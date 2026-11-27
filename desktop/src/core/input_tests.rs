use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::core::layout::Layout;

fn state(mode: Mode) -> ViewerState {
    let mut s = ViewerState::new();
    s.mode = mode;
    s.online = true;
    s.has_picture = true;
    s.scale = 1.0;
    s.frame = (1206, 2622);
    s.points = Some((402.0, 874.0));
    s.layout = Layout::compute(460.0, 900.0, s.frame, false, 1.0);
    s
}

fn centre(s: &ViewerState) -> (f32, f32) {
    let r = s.layout.screen;
    ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0)
}

fn ms(t: Instant, n: u64) -> Instant {
    t + Duration::from_millis(n)
}

fn kinds(calls: &[HostCall]) -> Vec<String> {
    calls
        .iter()
        .map(|c| match c {
            HostCall::Live(v) => format!("live:{}:{}", v["t"].as_str().unwrap_or(""), v["p"].as_str().or(v["name"].as_str()).unwrap_or("")),
            HostCall::Input(v) => format!("input:{}", v["kind"].as_str().unwrap_or("")),
            HostCall::Toast(t, _) => format!("toast:{t}"),
            HostCall::Screenshot => "screenshot".into(),
            HostCall::Paste => "paste".into(),
            HostCall::PullPasteboard => "pull".into(),
        })
        .collect()
}

#[test]
fn live_tap_is_one_touch_down_move_up() {
    let mut s = state(Mode::Live);
    let (x, y) = centre(&s);
    let t = Instant::now();
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerDown { x, y }, t)), ["live:touch:down"]);
    assert_eq!(s.touch, Some((x, y)));
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerUp { x, y }, ms(t, 120))), ["live:touch:move", "live:touch:up"]);
    assert_eq!(s.touch, None);
    assert!(s.next_deadline().is_none());
}

#[test]
fn fallback_tap_long_press_and_swipe() {
    let mut s = state(Mode::Fallback);
    let (x, y) = centre(&s);
    let t = Instant::now();
    // A quick press that barely moves is a tap.
    assert!(s.handle_at(InputEvent::PointerDown { x, y }, t).is_empty());
    assert!(s.handle_at(InputEvent::PointerMove { x: x + 3.0, y }, ms(t, 50)).is_empty());
    let c = s.handle_at(InputEvent::PointerUp { x: x + 3.0, y }, ms(t, 150));
    assert_eq!(kinds(&c), ["input:tap"]);
    // Held: a long press, with how long.
    s.handle_at(InputEvent::PointerDown { x, y }, t);
    let c = s.handle_at(InputEvent::PointerUp { x, y }, ms(t, 600));
    assert_eq!(kinds(&c), ["input:longpress"]);
    let HostCall::Input(v) = &c[0] else { panic!() };
    assert_eq!(v["ms"], json!(600));
    // Moved: one swipe from the press to the release.
    s.handle_at(InputEvent::PointerDown { x, y }, t);
    let c = s.handle_at(InputEvent::PointerUp { x, y: y - 200.0 }, ms(t, 300));
    assert_eq!(kinds(&c), ["input:swipe"]);
}

#[test]
fn live_drag_streams_moves_at_most_every_8ms() {
    let mut s = state(Mode::Live);
    let (x, y) = centre(&s);
    let t = Instant::now();
    s.handle_at(InputEvent::PointerDown { x, y }, t);
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerMove { x, y: y - 10.0 }, ms(t, 10))), ["live:touch:move"]);
    // 2 ms later: held back until 8 ms after the last one went out.
    assert!(s.handle_at(InputEvent::PointerMove { x, y: y - 20.0 }, ms(t, 12)).is_empty());
    assert_eq!(s.next_deadline(), Some(ms(t, 18)));
    assert!(s.tick(ms(t, 15)).is_empty());
    let c = s.tick(ms(t, 18));
    assert_eq!(kinds(&c), ["live:touch:move"]);
    let HostCall::Live(v) = &c[0] else { panic!() };
    assert_eq!(v["y"].as_f64().unwrap() as f32, s.layout.normalize(x, y - 20.0).1);
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerUp { x, y: y - 20.0 }, ms(t, 40))), ["live:touch:move", "live:touch:up"]);
}

#[test]
fn bottom_bezel_swipe_is_home_or_app_switcher() {
    let mut s = state(Mode::Live);
    let (x, _) = centre(&s);
    let y = s.layout.outer.bottom - 3.0;
    let t = Instant::now();
    // A flick up from the frame below the screen: Home, and no touches.
    assert!(s.handle_at(InputEvent::PointerDown { x, y }, t).is_empty());
    s.handle_at(InputEvent::PointerMove { x, y: y - 60.0 }, ms(t, 40));
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerUp { x, y: y - 60.0 }, ms(t, 80))), ["live:button:HOME"]);
    // Up and a pause before letting go: App Switcher (Home twice, 150 ms apart).
    s.handle_at(InputEvent::PointerDown { x, y }, t);
    s.handle_at(InputEvent::PointerMove { x, y: y - 60.0 }, ms(t, 40));
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerUp { x, y: y - 60.0 }, ms(t, 500))), ["live:button:HOME"]);
    assert_eq!(s.next_deadline(), Some(ms(t, 650)));
    assert_eq!(kinds(&s.tick(ms(t, 650))), ["live:button:HOME"]);
}

