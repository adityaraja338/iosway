// The main window's egui pieces: the sessions panel on the left, tabs across
// the top, the selected session's output at the bottom, and the questions
// (which simulator, where a Metro goes, closing a pop-out, quitting). The
// session's picture is custom-drawn in the rect main_ui leaves (chrome.rs).

use egui::text::LayoutJob;
use egui::{pos2, vec2, Align, Align2, Button, Color32, Context, FontId, Frame, Id, Key, Layout, Margin, Rect, RichText, Stroke, TextFormat, Ui, WidgetText};
use iosway_core::run_ios::{RunLine, Style};

use super::ui::{dialog, modal, MenuItem};
use crate::core::layout::{Rgb, Theme};
use crate::core::SessionId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetroState {
    None,
    Running { port: u16, mac_port: Option<u16> },
    Stopped { port: u16 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRow {
    pub id: SessionId,
    pub tab: String,
    pub mac: String,
    pub sim: String,
    pub project: Option<String>,
    pub metro: MetroState,
    pub running: bool,
    // The agents attached to this session, in the order they attached.
    pub agents: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainAction {
    Select(SessionId),
    New,
    Stop(SessionId),
    PopOut(SessionId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimPick {
    Start(String),
    Back,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetroAnswer {
    Connect(SessionId),
    New,
    NotNow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopOutClose {
    BackToApp,
    CloseSession,
    Cancel,
}

// Points: the sessions panel's width and the output panel's starting height.
const PANEL: f32 = 250.0;
const OUTPUT: f32 = 160.0;

fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

fn theme(ctx: &Context) -> Theme {
    Theme::new(ctx.global_style().visuals.dark_mode)
}

fn metro_text(m: MetroState) -> String {
    match m {
        MetroState::None => "No Metro".into(),
        MetroState::Running { port, mac_port: Some(mac) } => format!("Metro :{port} to Mac :{mac}"),
        MetroState::Running { port, mac_port: None } => format!("Metro :{port}"),
        MetroState::Stopped { .. } => "Metro stopped".into(),
    }
}

// A session's row: the simulator, then its Mac, project and Metro in small type.
// Selected, every line is white (the selection stroke, ui.rs) to read on the accent fill.
fn row_text(r: &SessionRow, t: &Theme, selected: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut add = |text: &str, size: f32, c: Rgb| {
        let color = if selected { Color32::WHITE } else { color(c) };
        job.append(text, 0.0, TextFormat { font_id: FontId::proportional(size), color, ..Default::default() })
    };
    add(&r.sim, 14.0, t.text);
    if !r.agents.is_empty() {
        add(&format!("  {AI}"), 12.0, t.accent);
    }
    if r.running {
        add(" · running", 12.0, t.accent);
    }
    add(&format!("\n{}", r.mac), 12.0, t.muted);
    if let Some(p) = &r.project {
        add(&format!("\n{p}"), 12.0, t.text);
    }
    let metro = match r.metro {
        MetroState::Running { .. } => t.ok,
        MetroState::Stopped { .. } => t.warn,
        MetroState::None => t.muted,
    };
    add(&format!("\n{}", metro_text(r.metro)), 12.0, metro);
    job.halign = Align::LEFT;
    job
}

// The badge after a session's name when an agent is attached to it.
const AI: &str = "AI";

// egui's built-in fonts have no ✓ ✗ ▸ →, which draw as boxes; these look alike and are there.
// ponytail: drop once the window's fonts carry those glyphs.
fn drawable(text: &str) -> String {
    text.chars().map(|c| match c { '✓' => '√', '✗' => '×', '▸' | '→' => '»', c => c }).collect()
}

// One line of run output in its colours (Ok: a green "✓ ", drawn as "√ ", the rest plain).
fn line_text(l: &RunLine, t: &Theme) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut add = |text: &str, c: Color32| job.append(&drawable(text), 0.0, TextFormat { font_id: FontId::monospace(12.0), color: c, ..Default::default() });
    match (l.style, l.text.strip_prefix("✓ ")) {
        (Style::Ok, Some(rest)) => {
            add("✓ ", color(t.ok));
            add(rest, color(t.text));
        }
        (Style::Ok, None) => add(&l.text, color(t.text)),
        (s, _) => add(&l.text, style_color(s, t)),
    }
    job
}

fn wide(text: impl Into<WidgetText>, ui: &Ui) -> Button<'static> {
    Button::new(text.into()).min_size(vec2(ui.available_width(), 30.0)).corner_radius(15)
}

/// Left panel (rows: Mac, simulator, project, Metro state; Stop and Pop out on the selected row; New session),
/// tabs across the top (below `top_inset` points, chrome::TITLEBAR on macOS), output panel at the bottom for
/// `output`. Returns what was clicked and the central rect (points) left for the session's picture.
pub fn main_ui(ctx: &Context, rows: &[SessionRow], selected: Option<SessionId>, output: &[RunLine], top_inset: f32) -> (Option<MainAction>, Rect) {
    let t = theme(ctx);
    let mut action = None;
    let rect = ctx.root_ui(|ui| {
        egui::Panel::left("app-sessions").resizable(false).exact_size(PANEL).show(ui, |ui| {
            ui.add_space(top_inset);
            if ui.add(wide("New session", ui)).clicked() {
                action = Some(MainAction::New);
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for r in rows {
                    let here = selected == Some(r.id);
                    if ui.add(Button::selectable(here, row_text(r, &t, here)).min_size(vec2(ui.available_width(), 0.0))).clicked() {
                        action = Some(MainAction::Select(r.id));
                    }
                    if here {
                        // Framed, so they read as buttons under the row.
                        let framed = |text: &'static str, ui: &Ui| Button::new(text).min_size(vec2(80.0, 26.0)).corner_radius(13).fill(ui.visuals().widgets.inactive.bg_fill).stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color));
                        ui.horizontal(|ui| {
                            if ui.add(framed("Stop", ui)).clicked() {
                                action = Some(MainAction::Stop(r.id));
                            }
                            if ui.add(framed("Pop out", ui)).clicked() {
                                action = Some(MainAction::PopOut(r.id));
                            }
                        });
                    }
                    ui.add_space(6.0);
                }
            });
        });
        egui::Panel::top("app-tabs").show(ui, |ui| {
            ui.add_space(top_inset);
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for r in rows {
                        let on = selected == Some(r.id);
                        let mut b = Button::selectable(on, r.tab.as_str()).min_size(vec2(0.0, 28.0));
                        if !r.agents.is_empty() {
                            // White on the selected tab's accent fill, as on the selected row.
                            let c = if on { Color32::WHITE } else { color(t.accent) };
                            b = b.right_text(RichText::new(AI).size(12.0).strong().color(c));
                        }
                        if ui.add(b).clicked() {
                            action = Some(MainAction::Select(r.id));
                        }
                    }
                });
            });
        });
        if selected.is_some() {
            egui::Panel::bottom("app-output").resizable(true).default_size(OUTPUT).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                    if output.is_empty() {
                        ui.label(RichText::new("No output yet. iosway run ios on this session shows here.").weak());
                    }
                    for l in output {
                        ui.label(line_text(l, &t));
                    }
                });
            });
        }
        // Left unused so egui doesn't take the pointer there: taps go to the simulator.
        ui.available_rect_before_wrap()
    });
    (action, rect)
}

