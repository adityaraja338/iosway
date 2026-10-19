use std::sync::mpsc::Sender;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::net::{Device, LiveEvent, MacState};
use crate::video::VideoEvent;

// Posted to the main window whenever a UiEvent is queued.
pub const WM_APP_EVENT: u32 = WM_APP + 1;

#[derive(Debug)]
pub enum UiEvent {
    Mac(MacState),
    Devices(Result<Vec<Device>, String>),
    Live { gen: u64, ev: LiveEvent },
    FallbackError { gen: u64, msg: String },
    Toast(String, bool),
    Video(VideoEvent),
}

// Sends events to the window thread from network tasks and the video thread.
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
}