#[test]
fn side_and_volume_buttons() {
    let mut s = state(Mode::Live);
    let l = s.layout;
    let t = Instant::now();
    let (sx, sy) = ((l.side.left + l.side.right) / 2.0, (l.side.top + l.side.bottom) / 2.0);
    assert!(s.handle_at(InputEvent::PointerDown { x: sx, y: sy }, t).is_empty());
    let c = s.handle_at(InputEvent::PointerUp { x: sx, y: sy }, ms(t, 900));
    let HostCall::Live(v) = &c[0] else { panic!() };
    assert_eq!((v["name"].as_str(), v["hold"].as_f64().map(|h| (h * 10.0).round())), (Some("SIDE_BUTTON"), Some(9.0)));
    let (vx, vy) = ((l.vol_up.left + l.vol_up.right) / 2.0, (l.vol_up.top + l.vol_up.bottom) / 2.0);
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerDown { x: vx, y: vy }, t)), ["live:button:VOLUME_UP"]);
    // The fallback view has no volume buttons.
    s.mode = Mode::Fallback;
    s.handle_at(InputEvent::PointerUp { x: vx, y: vy }, t);
    assert_eq!(kinds(&s.handle_at(InputEvent::PointerDown { x: vx, y: vy }, t)), ["toast:Volume buttons need the live view"]);
}

#[test]
fn nothing_goes_out_without_a_picture() {
    let mut s = state(Mode::Live);
    s.has_picture = false;
    let (x, y) = centre(&s);
    assert!(s.handle(InputEvent::PointerDown { x, y }).is_empty());
    assert!(s.handle(InputEvent::PointerUp { x, y }).is_empty());
}

#[test]
fn keys_live_and_shortcuts() {
    let mut s = state(Mode::Live);
    let t = Instant::now();
    let none = Mods::default();
    let primary = Mods { primary: true, ..none };
    let key = |hid, mods| InputEvent::Key { hid, down: true, mods };
    let c = s.handle_at(key(4, none), t);
    let HostCall::Live(v) = &c[0] else { panic!() };
    assert_eq!(*v, json!({ "t": "key", "code": 4, "shift": false, "meta": false, "alt": false }));
    // Releases send nothing.
    assert!(s.handle_at(InputEvent::Key { hid: 4, down: false, mods: none }, t).is_empty());
    assert_eq!(kinds(&s.handle_at(key(22, primary), t)), ["screenshot"]);
    assert_eq!(kinds(&s.handle_at(key(25, primary), t)), ["paste"]);
    assert_eq!(kinds(&s.handle_at(key(11, Mods { shift: true, ..primary }), t)), ["live:button:HOME"]);
    // Copy in iOS: the pasteboard is read once the app has had time to fill it.
    let c = s.handle_at(key(6, primary), t);
    assert_eq!(c.len(), 1);
    let HostCall::Live(v) = &c[0] else { panic!() };
    assert_eq!(v["meta"], json!(true));
    assert_eq!(s.next_deadline(), Some(ms(t, 400)));
    assert_eq!(kinds(&s.tick(ms(t, 400))), ["pull"]);
    // Offline: shortcuts still work, keys don't go out.
    s.online = false;
    assert!(s.handle_at(key(4, none), t).is_empty());
    assert_eq!(kinds(&s.handle_at(key(22, primary), t)), ["screenshot"]);
}

#[test]
fn fallback_typing_is_batched() {
    let mut s = state(Mode::Fallback);
    let t = Instant::now();
    assert!(s.handle_at(InputEvent::Text("h".into()), t).is_empty());
    assert!(s.handle_at(InputEvent::Text("i".into()), ms(t, 50)).is_empty());
    // Enter flushes the text first, then goes as a key.
    let c = s.handle_at(InputEvent::Key { hid: 40, down: true, mods: Mods::default() }, ms(t, 60));
    assert_eq!(kinds(&c), ["input:text", "input:key"]);
    let HostCall::Input(v) = &c[0] else { panic!() };
    assert_eq!(v["text"], json!("hi"));
    // Otherwise it goes 120 ms after the last character.
    s.handle_at(InputEvent::Text("ok\r".into()), ms(t, 100));
    assert_eq!(s.next_deadline(), Some(ms(t, 220)));
    let c = s.tick(ms(t, 220));
    let HostCall::Input(v) = &c[0] else { panic!() };
    assert_eq!(v["text"], json!("ok"));
    // Letters are text in this mode, not keys.
    assert!(s.handle_at(InputEvent::Key { hid: 4, down: true, mods: Mods::default() }, t).is_empty());
}

#[test]
fn fallback_wheel_is_a_swipe_against_the_scroll() {
    let mut s = state(Mode::Fallback);
    let (x, y) = centre(&s);
    let t = Instant::now();
    s.handle_at(InputEvent::Wheel { x, y, dx: 0.0, dy: 100.0 }, t);
    let c = s.tick(ms(t, 50));
    let HostCall::Input(v) = &c[0] else { panic!() };
    // Scrolling down: the finger moves up.
    assert!(v["ny2"].as_f64().unwrap() < v["ny"].as_f64().unwrap());
}

#[test]
fn wheel_becomes_one_scroll() {
    let mut s = state(Mode::Live);
    let (x, y) = centre(&s);
    let t = Instant::now();
    assert!(s.handle_at(InputEvent::Wheel { x, y, dx: 0.0, dy: 100.0 }, t).is_empty());
    assert!(s.handle_at(InputEvent::Wheel { x, y, dx: 0.0, dy: 100.0 }, ms(t, 20)).is_empty());
    assert_eq!(s.next_deadline(), Some(ms(t, 70)));
    let c = s.tick(ms(t, 70));
    let HostCall::Live(v) = &c[0] else { panic!() };
    assert_eq!(v["t"], json!("scroll"));
    // As the Win32 window always sent it: scrolling down is a positive dy in points.
    assert!(v["dy"].as_f64().unwrap() > 100.0);
    // Off the screen: ignored.
    assert!(s.handle_at(InputEvent::Wheel { x: 1.0, y: 1.0, dx: 0.0, dy: 100.0 }, t).is_empty());
    assert!(s.next_deadline().is_none());
}