/// None for no agents, else the first to attach and a count of the rest:
/// "claude-code is using this session", "claude-code and 1 other agent are using this session".
pub fn banner_text(agents: &[String]) -> Option<String> {
    let first = agents.first()?;
    Some(match agents.len() - 1 {
        0 => format!("{first} is using this session"),
        1 => format!("{first} and 1 other agent are using this session"),
        n => format!("{first} and {n} other agents are using this session"),
    })
}

/// The banner at the top centre of `area` (points), 12 pt down (56 pt when `below_mac_banner`): text and a
/// Stop button. True when Stop was clicked. An egui Area, so it takes the pointer only over itself.
pub fn agent_banner(ctx: &Context, area: Rect, text: &str, below_mac_banner: bool) -> bool {
    let t = theme(ctx);
    let top = area.top() + if below_mac_banner { 56.0 } else { 12.0 };
    egui::Area::new(Id::unique("agent-banner"))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(pos2(area.center().x, top))
        .show(ctx, |ui| {
            Frame::popup(&ctx.global_style())
                .inner_margin(Margin::symmetric(14, 8))
                .corner_radius(18)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(AI).size(12.0).strong().color(color(t.accent)));
                        ui.label(RichText::new(text).size(14.0).strong());
                        ui.add(Button::new("Stop").min_size(vec2(60.0, 26.0)).corner_radius(13)).clicked()
                    })
                    .inner
                })
                .inner
        })
        .inner
}

