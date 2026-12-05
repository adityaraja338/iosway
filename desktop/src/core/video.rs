// What the window thread and the video thread tell each other.

use std::sync::atomic::{AtomicU32, AtomicU64};
use std::time::Instant;

pub enum VideoCmd {
    // A new connection: forget the picture and decoder state; ignore older frames.
    Reset { gen: u64 },
    // [1 = keyframe | 0 = delta] followed by one H.264 Annex B access unit.
    Frame { gen: u64, data: Vec<u8> },
    Jpeg { gen: u64, data: Vec<u8> },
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

#[derive(Default)]
pub struct Stats {
    pub presented: AtomicU32,
    // The newest frame some window drew, so a frame drawn by two windows counts once.
    pub shown_seq: AtomicU64,
    pub decode_us: AtomicU32,
}
