use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::net::{Device, LiveEvent, MacState};
use super::video::VideoEvent;

#[derive(Debug)]
pub enum UiEvent {
    Mac(MacState),
    Devices(Result<Vec<Device>, String>),
    // Live and fallback streams are told apart by their generation, unique per process.
    Live { gen: u64, ev: LiveEvent },
    FallbackError { gen: u64, msg: String },
    // `win` is the window it's about; None means whichever window was used last.
    Toast { win: Option<u32>, text: String, err: bool },
    Video { win: u32, ev: VideoEvent },
    // A window's screen recording didn't start, or ended on the Mac's side.
    RecordingEnded { win: u32 },
    // The simulator's pasteboard, read for a window, to go on this computer's clipboard.
    // `copied`: read because the user just copied in the window.
    Pasteboard { win: u32, text: String, copied: bool },
    // A later launch (`devbridge view`) handed its request to this process
    // (the Win32 window gets it as WM_COPYDATA instead).
    #[cfg_attr(windows, allow(dead_code))]
    Request(super::Request),
}

// Sends events to the window thread from network tasks and video threads.
// `wake` nudges the window thread's event loop (a posted message on Windows,
// an event-loop proxy with winit).
#[derive(Clone)]
pub struct UiSink {
    tx: Sender<UiEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl UiSink {
    pub fn new(tx: Sender<UiEvent>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        UiSink { tx, wake }
    }

    pub fn send(&self, ev: UiEvent) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }

    pub fn toast(&self, win: Option<u32>, text: impl Into<String>, err: bool) {
        self.send(UiEvent::Toast { win, text: text.into(), err });
    }
}