/// Tab labels: the simulator's name, plus " · <Mac>" when two sessions share that name.
pub fn tab_labels(rows: &[(String, String)]) -> Vec<String> {
    rows.iter()
        .map(|(sim, mac)| match rows.iter().filter(|(s, _)| s == sim).count() > 1 {
            true => format!("{sim} · {mac}"),
            false => sim.clone(),
        })
        .collect()
}

fn outlined(b: Button<'static>, on: bool, ui: &Ui) -> Button<'static> {
    if on { b.stroke(Stroke::new(1.5, ui.visuals().selection.bg_fill)) } else { b }
}

/// Which of `mac`'s free simulators a new session starts; Enter takes `default` (outlined).
pub fn pick_simulator(ctx: &Context, mac: &str, items: &[MenuItem], default: Option<&str>) -> Option<SimPick> {
    let max = ctx.content_rect().height() * 0.6;
    modal(ctx, "pick-simulator", SimPick::Cancel, |ui| {
        let mut picked = None;
        ui.label(RichText::new(format!("New session on {mac}")).size(15.0).strong());
        ui.label(RichText::new(if items.is_empty() { "No free simulators on this Mac." } else { "Pick a simulator." }).weak());
        ui.add_space(10.0);
        egui::ScrollArea::vertical().max_height(max).show(ui, |ui| {
            for it in items {
                let label = match &it.in_use_by {
                    Some(pc) => format!("{} · in use by {pc}", it.name),
                    None => format!("{}{}", it.name, it.note),
                };
                let b = Button::new(label).right_text(RichText::new(&it.runtime).small().weak()).min_size(vec2(ui.available_width(), 30.0)).corner_radius(8);
                if ui.add_enabled(it.in_use_by.is_none(), outlined(b, default == Some(it.udid.as_str()), ui)).clicked() {
                    picked = Some(SimPick::Start(it.udid.clone()));
                }
            }
        });
        if let Some(d) = default.filter(|_| ui.input(|i| i.key_pressed(Key::Enter))) {
            picked = Some(SimPick::Start(d.to_string()));
        }
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Button::new("Cancel").min_size(vec2(80.0, 30.0)).corner_radius(15)).clicked() {
                picked = Some(SimPick::Cancel);
            }
            if ui.add(Button::new("Back").min_size(vec2(80.0, 30.0)).corner_radius(15)).clicked() {
                picked = Some(SimPick::Back);
            }
        });
        picked
    })
}

