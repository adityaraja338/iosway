// devbridge-view: native Windows windows for the Mac's iOS Simulators, one
// device per window. One process runs at a time and holds the connection to
// the Mac; starting it again hands the request (device, quality, what to do)
// to the running process.

#![windows_subsystem = "windows"]

mod app;
mod chrome;
mod config;
mod keys;
mod layout;
mod net;
mod ui;
mod video;
mod viewer;

use serde_json::json;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, MessageBoxW, SendMessageW, HWND_MESSAGE, MB_ICONERROR, MB_OK, WM_COPYDATA,
};

pub const MAIN_CLASS: PCWSTR = w!("DevbridgeView");
// A hidden message-only window that receives requests and background events.
pub const HOST_CLASS: PCWSTR = w!("DevbridgeViewHost");
pub const COPYDATA_ARGS: usize = 0x4442_5631; // "DBV1"

// What a launch asks for. `action` decides what happens when the device isn't
// open yet but other windows are: "new" (new window), "replace" (switch the
// most recently used window), or none (ask in a popup).
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub device: Option<String>,
    pub quality: Option<String>,
    pub action: Option<String>,
}

fn parse_args() -> Request {
    let mut req = Request::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--device" | "-d" => req.device = it.next(),
            "--quality" | "-q" => req.quality = it.next(),
            "--action" => req.action = it.next(),
            _ => {}
        }
    }
    req
}

pub fn error_box(msg: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(msg), w!("devbridge"), MB_OK | MB_ICONERROR);
    }
}

// Hands the request to the copy that's already running, waiting for it if
// it's still starting up.
fn forward_to_running(req: &Request) {
    let payload = json!({ "device": req.device, "quality": req.quality, "action": req.action }).to_string();
    for _ in 0..66 {
        unsafe {
            if let Ok(host) = FindWindowExW(HWND_MESSAGE, HWND::default(), HOST_CLASS, None) {
                if !host.0.is_null() {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(host, Some(&mut pid));
                    // We were just started by the user, so we may pass on the right to come to the front.
                    let _ = AllowSetForegroundWindow(pid);
                    let cds = COPYDATASTRUCT { dwData: COPYDATA_ARGS, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
                    SendMessageW(host, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const _ as isize));
                    return;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

fn main() {
    let req = parse_args();
    // Held for the life of the process; the name is per Windows session. Windows
    // removes it when the holder exits, even if it crashes, so "already exists"
    // always means a live copy: never start a second one.
    let _mutex = unsafe { CreateMutexW(None, true, w!("Local\\devbridge-view")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return forward_to_running(&req);
    }
    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => return error_box(&e),
    };
    if let Err(e) = app::run(cfg, req) {
        error_box(&format!("devbridge couldn't open its window: {}", e.message()));
    }
}
