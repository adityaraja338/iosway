// What the window draws with egui: dialogs and prompts, in the window's
// colours (chrome::Theme). The toolbar, footer, phone frame and video stay
// custom-drawn (chrome.rs, render.rs).

use egui::{vec2, Align, Button, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, RichText, Stroke, Theme as EguiTheme, Visuals};

use crate::core::layout::{Rgb, Theme};

pub struct MenuItem {
    pub udid: String,
    pub name: String,
    pub runtime: String,
    // " · running", " · open in another window", or "".
    pub note: &'static str,
    /// Another PC watches it (`inUseBy`): shown, not clickable.
    pub in_use_by: Option<String>,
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

// Seconds a question is on screen before it takes an answer. Until then keys
// and clicks were meant for what was there (typing in the simulator as a Metro
// popup opens), and a new question's first pass isn't even drawn (egui sizes it).
const SETTLE: f64 = 0.5;

// A modal in the window's style; `close` is what Escape or a click outside
// means. Every question goes through here, so none is answered unseen.
pub fn modal<T>(ctx: &Context, id: &str, close: T, add: impl FnOnce(&mut egui::Ui) -> Option<T>) -> Option<T> {
    let id = Id::unique(id);
    let width = (420.0f32).min(ctx.content_rect().width() - 32.0);
    let r = egui::Modal::new(id).frame(Frame::window(&ctx.global_style()).inner_margin(Margin::same(20))).show(ctx, |ui| {
        ui.set_width(width - 40.0);
        add(ui)
    });
    // When it last came on screen (this pass if it wasn't up in the last one).
    let since = egui::AreaState::load(ctx, id).and_then(|a| a.last_became_visible_at);
    if !since.is_some_and(|t| ctx.input(|i| i.time) - t >= SETTLE) {
        return None;
    }
    let closed = r.should_close();
    r.inner.or_else(|| closed.then_some(close))
}

// A small dialog: a bold title, a line under it, and buttons right to left
// (the first is the default, outlined); the index of the button clicked.
// Escape or a click outside picks `dismiss`.
pub fn dialog(ctx: &Context, id: &str, title: &str, detail: &str, buttons: &[&str], dismiss: usize) -> Option<usize> {
    modal(ctx, id, dismiss, |ui| {
        let mut picked = None;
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
        picked
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Event, RawInput, Rect};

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
}
