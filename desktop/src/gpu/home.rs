// The home screen (egui only): the Macs this PC knows, in three groups, and
// pairing with a code. The window it's in becomes the simulator view when a
// Mac is opened (gpu/mod.rs does the switching).

use egui::{pos2, vec2, Align, Button, Color32, Context, Frame, Id, Layout, Margin, Order, RichText, Sense, Stroke, TextEdit, TextStyle, Ui};
use iosway_core::config::key;
use iosway_core::macs::MacList;
use iosway_core::pairing::PairProblem;

use crate::core::layout::{Rgb, Theme};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeAction {
    // A paired Mac's key.
    Open(String),
    Pair { host: String, port: u16, code: String, force: bool },
    Wake(String),
    Forget(String),
    Refresh,
}

// A Mac found on this network, being paired.
struct Pairing {
    name: String,
    host: String,
    port: u16,
    code: String,
    // The code last sent, for "Take over".
    sent: String,
    busy: bool,
    problem: Option<PairProblem>,
    error: Option<String>,
    focus: bool,
}

#[derive(Default)]
pub struct HomeState {
    // No list yet.
    pub loading: bool,
    // A line under the title: config.json's error, "Waking …", what went wrong.
    pub note: Option<String>,
    pairing: Option<Pairing>,
}

impl HomeState {
    pub fn new(note: Option<String>) -> HomeState {
        HomeState { loading: true, note, pairing: None }
    }

    // Opens the code box for a Mac found on this network.
    pub fn pair_with(&mut self, name: String, host: String, port: u16) {
        self.pairing = Some(Pairing { name, host, port, code: String::new(), sent: String::new(), busy: false, problem: None, error: None, focus: true });
    }

    // Pairing failed: `problem` from pair_error_text, else `text`.
    pub fn pair_failed(&mut self, problem: Option<PairProblem>, text: String) {
        let Some(p) = &mut self.pairing else { return };
        p.busy = false;
        p.focus = !matches!(problem, Some(PairProblem::InUse { .. }));
        p.error = problem.is_none().then_some(text);
        p.problem = problem;
    }
}

fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

// A dot, the name and a note on the left; buttons on the right (the index of the one clicked).
fn row(ui: &mut Ui, dot: (Color32, bool), name: &str, current: bool, note: &str, buttons: &[&str]) -> Option<usize> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
        match dot {
            (c, true) => _ = ui.painter().circle_filled(r.center(), 4.5, c),
            (c, false) => _ = ui.painter().circle_stroke(r.center(), 4.0, Stroke::new(1.5, c)),
        }
        let name = RichText::new(name).size(14.0);
        ui.label(if current { name.strong() } else { name });
        ui.label(RichText::new(note).weak());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for (i, b) in buttons.iter().enumerate().rev() {
                if ui.add(Button::new(*b).min_size(vec2(70.0, 28.0)).corner_radius(14)).clicked() {
                    clicked = Some(i);
                }
            }
        });
    });
    clicked
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(12.0).strong().weak());
}

