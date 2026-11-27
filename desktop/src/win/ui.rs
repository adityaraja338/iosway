use std::sync::mpsc::Sender;
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::core::ui::{UiEvent, UiSink};

// Posted to the host window whenever a UiEvent is queued.
pub const WM_APP_EVENT: u32 = WM_APP + 1;
// Posted to the host window to run work that must happen outside message
// handling, such as showing a modal popup.
pub const WM_APP_DEFERRED: u32 = WM_APP + 2;

// A sink that wakes the host window with WM_APP_EVENT.
pub fn sink(tx: Sender<UiEvent>, hwnd: HWND) -> UiSink {
    let raw = hwnd.0 as isize;
    UiSink::new(
        tx,
        Arc::new(move || unsafe {
            let _ = PostMessageW(HWND(raw as *mut _), WM_APP_EVENT, WPARAM(0), LPARAM(0));
        }),
    )
}
