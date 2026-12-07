// A session: one Mac and one of its simulators. It owns the simulator's stream
// (live, or the fallback view), its decode thread and last frame, what's drawn
// over the picture, and the actions on the simulator. Windows draw it
// (viewer.rs View): a session no window shows pauses its live stream on the
// same connection and keeps its last frame, so showing it again is instant.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iosway_core::run_ios::RunLine;
use serde_json::{json, Value};
use winit::window::Window;

use crate::core::config::Config;
use crate::core::input::Mode;
use crate::core::net::{self, Device, LiveEvent, LiveHandle, TaskHandle};
use crate::core::ui::UiEvent;
use crate::core::video::{Stats, Toast, VideoCmd, VideoEvent};
use crate::core::SessionId;

use super::agents::AgentRun;
use super::chrome;
use super::conn::MacConn;
use super::platform;
use super::video::{self, Latest, Watchers};
use super::{Mac, Shared};

// The output panel keeps this many lines of a session's runs.
pub const OUTPUT_LINES: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dot {
    Idle,
    Live,
    Err,
}

// The Metro connected to a session (the Metro popup's Connect).
pub struct Metro {
    pub port: u16,
    pub root: PathBuf,
    // The Mac port the host gave it.
    pub mac_port: Option<u16>,
}

pub struct Session {
    pub id: SessionId,
    // Its Mac's key in sh.conns.
    pub mac: String,
    pub udid: String,
    pub name: String,
    pub runtime: String,
    pub metro: Option<Metro>,
    pub output: VecDeque<RunLine>,
    // A run (gpu/mod.rs start_run) is going.
    pub running: bool,
    // That run is an agent's: it gets the run's lines and end.
    pub agent_run: Option<AgentRun>,
    // Where an agent last acted (points) and when, for the tap dot.
    pub tap: Option<(f64, f64, Instant)>,
    quality: String,
    // The stream's generation: events and frames of an older stream are dropped.
    pub gen: u64,
    video_tx: Sender<VideoCmd>,
    pub latest: video::Shared,
    watchers: Watchers,
    pub stats: Arc<Stats>,
    live: Option<LiveHandle>,
    live_opened: bool,
    live_fatal: Option<String>,
    live_retry: Option<Instant>,
    fallback: Option<TaskHandle>,
    // Some window shows it; else its live stream is paused (fallback: stopped).
    visible: bool,
    landscape: Option<bool>,
    sim_dark: bool,
    pub recording: Option<Instant>,
    pasteboard_seen: Option<String>,
    pub status: String,
    pub dot: Dot,
    pub mode_label: String,
    pub fps_label: String,
    stats_due: Instant,
    // The picture: its size, the screen in points, live or fallback, shown yet.
    pub frame: (u32, u32),
    pub points: Option<(f64, f64)>,
    pub mode: Mode,
    pub has_picture: bool,
    // What's drawn over the video area.
    pub show_phone: bool,
    pub placeholder: Option<String>,
    pub banner: Option<String>,
    pub toast: Option<Toast>,
    pub offline: bool,
}

/// What to tell the live stream when the session's visibility changes.
pub fn visibility_msg(was: bool, now: bool) -> Option<Value> {
    match (was, now) {
        (true, false) => Some(json!({ "t": "pause" })),
        (false, true) => Some(json!({ "t": "resume" })),
        _ => None,
    }
}

/// A new session's simulator: a booted one, else the first iPhone, else the first.
pub fn default_device<'a>(free: &[&'a Device]) -> Option<&'a Device> {
    let free: Vec<&Device> = free.iter().copied().filter(|d| d.in_use_by.is_none()).collect();
    free.iter().find(|d| d.state == "Booted").or_else(|| free.iter().find(|d| d.name.starts_with("iPhone"))).or(free.first()).copied()
}

