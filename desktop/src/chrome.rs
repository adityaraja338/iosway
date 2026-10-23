// Draws the window's own chrome (toolbar, its buttons, the footer) with
// Direct2D onto the GDI device contexts Windows hands us, so shapes are
// anti-aliased and text goes through DirectWrite like the rest of the app.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{BOOL, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;

use crate::layout::{RectF, Rgb};

// The UI font and the icon font: Windows 11's, or Windows 10's where they're missing.
pub unsafe fn families(dwrite: &IDWriteFactory) -> (PCWSTR, PCWSTR) {
    let mut fonts = None;
    let has = |fonts: &Option<IDWriteFontCollection>, name: PCWSTR| {
        let (mut index, mut exists) = (0u32, BOOL(0));
        fonts.as_ref().is_some_and(|f| f.FindFamilyName(name, &mut index, &mut exists).is_ok() && exists.as_bool())
    };
    let _ = dwrite.GetSystemFontCollection(&mut fonts, false);
    let text = if has(&fonts, w!("Segoe UI Variable Text")) { w!("Segoe UI Variable Text") } else { w!("Segoe UI") };
    let icons = if has(&fonts, w!("Segoe Fluent Icons")) { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
    (text, icons)
}

pub fn color(c: Rgb, a: f32) -> D2D1_COLOR_F {
    let [r, g, b] = c.f();
    D2D1_COLOR_F { r, g, b, a }
}

pub fn rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

pub fn rounded(r: RectF, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect(r), radiusX: radius, radiusY: radius }
}

#[derive(Clone, Copy)]
pub enum Font {
    Body,
    Strong,
    Small,
    Badge,
    Icon,
    IconSmall,
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
    Right,
}

struct Fonts {
    scale: f32,
    body: IDWriteTextFormat,
    strong: IDWriteTextFormat,
    small: IDWriteTextFormat,
    badge: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    icon_small: IDWriteTextFormat,
}

pub struct Chrome {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    families: (PCWSTR, PCWSTR),
    target: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    fonts: Option<Fonts>,
}

impl Chrome {
    pub unsafe fn new() -> Result<Chrome> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let families = families(&dwrite);
        Ok(Chrome { factory, dwrite, families, target: None, fonts: None })
    }

    unsafe fn ensure_fonts(&mut self, scale: f32) -> Result<()> {
        if self.fonts.as_ref().map(|f| f.scale) == Some(scale) {
            return Ok(());
        }
        let make = |family: PCWSTR, px: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
            let f = self.dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, px * scale, w!("en-us"))?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            // Long names end in "…" rather than being cut off.
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            f.SetTrimming(&trimming, &sign)?;
            Ok(f)
        };
        let (text, icons) = self.families;
        self.fonts = Some(Fonts {
            scale,
            body: make(text, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            strong: make(text, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            small: make(text, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            badge: make(text, 10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            icon: make(icons, 16.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            icon_small: make(icons, 10.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        });
        Ok(())
    }

    // How wide `s` is drawn at `scale`, outside of painting (for layout).
    pub unsafe fn measure(&mut self, s: &str, font: Font, scale: f32) -> f32 {
        if s.is_empty() || self.ensure_fonts(scale).is_err() {
            return 0.0;
        }
        let f = self.fonts.as_ref().unwrap();
        let format = match font {
            Font::Body => &f.body,
            Font::Strong => &f.strong,
            Font::Small => &f.small,
            Font::Badge => &f.badge,
            Font::Icon => &f.icon,
            Font::IconSmall => &f.icon_small,
        };
        let text: Vec<u16> = s.encode_utf16().collect();
        let Ok(layout) = self.dwrite.CreateTextLayout(&text, format, 10_000.0, 1_000.0) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        let _ = layout.GetMetrics(&mut m);
        m.widthIncludingTrailingWhitespace.ceil()
    }

    // Draws into `rc` of `hdc`; inside `f`, (0, 0) is the top-left of `rc`.
    pub unsafe fn paint(&mut self, hdc: HDC, rc: &RECT, scale: f32, f: impl FnOnce(&Canvas)) {
        if self.ensure_fonts(scale).is_err() {
            return;
        }
        if self.target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let Ok(rt) = self.factory.CreateDCRenderTarget(&props) else { return };
            let Ok(brush) = rt.CreateSolidColorBrush(&color(Rgb(0, 0, 0), 1.0), None) else { return };
            self.target = Some((rt, brush));
        }
        let (rt, brush) = self.target.clone().unwrap();
        if rt.BindDC(hdc, rc).is_err() {
            return;
        }
        rt.BeginDraw();
        f(&Canvas { rt: &rt, brush: &brush, dwrite: &self.dwrite, fonts: self.fonts.as_ref().unwrap() });
        if rt.EndDraw(None, None).is_err() {
            // The device was lost (driver update, remote session): start over next time.
            self.target = None;
        }
    }
}

pub struct Canvas<'a> {
    rt: &'a ID2D1DCRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    dwrite: &'a IDWriteFactory,
    fonts: &'a Fonts,
}

impl Canvas<'_> {
    fn format(&self, font: Font) -> &IDWriteTextFormat {
        let f = self.fonts;
        match font {
            Font::Body => &f.body,
            Font::Strong => &f.strong,
            Font::Small => &f.small,
            Font::Badge => &f.badge,
            Font::Icon => &f.icon,
            Font::IconSmall => &f.icon_small,
        }
    }

    pub fn rect(&self, r: RectF, c: Rgb, a: f32) {
        unsafe {
            self.brush.SetColor(&color(c, a));
            self.rt.FillRectangle(&rect(r), self.brush);
        }
    }

    pub fn round(&self, r: RectF, radius: f32, c: Rgb, a: f32) {
        unsafe {
            self.brush.SetColor(&color(c, a));
            self.rt.FillRoundedRectangle(&rounded(r, radius), self.brush);
        }
    }

    // The outline of a rounded rectangle, `w` wide, inside `r`.
    pub fn ring(&self, r: RectF, radius: f32, w: f32, c: Rgb, a: f32) {
        let h = w / 2.0;
        let r = RectF::new(r.left + h, r.top + h, r.width() - w, r.height() - w);
        unsafe {
            self.brush.SetColor(&color(c, a));
            self.rt.DrawRoundedRectangle(&rounded(r, (radius - h).max(0.0)), self.brush, w, None);
        }
    }

    // One line, centred vertically in `r`, trimmed with "…" if it doesn't fit.
    pub fn text(&self, s: &str, font: Font, r: RectF, c: Rgb, a: f32, align: Align) {
        if s.is_empty() || r.width() <= 0.0 {
            return;
        }
        let text: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&text, self.format(font), r.width(), r.height()) else { return };
            let _ = layout.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            self.brush.SetColor(&color(c, a));
            self.rt.DrawTextLayout(D2D_POINT_2F { x: r.left, y: r.top }, &layout, self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
    }

    pub fn measure(&self, s: &str, font: Font) -> f32 {
        let text: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&text, self.format(font), 10_000.0, 1_000.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            m.widthIncludingTrailingWhitespace.ceil()
        }
    }
}
