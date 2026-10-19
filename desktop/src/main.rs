// devbridge-view: a native Windows window for the Mac's iOS Simulator.
// One copy runs at a time; starting it again hands the arguments (device,
// quality) to the running window and brings it to the front.

#![windows_subsystem = "windows"]

mod app;
mod config;
mod keys;
mod layout;
mod net;
mod ui;
mod video;

use serde_json::json;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, MessageBoxW, SendMessageW, MB_ICONERROR, MB_OK, WM_COPYDATA,
};

pub const MAIN_CLASS: PCWSTR = w!("DevbridgeView");
pub const COPYDATA_ARGS: usize = 0x4442_5631; // "DBV1"

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub device: Option<String>,
    pub quality: Option<String>,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--device" | "-d" => args.device = it.next(),
            "--quality" | "-q" => args.quality = it.next(),
            _ => {}
        }
    }
    args
}

pub fn error_box(msg: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(msg), w!("devbridge"), MB_OK | MB_ICONERROR);
    }
}

// Hands the arguments to the window that's already open, waiting for it if
// the first copy is still starting up.
fn forward_to_running(args: &Args) -> bool {
    let payload = json!({ "device": args.device, "quality": args.quality }).to_string();
    for _ in 0..66 {
        unsafe {
            if let Ok(hwnd) = FindWindowW(MAIN_CLASS, None) {
                if !hwnd.0.is_null() {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    // We were just started by the user, so we may pass on the right to come to the front.
                    let _ = AllowSetForegroundWindow(pid);
                    let cds = COPYDATASTRUCT { dwData: COPYDATA_ARGS, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
                    SendMessageW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const _ as isize));
                    return true;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    false
}

fn main() {
    let args = parse_args();
    // Held for the life of the process; the name is per Windows session. Windows
    // removes it when the holder exits, even if it crashes, so "already exists"
    // always means a live copy: never open a second window.
    let _mutex = unsafe { CreateMutexW(None, true, w!("Local\\devbridge-view")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        forward_to_running(&args);
        return;
    }
    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => return error_box(&e),
    };
    if let Err(e) = app::run(cfg, args) {
        error_box(&format!("devbridge couldn't open its window: {}", e.message()));
    }
}