/// The Mac's simulators no session uses (two sessions never share one).
pub fn free_devices<'a>(devices: &'a [Device], sessions: &Sessions, mac: &str) -> Vec<&'a Device> {
    devices.iter().filter(|d| !sessions.on_mac(mac).any(|s| s.udid == d.udid)).collect()
}

impl Session {
    // The session's state before anything runs (no decode thread, no stream).
    pub fn new(id: SessionId, mac: String, device: &Device, quality: String) -> Session {
        Session {
            id,
            mac,
            udid: device.udid.clone(),
            name: device.name.clone(),
            runtime: device.runtime.clone(),
            metro: None,
            output: VecDeque::new(),
            running: false,
            agent_run: None,
            tap: None,
            quality,
            gen: 0,
            video_tx: std::sync::mpsc::channel().0,
            latest: Arc::new(Mutex::new(Latest { gen: 0, seq: 0, frame: None })),
            watchers: Arc::new(Mutex::new(Vec::new())),
            stats: Arc::new(Stats::default()),
            live: None,
            live_opened: false,
            live_fatal: None,
            live_retry: None,
            fallback: None,
            visible: true,
            landscape: None,
            sim_dark: platform::desktop_dark(),
            recording: None,
            pasteboard_seen: None,
            status: format!("Connecting to {}…", device.name),
            dot: Dot::Idle,
            mode_label: String::new(),
            fps_label: String::new(),
            stats_due: Instant::now() + Duration::from_secs(1),
            frame: (0, 0),
            points: None,
            mode: Mode::None,
            has_picture: false,
            show_phone: false,
            placeholder: Some(format!("Connecting to {}…", device.name)),
            banner: None,
            toast: None,
            offline: false,
        }
    }

    /// A session on `device`: its decode thread, and /live connecting.
    pub fn start(sh: &Shared, id: SessionId, mac: String, device: &Device, quality: String) -> Session {
        let mut s = Session::new(id, mac, device, quality);
        s.video_tx = video::spawn(id, s.latest.clone(), s.watchers.clone(), s.stats.clone(), sh.ui.clone());
        s.gen = sh.next_gen();
        let _ = s.video_tx.send(VideoCmd::Reset { gen: s.gen });
        s.pull_pasteboard(sh, false);
        s.start_live(sh);
        s
    }

    /// Ends the session: a recording is saved, the streams and decode thread stop.
    pub fn stop(&mut self, sh: &Shared) {
        self.finish_recording(sh);
        self.stop_streams();
        let _ = self.video_tx.send(VideoCmd::Quit);
        self.watchers.lock().unwrap().clear();
    }

    pub fn push_output(&mut self, line: RunLine) {
        if let Some(r) = self.agent_run.as_mut() {
            if r.lines.len() >= OUTPUT_LINES {
                r.lines.remove(0);
            }
            r.lines.push(line.clone());
        }
        if self.output.len() >= OUTPUT_LINES {
            self.output.pop_front();
        }
        self.output.push_back(line);
    }

    /// Where an agent last acted (points) and the dot's alpha, while the dot lasts.
    /// None before the picture's size is known (the point can't be placed).
    pub fn tap_dot(&self, now: Instant) -> Option<((f64, f64), f32)> {
        let (x, y, at) = self.tap?;
        self.points?;
        Some(((x, y), chrome::tap_alpha(now.saturating_duration_since(at))?))
    }

    pub fn is_pad(&self) -> bool {
        self.name.starts_with("iPad")
    }

    // ---- the windows drawing it ----------------------------------------------------

    pub fn watch(&self, w: Arc<Window>) {
        let mut ws = self.watchers.lock().unwrap();
        if !ws.iter().any(|x| x.id() == w.id()) {
            ws.push(w);
        }
    }

    pub fn unwatch(&self, w: &Window) {
        self.watchers.lock().unwrap().retain(|x| x.id() != w.id());
    }

    pub fn redraw(&self) {
        video::redraw(&self.watchers);
    }