// The code box under "On this network"; Some when a code is to be sent.
fn pairing(ui: &mut Ui, state: &mut HomeState) -> Option<HomeAction> {
    let p = state.pairing.as_mut()?;
    let mut action = None;
    let mut close = false;
    Frame::group(ui.style()).inner_margin(Margin::same(12)).corner_radius(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(format!("Type the code {} shows (run iwh pair on the Mac).", p.name));
        ui.horizontal(|ui| {
            let r = ui.add_enabled(!p.busy, TextEdit::singleline(&mut p.code).hint_text("6 digits").desired_width(120.0).font(TextStyle::Heading));
            if std::mem::take(&mut p.focus) {
                r.request_focus();
            }
            if r.changed() {
                p.code.retain(|c| c.is_ascii_digit());
                p.code.truncate(6);
                if p.code.len() == 6 {
                    p.sent = std::mem::take(&mut p.code);
                    p.busy = true;
                    p.problem = None;
                    p.error = None;
                    action = Some(HomeAction::Pair { host: p.host.clone(), port: p.port, code: p.sent.clone(), force: false });
                }
            }
            if p.busy {
                ui.label(RichText::new("Pairing…").weak());
            } else if ui.button("Cancel").clicked() {
                close = true;
            }
        });
        let danger = ui.visuals().error_fg_color;
        match &p.problem {
            Some(PairProblem::WrongCode { text, .. } | PairProblem::Locked(text) | PairProblem::Closed(text)) => _ = ui.label(RichText::new(text).color(danger)),
            Some(PairProblem::InUse { by }) => {
                ui.label(format!("The Mac is in use by {by} right now."));
                ui.horizontal(|ui| {
                    if ui.button("Take over").clicked() {
                        p.busy = true;
                        p.problem = None;
                        action = Some(HomeAction::Pair { host: p.host.clone(), port: p.port, code: p.sent.clone(), force: true });
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
            }
            None => {}
        }
        if let Some(e) = &p.error {
            ui.label(RichText::new(e).color(danger));
        }
    });
    if close {
        state.pairing = None;
    }
    action
}

// The whole window below the title strip (macOS draws its buttons there).
pub fn home(ctx: &Context, state: &mut HomeState, list: &MacList) -> Option<HomeAction> {
    let screen = ctx.content_rect();
    let theme = Theme::new(ctx.global_style().visuals.dark_mode);
    let (ok, muted) = (color(theme.ok), color(theme.muted));
    let mut action = None;
    let top = super::chrome::TITLEBAR;
    egui::Area::new(Id::unique("home")).fixed_pos(pos2(screen.left(), screen.top() + top)).order(Order::Background).show(ctx, |ui| {
        Frame::NONE.inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
            ui.set_width(screen.width() - 40.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Macs").size(20.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Refresh").clicked() {
                        action = Some(HomeAction::Refresh);
                    }
                });
            });
            if let Some(n) = &state.note {
                ui.label(RichText::new(n).color(ui.visuals().warn_fg_color));
            }
            // The full height, not last frame's content height: a refresh that finds more Macs shows them at once.
            egui::ScrollArea::vertical().auto_shrink(false).max_height((screen.height() - top - 80.0).max(100.0)).show(ui, |ui| {
                let empty = list.paired.is_empty() && list.nearby.is_empty() && list.before.is_empty();
                if empty && state.pairing.is_none() {
                    ui.add_space(10.0);
                    ui.label(RichText::new(if state.loading { "Looking for Macs on this network…" } else { "No Macs found. Start iosway-host on the Mac (it must be on this network), then Refresh." }).weak());
                }
                if !list.paired.is_empty() {
                    heading(ui, "Paired");
                    for r in &list.paired {
                        if row(ui, (ok, true), &name(&r.cfg), r.current, "online", &["Open ›"]).is_some() {
                            action = Some(HomeAction::Open(key(&r.cfg)));
                        }
                    }
                }
                if !list.nearby.is_empty() || state.pairing.is_some() {
                    heading(ui, "On this network");
                    for f in &list.nearby {
                        if row(ui, (muted, false), &f.name, false, "not paired", &["Pair ›"]).is_some() {
                            state.pair_with(f.name.clone(), f.host.to_string(), f.port);
                        }
                    }
                    if let Some(a) = pairing(ui, state) {
                        action = Some(a);
                    }
                }
                if !list.before.is_empty() {
                    heading(ui, "Paired before");
                    for r in &list.before {
                        let buttons: &[&str] = if r.cfg.wake.is_some() { &["Wake ›", "Forget"] } else { &["Forget"] };
                        match row(ui, (muted, true), &name(&r.cfg), r.current, "offline", buttons) {
                            Some(0) if r.cfg.wake.is_some() => action = Some(HomeAction::Wake(key(&r.cfg))),
                            Some(_) => action = Some(HomeAction::Forget(key(&r.cfg))),
                            None => {}
                        }
                    }
                }
            });
        });
    });
    action
}