/// "Metro started for <project> on :<port>." "Connect it to:" [each session's tab] [New session]; Escape/outside: NotNow.
pub fn metro_popup(ctx: &Context, project: &str, port: u16, rows: &[SessionRow], pre: Option<SessionId>) -> Option<MetroAnswer> {
    modal(ctx, "metro-popup", MetroAnswer::NotNow, |ui| {
        let mut answer = None;
        ui.label(RichText::new(format!("Metro started for {project} on :{port}.")).size(15.0).strong());
        ui.label(RichText::new("Connect it to:").weak());
        ui.add_space(10.0);
        for r in rows {
            let b = Button::new(r.tab.as_str()).right_text(RichText::new(&r.mac).small().weak()).min_size(vec2(ui.available_width(), 30.0)).corner_radius(8);
            if ui.add(outlined(b, pre == Some(r.id), ui)).clicked() {
                answer = Some(MetroAnswer::Connect(r.id));
            }
        }
        if ui.add(Button::new("New session").min_size(vec2(ui.available_width(), 30.0)).corner_radius(8)).clicked() {
            answer = Some(MetroAnswer::New);
        }
        if let Some(id) = pre.filter(|_| ui.input(|i| i.key_pressed(Key::Enter))) {
            answer = Some(MetroAnswer::Connect(id));
        }
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Button::new("Not now").min_size(vec2(80.0, 30.0)).corner_radius(15)).clicked() {
                answer = Some(MetroAnswer::NotNow);
            }
        });
        answer
    })
}

/// The only session without a running Metro, if exactly one.
pub fn preselect(rows: &[SessionRow]) -> Option<SessionId> {
    let mut free = rows.iter().filter(|r| !matches!(r.metro, MetroState::Running { .. }));
    match (free.next(), free.next()) {
        (Some(r), None) => Some(r.id),
        _ => None,
    }
}

/// Closing a pop-out: [Back to the app] [Close the session] [Cancel]; Escape cancels.
pub fn popout_close(ctx: &Context, sim: &str) -> Option<PopOutClose> {
    let answers = [PopOutClose::BackToApp, PopOutClose::CloseSession, PopOutClose::Cancel];
    dialog(ctx, "popout-close", &format!("Close {sim}?"), "The session can keep running in the app.", &["Back to the app", "Close the session", "Cancel"], 2).map(|i| answers[i])
}

/// "Quit iosway?" "<n> sessions end and their simulators shut down." [Quit] [Cancel]; Escape cancels.
pub fn quit_question(ctx: &Context, sessions: usize) -> Option<bool> {
    let detail = if sessions == 1 { "1 session ends and its simulator shuts down.".to_string() } else { format!("{sessions} sessions end and their simulators shut down.") };
    dialog(ctx, "quit", "Quit iosway?", &detail, &["Quit", "Cancel"], 1).map(|i| i == 0)
}

/// "Stop <sim>?" "The session ends and <sim> shuts down on <mac>." [Stop] [Cancel]; Escape cancels.
pub fn stop_question(ctx: &Context, sim: &str, mac: &str) -> Option<bool> {
    let detail = format!("The session ends and {sim} shuts down on {mac}.");
    dialog(ctx, "stop", &format!("Stop {sim}?"), &detail, &["Stop", "Cancel"], 1).map(|i| i == 0)
}

