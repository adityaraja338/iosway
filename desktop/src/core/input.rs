// Input on the simulator's picture, independent of the OS: pointer gestures
// (touches, the bottom-bezel Home swipe, the hardware buttons on the frame),
// the wheel, and the keyboard. Each window feeds it events and gets back the
// calls to make on the Mac. Timed work (throttled drag moves, batched wheel and
// typing, the second Home press, reading the pasteboard after a copy) comes out
// of `tick` once `next_deadline` has passed.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::layout::{HwButton, Layout};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    None,
    Live,
    Fallback,
}

// `primary` is the shortcut modifier: Command on macOS, Ctrl elsewhere. It is
// sent to iOS as Command.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub primary: bool,
}

// Coordinates are pixels in the video area (where `layout` was computed).
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    PointerDown { x: f32, y: f32 },
    PointerMove { x: f32, y: f32 },
    PointerUp { x: f32, y: f32 },
    // Positive dy scrolls down (towards later content), in pixels.
    Wheel { x: f32, y: f32, dx: f32, dy: f32 },
    // `hid` is the USB HID usage code of the physical key.
    Key { hid: u32, down: bool, mods: Mods },
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum HostCall {
    // A message on the live WebSocket.
    Live(Value),
    // A fallback-mode POST /input body; the caller adds the device.
    Input(Value),
    Toast(String, bool),
    Screenshot,
    Paste,
    PullPasteboard,
}

// Drag moves go out at most this often (a mouse can report at 1000 Hz).
const MOVE_INTERVAL: Duration = Duration::from_millis(8);
const WHEEL_BATCH: Duration = Duration::from_millis(50);
const TYPED_BATCH: Duration = Duration::from_millis(120);
const HOME_AGAIN: Duration = Duration::from_millis(150);
const PASTEBOARD_AFTER_COPY: Duration = Duration::from_millis(400);

// HID usage codes used for shortcuts.
const HID_A: u32 = 4;
const HID_C: u32 = 6;
const HID_H: u32 = 11;
const HID_S: u32 = 22;
const HID_V: u32 = 25;
const HID_X: u32 = 27;

struct Press {
    nx: f32,
    ny: f32,
    x: f32,
    y: f32,
    at: Instant,
    // Started on the bottom bezel: a swipe up there becomes Home or App Switcher,
    // because idb can't send the "edge swipe" touches iOS's system gestures need.
    edge: bool,
    last_x: f32,
    last_y: f32,
    last_motion: Instant,
}

#[derive(Default)]
struct Wheel {
    dx: f32,
    dy: f32,
    at: Option<(f32, f32)>,
    due: Option<Instant>,
}