pub fn name(cfg: &iosway_core::Config) -> String {
    cfg.mac_name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| cfg.host.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, Modifiers, PointerButton, RawInput, Rect};
    use iosway_core::discovery::FoundMac;
    use iosway_core::macs::MacRow;
    use iosway_core::types::WakeInfo;
    use iosway_core::Config;

    fn frame(ctx: &Context, events: Vec<Event>, ui: impl FnMut(&Context)) -> Vec<egui::epaint::ClippedShape> {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(460.0, 640.0))), events, ..Default::default() };
        let mut out = ctx.run_pass(input, ui);
        out.textures_delta.clear();
        out.shapes
    }

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect()
    }

    fn at(shapes: &[egui::epaint::ClippedShape], text: &str) -> egui::Pos2 {
        shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains(text) => Some(t.pos + t.galley.rect.center().to_vec2()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {text:?} on screen"))
    }

    fn mac(host: &str, name: &str, wake: bool) -> MacRow {
        let mut cfg = Config::new(host, 7878, "t", "c");
        cfg.agent_id = Some(format!("id-{host}"));
        cfg.mac_name = Some(name.into());
        cfg.wake = wake.then(|| WakeInfo { mac: "aa:bb:cc:dd:ee:ff".into(), interface: "en0".into(), address: host.into(), netmask: "255.255.255.0".into() });
        MacRow { cfg, current: false }
    }

    fn list(wake: bool) -> MacList {
        let found = FoundMac { agent_id: "studio".into(), name: "Studio Mac".into(), host: "10.0.0.3".parse().unwrap(), port: 7878, protocol: 1, version: "0.13.0".into() };
        MacList { paired: vec![mac("10.0.0.1", "Mac mini", false)], nearby: vec![found], before: vec![mac("10.0.0.2", "Office MacBook Pro", wake)] }
    }

    // Two frames (areas are sized on the first); the second's texts.
    fn shown(state: &mut HomeState, list: &MacList) -> Vec<egui::epaint::ClippedShape> {
        let ctx = Context::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = frame(&ctx, vec![], |ctx| _ = home(ctx, state, list));
        }
        shapes
    }

    #[test]
    fn rows_show_the_three_groups() {
        let mut state = HomeState::default();
        let t = texts(&shown(&mut state, &list(true)));
        for heading in ["Paired", "On this network", "Paired before"] {
            assert!(t.iter().any(|s| s == heading), "{heading} in {t:?}");
        }
        for (name, action) in [("Mac mini", "Open"), ("Studio Mac", "Pair"), ("Office MacBook Pro", "Wake"), ("Office MacBook Pro", "Forget")] {
            assert!(t.iter().any(|s| s.contains(name)), "{name} in {t:?}");
            assert!(t.iter().any(|s| s.starts_with(action)), "{action} in {t:?}");
        }
    }

    // A refresh that finds more Macs shows them in its first frame (nothing else redraws the home screen).
    #[test]
    fn a_longer_list_shows_at_once() {
        let ctx = Context::default();
        let mut state = HomeState::default();
        let mut list = list(false);
        for _ in 0..2 {
            frame(&ctx, vec![], |ctx| _ = home(ctx, &mut state, &list));
        }
        list.paired.push(mac("10.0.0.9", "Second mini", false));
        let shapes = frame(&ctx, vec![], |ctx| _ = home(ctx, &mut state, &list));
        let p = at(&shapes, "Office MacBook Pro");
        assert!(shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains("Office") && s.clip_rect.contains(p))), "the last row is cut off");
    }

    #[test]
    fn wake_hidden_without_wake_info() {
        let mut state = HomeState::default();
        let t = texts(&shown(&mut state, &list(false)));
        assert!(!t.iter().any(|s| s.starts_with("Wake")), "{t:?}");
        assert!(t.iter().any(|s| s.starts_with("Forget")), "{t:?}");
    }

    fn pairing(state: &mut HomeState) {
        state.pairing = Some(Pairing { name: "Studio Mac".into(), host: "10.0.0.3".into(), port: 7878, code: String::new(), sent: String::new(), busy: false, problem: None, error: None, focus: true });
    }

    #[test]
    fn code_box_takes_digits_only_and_submits_at_six() {
        let ctx = Context::default();
        let mut state = HomeState::default();
        pairing(&mut state);
        let list = list(true);
        for _ in 0..2 {
            frame(&ctx, vec![], |ctx| assert_eq!(home(ctx, &mut state, &list), None));
        }
        let mut action = None;
        frame(&ctx, vec![Event::Text("12a3456".into())], |ctx| action = home(ctx, &mut state, &list));
        assert_eq!(action, Some(HomeAction::Pair { host: "10.0.0.3".into(), port: 7878, code: "123456".into(), force: false }));
    }

    #[test]
    fn in_use_offers_take_over() {
        let ctx = Context::default();
        let mut state = HomeState::default();
        pairing(&mut state);
        let p = state.pairing.as_mut().unwrap();
        p.sent = "123456".into();
        p.problem = Some(PairProblem::InUse { by: "Studio PC".into() });
        let list = list(true);
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = frame(&ctx, vec![], |ctx| _ = home(ctx, &mut state, &list));
        }
        assert!(texts(&shapes).iter().any(|s| s.contains("The Mac is in use by Studio PC right now.")), "{:?}", texts(&shapes));
        let at = at(&shapes, "Take over");
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut action = None;
        for events in [vec![Event::PointerMoved(at)], vec![press(true)], vec![press(false)]] {
            frame(&ctx, events, |ctx| {
                if let Some(a) = home(ctx, &mut state, &list) {
                    action = Some(a);
                }
            });
        }
        assert_eq!(action, Some(HomeAction::Pair { host: "10.0.0.3".into(), port: 7878, code: "123456".into(), force: true }));
    }
}
