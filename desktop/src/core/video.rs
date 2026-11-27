// What the window thread and the video thread tell each other, and what the
// window wants drawn over the picture. Shared by every renderer.

use std::sync::atomic::AtomicU32;
use std::time::Instant;

use super::layout::Theme;

pub enum VideoCmd {
    // A new connection: forget the picture and decoder state; ignore older frames.
    Reset { gen: u64 },
    // [1 = keyframe | 0 = delta] followed by one H.264 Annex B access unit.
    Frame { gen: u64, data: Vec<u8> },
    Jpeg { gen: u64, data: Vec<u8> },
    Resize(u32, u32),
    Redraw,
    Quit,
}

#[derive(Debug)]
pub enum VideoEvent {
    FrameSize { gen: u64, width: u32, height: u32 },
    FirstFrame { gen: u64 },
    DecodeFailed { gen: u64, msg: String },
    InitFailed(String),
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub err: bool,
    pub until: Instant,
}

// What the window wants drawn around (and over) the picture.
#[derive(Clone, Debug)]
pub struct Overlay {
    pub theme: Theme,
    pub scale: f32,
    pub is_pad: bool,
    pub show_phone: bool,
    pub placeholder: Option<String>,
    pub banner: Option<String>,
    pub toast: Option<Toast>,
    pub touch: Option<(f32, f32)>,
    pub offline: bool,
}

#[derive(Default)]
pub struct Stats {
    pub presented: AtomicU32,
    pub decode_us: AtomicU32,
}
