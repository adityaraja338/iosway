// Where the phone frame sits in the video area. Shared by the renderer (to draw
// it) and the window (to map clicks to touches and hit the side buttons).

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub fn new(left: f32, top: f32, width: f32, height: f32) -> Self {
        RectF { left, top, right: left + width, bottom: top + height }
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn inflate(&self, dx: f32, dy: f32) -> Self {
        RectF { left: self.left - dx, top: self.top - dy, right: self.right + dx, bottom: self.bottom + dy }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    pub screen: RectF,
    pub screen_radius: f32,
    pub outer: RectF,
    pub outer_radius: f32,
    pub side: RectF,
    pub vol_up: RectF,
    pub vol_down: RectF,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwButton {
    Side,
    VolumeUp,
    VolumeDown,
}

impl Layout {
    // Space around the screen in the video area: margin, bezel and (sideways)
    // room for the hardware buttons. The window sizes itself from this.
    pub fn chrome(is_pad: bool, scale: f32) -> (f32, f32) {
        let bez = if is_pad { 18.0 } else { 12.0 } * scale;
        let margin = 14.0 * scale;
        let gutter = 8.0 * scale;
        (2.0 * (margin + bez + gutter), 2.0 * (margin + bez))
    }

    // `scale` is the window's DPI scale (1.0 at 96 DPI).
    pub fn compute(width: f32, height: f32, frame: (u32, u32), is_pad: bool, scale: f32) -> Layout {
        let (fw, fh) = if frame.0 > 0 && frame.1 > 0 { (frame.0 as f32, frame.1 as f32) } else { (1206.0, 2622.0) };
        let bez = if is_pad { 18.0 } else { 12.0 } * scale;
        let (cx, cy) = Layout::chrome(is_pad, scale);
        let avail_w = (width - cx).max(40.0);
        let avail_h = (height - cy).max(40.0);
        let fit = (avail_w / fw).min(avail_h / fh);
        let (w, h) = ((fw * fit).floor().max(40.0), (fh * fit).floor().max(40.0));
        let screen = RectF::new(((width - w) / 2.0).round(), ((height - h) / 2.0).round(), w, h);
        let screen_radius = (w.min(h) * if is_pad { 0.04 } else { 0.13 }).round();
        let outer = screen.inflate(bez, bez);
        let oh = outer.height();
        let btn = 4.0 * scale;
        let gap = 2.0 * scale;
        Layout {
            screen,
            screen_radius,
            outer,
            outer_radius: screen_radius + bez,
            side: RectF::new(outer.right + gap, outer.top + oh * 0.24, btn, oh * 0.11),
            vol_up: RectF::new(outer.left - gap - btn, outer.top + oh * 0.22, btn, oh * 0.07),
            vol_down: RectF::new(outer.left - gap - btn, outer.top + oh * 0.31, btn, oh * 0.07),
        }
    }

    // Side buttons are thin; accept clicks a little around them.
    pub fn button_at(&self, x: f32, y: f32, scale: f32) -> Option<HwButton> {
        let pad = 6.0 * scale;
        if self.side.inflate(pad, 0.0).contains(x, y) {
            Some(HwButton::Side)
        } else if self.vol_up.inflate(pad, 0.0).contains(x, y) {
            Some(HwButton::VolumeUp)
        } else if self.vol_down.inflate(pad, 0.0).contains(x, y) {
            Some(HwButton::VolumeDown)
        } else {
            None
        }
    }

    // Window pixels to screen coordinates, kept just inside the screen. A touch
    // at exactly 1.0 is one point past the last row, which iOS ignores, so a
    // swipe up from the bottom edge (home, app switcher) would never start.
    pub fn normalize(&self, x: f32, y: f32) -> (f32, f32) {
        const INSIDE: f32 = 0.999;
        let nx = ((x - self.screen.left) / self.screen.width()).clamp(0.0, INSIDE);
        let ny = ((y - self.screen.top) / self.screen.height()).clamp(0.0, INSIDE);
        (nx, ny)
    }

    // Presses on the bezel count as touches at the nearest screen edge; presses
    // on the background around the phone don't.
    pub fn accepts_touch(&self, x: f32, y: f32, scale: f32) -> bool {
        self.outer.inflate(8.0 * scale, 8.0 * scale).contains(x, y)
    }

    // The frame below the screen, where a swipe up means Home or App Switcher.
    pub fn in_bottom_bezel(&self, x: f32, y: f32, scale: f32) -> bool {
        let pad = 8.0 * scale;
        y >= self.screen.bottom && y < self.outer.bottom + pad && x >= self.outer.left - pad && x < self.outer.right + pad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_touches_stay_on_screen() {
        let l = Layout::compute(560.0, 1060.0, (1206, 2622), false, 1.25);
        // Pressing on the bottom bezel lands on the screen's last row, not past it.
        let (_, y) = l.normalize(l.screen.left + 50.0, l.outer.bottom - 2.0);
        assert!(y < 1.0 && y * 874.0 < 874.0 && y * 874.0 > 872.0);
        assert!(l.accepts_touch(l.screen.left + 50.0, l.outer.bottom - 2.0, 1.25));
        // The top-left corner is still exactly 0.
        assert_eq!(l.normalize(l.outer.left, l.outer.top), (0.0, 0.0));
        // The background well outside the phone doesn't touch.
        assert!(!l.accepts_touch(2.0, 2.0, 1.25));
        // The bottom bezel is the Home / App Switcher zone; the screen isn't.
        let cx = (l.screen.left + l.screen.right) / 2.0;
        assert!(l.in_bottom_bezel(cx, l.outer.bottom - 2.0, 1.25));
        assert!(!l.in_bottom_bezel(cx, l.screen.bottom - 2.0, 1.25));
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    #[cfg(windows)]
    pub fn colorref(self) -> u32 {
        self.0 as u32 | (self.1 as u32) << 8 | (self.2 as u32) << 16
    }
    pub fn f(self) -> [f32; 3] {
        [self.0 as f32 / 255.0, self.1 as f32 / 255.0, self.2 as f32 / 255.0]
    }
}

// iOS system colors (systemBlue, systemGroupedBackground, separator, ...), so
// the window around the simulator looks like it belongs to the phone.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    // Behind the phone.
    pub bg: Rgb,
    // Toolbar, footer and title bar.
    pub bar: Rgb,
    // Floating surfaces: toasts.
    pub card: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    // Hairline separators.
    pub line: Rgb,
    // Button and device picker backgrounds, and their hover state.
    pub fill: Rgb,
    pub fill_hover: Rgb,
    pub bezel: Rgb,
    // The metal band around the bezel, and the side buttons.
    pub rim: Rgb,
    pub accent: Rgb,
    pub danger: Rgb,
    pub warn: Rgb,
    pub ok: Rgb,
}

impl Theme {
    pub fn new(dark: bool) -> Theme {
        if dark {
            Theme {
                dark,
                bg: Rgb(0x0e, 0x0e, 0x10),
                bar: Rgb(0x1c, 0x1c, 0x1e),
                card: Rgb(0x2c, 0x2c, 0x2e),
                text: Rgb(0xf5, 0xf5, 0xf7),
                muted: Rgb(0x8e, 0x8e, 0x93),
                line: Rgb(0x38, 0x38, 0x3a),
                fill: Rgb(0x2c, 0x2c, 0x2e),
                fill_hover: Rgb(0x3a, 0x3a, 0x3c),
                bezel: Rgb(0x05, 0x05, 0x06),
                rim: Rgb(0x4a, 0x4a, 0x4e),
                accent: Rgb(0x0a, 0x84, 0xff),
                danger: Rgb(0xff, 0x45, 0x3a),
                warn: Rgb(0xff, 0x9f, 0x0a),
                ok: Rgb(0x30, 0xd1, 0x58),
            }
        } else {
            Theme {
                dark,
                bg: Rgb(0xf2, 0xf2, 0xf7),
                bar: Rgb(0xf9, 0xf9, 0xfb),
                card: Rgb(0xff, 0xff, 0xff),
                text: Rgb(0x1c, 0x1c, 0x1e),
                muted: Rgb(0x8a, 0x8a, 0x8e),
                line: Rgb(0xd8, 0xd8, 0xdc),
                fill: Rgb(0xec, 0xec, 0xf0),
                fill_hover: Rgb(0xe1, 0xe1, 0xe6),
                bezel: Rgb(0x0b, 0x0b, 0x0c),
                rim: Rgb(0xb4, 0xb6, 0xbc),
                accent: Rgb(0x00, 0x7a, 0xff),
                danger: Rgb(0xff, 0x3b, 0x30),
                warn: Rgb(0xff, 0x95, 0x00),
                ok: Rgb(0x34, 0xc7, 0x59),
            }
        }
    }
}