pub struct ViewerState {
    pub mode: Mode,
    // The Mac is connected and the window shows a picture: input goes out.
    pub online: bool,
    pub has_picture: bool,
    // Where the phone is in the video area, and the display scale.
    pub layout: Layout,
    pub scale: f32,
    // The device's screen in points (from the live stream's "info").
    pub points: Option<(f64, f64)>,
    pub frame: (u32, u32),
    // Where to draw the touch indicator.
    pub touch: Option<(f32, f32)>,
    press: Option<Press>,
    side_down: Option<Instant>,
    pending_move: Option<(f32, f32)>,
    last_move: Option<Instant>,
    wheel: Wheel,
    typed: String,
    typed_due: Option<Instant>,
    home_again: Option<Instant>,
    pasteboard_due: Option<Instant>,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewerState {
    pub fn new() -> Self {
        ViewerState {
            mode: Mode::None,
            online: false,
            has_picture: false,
            layout: Layout::default(),
            scale: 1.0,
            points: None,
            frame: (0, 0),
            touch: None,
            press: None,
            side_down: None,
            pending_move: None,
            last_move: None,
            wheel: Wheel::default(),
            typed: String::new(),
            typed_due: None,
            home_again: None,
            pasteboard_due: None,
        }
    }

    pub fn handle(&mut self, ev: InputEvent) -> Vec<HostCall> {
        self.handle_at(ev, Instant::now())
    }

    pub fn handle_at(&mut self, ev: InputEvent, now: Instant) -> Vec<HostCall> {
        let mut out = Vec::new();
        match ev {
            InputEvent::PointerDown { x, y } => self.down(x, y, now, &mut out),
            InputEvent::PointerMove { x, y } => self.moved(x, y, now, &mut out),
            InputEvent::PointerUp { x, y } => self.up(x, y, now, &mut out),
            InputEvent::Wheel { x, y, dx, dy } => self.on_wheel(x, y, dx, dy, now),
            InputEvent::Key { hid, down: true, mods } => self.key(hid, mods, now, &mut out),
            InputEvent::Key { .. } => {}
            InputEvent::Text(t) => {
                if self.mode == Mode::Fallback {
                    let before = self.typed.len();
                    self.typed.extend(t.chars().filter(|c| !c.is_control()));
                    if self.typed.len() != before {
                        self.typed_due = Some(now + TYPED_BATCH);
                    }
                }
            }
        }
        out
    }

    // The earliest time `tick` has work to do.
    pub fn next_deadline(&self) -> Option<Instant> {
        let moved = self.pending_move.and(self.last_move).map(|t| t + MOVE_INTERVAL);
        [moved, self.wheel.due, self.typed_due, self.home_again, self.pasteboard_due].into_iter().flatten().min()
    }

    pub fn tick(&mut self, now: Instant) -> Vec<HostCall> {
        let mut out = Vec::new();
        let due = |t: Option<Instant>| t.is_some_and(|t| t <= now);
        if self.pending_move.is_some() && due(self.last_move.map(|t| t + MOVE_INTERVAL)) {
            self.flush_move(now, &mut out);
        }
        if due(self.wheel.due) {
            self.flush_wheel(&mut out);
        }
        if due(self.typed_due) {
            self.flush_typed(&mut out);
        }
        if due(self.home_again) {
            self.home_again = None;
            self.press_button("HOME", &mut out);
        }
        if due(self.pasteboard_due) {
            self.pasteboard_due = None;
            out.push(HostCall::PullPasteboard);
        }
        out
    }

    // Lets go of a touch in progress (the Mac went away, another device).
    pub fn cancel(&mut self) -> Vec<HostCall> {
        let mut out = Vec::new();
        if let Some(p) = self.press.take() {
            if self.mode == Mode::Live && !p.edge {
                out.push(HostCall::Live(serde_json::json!({ "t": "touch", "p": "up", "x": p.nx, "y": p.ny })));
            }
        }
        self.pending_move = None;
        self.side_down = None;
        self.touch = None;
        out
    }

    // A hardware button: the toolbar's Home, the frame's side and volume buttons.
    pub fn press_button(&mut self, name: &str, out: &mut Vec<HostCall>) {
        if !self.online {
            return;
        }
        if self.mode == Mode::Live {
            return out.push(HostCall::Live(serde_json::json!({ "t": "button", "name": name })));
        }
        let mapped = match name {
            "HOME" => "home",
            "SIDE_BUTTON" => "side-button",
            "LOCK" => "lock",
            "SIRI" => "siri",
            _ => return out.push(HostCall::Toast("Volume buttons need the live view".into(), true)),
        };
        out.push(HostCall::Input(serde_json::json!({ "kind": "button", "button": mapped })));
    }

    // Double Home press, which is how Simulator's own "App Switcher" works.
    pub fn app_switcher(&mut self, now: Instant, out: &mut Vec<HostCall>) {
        self.press_button("HOME", out);
        self.home_again = Some(now + HOME_AGAIN);
    }

    fn active(&self) -> bool {
        self.online && self.has_picture
    }

    fn down(&mut self, x: f32, y: f32, now: Instant, out: &mut Vec<HostCall>) {
        if !self.active() {
            return;
        }
        let (l, s) = (self.layout, self.scale);
        match l.button_at(x, y, s) {
            Some(HwButton::Side) => self.side_down = Some(now),
            Some(HwButton::VolumeUp) => self.press_button("VOLUME_UP", out),
            Some(HwButton::VolumeDown) => self.press_button("VOLUME_DOWN", out),
            None if !l.accepts_touch(x, y, s) => {}
            None => {
                let (nx, ny) = l.normalize(x, y);
                let edge = l.in_bottom_bezel(x, y, s);
                self.press = Some(Press { nx, ny, x, y, at: now, edge, last_x: x, last_y: y, last_motion: now });
                self.touch = Some((x, y));
                if self.mode == Mode::Live && !edge {
                    out.push(HostCall::Live(serde_json::json!({ "t": "touch", "p": "down", "x": nx, "y": ny })));
                    self.last_move = Some(now);
                }
            }
        }
    }

    fn moved(&mut self, x: f32, y: f32, now: Instant, out: &mut Vec<HostCall>) {
        let threshold = 4.0 * self.scale;
        let live = self.mode == Mode::Live;
        let Some(p) = self.press.as_mut() else { return };
        self.touch = Some((x, y));
        if p.edge {
            // Only track whether the pointer is still moving (for "hold" = App Switcher).
            if (x - p.last_x).hypot(y - p.last_y) > threshold {
                (p.last_x, p.last_y, p.last_motion) = (x, y, now);
            }
        } else if live {
            self.pending_move = Some(self.layout.normalize(x, y));
            if self.last_move.is_none_or(|t| now >= t + MOVE_INTERVAL) {
                self.flush_move(now, out);
            }
        }
    }

    fn flush_move(&mut self, now: Instant, out: &mut Vec<HostCall>) {
        if let (Some((x, y)), true) = (self.pending_move.take(), self.press.is_some()) {
            out.push(HostCall::Live(serde_json::json!({ "t": "touch", "p": "move", "x": x, "y": y })));
            self.last_move = Some(now);
        }
    }

    fn up(&mut self, x: f32, y: f32, now: Instant, out: &mut Vec<HostCall>) {
        if let Some(t) = self.side_down.take() {
            let held = now - t;
            if self.mode == Mode::Live && held > Duration::from_millis(600) {
                out.push(HostCall::Live(serde_json::json!({ "t": "button", "name": "SIDE_BUTTON", "hold": held.as_secs_f32() })));
            } else {
                self.press_button("SIDE_BUTTON", out);
            }
            return;
        }
        let Some(p) = self.press.take() else { return };
        let (nx, ny) = self.layout.normalize(x, y);
        self.touch = None;
        self.pending_move = None;
        if p.edge {
            // Swipe up from the bottom frame: a flick is Home; moving up and
            // pausing before letting go is App Switcher, like on the phone.
            if p.y - y > 30.0 * self.scale {
                if now - p.last_motion > Duration::from_millis(300) {
                    self.app_switcher(now, out);
                } else {
                    self.press_button("HOME", out);
                }
            }
        } else if self.mode == Mode::Live {
            out.push(HostCall::Live(serde_json::json!({ "t": "touch", "p": "move", "x": nx, "y": ny })));
            out.push(HostCall::Live(serde_json::json!({ "t": "touch", "p": "up", "x": nx, "y": ny })));
        } else {
            let ms = (now - p.at).as_millis() as u64;
            let dist = (x - p.x).hypot(y - p.y) / self.scale;
            out.push(HostCall::Input(if dist >= 8.0 {
                serde_json::json!({ "kind": "swipe", "nx": p.nx, "ny": p.ny, "nx2": nx, "ny2": ny, "ms": ms.max(80) })
            } else if ms < 450 {
                serde_json::json!({ "kind": "tap", "nx": p.nx, "ny": p.ny })
            } else {
                serde_json::json!({ "kind": "longpress", "nx": p.nx, "ny": p.ny, "ms": ms })
            }));
        }
    }

    fn on_wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, now: Instant) {
        if !self.active() || !self.layout.screen.contains(x, y) {
            return;
        }
        if self.wheel.at.is_none() {
            self.wheel.at = Some(self.layout.normalize(x, y));
        }
        // Sent as scroll amounts (down and right positive); the fallback swipe goes the other way.
        self.wheel.dx += dx;
        self.wheel.dy += dy;
        self.wheel.due = Some(now + WHEEL_BATCH);
    }

