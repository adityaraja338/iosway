// What a window looks like: the same toolbar, footer, phone frame, toasts and
// colours as the Win32 window (win/viewer.rs, win/video.rs), plus the device
// menu, the "this window or a new one" question and tooltips, which Windows
// draws itself there. Icons are Lucide's, from a font cut to the ones used. All sizes are points times `s`.

use crate::core::layout::{Layout, RectF, Rgb, Theme};

use super::render::{rgba, Align, Font, Fonts, Scene};

pub const TOOLBAR: f32 = 54.0;
pub const FOOTER: f32 = 30.0;
// macOS draws its traffic lights and the title in a transparent strip this
// tall at the top of the window, above the toolbar.
#[cfg(target_os = "macos")]
pub const TITLEBAR: f32 = 28.0;
#[cfg(not(target_os = "macos"))]
pub const TITLEBAR: f32 = 0.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Picker,
    Home,
    Rotate,
    Dark,
    Shot,
    Record,
    MenuItem(usize),
    AskThis,
    AskNew,
    AskCancel,
}

pub const BUTTONS: [Hit; 5] = [Hit::Home, Hit::Rotate, Hit::Dark, Hit::Shot, Hit::Record];

pub fn tooltip_text(h: Hit) -> String {
    let (cmd, shift) = super::platform::SHORTCUT;
    match h {
        Hit::Picker => "Choose a simulator".into(),
        Hit::Home => format!("Home ({cmd}{shift}H, or swipe up from the bottom of the frame). App Switcher: {cmd}{shift}A, or swipe up and hold"),
        Hit::Rotate => "Rotate left (right-click to rotate right)".into(),
        Hit::Dark => "Toggle dark mode".into(),
        Hit::Shot => format!("Screenshot ({cmd}S)"),
        Hit::Record => "Record the screen (saved to Downloads)".into(),
        _ => String::new(),
    }
}

// Where the toolbar's controls are, for a window `w` wide.
pub fn toolbar(w: f32, s: f32) -> (RectF, [RectF; 5]) {
    let top = TITLEBAR * s;
    let (pad, bh, gap) = ((12.0 * s).floor(), (34.0 * s).floor(), (8.0 * s).floor());
    let y = top + ((TOOLBAR * s).round() - bh) / 2.0;
    let mut x = w - pad;
    let mut buttons = [RectF::default(); 5];
    for b in buttons.iter_mut().rev() {
        x -= bh;
        *b = RectF::new(x, y.floor(), bh, bh);
        x -= gap;
    }
    (RectF::new(pad, y.floor(), (x - pad).max(60.0), bh), buttons)
}

// The video area: between the toolbar and the footer.
pub fn video_area(w: f32, h: f32, s: f32) -> RectF {
    let top = ((TITLEBAR + TOOLBAR) * s).round();
    RectF { left: 0.0, top, right: w, bottom: (h - (FOOTER * s).round()).max(top + 1.0) }
}

// ---- icons -------------------------------------------------------------------

// Lucide codepoints (desktop/assets/lucide-subset.ttf holds just these).
const HOUSE: &str = "\u{E0F5}";
const ROTATE: &str = "\u{E5D0}"; // rotate-ccw-square
const SUN_MOON: &str = "\u{E2B2}";
const CAMERA: &str = "\u{E064}";
const PHONE: &str = "\u{E163}"; // smartphone
const CHEVRON_DOWN: &str = "\u{E06D}";
const CHECK: &str = "\u{E06C}";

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
    pub picker: (&'a str, &'a str),
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub recording: Option<String>,
    pub status: &'a str,
    pub dot: Rgb,
    pub mode: &'a str,
    pub fps: &'a str,
}

