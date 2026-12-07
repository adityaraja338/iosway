// What a session looks like in a window: the toolbar, footer, phone frame,
// toasts, colours and tooltips, laid out in an area of the window (all of a
// pop-out, the central part of the main window). Icons are Lucide's, from a font cut to the ones used. All sizes are points times `s`.

use std::time::Duration;

use crate::core::layout::{Layout, RectF, Rgb, Theme};

use super::render::{rgba, Align, Font, Fonts, Scene};

pub const TOOLBAR: f32 = 54.0;
pub const FOOTER: f32 = 30.0;
// macOS draws its traffic lights and the title in a transparent strip this
// tall at the top of the window; a full-window area starts below it.
#[cfg(target_os = "macos")]
pub const TITLEBAR: f32 = 28.0;
#[cfg(not(target_os = "macos"))]
pub const TITLEBAR: f32 = 0.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Home,
    Rotate,
    Dark,
    Shot,
    Record,
}

pub const BUTTONS: [Hit; 5] = [Hit::Home, Hit::Rotate, Hit::Dark, Hit::Shot, Hit::Record];

pub fn tooltip_text(h: Hit) -> String {
    let (cmd, shift) = super::platform::SHORTCUT;
    match h {
        Hit::Home => format!("Home ({cmd}{shift}H, or swipe up from the bottom of the frame). App Switcher: {cmd}{shift}A, or swipe up and hold"),
        Hit::Rotate => "Rotate left (right-click to rotate right)".into(),
        Hit::Dark => "Toggle dark mode".into(),
        Hit::Shot => format!("Screenshot ({cmd}S)"),
        Hit::Record => "Record the screen (saved to Downloads)".into(),
    }
}

// Where the toolbar's buttons are, at the right end of the toolbar along the top of `area`.
pub fn toolbar(area: RectF, s: f32) -> [RectF; 5] {
    let (pad, bh, gap) = ((12.0 * s).floor(), (34.0 * s).floor(), (8.0 * s).floor());
    let y = (area.top + ((TOOLBAR * s).round() - bh) / 2.0).floor();
    let mut x = area.right - pad;
    let mut buttons = [RectF::default(); 5];
    for b in buttons.iter_mut().rev() {
        x -= bh;
        *b = RectF::new(x, y, bh, bh);
        x -= gap;
    }
    buttons
}

// The video area: `area` between the toolbar and the footer.
pub fn video_area(area: RectF, s: f32) -> RectF {
    let top = area.top + (TOOLBAR * s).round();
    RectF { left: area.left, top, right: area.right, bottom: (area.bottom - (FOOTER * s).round()).max(top + 1.0) }
}

// ---- icons -------------------------------------------------------------------

// Lucide codepoints (desktop/assets/lucide-subset.ttf holds just these).
const HOUSE: &str = "\u{E0F5}";
const ROTATE: &str = "\u{E5D0}"; // rotate-ccw-square
const SUN_MOON: &str = "\u{E2B2}";
const CAMERA: &str = "\u{E064}";
const PHONE: &str = "\u{E163}"; // smartphone

// One icon centred on (cx, cy).
fn glyph(sc: &mut Scene, g: &str, font: Font, cx: f32, cy: f32, size: f32, c: [f32; 4]) {
    let k = size * 1.5;
    sc.text(g, font, RectF::new(cx - k / 2.0, cy - k / 2.0, k, k), c, Align::Center);
}

pub fn icon(sc: &mut Scene, h: Hit, r: RectF, s: f32, c: [f32; 4]) {
    let g = match h {
        Hit::Home => HOUSE,
        Hit::Rotate => ROTATE,
        Hit::Dark => SUN_MOON,
        Hit::Shot => CAMERA,
        _ => return,
    };
    glyph(sc, g, Font::Icon, (r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0, 18.0 * s, c);
}

// A floating card: soft shadow, fill and hairline border.
fn card(sc: &mut Scene, r: RectF, radius: f32, t: &Theme, s: f32) {
    sc.soft(r.inflate(0.0, 0.0).offset(0.0, 3.0 * s), radius, 9.0 * s, None, [0.0, 0.0, 0.0, if t.dark { 0.45 } else { 0.16 }]);
    sc.round(r, radius, rgba(t.card, 1.0));
    sc.stroke(r, radius, 1.0, rgba(t.line, if t.dark { 1.0 } else { 0.7 }));
}

trait Offset {
    fn offset(self, dx: f32, dy: f32) -> Self;
}

impl Offset for RectF {
    fn offset(self, dx: f32, dy: f32) -> RectF {
        RectF { left: self.left + dx, top: self.top + dy, right: self.right + dx, bottom: self.bottom + dy }
    }
}

// ---- the parts ---------------------------------------------------------------

pub struct Bars<'a> {
    // The simulator's name and iOS version.
    pub device: (&'a str, &'a str),
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub recording: Option<String>,
    pub status: &'a str,
    pub dot: Rgb,
    pub mode: &'a str,
    pub fps: &'a str,
}