    fn flush_wheel(&mut self, out: &mut Vec<HostCall>) {
        let wheel = std::mem::take(&mut self.wheel);
        let Some((x, y)) = wheel.at else { return };
        let (sw, sh) = (self.layout.screen.width(), self.layout.screen.height());
        if self.mode == Mode::Live {
            let Some((w, h)) = self.points else { return };
            let portrait = self.frame.0 <= self.frame.1;
            let (pw, ph) = if portrait { (w.min(h), w.max(h)) } else { (w.max(h), w.min(h)) };
            let dx = wheel.dx as f64 / sw as f64 * pw;
            let dy = wheel.dy as f64 / sh as f64 * ph;
            out.push(HostCall::Live(serde_json::json!({ "t": "scroll", "x": x, "y": y, "dx": dx, "dy": dy })));
        } else {
            let clamp = |v: f32| v.clamp(-0.45, 0.45);
            let (sx, sy) = (x.clamp(0.1, 0.9), y.clamp(0.15, 0.85));
            out.push(HostCall::Input(serde_json::json!({
                "kind": "swipe", "nx": sx, "ny": sy,
                "nx2": sx - clamp(wheel.dx / sw), "ny2": sy - clamp(wheel.dy / sh), "ms": 200
            })));
        }
    }

    fn flush_typed(&mut self, out: &mut Vec<HostCall>) {
        self.typed_due = None;
        if !self.typed.is_empty() {
            let text = std::mem::take(&mut self.typed);
            out.push(HostCall::Input(serde_json::json!({ "kind": "text", "text": text })));
        }
    }

    fn key(&mut self, hid: u32, m: Mods, now: Instant, out: &mut Vec<HostCall>) {
        match (m.primary, m.shift, hid) {
            (true, true, HID_H) => return self.press_button("HOME", out),
            (true, true, HID_A) => return self.app_switcher(now, out),
            (true, false, HID_S) => return out.push(HostCall::Screenshot),
            (true, false, HID_V) => return out.push(HostCall::Paste),
            _ => {}
        }
        if !self.online {
            return;
        }
        match self.mode {
            Mode::Live => {
                // The shortcut modifier acts as Command, so ⌘/Ctrl+A/C/Z work like on a Mac keyboard.
                out.push(HostCall::Live(serde_json::json!({ "t": "key", "code": hid, "shift": m.shift, "meta": m.primary, "alt": m.alt })));
                if m.primary && !m.alt && (hid == HID_C || hid == HID_X) {
                    // Copied in iOS: once the app has put it on the pasteboard, bring it over.
                    self.pasteboard_due = Some(now + PASTEBOARD_AFTER_COPY);
                }
            }
            Mode::Fallback if !m.primary && !m.alt => {
                if let Some(code) = crate::keys::fallback_hid(hid) {
                    self.flush_typed(out);
                    out.push(HostCall::Input(serde_json::json!({ "kind": "key", "key": code })));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