    /// Shown by some window or not: live pauses and resumes on the same
    /// connection (the host replays from the last keyframe); the fallback
    /// view's polling stops and starts again.
    pub fn set_visible(&mut self, sh: &Shared, on: bool) {
        let Some(msg) = visibility_msg(self.visible, on) else { return };
        self.visible = on;
        match self.mode {
            Mode::Live => self.send_live(msg),
            Mode::Fallback if on => self.spawn_fallback(sh),
            Mode::Fallback => self.fallback = None,
            Mode::None => {}
        }
    }

    // ---- state shown over the picture ------------------------------------------------

    fn set_status(&mut self, text: impl Into<String>, dot: Dot) {
        self.status = text.into();
        self.dot = dot;
        self.redraw();
    }

    pub fn toast(&mut self, text: impl Into<String>, err: bool) {
        let until = Instant::now() + Duration::from_millis(if err { 4500 } else { 1600 });
        self.toast = Some(Toast { text: text.into(), err, until });
        self.redraw();
    }

    fn set_placeholder(&mut self, text: impl Into<String>) {
        if !self.show_phone {
            self.placeholder = Some(text.into());
        }
        self.redraw();
    }

    fn conn<'a>(&self, sh: &'a Shared) -> Option<&'a MacConn> {
        sh.conns.get(&self.mac)
    }

    pub fn online(&self, sh: &Shared) -> bool {
        self.conn(sh).is_some_and(|c| c.state == Mac::Online)
    }

    // The Mac's HTTP client and config, for calls to it.
    fn http(&self, sh: &Shared) -> Option<(reqwest::Client, Config)> {
        self.conn(sh).map(|c| (c.client.clone(), c.cfg.clone()))
    }

    // ---- connection state ------------------------------------------------------------

    pub fn on_mac_online(&mut self, sh: &Shared, was: Mac) {
        if was == Mac::Online {
            return;
        }
        self.banner = None;
        self.offline = false;
        if was == Mac::Offline {
            self.toast("Reconnected to the Mac", false);
        }
        if !self.stream_active() {
            self.live_retry = None;
            self.start_live(sh);
        }
        self.redraw();
    }

    pub fn on_mac_lost(&mut self, refused: bool, msg: &str) {
        self.stop_streams();
        self.offline = true;
        self.banner = Some(if refused { msg.to_string() } else { format!("{msg} Reconnecting…") });
        self.set_status(if refused { "Not allowed by the Mac" } else { "Mac disconnected · reconnecting…" }, Dot::Err);
        if self.recording.is_some() {
            self.recording = None;
            self.toast("Recording stopped: the Mac disconnected", true);
        }
        if !self.has_picture {
            self.set_placeholder(if refused { msg.to_string() } else { "Waiting for the Mac…".into() });
        }
    }

    // The Mac was paired again (a new address or token): its connection is
    // new, and the stream starts again once it answers (on_mac_online).
    pub fn on_mac_changed(&mut self, sh: &Shared) {
        self.finish_recording(sh);
        self.stop_streams();
        self.banner = None;
        self.offline = false;
        self.set_status("Connecting to the Mac…", Dot::Idle);
    }

    fn stream_active(&self) -> bool {
        match self.mode {
            Mode::Live => self.live.is_some(),
            Mode::Fallback => self.fallback.is_some(),
            Mode::None => false,
        }
    }

    // A later `iosway view` for this simulator: another quality, or another
    // try at live after the fallback view, restarts the stream.
    pub fn refresh(&mut self, sh: &Shared, quality: Option<&str>) {
        let changed = quality.is_some_and(|q| q != self.quality);
        if let Some(q) = quality {
            self.quality = q.to_string();
        }
        if (changed || self.mode == Mode::Fallback) && self.online(sh) {
            self.stop_streams();
            self.start_live(sh);
        }
    }

    fn stop_streams(&mut self) {
        self.live = None;
        self.fallback = None;
        self.live_retry = None;
    }

    fn start_live(&mut self, sh: &Shared) {
        let Some((_, cfg)) = self.http(sh) else { return };
        self.fallback = None;
        self.mode = Mode::Live;
        self.mode_label = "Live".into();
        self.live_opened = false;
        self.live_fatal = None;
        let live = net::spawn_live(sh.rt.handle(), cfg, self.udid.clone(), self.quality.clone(), self.gen, sh.ui.clone(), self.video_tx.clone());
        // A session in the background starts paused (sent once the socket opens).
        if !self.visible {
            live.send(&json!({ "t": "pause" }));
        }
        self.live = Some(live);
        if !self.has_picture {
            self.set_status(format!("Connecting to {}…", self.name), Dot::Idle);
        }
    }

    fn start_fallback(&mut self, sh: &Shared, reason: &str) {
        self.live = None;
        self.mode = Mode::Fallback;
        self.mode_label = "Fallback".into();
        self.spawn_fallback(sh);
        self.set_status(format!("{} · fallback view ({reason})", self.name), Dot::Idle);
    }

    fn spawn_fallback(&mut self, sh: &Shared) {
        let Some((client, cfg)) = self.http(sh).filter(|_| self.visible) else { return };
        self.fallback = Some(net::spawn_fallback(sh.rt.handle(), cfg, client, self.udid.clone(), self.gen, sh.ui.clone(), self.video_tx.clone()));
    }

    pub fn send_live(&self, v: Value) {
        if let Some(l) = &self.live {
            l.send(&v);
        }
    }

    // Returns the reason if the Mac refused this computer.
    pub fn on_live(&mut self, sh: &Shared, ev: LiveEvent) -> Option<String> {
        if self.mode != Mode::Live {
            return None;
        }
        match ev {
            LiveEvent::Opened => self.live_opened = true,
            LiveEvent::Text(v) => {
                let msg = v["msg"].as_str().unwrap_or_default().to_string();
                match v["t"].as_str().unwrap_or_default() {
                    "info" => {
                        let (w, h) = (v["points"]["w"].as_f64().unwrap_or(0.0), v["points"]["h"].as_f64().unwrap_or(0.0));
                        self.points = (w > 0.0 && h > 0.0).then_some((w, h));
                        if !self.has_picture {
                            self.set_status(format!("{} · waiting for the screen", self.name), Dot::Live);
                        }
                    }
                    "status" => {
                        if !self.has_picture {
                            self.set_placeholder(msg.clone());
                        }
                        self.set_status(msg, Dot::Idle);
                    }
                    "warn" => {
                        if self.has_picture {
                            self.toast(msg, false);
                        } else {
                            self.set_placeholder(msg);
                        }
                    }
                    "error" => self.toast(msg, true),
                    "fatal" => self.live_fatal = Some(msg),
                    _ => {}
                }
            }
            LiveEvent::Closed { code, reason } => {
                self.live = None;
                if code == 4003 {
                    return Some(reason);
                }
                // Another PC watches this simulator (one PC per simulator): final, no
                // retry and no fallback view; the host's reason says who.
                if code == 4010 {
                    let why = if reason.is_empty() { format!("{} is in use by another computer.", self.name) } else { reason };
                    self.set_status(why.clone(), Dot::Err);
                    self.set_placeholder(why);
                    return None;
                }
                if code == 4000 || !self.online(sh) {
                    self.set_status("Mac disconnected · reconnecting…", Dot::Err);
                    self.live_retry = Some(Instant::now() + Duration::from_millis(2000));
                } else if self.live_fatal.is_some() || !self.live_opened {
                    let why = self.live_fatal.clone().unwrap_or_else(|| "Live view unavailable.".into());
                    self.toast(format!("{why} Using the slower fallback view."), true);
                    self.start_fallback(sh, &why);
                } else {
                    self.set_status("Reconnecting…", Dot::Err);
                    self.live_retry = Some(Instant::now() + Duration::from_millis(1500));
                }
            }
        }
        None
    }

    pub fn on_fallback_error(&mut self, sh: &Shared, msg: &str) {
        if self.mode == Mode::Fallback && self.online(sh) {
            self.set_status(format!("Disconnected: {msg}. Retrying…"), Dot::Err);
        }
    }

    pub fn on_video(&mut self, sh: &Shared, v: VideoEvent) {
        match v {
            VideoEvent::FrameSize { gen, width, height } if gen == self.gen => {
                if (width, height) != self.frame {
                    self.frame = (width, height);
                    let landscape = width > height;
                    if self.landscape != Some(landscape) {
                        self.landscape = Some(landscape);
                        if self.mode == Mode::Live {
                            self.send_live(json!({ "t": "orientation", "landscape": landscape }));
                        }
                    }
                    self.redraw();
                }
            }
            VideoEvent::FirstFrame { gen } if gen == self.gen => {
                self.has_picture = true;
                self.show_phone = true;
                self.placeholder = None;
                let name = self.name.clone();
                if self.mode == Mode::Live {
                    self.set_status(name, Dot::Live);
                } else {
                    self.set_status(format!("{name} · fallback view"), Dot::Live);
                }
            }
            VideoEvent::DecodeFailed { gen, msg } if gen == self.gen && self.mode == Mode::Live => {
                let why = format!("This computer couldn't decode the video ({msg}).");
                self.toast(format!("{why} Using the slower fallback view."), true);
                self.start_fallback(sh, &why);
            }
            VideoEvent::InitFailed(msg) => {
                self.set_placeholder(format!("Couldn't start video on this computer: {msg}"));
                self.set_status("Video unavailable", Dot::Err);
            }
            _ => {}
        }
    }

    // ---- timed work ------------------------------------------------------------------

    pub fn next_deadline(&self) -> Option<Instant> {
        [self.toast.as_ref().map(|t| t.until), self.live_retry, Some(self.stats_due)].into_iter().flatten().min()
    }

    pub fn tick(&mut self, sh: &Shared, now: Instant) {
        if self.toast.as_ref().is_some_and(|t| t.until <= now) {
            self.toast = None;
            self.redraw();
        }
        if self.live_retry.is_some_and(|t| t <= now) {
            self.live_retry = None;
            if self.mode == Mode::Live && self.online(sh) && self.live.is_none() {
                self.start_live(sh);
            }
        }
        if self.stats_due <= now {
            self.stats_due = now + Duration::from_secs(1);
            let fps = self.stats.presented.swap(0, Ordering::Relaxed);
            let ms = self.stats.decode_us.load(Ordering::Relaxed) as f32 / 1000.0;
            let label = if !self.has_picture || !self.online(sh) {
                String::new()
            } else if self.mode == Mode::Live {
                format!("{fps} fps · {ms:.1} ms")
            } else {
                format!("{fps} fps")
            };
            if label != self.fps_label || self.recording.is_some() {
                self.fps_label = label;
                self.redraw();
            }
        }
    }

    // ---- actions on the Mac ----------------------------------------------------------

    pub fn fallback_input(&self, sh: &Shared, mut ev: Value) {
        if let Some(c) = self.conn(sh) {
            ev["device"] = json!(self.udid);
            let _ = c.input_tx.send(ev);
        }
    }

    pub fn toggle_appearance(&mut self, sh: &Shared) {
        let Some((client, cfg)) = self.http(sh) else { return };
        self.sim_dark = !self.sim_dark;
        let action = if self.sim_dark { "dark" } else { "light" };
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        sh.rt.spawn(async move {
            match net::post_json(&client, &cfg, "/sim", json!({ "action": action, "device": udid })).await {
                Ok(()) => ui.toast(Some(id), if action == "dark" { "Dark mode" } else { "Light mode" }, false),
                Err(e) => ui.toast(Some(id), e, true),
            }
        });
    }

    /// Asks the Mac to shut this simulator down now (Stop, a pop-out's Close the
    /// session, Quit). The session is gone by the reply, so a failure is the app's
    /// toast. The task, so quitting can wait for the call to go out.
    pub fn shut_down_simulator(&self, sh: &Shared) -> Option<tokio::task::JoinHandle<()>> {
        let (client, cfg) = self.http(sh)?;
        let (ui, name, udid) = (sh.ui.clone(), self.name.clone(), self.udid.clone());
        Some(sh.rt.spawn(async move {
            if let Err(e) = net::post_json(&client, &cfg, "/sim", json!({ "action": "shutdown", "device": udid })).await {
                ui.toast(None, format!("Couldn't shut down {name}: {e}"), true);
            }
        }))
    }

    pub fn screenshot(&mut self, sh: &Shared) {
        let file = platform::downloads_dir().join(format!("Simulator {}.png", platform::timestamp()));
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        sh.rt.spawn(async move {
            let r = net::get_screenshot(&client, &cfg, &udid).await.and_then(|png| std::fs::write(&file, png).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.toast(Some(id), "Screenshot saved to Downloads", false),
                Err(e) => ui.toast(Some(id), format!("Screenshot failed: {e}"), true),
            }
        });
    }

    // Primary+V: puts this computer's clipboard on the simulator's pasteboard (so
    // iOS's own Paste menu has it too) and types it. ⌘V from here makes iOS ask
    // "Allow Paste?" every time, so it's only for text a US keyboard can't type.
    // In fallback mode the text is typed.
    pub fn paste(&mut self, sh: &Shared) {
        let Some(text) = platform::clipboard().filter(|t| !t.is_empty()) else {
            return self.toast("The clipboard has no text", false);
        };
        let Some(tx) = self.live.as_ref().filter(|_| self.mode == Mode::Live).map(|l| l.tx.clone()) else {
            let text: String = text.chars().take(2000).collect();
            return self.fallback_input(sh, json!({ "kind": "text", "text": text }));
        };
        self.pasteboard_seen = Some(text.clone());
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        sh.rt.spawn(async move {
            let msg = match net::set_pasteboard(&client, &cfg, &udid, &text).await {
                Ok(()) if typable(&text) => json!({ "t": "text", "text": text }),
                Ok(()) => json!({ "t": "key", "code": 25, "shift": false, "meta": true, "alt": false }),
                Err(e) => return ui.toast(Some(id), format!("Paste failed: {e}"), true),
            };
            let _ = tx.send(msg.to_string());
        });
    }

    pub fn pull_pasteboard(&self, sh: &Shared, copied: bool) {
        let Some((client, cfg)) = self.http(sh).filter(|_| self.online(sh)) else { return };
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        sh.rt.spawn(async move {
            match net::get_pasteboard(&client, &cfg, &udid).await {
                Ok(text) => ui.send(UiEvent::Pasteboard { session: id, text, copied }),
                Err(e) if copied => ui.toast(Some(id), format!("Couldn't read the iOS clipboard: {e}"), true),
                Err(_) => {}
            }
        });
    }

    pub fn on_pasteboard(&mut self, text: String, copied: bool) {
        let first = self.pasteboard_seen.is_none();
        let changed = self.pasteboard_seen.as_deref() != Some(text.as_str());
        self.pasteboard_seen = Some(text.clone());
        if text.is_empty() || !(copied || (changed && !first)) {
            return;
        }
        if platform::set_clipboard(&text) {
            if copied {
                self.toast("Copied to the clipboard", false);
            }
        } else {
            self.toast("Couldn't put the iOS copy on the clipboard", true);
        }
    }

    pub fn rotate(&mut self, sh: &Shared, dir: &'static str) {
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        sh.rt.spawn(async move {
            if let Err(e) = net::post_json(&client, &cfg, "/sim", json!({ "action": format!("rotate-{dir}"), "device": udid })).await {
                ui.toast(Some(id), e, true);
            }
        });
    }

    pub fn toggle_recording(&mut self, sh: &Shared) {
        if self.recording.is_some() {
            return self.finish_recording(sh);
        }
        let Some((client, cfg)) = self.http(sh) else { return };
        self.recording = Some(Instant::now());
        self.redraw();
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        sh.rt.spawn(async move {
            if let Err(e) = net::record(&client, &cfg, &udid, true).await {
                ui.send(UiEvent::RecordingEnded { session: id });
                ui.toast(Some(id), format!("Couldn't start recording: {e}"), true);
            }
        });
    }

    // Stops a running recording and saves it to Downloads (also when the
    // session stops, and before the app quits).
    pub fn finish_recording(&mut self, sh: &Shared) {
        if self.recording.take().is_none() {
            return;
        }
        self.toast("Saving the recording…", false);
        let file = platform::downloads_dir().join(format!("Simulator Recording {}.mp4", platform::timestamp()));
        let Some((client, cfg)) = self.http(sh) else { return };
        let (ui, id, udid) = (sh.ui.clone(), self.id, self.udid.clone());
        let task = sh.rt.spawn(async move {
            let r = net::record(&client, &cfg, &udid, false).await.and_then(|mp4| std::fs::write(&file, mp4.unwrap_or_default()).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.toast(Some(id), "Recording saved to Downloads", false),
                Err(e) => ui.toast(Some(id), format!("Recording failed: {e}"), true),
            }
        });
        sh.saves.borrow_mut().push(task);
    }

    pub fn recording_ended(&mut self) {
        self.recording = None;
        self.redraw();
    }
}