pub fn bars(sc: &mut Scene, f: &mut Fonts, t: &Theme, s: f32, area: RectF, b: &Bars) {
    let v = video_area(area, s);
    let (l, r, h) = (area.left, area.right, area.bottom);
    sc.rect(RectF { left: l, top: area.top, right: r, bottom: v.top }, rgba(t.bar, 1.0));
    sc.rect(RectF { left: l, top: v.top - 1.0, right: r, bottom: v.top }, rgba(t.line, 1.0));
    sc.rect(RectF { left: l, top: v.bottom, right: r, bottom: h }, rgba(t.bar, 1.0));
    sc.rect(RectF { left: l, top: v.bottom, right: r, bottom: v.bottom + 1.0 }, rgba(t.line, 1.0));

    let buttons = toolbar(area, s);
    let fill = |hit: Hit| if b.pressed == Some(hit) || b.hover == Some(hit) { t.fill_hover } else { t.fill };
    // The phone icon, the simulator's name and its iOS version (fixed for the session).
    let (pad, gap) = ((12.0 * s).floor(), (8.0 * s).floor());
    let (top, bottom) = (buttons[0].top, buttons[0].bottom);
    let mid = (top + bottom) / 2.0;
    glyph(sc, PHONE, Font::Icon, l + pad + 9.0 * s, mid, 18.0 * s, rgba(t.accent, 1.0));
    let left = l + pad + 26.0 * s;
    let right = buttons[0].left - gap;
    let (name, runtime) = b.device;
    let nw = f.measure(name, Font::Strong).min((right - left).max(0.0));
    sc.text(name, Font::Strong, RectF { left, top, right: left + nw + 1.0, bottom }, rgba(t.text, 1.0), Align::Left);
    let x = left + nw + 6.0 * s;
    sc.text(runtime, Font::Body, RectF { left: x, top, right: right.max(x), bottom }, rgba(t.muted, 1.0), Align::Left);

    for (hit, r) in BUTTONS.iter().zip(buttons) {
        let recording = *hit == Hit::Record && b.recording.is_some();
        let hot = b.pressed == Some(*hit) || b.hover == Some(*hit);
        if recording {
            sc.round(r, r.height() / 2.0, rgba(t.danger, if hot { 0.85 } else { 1.0 }));
        } else {
            sc.round(r, r.height() / 2.0, rgba(fill(*hit), 1.0));
            if b.pressed == Some(*hit) {
                sc.round(r, r.height() / 2.0, rgba(t.accent, 0.14));
            }
        }
        let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        match hit {
            Hit::Record if recording => {
                let k = 11.0 * s;
                sc.round(RectF::new(cx - k / 2.0, cy - k / 2.0, k, k), 2.5 * s, [1.0; 4]);
            }
            Hit::Record => {
                let k = 14.0 * s;
                sc.round(RectF::new(cx - k / 2.0, cy - k / 2.0, k, k), k / 2.0, rgba(t.danger, 1.0));
            }
            _ => icon(sc, *hit, r, s, rgba(t.accent, 1.0)),
        }
    }

    // Footer: status dot and line on the left; recording, mode and fps on the right.
    let (top, ft) = (v.bottom, h - v.bottom);
    let pad = 14.0 * s;
    let mid = top + ft / 2.0;
    let d = 7.0 * s;
    sc.round(RectF::new(l + pad, mid - d / 2.0, d, d), d / 2.0, rgba(b.dot, 1.0));
    let mut right = r - pad;
    if !b.fps.is_empty() {
        let fw = f.measure(b.fps, Font::Small);
        sc.text(b.fps, Font::Small, RectF::new(right - fw, top, fw + 1.0, ft), rgba(t.muted, 1.0), Align::Right);
        right -= fw + 10.0 * s;
    }
    if !b.mode.is_empty() {
        let label = b.mode.to_uppercase();
        let (bw, bh) = (f.measure(&label, Font::Badge) + 14.0 * s, 18.0 * s);
        let r = RectF::new(right - bw, (mid - bh / 2.0).round(), bw, bh);
        let tint = if b.mode == "Live" { t.ok } else { t.warn };
        sc.round(r, bh / 2.0, rgba(tint, if t.dark { 0.22 } else { 0.15 }));
        sc.text(&label, Font::Badge, r, rgba(tint, 1.0), Align::Center);
        right = r.left - 8.0 * s;
    }
    if let Some(label) = &b.recording {
        let (dot_d, bh) = (6.0 * s, 18.0 * s);
        let bw = f.measure(label, Font::Badge) + dot_d + 19.0 * s;
        let r = RectF::new(right - bw, (mid - bh / 2.0).round(), bw, bh);
        sc.round(r, bh / 2.0, rgba(t.danger, 1.0));
        sc.round(RectF::new(r.left + 8.0 * s, mid - dot_d / 2.0, dot_d, dot_d), dot_d / 2.0, [1.0; 4]);
        sc.text(label, Font::Badge, RectF::new(r.left + dot_d + 12.0 * s, r.top, bw - dot_d - 19.0 * s + 2.0, bh), [1.0; 4], Align::Left);
        right = r.left - 8.0 * s;
    }
    let left = l + pad + d + 8.0 * s;
    sc.text(b.status, Font::Small, RectF { left, top, right: right.max(left), bottom: h }, rgba(t.text, 0.8), Align::Left);
}

