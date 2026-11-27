// Each window's decode thread: turns the stream into pictures and leaves the
// newest one for the window thread, which uploads and draws it.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use winit::window::Window;

use crate::core::ui::{UiEvent, UiSink};
use crate::core::video::{Stats, VideoCmd, VideoEvent};
use crate::decode::{self, Decoder, Frame};

// The newest picture, with its stream generation.
pub type Slot = Arc<Mutex<Option<(u64, Frame)>>>;

pub fn spawn(win: u32, window: Arc<Window>, slot: Slot, stats: Arc<Stats>, ui: UiSink) -> Sender<VideoCmd> {
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name(format!("devbridge-video-{win}"))
        .spawn(move || {
            let mut gen = 0;
            let mut decoder: Option<Box<dyn Decoder>> = None;
            let mut waiting_key = true;
            let mut errors = 0;
            let mut size = (0, 0);
            let mut shown_first = false;
            let mut jpeg_failed = false;
            let event = |ev| ui.send(UiEvent::Video { win, ev });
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
                        *slot.lock().unwrap() = None;
                        window.request_redraw();
                        continue;
                    }
                    VideoCmd::Resize(..) | VideoCmd::Redraw => continue,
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
                *slot.lock().unwrap() = Some((gen, frame));
                window.request_redraw();
                if !shown_first {
                    shown_first = true;
                    event(VideoEvent::FirstFrame { gen });
                }
            }
        })
        .expect("video thread");
    tx
}