// The app's sessions, in tab order.
#[derive(Default)]
pub struct Sessions {
    list: Vec<Session>,
    next: u64,
}

impl Sessions {
    pub fn add(&mut self, s: Session) {
        self.list.push(s);
    }

    pub fn next_id(&mut self) -> SessionId {
        self.next += 1;
        SessionId(self.next)
    }

    pub fn get(&self, id: SessionId) -> Option<&Session> {
        self.list.iter().find(|s| s.id == id)
    }

    pub fn get_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.list.iter_mut().find(|s| s.id == id)
    }

    pub fn remove(&mut self, id: SessionId) -> Option<Session> {
        let i = self.list.iter().position(|s| s.id == id)?;
        Some(self.list.remove(i))
    }

    pub fn iter(&self) -> impl Iterator<Item = &Session> {
        self.list.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Session> {
        self.list.iter_mut()
    }

    pub fn by_gen(&mut self, gen: u64) -> Option<&mut Session> {
        self.list.iter_mut().find(|s| s.gen == gen)
    }

    pub fn on_mac<'a>(&'a self, mac: &'a str) -> impl Iterator<Item = &'a Session> {
        self.list.iter().filter(move |s| s.mac == mac)
    }
}

// What the host's /live "text" can type: printable ASCII, newlines and tabs, up to its 2000 characters.
fn typable(text: &str) -> bool {
    text.chars().count() <= 2000 && text.chars().all(|c| matches!(c, ' '..='~' | '\n' | '\r' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn paste_types_what_a_us_keyboard_can() {
        assert!(typable("Hello, world!\n\tx = [1, 2]; ~`"));
        assert!(!typable("café"));
        assert!(!typable("👍"));
        assert!(!typable(&"a".repeat(2001)));
    }

    fn dev(udid: &str, name: &str, state: &str) -> Device {
        Device { udid: udid.into(), name: name.into(), state: state.into(), runtime: "iOS 26.0".into(), rank: 0, in_use_by: None }
    }

    fn shared() -> Shared {
        let (tx, _rx) = std::sync::mpsc::channel();
        Shared {
            conns: Default::default(),
            macs: None,
            config_error: None,
            rt: tokio::runtime::Builder::new_current_thread().build().unwrap(),
            ui: crate::core::ui::UiSink::new(tx, Arc::new(|| {})),
            next_gen: Default::default(),
            outbox: Default::default(),
            saves: Default::default(),
        }
    }

    #[test]
    fn live_closed_4010_shows_the_reason_and_stays_put() {
        let sh = shared();
        let mut s = Session::new(SessionId(1), "mac-a".into(), &dev("X", "iPhone 17", "Booted"), "balanced".into());
        s.mode = Mode::Live;
        let reason = "iPhone 17 is in use by Aadi-PC.".to_string();
        assert_eq!(s.on_live(&sh, LiveEvent::Closed { code: 4010, reason: reason.clone() }), None);
        assert_eq!(s.status, reason);
        assert_eq!(s.placeholder.as_deref(), Some(reason.as_str()));
        // Final: no retry, no fallback view.
        assert!(s.live_retry.is_none());
        assert_eq!(s.mode, Mode::Live);
        assert!(s.fallback.is_none());
    }

    #[test]
    fn visibility_messages_only_on_change() {
        assert_eq!(visibility_msg(true, false), Some(json!({"t": "pause"})));
        assert_eq!(visibility_msg(false, true), Some(json!({"t": "resume"})));
        assert_eq!(visibility_msg(true, true), None);
        assert_eq!(visibility_msg(false, false), None);
    }

    #[test]
    fn default_device_prefers_booted_then_iphone() {
        let (pad, phone, booted) = (dev("1", "iPad Air", "Shutdown"), dev("2", "iPhone 17", "Shutdown"), dev("3", "iPad Pro", "Booted"));
        assert_eq!(default_device(&[&pad, &phone, &booted]).unwrap().udid, "3");
        assert_eq!(default_device(&[&pad, &phone]).unwrap().udid, "2");
        assert_eq!(default_device(&[&pad]).unwrap().udid, "1");
        assert!(default_device(&[]).is_none());
        // Another PC's simulator is never the default.
        let taken = Device { in_use_by: Some("Aadi-PC".into()), ..dev("4", "iPhone 17 Pro", "Booted") };
        assert_eq!(default_device(&[&taken, &pad, &phone]).unwrap().udid, "2");
    }

    #[test]
    fn free_devices_skip_this_macs_sessions_only() {
        let devices = [dev("X", "iPhone 17", "Booted"), dev("Y", "iPhone 17 Pro", "Shutdown")];
        let mut sessions = Sessions::default();
        let id = sessions.next_id();
        sessions.add(Session::new(id, "mac-a".into(), &devices[0], "balanced".into()));
        let udids = |mac| free_devices(&devices, &sessions, mac).iter().map(|d| d.udid.clone()).collect::<Vec<_>>();
        assert_eq!(udids("mac-a"), ["Y"]);
        assert_eq!(udids("mac-b"), ["X", "Y"]);
        assert!(sessions.on_mac("mac-a").count() == 1 && sessions.on_mac("mac-b").count() == 0);
    }

    #[test]
    fn a_tap_dot_lives_1_5_s_and_needs_the_screen_size() {
        let mut s = Session::new(SessionId(1), "mac-a".into(), &dev("X", "iPhone 17", "Booted"), "balanced".into());
        let t0 = Instant::now();
        s.tap = Some((10., 20., t0));
        assert_eq!(s.tap_dot(t0), None);
        s.points = Some((393., 852.));
        assert_eq!(s.tap_dot(t0), Some(((10., 20.), 0.8)));
        assert!(s.tap_dot(t0 + Duration::from_millis(750)).is_some());
        assert_eq!(s.tap_dot(t0 + chrome::TAP_DOT), None);
    }
}