pub struct Picture<'a> {
    pub show_phone: bool,
    pub placeholder: Option<&'a str>,
    pub banner: Option<&'a str>,
    pub toast: Option<(&'a str, bool)>,
    pub touch: Option<(f32, f32)>,
    pub offline: bool,
    // Where an agent last tapped, in video-area pixels, and the dot's alpha.
    pub agent_tap: Option<(f32, f32, f32)>,
}

// How long the dot where an agent tapped stays, fading as it goes.
pub const TAP_DOT: Duration = Duration::from_millis(1500);

/// Alpha 0.8 at 0, linearly to 0 at TAP_DOT; None from then on.
pub fn tap_alpha(age: Duration) -> Option<f32> {
    (age < TAP_DOT).then(|| 0.8 * (1.0 - age.as_secs_f32() / TAP_DOT.as_secs_f32()))
}

/// A point on the simulator (points, of a `points` sized screen) in video-area pixels on `screen`.
pub fn tap_px(screen: RectF, points: (f64, f64), at: (f64, f64)) -> (f32, f32) {
    let x = screen.left as f64 + at.0 * screen.width() as f64 / points.0;
    let y = screen.top as f64 + at.1 * screen.height() as f64 / points.1;
    (x as f32, y as f32)
}

// The phone around the picture, and what's drawn over the video area.
// `l` is in video-area coordinates; `v` is where the video area is.
pub fn picture(sc: &mut Scene, f: &mut Fonts, t: &Theme, s: f32, v: RectF, l: &Layout, p: &Picture) {
    let at = |r: RectF| r.offset(v.left, v.top);
    let (w, h) = (v.width(), v.height());
    if p.show_phone {
        let (outer, screen) = (at(l.outer), at(l.screen));
        sc.screen = Some((screen, l.screen_radius));
        if !t.dark {
            // A soft shadow under the phone on the light background.
            sc.soft(outer.offset(0.0, 6.0 * s), l.outer_radius, 12.0 * s, Some((outer, l.outer_radius)), [0.0, 0.0, 0.0, 0.16]);
        }
        sc.ring(outer, l.outer_radius, screen, l.screen_radius, rgba(t.bezel, 1.0));
        // The metal band around it, and the side buttons in the same metal.
        let band = 2.5 * s;
        sc.stroke(outer, l.outer_radius, band, rgba(t.rim, 1.0));
        for b in [l.side, l.vol_up, l.vol_down] {
            sc.round(at(b), 2.0 * s, rgba(t.rim, 1.0));
        }
        if let Some((x, y)) = p.touch {
            let r = 17.0 * s;
            let dot = RectF::new(v.left + x - r, v.top + y - r, 2.0 * r, 2.0 * r);
            sc.round(dot, r, [1.0, 1.0, 1.0, 0.55]);
            sc.stroke(dot, r, 1.0 * s, [0.0, 0.0, 0.0, 0.35]);
        }
        if let Some((x, y, a)) = p.agent_tap {
            let r = 14.0 * s;
            let dot = RectF::new(v.left + x - r, v.top + y - r, 2.0 * r, 2.0 * r);
            sc.round(dot, r, rgba(t.accent, a));
            sc.stroke(dot, r, 1.5 * s, [1.0, 1.0, 1.0, a]);
        }
        if p.offline {
            sc.rect(at(l.outer.inflate(10.0 * s, 10.0 * s)), rgba(t.bg, 0.65));
        }
    } else if let Some(text) = p.placeholder {
        // A phone over the message, the pair centred in the video area.
        let box_w = (280.0 * s).min(w - 32.0 * s).max(1.0);
        let (_, th) = f.wrapped(text, Font::Body, box_w);
        let (icon, gap) = (44.0 * s, 14.0 * s);
        let top = v.top + ((h - icon - gap - th) / 2.0).round();
        glyph(sc, PHONE, Font::IconLarge, v.left + w / 2.0, top + icon / 2.0, icon, rgba(t.muted, 0.55));
        sc.para(text, Font::Body, RectF::new(v.left + (w - box_w) / 2.0, top + icon + gap, box_w, th + 4.0), rgba(t.muted, 1.0), Align::Center);
    }
    if let Some(text) = p.banner {
        panel(sc, f, text, Font::Strong, v.left + w / 2.0, v.top + 12.0 * s, false, t.danger, Rgb(255, 255, 255), true, s, w);
    }
    if let Some((text, err)) = p.toast {
        let fg = if err { t.danger } else { t.text };
        panel(sc, f, text, Font::Body, v.left + w / 2.0, v.bottom - 16.0 * s, true, t.card, fg, !t.dark, s, w);
    }
}