pub fn style_color(style: Style, t: &Theme) -> Color32 {
    color(match style {
        Style::Red => t.danger,
        Style::Yellow => t.warn,
        Style::Green | Style::Ok => t.ok,
        Style::Cyan => t.accent,
        Style::Dim => t.muted,
        Style::Plain => t.text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, Key, Modifiers, PointerButton, RawInput};

    const S1: SessionId = SessionId(1);
    const S2: SessionId = SessionId(2);
    const W: f32 = 1100.0;
    const H: f32 = 800.0;
    const INSET: f32 = 28.0;

    type Shapes = Vec<egui::epaint::ClippedShape>;

    // A frame `dt` seconds after the last one.
    fn frame_after(ctx: &Context, dt: f64, events: Vec<Event>, ui: impl FnMut(&Context)) -> Shapes {
        let time = Some(ctx.input(|i| i.time) + dt);
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(W, H))), time, events, ..Default::default() };
        let mut out = ctx.run_pass(input, ui);
        out.textures_delta.clear();
        out.shapes
    }

    // Frames a second apart: a person's pace.
    fn frame(ctx: &Context, events: Vec<Event>, ui: impl FnMut(&Context)) -> Shapes {
        frame_after(ctx, 1.0, events, ui)
    }

    fn texts(shapes: &Shapes) -> Vec<String> {
        shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect()
    }

    // Where `text` was drawn: an exact match (a button) first, else a text containing it.
    fn at(shapes: &Shapes, text: &str) -> egui::Pos2 {
        let find = |exact: bool| {
            shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if (exact && t.galley.text() == text) || (!exact && t.galley.text().contains(text)) => Some(t.pos + t.galley.rect.center().to_vec2()),
                _ => None,
            })
        };
        find(true)
            .or_else(|| find(false))
            .unwrap_or_else(|| panic!("no {text:?} on screen in {:?}", texts(shapes)))
    }

    fn key(key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    // Two frames (areas and panels are sized on the first); the second's shapes.
    fn shown<T>(ctx: &Context, f: &mut impl FnMut(&Context) -> Option<T>) -> Shapes {
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = frame(ctx, vec![], |ctx| assert!(f(ctx).is_none()));
        }
        shapes
    }

    // Shows `f`, then clicks the text containing `label`; what `f` returned on the click.
    fn click<T>(label: &str, mut f: impl FnMut(&Context) -> Option<T>) -> Option<T> {
        let ctx = Context::default();
        let at = at(&shown(&ctx, &mut f), label);
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut got = None;
        for events in [vec![Event::PointerMoved(at)], vec![press(true)], vec![press(false)]] {
            frame_after(&ctx, 0.05, events, |ctx| got = got.take().or(f(ctx)));
        }
        got
    }

    // Shows `f`, then presses `k`; what `f` returned.
    fn press<T>(k: Key, mut f: impl FnMut(&Context) -> Option<T>) -> Option<T> {
        let ctx = Context::default();
        shown(&ctx, &mut f);
        let mut got = None;
        frame(&ctx, vec![key(k)], |ctx| got = f(ctx));
        got
    }

    fn row(id: SessionId, mac: &str, sim: &str, project: Option<&str>, metro: MetroState) -> SessionRow {
        SessionRow { id, tab: sim.into(), mac: mac.into(), sim: sim.into(), project: project.map(Into::into), metro, running: false, agents: vec![] }
    }

    fn rows() -> Vec<SessionRow> {
        vec![
            row(S1, "Mac mini", "iPhone 17", Some("my-app"), MetroState::Running { port: 8081, mac_port: Some(18081) }),
            row(S2, "Studio Mac", "iPad Air", None, MetroState::None),
            row(SessionId(3), "Studio Mac", "iPhone 16e", None, MetroState::Stopped { port: 8082 }),
        ]
    }

    fn output() -> Vec<RunLine> {
        vec![RunLine::new(Style::Cyan, "▸ Building"), RunLine::new(Style::Red, "✗ Build failed")]
    }

    // main_ui as a click-test function: its action, the rect dropped.
    fn main<'a>(rows: &'a [SessionRow], out: &'a [RunLine]) -> impl FnMut(&Context) -> Option<MainAction> + 'a {
        move |ctx| main_ui(ctx, rows, Some(S1), out, INSET).0
    }

    #[test]
    fn rows_show_mac_simulator_project_and_metro() {
        let (rows, out) = (rows(), output());
        let t = texts(&shown(&Context::default(), &mut main(&rows, &out)));
        for s in ["Mac mini", "Studio Mac", "iPhone 17", "iPad Air", "my-app", "Metro :8081 to Mac :18081", "No Metro", "Metro stopped"] {
            assert!(t.iter().any(|x| x.contains(s)), "{s} in {t:?}");
        }
    }

    #[test]
    fn clicking_a_row_or_tab_selects_it() {
        let (rows, out) = (rows(), output());
        assert_eq!(click("iPad Air", main(&rows, &out)), Some(MainAction::Select(S2)));
        assert_eq!(click("iPhone 16e", main(&rows, &out)), Some(MainAction::Select(SessionId(3))));
        // Only the row says the Mac: this is the row, not the tab.
        assert_eq!(click("Studio Mac", main(&rows, &out)), Some(MainAction::Select(S2)));
    }

    #[test]
    fn stop_and_pop_out_act_on_the_selected_session() {
        let (rows, out) = (rows(), output());
        assert_eq!(click("Stop", main(&rows, &out)), Some(MainAction::Stop(S1)));
        assert_eq!(click("Pop out", main(&rows, &out)), Some(MainAction::PopOut(S1)));
        assert_eq!(click("New session", main(&rows, &out)), Some(MainAction::New));
        // No sessions: New session is still there.
        assert_eq!(click("New session", |ctx| main_ui(ctx, &[], None, &[], INSET).0), Some(MainAction::New));
    }

    #[test]
    fn central_rect_leaves_room_for_the_panels() {
        let (rows, out) = (rows(), output());
        let ctx = Context::default();
        let mut rect = Rect::NOTHING;
        for _ in 0..2 {
            frame(&ctx, vec![], |ctx| rect = main_ui(ctx, &rows, Some(S1), &out, INSET).1);
        }
        assert!(rect.left() > 0.0 && rect.top() > INSET && rect.bottom() < H, "{rect:?}");
        assert!(rect.width() > 500.0 && rect.height() > 400.0, "{rect:?}");
        // Taps on the picture go to the simulator, not egui.
        frame(&ctx, vec![Event::PointerMoved(rect.center())], |ctx| _ = main_ui(ctx, &rows, Some(S1), &out, INSET));
        assert!(!ctx.egui_wants_pointer_input());
    }

    #[test]
    fn output_panel_shows_the_lines() {
        let (rows, out) = (rows(), output());
        let t = texts(&shown(&Context::default(), &mut main(&rows, &out)));
        for s in ["» Building", "× Build failed"] {
            assert!(t.iter().any(|x| x.contains(s)), "{s} in {t:?}");
        }
    }

    #[test]
    fn tab_labels_add_the_mac_only_for_twins() {
        assert_eq!(tab_labels(&[("iPhone 17".into(), "A".into()), ("iPhone 17".into(), "B".into()), ("iPad".into(), "A".into())]), ["iPhone 17 · A", "iPhone 17 · B", "iPad"]);
    }

    #[test]
    fn preselect_only_the_single_session_without_metro() {
        let r = |id, metro| row(id, "A", "iPhone 17", None, metro);
        let running = MetroState::Running { port: 8081, mac_port: None };
        assert_eq!(preselect(&[r(S1, MetroState::None), r(S2, running)]), Some(S1));
        assert_eq!(preselect(&[r(S1, MetroState::None), r(S2, MetroState::None)]), None);
        assert_eq!(preselect(&[]), None);
    }

    #[test]
    fn metro_popup_enter_connects_the_preselected_escape_is_not_now() {
        let rows = rows();
        let popup = |ctx: &Context| metro_popup(ctx, "my-app", 8081, &rows, Some(S2));
        assert_eq!(press(Key::Enter, popup), Some(MetroAnswer::Connect(S2)));
        assert_eq!(press(Key::Escape, popup), Some(MetroAnswer::NotNow));
        assert_eq!(click("New session", popup), Some(MetroAnswer::New));
        assert_eq!(click("iPhone 16e", popup), Some(MetroAnswer::Connect(SessionId(3))));
        assert!(texts(&shown(&Context::default(), &mut { popup })).iter().any(|t| t.contains("Metro started for my-app on :8081.")));
    }

    #[test]
    fn metro_popup_takes_no_answer_before_the_person_has_seen_it() {
        let rows = rows();
        let popup = |ctx: &Context| metro_popup(ctx, "my-app", 8081, &rows, Some(S2));
        let ctx = Context::default();
        let got = |dt, events| {
            let mut a = None;
            frame_after(&ctx, dt, events, |ctx| a = a.or(popup(ctx)));
            a
        };
        // Typing in the simulator as it opens: Enter in its first pass (not drawn yet) and just after.
        assert_eq!(got(1.0, vec![key(Key::Enter)]), None);
        assert_eq!(got(0.016, vec![key(Key::Enter)]), None);
        assert_eq!(got(0.1, vec![key(Key::Escape)]), None);
        // Up a while: Enter is the person's.
        assert_eq!(got(1.0, vec![key(Key::Enter)]), Some(MetroAnswer::Connect(S2)));
        // Gone a frame, then back (the next Metro): egui knows its size, so it's
        // live in its first pass; that pass's keys and clicks still aren't answers.
        frame(&ctx, vec![], |_| {});
        let new = at(&frame_after(&ctx, 0.016, vec![key(Key::Enter)], |ctx| assert_eq!(popup(ctx), None)), "New session");
        let press = |pressed| Event::PointerButton { pos: new, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut clicked = None;
        for events in [vec![Event::PointerMoved(new), press(true)], vec![press(false)]] {
            frame_after(&ctx, 0.05, events, |ctx| clicked = clicked.or(popup(ctx)));
        }
        assert_eq!(clicked, None);
    }

    #[test]
    fn popout_close_answers() {
        let f = |ctx: &Context| popout_close(ctx, "iPhone 17");
        assert_eq!(click("Back to the app", f), Some(PopOutClose::BackToApp));
        assert_eq!(click("Close the session", f), Some(PopOutClose::CloseSession));
        assert_eq!(click("Cancel", f), Some(PopOutClose::Cancel));
        assert_eq!(press(Key::Escape, f), Some(PopOutClose::Cancel));
    }

    #[test]
    fn quit_question_answers() {
        let f = |ctx: &Context| quit_question(ctx, 2);
        assert!(texts(&shown(&Context::default(), &mut { f })).iter().any(|t| t == "2 sessions end and their simulators shut down."));
        let one = |ctx: &Context| quit_question(ctx, 1);
        assert!(texts(&shown(&Context::default(), &mut { one })).iter().any(|t| t == "1 session ends and its simulator shuts down."));
        assert_eq!(click("Quit", f), Some(true));
        assert_eq!(click("Cancel", f), Some(false));
        assert_eq!(press(Key::Escape, f), Some(false));
    }

    #[test]
    fn stop_question_answers() {
        let f = |ctx: &Context| stop_question(ctx, "iPhone 17", "Mac mini");
        let t = texts(&shown(&Context::default(), &mut { f }));
        assert!(t.iter().any(|t| t == "Stop iPhone 17?"), "{t:?}");
        assert!(t.iter().any(|t| t == "The session ends and iPhone 17 shuts down on Mac mini."), "{t:?}");
        assert_eq!(click("Stop", f), Some(true));
        assert_eq!(click("Cancel", f), Some(false));
        assert_eq!(press(Key::Escape, f), Some(false));
    }

    #[test]
    fn selected_row_text_is_one_light_colour() {
        let t = Theme::new(true);
        let mut r = rows().remove(0);
        r.running = true;
        r.agents = vec!["claude-code".into()];
        let colours = |job: LayoutJob| job.sections.iter().map(|s| s.format.color).collect::<Vec<_>>();
        assert!(colours(row_text(&r, &t, true)).iter().all(|c| *c == Color32::WHITE));
        // Not selected: today's colours (the Mac muted, Metro green).
        let plain = colours(row_text(&r, &t, false));
        assert_eq!(plain[0], color(t.text));
        assert!(plain.contains(&color(t.muted)) && plain.contains(&color(t.ok)), "{plain:?}");
    }

    #[test]
    fn pick_simulator_starts_the_clicked_one() {
        let items: Vec<MenuItem> = [("UDID-1", "iPhone 17"), ("UDID-2", "iPad Air")]
            .into_iter()
            .map(|(u, n)| MenuItem { udid: u.into(), name: n.into(), runtime: "iOS 26.0".into(), note: "", in_use_by: None })
            .collect();
        let f = |ctx: &Context| pick_simulator(ctx, "Mac mini", &items, Some("UDID-1"));
        assert_eq!(click("iPad Air", f), Some(SimPick::Start("UDID-2".into())));
        assert_eq!(press(Key::Enter, f), Some(SimPick::Start("UDID-1".into())));
        assert_eq!(click("Back", f), Some(SimPick::Back));
        assert_eq!(press(Key::Escape, f), Some(SimPick::Cancel));
    }

    #[test]
    fn pick_simulator_greys_one_another_pc_uses() {
        let items = vec![
            MenuItem { udid: "UDID-1".into(), name: "iPhone 17".into(), runtime: "iOS 26.0".into(), note: "", in_use_by: Some("Aadi-PC".into()) },
            MenuItem { udid: "UDID-2".into(), name: "iPad Air".into(), runtime: "iOS 26.0".into(), note: "", in_use_by: None },
        ];
        let f = |ctx: &Context| pick_simulator(ctx, "Mac mini", &items, Some("UDID-2"));
        assert!(texts(&shown(&Context::default(), &mut { f })).iter().any(|t| t == "iPhone 17 · in use by Aadi-PC"));
        assert_eq!(click("iPhone 17 · in use by Aadi-PC", f), None);
        assert_eq!(click("iPad Air", f), Some(SimPick::Start("UDID-2".into())));
    }

    #[test]
    fn banner_text_names_one_or_counts() {
        assert_eq!(banner_text(&[]), None);
        assert_eq!(banner_text(&["claude-code".into()]).unwrap(), "claude-code is using this session");
        assert_eq!(banner_text(&["a".into(), "a".into()]).unwrap(), "a and 1 other agent are using this session");
        assert_eq!(banner_text(&["a".into(), "b".into(), "c".into()]).unwrap(), "a and 2 other agents are using this session");
    }

    #[test]
    fn rows_and_tabs_show_the_ai_badge() {
        let out = output();
        let ai = |rows: &[SessionRow]| texts(&shown(&Context::default(), &mut main(rows, &out))).iter().filter(|t| t.contains("AI")).count();
        assert_eq!(ai(&rows()), 0);
        let mut with = rows();
        with[1].agents = vec!["claude-code".into()];
        // The row's first line and the tab.
        assert_eq!(ai(&with), 2);
    }

    #[test]
    fn the_selected_tabs_badge_is_white() {
        let out = output();
        let mut rows = rows();
        rows[0].agents = vec!["claude-code".into()];
        rows[1].agents = vec!["claude-code".into()];
        // The tabs' badges (the rows' are inside the name's text); S1 is selected.
        let colors: Vec<Color32> = shown(&Context::default(), &mut main(&rows, &out))
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == AI => Some(t.override_text_color.unwrap_or(t.galley.job.sections[0].format.color)),
                _ => None,
            })
            .collect();
        let t = Theme::new(true);
        assert_eq!(colors.len(), 2, "{colors:?}");
        assert!(colors.contains(&Color32::WHITE) && colors.contains(&color(t.accent)), "{colors:?}");
    }

    #[test]
    fn agent_banner_stop_is_clicked() {
        let area = Rect::from_min_max(pos2(250.0, 60.0), pos2(W, 640.0));
        let text = "claude-code is using this session";
        let f = |ctx: &Context| agent_banner(ctx, area, text, false).then_some(());
        // shown() also checks that nothing is clicked without a click.
        let p = at(&shown(&Context::default(), &mut { f }), text);
        assert!(area.contains(p) && p.y < area.center().y, "{p:?}");
        assert_eq!(click("Stop", f), Some(()));
        // Below the Mac's banner: further down.
        let low = at(&shown(&Context::default(), &mut |ctx: &Context| agent_banner(ctx, area, text, true).then_some(())), text);
        assert!(low.y > p.y + 30.0, "{low:?} vs {p:?}");
    }

    #[test]
    fn style_colors_follow_the_theme() {
        let t = Theme::new(true);
        let c = |x: crate::core::layout::Rgb| Color32::from_rgb(x.0, x.1, x.2);
        assert_eq!(style_color(Style::Red, &t), c(t.danger));
        assert_eq!(style_color(Style::Ok, &t), c(t.ok));
        assert_eq!(style_color(Style::Plain, &t), c(t.text));
    }
}
