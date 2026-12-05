// What the window draws with egui: dialogs and prompts, in the window's
// colours (chrome::Theme). The toolbar, footer, phone frame and video stay
// custom-drawn (chrome.rs, render.rs).

use egui::{vec2, Align, Button, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, RichText, Stroke, Theme as EguiTheme, Visuals};

use crate::core::layout::{Rgb, Theme};

#[allow(dead_code)] // the main window's session list (plan 2 Task 7)
pub struct MenuItem {
    pub udid: String,
    pub name: String,
    pub runtime: String,
    // " · running", " · open in another window", or "".
    pub note: &'static str,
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

// A small dialog: a bold title, a line under it, and buttons right to left
// (the first is the default, outlined); the index of the button clicked.
// Escape or a click outside picks `dismiss`.
pub fn dialog(ctx: &Context, id: &str, title: &str, detail: &str, buttons: &[&str], dismiss: usize) -> Option<usize> {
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

// Expo's Metro is running for `root`: it says how to run it, with OK (Some(false)).
// ponytail: Run on `device` comes back with the app's own runs (plan 2, Task 9).
pub fn expo_prompt(ctx: &Context, root: &std::path::Path, _device: &str) -> Option<bool> {
    let name = root.file_name().map(|n| n.to_string_lossy()).unwrap_or_else(|| root.to_string_lossy());
    let title = format!("Expo is running for {name}.");
    dialog(ctx, "expo", &title, &format!("Run it with iosway run ios in {}.", root.display()), &["OK"], 0).map(|_| false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, Modifiers, PointerButton, RawInput, Rect};

    // One frame with `events`; its shapes (the textures are dropped, there's no GPU here).
    fn frame(ctx: &Context, events: Vec<Event>, ui: impl FnMut(&Context)) -> Vec<egui::epaint::ClippedShape> {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(460.0, 900.0))), events, ..Default::default() };
        let mut out = ctx.run_pass(input, ui);
        out.textures_delta.clear();
        out.shapes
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
    fn expo_prompt_says_how_to_run() {
        let root = std::path::Path::new("/Users/me/my-app");
        assert_eq!(click("OK", |ctx| expo_prompt(ctx, root, "iPhone 17")), Some(false));
    }
}
