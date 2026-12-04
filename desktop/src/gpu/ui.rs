// What the window draws with egui: the device menu and the "this window or a
// new one" question, in the window's colours (chrome::Theme). The toolbar,
// footer, phone frame and video stay custom-drawn (chrome.rs, render.rs).

use egui::text::LayoutJob;
use egui::{vec2, Align, Button, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, Order, RichText, Stroke, TextFormat, Theme as EguiTheme, Visuals};
use egui::{FontId, Rect};

use crate::core::layout::{Rgb, Theme};

pub struct MenuItem {
    pub udid: String,
    pub name: String,
    pub runtime: String,
    // " · running", " · open in another window", or "".
    pub note: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    ThisWindow,
    NewWindow,
    Cancel,
}

fn c(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

// The window's colours (chrome::Theme) on egui's visuals.
pub fn theme(ctx: &Context, dark: bool) {
    let t = Theme::new(dark);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    v.weak_text_color = Some(c(t.muted));
    v.window_fill = c(t.card);
    v.panel_fill = c(t.card);
    v.window_stroke = Stroke::new(1.0, c(t.line));
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = c(t.accent);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = c(t.accent);
    v.error_fg_color = c(t.danger);
    v.warn_fg_color = c(t.warn);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke.color = c(t.text);
    w.noninteractive.bg_stroke.color = c(t.line);
    for (s, fill) in [(&mut w.inactive, t.fill), (&mut w.hovered, t.fill_hover), (&mut w.active, t.fill_hover), (&mut w.open, t.fill_hover)] {
        s.bg_fill = c(fill);
        s.weak_bg_fill = c(fill);
        s.bg_stroke = Stroke::NONE;
        s.fg_stroke.color = c(t.text);
        s.corner_radius = CornerRadius::same(6);
        s.expansion = 0.0;
    }
    let which = if dark { EguiTheme::Dark } else { EguiTheme::Light };
    ctx.set_visuals_of(which, v);
    ctx.set_theme(which);
}

const ROW: f32 = 30.0;

// The menu under the picker (`under`, in points); the udid clicked, if any.
pub fn device_menu(ctx: &Context, under: Rect, items: &[MenuItem], current: Option<&str>) -> Option<String> {
    let screen = ctx.content_rect();
    let width = under.width().max(300.0).min(screen.width() - 16.0);
    let top = under.bottom() + 6.0;
    let mut picked = None;
    let menu_id = Id::unique("device-menu");
    // The first pass sizes the area within default_height (egui's default is
    // 400 points, which cut the list off at 13 rows), so allow all the room below.
    egui::Area::new(menu_id).default_height(screen.bottom() - top).order(Order::Foreground).fixed_pos([under.left().min(screen.right() - 8.0 - width), top]).show(ctx, |ui| {
        Frame::menu(ui.style()).inner_margin(Margin::same(6)).show(ui, |ui| {
            ui.set_width(width - 12.0);
            if items.is_empty() {
                ui.add_sized([width - 12.0, ROW], egui::Label::new(RichText::new("No simulators on the Mac").weak()));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let max = (screen.bottom() - top - 24.0).max(ROW);
            let mut scroll = egui::ScrollArea::vertical().max_height(max);
            // More rows than fit: a scroll bar that shows without hovering.
            if items.len() as f32 * ROW > max {
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                scroll = scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
            }
            // Just opened (not drawn the pass before): start with the current
            // device's row in view. The area's first pass only sizes it, so
            // the first two passes set the offset.
            let pass = ctx.cumulative_pass_nr();
            let first = ctx.data_mut(|d| {
                let (first, last) = d.get_temp_mut_or(menu_id, (0u64, u64::MAX));
                if last.wrapping_add(1) != pass {
                    *first = pass;
                }
                *last = pass;
                *first
            });
            if let Some(i) = (pass - first < 2).then(|| items.iter().position(|it| current == Some(it.udid.as_str()))).flatten() {
                scroll = scroll.vertical_scroll_offset((i as f32 * ROW - (max - ROW) / 2.0).min(items.len() as f32 * ROW - max).max(0.0));
            }
            let tags = twin_tags(items);
            scroll.show(ui, |ui| {
                for (it, tag) in items.iter().zip(tags) {
                    let here = current == Some(it.udid.as_str());
                    let name = RichText::new(format!("{}{}", it.name, it.note));
                    let right = match tag {
                        Some(t) => format!("{} · {t}", it.runtime),
                        None => it.runtime.clone(),
                    };
                    let row = Button::selectable(here, if here { name.strong() } else { name })
                        .right_text(RichText::new(right).small().weak())
                        .min_size(vec2(ui.available_width(), ROW));
                    if ui.add(row).clicked() {
                        picked = Some(it.udid.clone());
                    }
                }
            });
        });
    });
    picked
}

// The last 4 characters of the udid for rows whose name and runtime another
// row has too (two "iPhone 17e" on iOS 27.0), so they can be told apart.
fn twin_tags(items: &[MenuItem]) -> Vec<Option<&str>> {
    items
        .iter()
        .map(|it| {
            let twins = items.iter().filter(|o| o.name == it.name && o.runtime == it.runtime).count() > 1;
            twins.then(|| it.udid.get(it.udid.len().saturating_sub(4)..).unwrap_or(&it.udid))
        })
        .collect()
}

// Two lines on a button: what it does, and what happens to the other device.
fn choice(ui: &mut egui::Ui, title: &str, detail: &str, default: bool) -> bool {
    let (accent, muted) = (ui.visuals().selection.bg_fill, ui.visuals().weak_text_color());
    let mut job = LayoutJob::default();
    job.append(&format!("{title}\n"), 0.0, TextFormat { font_id: FontId::proportional(14.0), color: accent, ..Default::default() });
    job.append(detail, 0.0, TextFormat { font_id: FontId::proportional(12.0), color: muted, ..Default::default() });
    job.halign = Align::LEFT;
    let mut b = Button::new(job).min_size(vec2(ui.available_width(), 52.0)).corner_radius(10);
    if default {
        b = b.stroke(Stroke::new(1.5, accent));
    }
    ui.add(b).clicked()
}

// Asked when a device is picked for a window that already shows one. Return
// opens it in a new window; Escape or a click outside cancels.
pub fn ask(ctx: &Context, current: &str, new: &str) -> Option<Answer> {
    let width = (420.0f32).min(ctx.content_rect().width() - 32.0);
    let mut answer = None;
    let r = egui::Modal::new(Id::unique("ask")).frame(Frame::window(&ctx.global_style()).inner_margin(Margin::same(20))).show(ctx, |ui| {
        ui.set_width(width - 40.0);
        ui.label(RichText::new(format!("Open {new}?")).size(15.0).strong());
        ui.label(RichText::new(format!("This window shows {current}. Each window shows one simulator.")).weak());
        ui.add_space(10.0);
        if choice(ui, "Open in this window", &format!("Shuts down {current} on the Mac"), false) {
            answer = Some(Answer::ThisWindow);
        }
        ui.add_space(4.0);
        if choice(ui, "Open in a new window", &format!("{current} stays open here"), true) || ui.input(|i| i.key_pressed(Key::Enter)) {
            answer = Some(Answer::NewWindow);
        }
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Button::new("Cancel").min_size(vec2(90.0, 30.0)).corner_radius(15)).clicked() {
                answer = Some(Answer::Cancel);
            }
        });
    });
    answer.or_else(|| r.should_close().then_some(Answer::Cancel))
}