pub fn bars(sc: &mut Scene, f: &mut Fonts, t: &Theme, s: f32, w: f32, h: f32, b: &Bars) {
    let v = video_area(w, h, s);
    // The title strip (macOS) and the toolbar read as one bar.
    sc.rect(RectF { left: 0.0, top: 0.0, right: w, bottom: v.top }, rgba(t.bar, 1.0));
    sc.rect(RectF { left: 0.0, top: v.top - 1.0, right: w, bottom: v.top }, rgba(t.line, 1.0));
    sc.rect(RectF { left: 0.0, top: v.bottom, right: w, bottom: h }, rgba(t.bar, 1.0));
    sc.rect(RectF { left: 0.0, top: v.bottom, right: w, bottom: v.bottom + 1.0 }, rgba(t.line, 1.0));

    let (picker, buttons) = toolbar(w, s);
    let fill = |hit: Hit| if b.pressed == Some(hit) || b.hover == Some(hit) { t.fill_hover } else { t.fill };
    // The picker: a pill with the phone icon, the name, the iOS version and a chevron.
    sc.round(picker, picker.height() / 2.0, rgba(fill(Hit::Picker), 1.0));
    if b.pressed == Some(Hit::Picker) {
        sc.round(picker, picker.height() / 2.0, rgba(t.accent, 0.14));
    }
    let pad = 12.0 * s;
    let mid = (picker.top + picker.bottom) / 2.0;
    glyph(sc, PHONE, Font::Icon, picker.left + pad + 9.0 * s, mid, 18.0 * s, rgba(t.accent, 1.0));
    glyph(sc, CHEVRON_DOWN, Font::IconSmall, picker.right - pad - 6.0 * s, mid, 13.0 * s, rgba(t.muted, 1.0));
    let left = picker.left + pad + 26.0 * s;
    let right = picker.right - pad - 20.0 * s;
    let (name, runtime) = b.picker;
    let nw = f.measure(name, Font::Strong).min((right - left).max(0.0));
    sc.text(name, Font::Strong, RectF { left, top: picker.top, right: left + nw + 1.0, bottom: picker.bottom }, rgba(t.text, 1.0), Align::Left);
    let x = left + nw + 6.0 * s;
    sc.text(runtime, Font::Body, RectF { left: x, top: picker.top, right: right.max(x), bottom: picker.bottom }, rgba(t.muted, 1.0), Align::Left);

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
    sc.round(RectF::new(pad, mid - d / 2.0, d, d), d / 2.0, rgba(b.dot, 1.0));
    let mut right = w - pad;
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
    let left = pad + d + 8.0 * s;
    sc.text(b.status, Font::Small, RectF { left, top, right: right.max(left), bottom: h }, rgba(t.text, 0.8), Align::Left);
}

pub struct Picture<'a> {
    pub show_phone: bool,
    pub placeholder: Option<&'a str>,
    pub banner: Option<&'a str>,
    pub toast: Option<(&'a str, bool)>,
    pub touch: Option<(f32, f32)>,
    pub offline: bool,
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

// ---- popups ------------------------------------------------------------------

pub struct MenuItem {
    pub name: String,
    pub note: &'static str,
    pub runtime: String,
    pub current: bool,
}

pub const MENU_ROW: f32 = 30.0;

// Where the device menu's rows go: the card, the first row's rect, and how
// many rows fit.
pub fn menu_geometry(picker: RectF, rows: usize, w: f32, h: f32, s: f32) -> (RectF, RectF, usize) {
    let (pad, row) = (6.0 * s, (MENU_ROW * s).round());
    let width = picker.width().max(300.0 * s).min(w - 16.0 * s);
    let top = picker.bottom + 6.0 * s;
    let fit = (((h - top - 12.0 * s - 2.0 * pad) / row).floor() as usize).max(1);
    let shown = rows.max(1).min(fit);
    let card = RectF::new(picker.left.min(w - 8.0 * s - width), top, width, shown as f32 * row + 2.0 * pad);
    (card, RectF::new(card.left + pad, card.top + pad, width - 2.0 * pad, row), shown)
}

#[allow(clippy::too_many_arguments)]
pub fn menu(sc: &mut Scene, t: &Theme, s: f32, picker: RectF, items: &[MenuItem], scroll: usize, hover: Option<usize>, w: f32, h: f32) {
    sc.layer = 1;
    let (cardr, first, shown) = menu_geometry(picker, items.len(), w, h, s);
    card(sc, cardr, 10.0 * s, t, s);
    if items.is_empty() {
        sc.text("No simulators on the Mac", Font::Body, first.inflate(-12.0 * s, 0.0), rgba(t.muted, 1.0), Align::Left);
    }
    for (i, it) in items.iter().enumerate().skip(scroll).take(shown) {
        let r = first.offset(0.0, (i - scroll) as f32 * first.height());
        if hover == Some(i) {
            sc.round(r, 6.0 * s, rgba(t.accent, 1.0));
        }
        let (fg, muted) = if hover == Some(i) { ([1.0; 4], [1.0, 1.0, 1.0, 0.8]) } else { (rgba(t.text, 1.0), rgba(t.muted, 1.0)) };
        let mid = (r.top + r.bottom) / 2.0;
        if it.current {
            glyph(sc, CHECK, Font::IconSmall, r.left + 13.0 * s, mid, 13.0 * s, fg);
        }
        let left = r.left + 28.0 * s;
        let rw = 90.0 * s;
        sc.text(&it.runtime, Font::Small, RectF { left: r.right - 10.0 * s - rw, top: r.top, right: r.right - 10.0 * s, bottom: r.bottom }, muted, Align::Right);
        let label = format!("{}{}", it.name, it.note);
        sc.text(&label, if it.current { Font::Strong } else { Font::Body }, RectF { left, top: r.top, right: r.right - 16.0 * s - rw, bottom: r.bottom }, fg, Align::Left);
    }
    sc.layer = 0;
}

// The question asked when a device is chosen for a window that already shows one.
pub struct Ask<'a> {
    pub new: &'a str,
    pub current: &'a str,
    pub hover: Option<Hit>,
}

