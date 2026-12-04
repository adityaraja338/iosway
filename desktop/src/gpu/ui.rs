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
    egui::Area::new(Id::unique("device-menu")).order(Order::Foreground).fixed_pos([under.left().min(screen.right() - 8.0 - width), top]).show(ctx, |ui| {
        Frame::menu(ui.style()).inner_margin(Margin::same(6)).show(ui, |ui| {
            ui.set_width(width - 12.0);
            if items.is_empty() {
                ui.add_sized([width - 12.0, ROW], egui::Label::new(RichText::new("No simulators on the Mac").weak()));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().max_height((screen.bottom() - top - 24.0).max(ROW)).show(ui, |ui| {
                for it in items {
                    let here = current == Some(it.udid.as_str());
                    let name = RichText::new(format!("{}{}", it.name, it.note));
                    let row = Button::selectable(here, if here { name.strong() } else { name })
                        .right_text(RichText::new(&it.runtime).small().weak())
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
}