// A small dialog: a bold title, a line under it, and buttons right to left
// (the first is the default, outlined); the index of the button clicked.
// Escape or a click outside picks `dismiss`.
fn dialog(ctx: &Context, id: &str, title: &str, detail: &str, buttons: &[&str], dismiss: usize) -> Option<usize> {
    let width = (420.0f32).min(ctx.content_rect().width() - 32.0);
    let mut picked = None;
    let r = egui::Modal::new(Id::unique(id)).frame(Frame::window(&ctx.global_style()).inner_margin(Margin::same(20))).show(ctx, |ui| {
        ui.set_width(width - 40.0);
        ui.label(RichText::new(title).size(15.0).strong());
        ui.label(RichText::new(detail).weak());
        ui.add_space(14.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let accent = ui.visuals().selection.bg_fill;
            for (i, label) in buttons.iter().enumerate() {
                let mut b = Button::new(*label).min_size(vec2(80.0, 30.0)).corner_radius(15);
                if i == 0 {
                    b = b.stroke(Stroke::new(1.5, accent));
                }
                if ui.add(b).clicked() {
                    picked = Some(i);
                }
            }
        });
    });
    picked.or_else(|| r.should_close().then_some(dismiss))
}

// Expo's Metro is running for `root`: run it on `device`? Some(true) is Run.
// Without the server (`linked` false) nothing here can run it: it says how, with OK.
pub fn expo_prompt(ctx: &Context, root: &std::path::Path, device: &str, linked: bool) -> Option<bool> {
    let name = root.file_name().map(|n| n.to_string_lossy()).unwrap_or_else(|| root.to_string_lossy());
    let title = format!("Expo is running for {name}.");
    if linked {
        dialog(ctx, "expo", &title, &format!("Run it on {device}?"), &["Run", "Not now"], 1).map(|i| i == 0)
    } else {
        dialog(ctx, "expo", &title, &format!("Run it with iosway run ios in {}.", root.display()), &["OK"], 0).map(|_| false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CloseAnswer {
    Close,
    Stop,
    Cancel,
}

// Closing the last window that the server started.
pub fn close_question(ctx: &Context) -> Option<CloseAnswer> {
    let i = dialog(ctx, "close", "Close iosway's window?", "iosway keeps running in the terminal until you stop it.", &["Close the window", "Stop iosway", "Cancel"], 2)?;
    Some([CloseAnswer::Close, CloseAnswer::Stop, CloseAnswer::Cancel][i])
}

// The server's run, one line under the toolbar (`top`, in points); it takes no pointer.
pub fn run_line(ctx: &Context, top: f32, text: &str) {
    let width = ctx.content_rect().width();
    egui::Area::new(Id::unique("run-line")).order(Order::Foreground).interactable(false).fixed_pos([0.0, top]).show(ctx, |ui| {
        Frame::new().fill(ui.visuals().panel_fill).inner_margin(Margin::symmetric(12, 4)).show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.add(egui::Label::new(RichText::new(text).small().weak()).truncate());
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, Key, Modifiers, PointerButton, RawInput};

    // One frame with `events`; its shapes (the textures are dropped, there's no GPU here).
    fn frame(ctx: &Context, events: Vec<Event>, ui: impl FnMut(&Context)) -> Vec<egui::epaint::ClippedShape> {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(460.0, 900.0))), events, ..Default::default() };
        let mut out = ctx.run_pass(input, ui);
        out.textures_delta.clear();
        out.shapes
    }
    fn items() -> Vec<MenuItem> {
        [("UDID-1", "iPhone 17"), ("UDID-2", "iPad Air")]
            .into_iter()
            .map(|(u, n)| MenuItem { udid: u.into(), name: n.into(), runtime: "iOS 26.0".into(), note: "" })
            .collect()
    }

    #[test]
    fn device_menu_returns_the_clicked_udid() {
        let ctx = Context::default();
        let under = Rect::from_min_size(pos2(12.0, 40.0), vec2(200.0, 34.0));
        let items = items();
        // Areas are sized on their first frame and drawn from the second.
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = frame(&ctx, vec![], |ctx| assert_eq!(device_menu(ctx, under, &items, Some("UDID-1")), None));
        }
        // Where the second row's name was drawn.
        let at = shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains("iPad Air") => Some(t.pos + t.galley.rect.center().to_vec2()),
                _ => None,
            })
            .expect("the second row");
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut picked = None;
        for events in [vec![Event::PointerMoved(at)], vec![press(true)], vec![press(false)]] {
            frame(&ctx, events, |ctx| {
                if let Some(u) = device_menu(ctx, under, &items, Some("UDID-1")) {
                    picked = Some(u);
                }
            });
        }
        assert_eq!(picked.as_deref(), Some("UDID-2"));
    }

    #[test]
    fn twin_tags_only_on_same_name_and_runtime() {
        let it = |u: &str, n: &str, r: &str| MenuItem { udid: u.into(), name: n.into(), runtime: r.into(), note: "" };
        let items = [it("AAAA-1234", "iPhone 17e", "iOS 27.0"), it("BBBB-9F0C", "iPhone 17e", "iOS 27.0"), it("CCCC-5555", "iPhone 17e", "iOS 26.5"), it("DDDD-6666", "iPad Air", "iOS 27.0")];
        assert_eq!(twin_tags(&items), [Some("1234"), Some("9F0C"), None, None]);
    }

    // 30 devices, the current one last: the menu opens scrolled to it.
    #[test]
    fn device_menu_opens_at_the_current_device() {
        let ctx = Context::default();
        let under = Rect::from_min_size(pos2(12.0, 40.0), vec2(200.0, 34.0));
        let items: Vec<MenuItem> = (1..=30).map(|i| MenuItem { udid: format!("UDID-{i}"), name: format!("Device {i}"), runtime: "iOS 26.0".into(), note: "" }).collect();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = frame(&ctx, vec![], |ctx| _ = device_menu(ctx, under, &items, Some("UDID-30")));
        }
        let visible = |name: &str| shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == name && s.clip_rect.contains(t.pos + t.galley.rect.center().to_vec2())));
        assert!(visible("Device 30"));
        assert!(!visible("Device 1"));
        assert!(!shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Device 30" && t.pos.y < 700.0)), "scrolled past the end");
        // The list uses the height below the picker, not egui's 400-point default.
        assert!(visible("Device 10"));
    }

    // With nothing open, egui wants no pointer: taps go to the simulator.
    #[test]
    fn nothing_open_takes_no_pointer() {
        let ctx = Context::default();
        for _ in 0..2 {
            frame(&ctx, vec![Event::PointerMoved(pos2(200.0, 400.0))], |_| {});
        }
        assert!(!ctx.egui_wants_pointer_input());
    }

    #[test]
    fn ask_cancel_on_escape() {
        let ctx = Context::default();
        frame(&ctx, vec![], |ctx| assert_eq!(ask(ctx, "iPhone 17", "iPad Air"), None));
        let esc = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let mut answer = None;
        frame(&ctx, vec![esc], |ctx| answer = ask(ctx, "iPhone 17", "iPad Air"));
        assert_eq!(answer, Some(Answer::Cancel));
    }

    // Draws `f` for two frames (areas are sized on the first), then clicks `label`; what `f` returned on the click.
    fn click<T>(label: &str, mut f: impl FnMut(&Context) -> Option<T>) -> Option<T> {
        let ctx = Context::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = frame(&ctx, vec![], |ctx| assert!(f(ctx).is_none()));
        }
        let at = shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.rect.center().to_vec2()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {label:?} on screen"));
        let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut got = None;
        for events in [vec![Event::PointerMoved(at)], vec![press(true)], vec![press(false)]] {
            frame(&ctx, events, |ctx| got = got.take().or(f(ctx)));
        }
        got
    }

    #[test]
    fn expo_prompt_run_and_not_now() {
        let root = std::path::Path::new("/Users/me/my-app");
        assert_eq!(click("Run", |ctx| expo_prompt(ctx, root, "iPhone 17", true)), Some(true));
        assert_eq!(click("Not now", |ctx| expo_prompt(ctx, root, "iPhone 17", true)), Some(false));
        // Without the server there's nothing to run it: just OK.
        assert_eq!(click("OK", |ctx| expo_prompt(ctx, root, "iPhone 17", false)), Some(false));
    }

    #[test]
    fn close_question_answers() {
        assert_eq!(click("Close the window", close_question), Some(CloseAnswer::Close));
        assert_eq!(click("Stop iosway", close_question), Some(CloseAnswer::Stop));
        assert_eq!(click("Cancel", close_question), Some(CloseAnswer::Cancel));
    }
}