pub fn ask_geometry(f: &mut Fonts, a: &Ask, w: f32, h: f32, s: f32) -> (RectF, [RectF; 3], f32) {
    let width = (420.0 * s).min(w - 32.0 * s);
    let pad = 20.0 * s;
    let (_, body_h) = f.wrapped(&ask_body(a), Font::Body, width - 2.0 * pad);
    let title = 22.0 * s;
    let btn = 52.0 * s;
    let cancel = 30.0 * s;
    let height = pad + title + 6.0 * s + body_h + 16.0 * s + 2.0 * btn + 8.0 * s + 16.0 * s + cancel + pad;
    let card = RectF::new(((w - width) / 2.0).round(), ((h - height) / 2.0).max(8.0 * s).round(), width, height);
    let y = card.top + pad + title + 6.0 * s + body_h + 16.0 * s;
    let this = RectF::new(card.left + pad, y, width - 2.0 * pad, btn);
    let new = this.offset(0.0, btn + 8.0 * s);
    let cw = 90.0 * s;
    let cancel_r = RectF::new(card.right - pad - cw, new.bottom + 16.0 * s, cw, cancel);
    (card, [this, new, cancel_r], body_h)
}

fn ask_body(a: &Ask) -> String {
    format!("This window shows {}. Each window shows one simulator.", a.current)
}

pub fn ask(sc: &mut Scene, f: &mut Fonts, t: &Theme, s: f32, a: &Ask, w: f32, h: f32) {
    sc.layer = 1;
    sc.rect(RectF::new(0.0, 0.0, w, h), [0.0, 0.0, 0.0, if t.dark { 0.45 } else { 0.25 }]);
    let (cardr, [this, new, cancel], body_h) = ask_geometry(f, a, w, h, s);
    let pad = 20.0 * s;
    card(sc, cardr, 14.0 * s, t, s);
    sc.text(&format!("Open {}?", a.new), Font::Title, RectF::new(cardr.left + pad, cardr.top + pad, cardr.width() - 2.0 * pad, 22.0 * s), rgba(t.text, 1.0), Align::Left);
    sc.para(&ask_body(a), Font::Body, RectF::new(cardr.left + pad, cardr.top + pad + 28.0 * s, cardr.width() - 2.0 * pad, body_h + 4.0), rgba(t.muted, 1.0), Align::Left);
    let choices = [
        (Hit::AskThis, this, "Open in this window".to_string(), format!("Shuts down {} on the Mac", a.current)),
        (Hit::AskNew, new, "Open in a new window".to_string(), format!("{} stays open here", a.current)),
    ];
    for (hit, r, line1, line2) in choices {
        let hot = a.hover == Some(hit);
        sc.round(r, 10.0 * s, rgba(if hot { t.fill_hover } else { t.fill }, 1.0));
        if hit == Hit::AskNew {
            // The default (Return).
            sc.stroke(r, 10.0 * s, 1.5 * s, rgba(t.accent, 0.9));
        }
        let x = r.left + 14.0 * s;
        sc.text(&line1, Font::Strong, RectF::new(x, r.top + 7.0 * s, r.width() - 28.0 * s, 20.0 * s), rgba(t.accent, 1.0), Align::Left);
        sc.text(&line2, Font::Small, RectF::new(x, r.top + 26.0 * s, r.width() - 28.0 * s, 18.0 * s), rgba(t.muted, 1.0), Align::Left);
    }
    let hot = a.hover == Some(Hit::AskCancel);
    sc.round(cancel, cancel.height() / 2.0, rgba(if hot { t.fill_hover } else { t.fill }, 1.0));
    sc.text("Cancel", Font::Body, cancel, rgba(t.text, 1.0), Align::Center);
    sc.layer = 0;
}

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