// A capsule with centred text (a rounded box when it wraps), anchored at the
// top or bottom centre, like an iOS notification or HUD.
#[allow(clippy::too_many_arguments)]
fn panel(sc: &mut Scene, f: &mut Fonts, text: &str, font: Font, cx: f32, y: f32, from_bottom: bool, fill: Rgb, fg: Rgb, shadow: bool, s: f32, w: f32) {
    let max_w = (w * 0.9 - 32.0 * s).max(40.0);
    let (tw, th) = f.wrapped(text, font, max_w);
    let (pw, ph) = (tw + 32.0 * s, th + 16.0 * s);
    let top = if from_bottom { y - ph } else { y };
    let r = RectF::new((cx - pw / 2.0).round(), top.round(), pw.round(), ph.round());
    let radius = (ph / 2.0).min(18.0 * s);
    if shadow {
        sc.soft(r.offset(0.0, 2.0 * s), radius, 6.0 * s, None, [0.0, 0.0, 0.0, 0.14]);
    }
    sc.round(r, radius, rgba(fill, 0.98));
    sc.para(text, font, RectF::new(r.left + 16.0 * s, r.top + 8.0 * s, tw + 2.0, th + 4.0), rgba(fg, 1.0), Align::Center);
}

// ---- tooltips ----------------------------------------------------------------

pub fn tooltip(sc: &mut Scene, f: &mut Fonts, t: &Theme, s: f32, text: &str, under: RectF, w: f32) {
    sc.layer = 1;
    let max_w = (320.0 * s).min(w - 16.0 * s);
    let (tw, th) = f.wrapped(text, Font::Small, max_w - 16.0 * s);
    let (bw, bh) = (tw + 16.0 * s, th + 10.0 * s);
    let x = ((under.left + under.right) / 2.0 - bw / 2.0).clamp(8.0 * s, (w - 8.0 * s - bw).max(8.0 * s));
    let r = RectF::new(x.round(), (under.bottom + 6.0 * s).round(), bw.round(), bh.round());
    card(sc, r, 6.0 * s, t, s);
    sc.para(text, Font::Small, RectF::new(r.left + 8.0 * s, r.top + 5.0 * s, tw + 2.0, th + 2.0), rgba(t.text, 1.0), Align::Left);
    sc.layer = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_and_video_area_sit_inside_the_area() {
        let area = RectF::new(240.0, 40.0, 900.0, 700.0);
        for s in [1.0, 1.5, 2.0] {
            for r in toolbar(area, s) {
                assert!(r.left >= area.left && r.right <= area.right && r.top >= area.top && r.bottom <= area.bottom, "{r:?} at {s}");
            }
            let v = video_area(area, s);
            assert_eq!((v.left, v.right), (area.left, area.right));
            assert!(v.top >= area.top + TOOLBAR * s - 1.0 && v.bottom <= area.bottom, "{v:?} at {s}");
        }
    }

    #[test]
    fn tap_dot_fades_over_1_5_s() {
        assert_eq!(tap_alpha(Duration::ZERO), Some(0.8));
        assert!(tap_alpha(Duration::from_millis(750)).unwrap() < 0.5);
        assert_eq!(tap_alpha(TAP_DOT), None);
    }

    #[test]
    fn tap_px_maps_points_onto_the_screen_rect() {
        assert_eq!(tap_px(RectF::new(100., 50., 393., 852.), (393., 852.), (196.5, 426.)), (296.5, 476.));
        // A screen drawn at half size.
        assert_eq!(tap_px(RectF::new(0., 0., 196.5, 426.), (393., 852.), (100., 200.)), (50., 100.));
    }
}
