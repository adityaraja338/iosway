// Each session's decode thread: turns the stream into pictures and keeps the
// newest one for every window that draws the session (its watchers). Frames
// are kept, never taken, so a tab and its pop-out both get each one, and a tab
// shown again draws the last frame at once.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use winit::window::Window;

use crate::core::ui::{UiEvent, UiSink};
use crate::core::video::{Stats, VideoCmd, VideoEvent};
use crate::core::SessionId;
use crate::decode::{self, Decoder, Frame};

// The newest picture of stream `gen`; `seq` goes up with every picture (and
// never back, across streams), so a view knows whether it has drawn it.
pub struct Latest {
    pub gen: u64,
    pub seq: u64,
    pub frame: Option<Arc<Frame>>,
}

pub type Shared = Arc<Mutex<Latest>>;
// The windows the decode thread redraws: those showing the session.
pub type Watchers = Arc<Mutex<Vec<Arc<Window>>>>;

/// What a view should upload: the frame and its seq, unless `seen` (the view's
/// last (session, seq)) says it's drawn already. The caller checks the gen.
pub fn fresh(latest: &Latest, session: SessionId, seen: Option<(SessionId, u64)>) -> Option<(u64, Arc<Frame>)> {
    let f = latest.frame.as_ref()?;
    (seen != Some((session, latest.seq))).then(|| (latest.seq, f.clone()))
}

pub fn redraw(watchers: &Watchers) {
    // Not under the lock: on macOS request_redraw from the decode thread waits
    // for the main thread, which may be waiting for this lock (watch, unwatch).
    let windows = watchers.lock().unwrap().clone();
    for w in windows {
        w.request_redraw();
    }
}

pub fn spawn(session: SessionId, latest: Shared, watchers: Watchers, stats: Arc<Stats>, ui: UiSink) -> Sender<VideoCmd> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name(format!("iosway-video-{}", session.0))
        .spawn(move || {
            let mut gen = 0;
            let mut decoder: Option<Box<dyn Decoder>> = None;
            let mut waiting_key = true;
            let mut errors = 0;
            let mut size = (0, 0);
            let mut shown_first = false;
            let mut jpeg_failed = false;
            let event = |ev| ui.send(UiEvent::Video { session, ev });
            while let Ok(cmd) = rx.recv() {
                let t0 = Instant::now();
                let got = match cmd {
                    VideoCmd::Quit => return,
                    VideoCmd::Reset { gen: g } => {
                        gen = g;
                        decoder = None;
                        waiting_key = true;
                        errors = 0;
                        size = (0, 0);
                        shown_first = false;
                        jpeg_failed = false;
                        let mut l = latest.lock().unwrap();
                        (l.gen, l.frame) = (g, None);
                        drop(l);
                        redraw(&watchers);
                        continue;
                    }
                    VideoCmd::Frame { gen: g, data } if g == gen && !data.is_empty() => {
                        let key = data[0] == 1;
                        if waiting_key && !key {
                            continue;
                        }
                        if decoder.is_none() {
                            match decode::pick() {
                                Ok(d) => decoder = Some(d),
                                // No decoder on this machine: the window switches to fallback mode and says why.
                                Err(msg) => {
                                    event(VideoEvent::DecodeFailed { gen, msg });
                                    waiting_key = true;
                                    continue;
                                }
                            }
                        }
                        match decoder.as_mut().unwrap().decode(&data[1..], key) {
                            Ok(f) => {
                                waiting_key = false;
                                errors = 0;
                                f
                            }
                            Err(msg) => {
                                errors += 1;
                                waiting_key = true;
                                decoder = None;
                                if errors >= 3 {
                                    event(VideoEvent::DecodeFailed { gen, msg });
                                }
                                None
                            }
                        }
                    }
                    VideoCmd::Jpeg { gen: g, data } if g == gen => match decode::jpeg::decode_jpeg(&data) {
                        Ok(f) => Some(f),
                        // Said once per stream, in the window.
                        Err(msg) => {
                            if !std::mem::replace(&mut jpeg_failed, true) {
                                event(VideoEvent::InitFailed(msg));
                            }
                            None
                        }
                    },
                    _ => continue,
                };
                let Some(frame) = got else { continue };
                let us = t0.elapsed().as_micros() as u32;
                let prev = stats.decode_us.load(Ordering::Relaxed);
                stats.decode_us.store(if prev == 0 { us } else { (prev * 9 + us) / 10 }, Ordering::Relaxed);
                if (frame.width, frame.height) != size {
                    size = (frame.width, frame.height);
                    event(VideoEvent::FrameSize { gen, width: size.0, height: size.1 });
                }
                let mut l = latest.lock().unwrap();
                l.seq += 1;
                (l.gen, l.frame) = (gen, Some(Arc::new(frame)));
                drop(l);
                // Straight from this thread, so latency is as with one window.
                redraw(&watchers);
                if !shown_first {
                    shown_first = true;
                    event(VideoEvent::FirstFrame { gen });
                }
            }
        })
        .expect("video thread");
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::SessionId;
    use crate::decode::{FrameData, Plane};

    const S1: SessionId = SessionId(1);
    const S2: SessionId = SessionId(2);

    fn frame(w: u32, h: u32) -> Frame {
        Frame { width: w, height: h, data: FrameData::Bgra(Plane { data: vec![0; (w * h * 4) as usize], stride: (w * 4) as usize }) }
    }

    #[test]
    fn latest_frame_reaches_two_views() {
        let l = Latest { gen: 3, seq: 1, frame: Some(Arc::new(frame(4, 4))) };
        assert!(fresh(&l, S1, None).is_some()); // the main window
        assert!(fresh(&l, S1, None).is_some()); // and the pop-out: not taken
        assert!(fresh(&l, S1, Some((S1, 1))).is_none()); // already shown
        assert!(fresh(&l, S1, Some((S2, 1))).is_some()); // a view that switched tabs uploads at once
    }

    // A tab shown again (its view's `seen` cleared) draws the kept frame of the same stream.
    #[test]
    fn showing_a_kept_frame_needs_no_new_stream() {
        let l = Latest { gen: 3, seq: 1, frame: Some(Arc::new(frame(4, 4))) };
        assert!(fresh(&l, S1, Some((S1, 1))).is_none());
        let (seq, f) = fresh(&l, S1, None).expect("the kept frame");
        assert_eq!((seq, l.gen, f.width), (1, 3, 4));
        assert!(fresh(&Latest { gen: 3, seq: 0, frame: None }, S1, None).is_none());
    }
}
