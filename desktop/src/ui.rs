use std::sync::mpsc::Sender;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::net::{Device, LiveEvent, MacState};
use crate::video::VideoEvent;

// Posted to the host window whenever a UiEvent is queued.
pub const WM_APP_EVENT: u32 = WM_APP + 1;
// Posted to the host window to run work that must happen outside message
// handling, such as showing a modal popup.
pub const WM_APP_DEFERRED: u32 = WM_APP + 2;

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
    // The simulator's pasteboard, read for a window, to go on the Windows clipboard.
    // `copied`: read because the user just copied in the window.
    Pasteboard { win: u32, text: String, copied: bool },
}

// Sends events to the window thread from network tasks and video threads.
#[derive(Clone)]
pub struct UiSink {
    tx: Sender<UiEvent>,
    hwnd: isize,
}

impl UiSink {
    pub fn new(tx: Sender<UiEvent>, hwnd: HWND) -> Self {
        UiSink { tx, hwnd: hwnd.0 as isize }
    }

    pub fn send(&self, ev: UiEvent) {
        if self.tx.send(ev).is_ok() {
            unsafe {
                let _ = PostMessageW(HWND(self.hwnd as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn toast(&self, win: Option<u32>, text: impl Into<String>, err: bool) {
        self.send(UiEvent::Toast { win, text: text.into(), err });
    }
}
