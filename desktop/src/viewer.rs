// One simulator window: toolbar (device picker and buttons), the video area,
// the footer, input handling, and this window's live or fallback stream.
// Shared things (the Mac connection, the device list) live in app::Shared.

use std::ffi::c_void;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows::core::{w, Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SHGetKnownFolderPath, SetWindowSubclass, FOLDERID_Downloads, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{Mac, Out, Shared};
use crate::chrome::{Align, Chrome, Font};
use crate::keys;
use crate::layout::sizing;
use crate::layout::{HwButton, Layout, RectF, Rgb, Theme};
use crate::net::{self, Device, LiveEvent, LiveHandle, TaskHandle};
use crate::ui::UiEvent;
use crate::video::{self, Overlay, Stats, Toast, VideoCmd, VideoEvent};
use crate::MAIN_CLASS;

pub const VIDEO_CLASS: PCWSTR = w!("DevbridgeVideo");
const ID_DEVICE: i32 = 100;
const ID_HOME: i32 = 101;
const ID_DARK: i32 = 102;
const ID_SHOT: i32 = 103;
const ID_RECORD: i32 = 104;
const T_STATS: usize = 1;
const T_MOVE: usize = 2;
const T_WHEEL: usize = 3;
const T_LIVE_RETRY: usize = 4;
const T_TYPED: usize = 5;
const T_HOME_AGAIN: usize = 6;
const T_PASTEBOARD: usize = 7;
const CF_UNICODETEXT: u32 = 13;
// Drag moves go out at most this often (a mouse can report at 1000 Hz).
const MOVE_INTERVAL: Duration = Duration::from_millis(8);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    None,
    Live,
    Fallback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dot {
    Idle,
    Live,
    Err,
}

struct Press {
    nx: f32,
    ny: f32,
    x: f32,
    y: f32,
    at: Instant,
    // Started on the bottom bezel: a swipe up there becomes Home or App Switcher,
    // because idb can't send the "edge swipe" touches iOS's system gestures need.
    edge: bool,
    last_x: f32,
    last_y: f32,
    last_motion: Instant,
}

#[derive(Default)]
struct Wheel {
    dx: f32,
    dy: f32,
    at: Option<(f32, f32)>,
}

// A device as the picker lists it.
struct PickerItem {
    udid: String,
    name: String,
    runtime: String,
    booted: bool,
    // Shown in another window.
    taken: bool,
}

pub struct Viewer {
    pub id: u32,
    pub hwnd: HWND,
    video: HWND,
    // The device picker: a button that opens a menu of devices.
    picker: HWND,
    buttons: [HWND; 4],
    video_tx: Sender<VideoCmd>,
    overlay: Arc<Mutex<Overlay>>,
    stats: Arc<Stats>,
    scale: f32,
    theme: Theme,
    chrome: Chrome,
    // How wide the picker must be to show the device's name and iOS version in
    // full. When the toolbar can't fit that beside the buttons, the picker gets
    // a row of its own with the buttons below it.
    picker_need: f32,
    // The one device this window shows.
    pub udid: Option<String>,
    // What it was opened for, until the device list arrives and it's resolved.
    want: Option<String>,
    // In the order the device picker lists them.
    devices: Vec<PickerItem>,
    restart_on_refresh: bool,
    quality: String,
    mode: Mode,
    pub gen: u64,
    live: Option<LiveHandle>,
    live_opened: bool,
    live_fatal: Option<String>,
    fallback: Option<TaskHandle>,
    points: Option<(f64, f64)>,
    frame: (u32, u32),
    landscape: Option<bool>,
    // The screen shape the window was last sized for (width / height), and
    // whether that was with the iPad bezel.
    fitted: Option<(f32, bool)>,
    has_picture: bool,
    press: Option<Press>,
    pending_move: Option<(f32, f32)>,
    last_move: Instant,
    wheel: Wheel,
    typed: String,
    side_down: Option<Instant>,
    sim_dark: bool,
    // When the screen recording started, while one runs on the Mac.
    recording: Option<Instant>,
    // The simulator's pasteboard as last seen, so only new copies reach Windows.
    pasteboard_seen: Option<String>,
    status: String,
    dot: Dot,
    mode_label: String,
    fps_label: String,
    video_size: (i32, i32),
    // When this window was last in front (for "the most recently used window").
    pub last_active: std::cell::Cell<std::time::SystemTime>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn xy(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xffff) as u16 as i16 as f32, ((lp.0 >> 16) & 0xffff) as u16 as i16 as f32)
}

// Toolbar buttons: notes when the mouse is over one (in GWLP_USERDATA) so it
// can draw its hover state, and skips the gray background erase.
unsafe extern "system" fn hover_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
            let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut tme);
            let _ = InvalidateRect(hwnd, None, false);
        }
        WM_MOUSELEAVE => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = InvalidateRect(hwnd, None, false);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

pub fn system_dark() -> bool {
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    r.is_ok() && value == 0
}

fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} at {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

fn downloads_dir() -> std::path::PathBuf {
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            if !s.is_empty() {
                return s.into();
            }
        }
    }
    std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join("Downloads")).unwrap_or_else(|| ".".into())
}

fn clipboard_text(hwnd: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(hwnd).ok()?;
        let text = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let s = PCWSTR(p).to_string().ok();
            let _ = GlobalUnlock(g);
            s
        })();
        let _ = CloseClipboard();
        text
    }
}

impl Viewer {
    // Opens a window. `near` is a window to place it beside, so a new one doesn't
    // land exactly on top of the last.
    pub unsafe fn create(sh: &Shared, id: u32, want: Option<String>, quality: String, near: Option<HWND>) -> Result<Viewer> {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            MAIN_CLASS,
            w!("devbridge"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            460,
            960,
            None,
            None,
            sh.hinst,
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        // 460 x 960 at 100%, kept inside the screen's work area.
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let height = ((960.0 * scale) as i32).min(((work.bottom - work.top) as f32 * 0.95) as i32);
        let width = (460.0 * scale) as i32;
        let (mut x, mut y) = (work.left + ((work.right - work.left) - width) / 2, work.top + ((work.bottom - work.top) - height) / 2);
        if let Some(other) = near {
            let mut r = RECT::default();
            if GetWindowRect(other, &mut r).is_ok() {
                // Beside the other window if it fits, otherwise cascaded from it.
                let step = (32.0 * scale) as i32;
                if r.right + width <= work.right {
                    (x, y) = (r.right, r.top);
                } else {
                    (x, y) = ((r.left + step).min(work.right - width), (r.top + step).min(work.bottom - height));
                }
            }
        }
        let _ = SetWindowPos(hwnd, None, x, y, width, height, SWP_NOZORDER);

        let child = |class: PCWSTR, style: WINDOW_STYLE, cid: i32| {
            CreateWindowExW(WINDOW_EX_STYLE(0), class, None, WS_CHILD | WS_VISIBLE | style, 0, 0, 10, 10, hwnd, HMENU(cid as isize as *mut c_void), sh.hinst, None)
        };
        let button = |cid| child(w!("BUTTON"), WINDOW_STYLE(BS_OWNERDRAW as u32), cid);
        let picker = button(ID_DEVICE)?;
        let buttons = [button(ID_HOME)?, button(ID_DARK)?, button(ID_SHOT)?, button(ID_RECORD)?];
        let video = child(VIDEO_CLASS, WS_CLIPSIBLINGS, 0)?;
        for b in std::iter::once(picker).chain(buttons) {
            let _ = SetWindowSubclass(b, Some(hover_proc), 1, 0);
        }

        // Tooltips for the toolbar.
        let tip = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP), CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, hwnd, None, sh.hinst, None)?;
        for (b, text) in std::iter::once(picker).chain(buttons).zip([
            "Choose a simulator",
            "Home (Ctrl+Shift+H, or swipe up from the bottom of the frame). App Switcher: Ctrl+Shift+A, or swipe up and hold",
            "Toggle dark mode",
            "Screenshot (Ctrl+S)",
            "Record the screen (saved to Downloads)",
        ]) {
            let mut text = wide(text);
            let ti = TTTOOLINFOW {
                cbSize: std::mem::size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                hwnd,
                uId: b.0 as usize,
                lpszText: PWSTR(text.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(tip, TTM_ADDTOOLW, WPARAM(0), LPARAM(&ti as *const _ as isize));
        }

        let theme = Theme::new(system_dark());
        let overlay = Arc::new(Mutex::new(Overlay {
            theme,
            scale,
            is_pad: false,
            show_phone: false,
            placeholder: Some("Connecting to the Mac…".into()),
            banner: None,
            toast: None,
            touch: None,
            offline: false,
        }));
        let stats = Arc::new(Stats::default());
        let video_tx = video::spawn(video, id, overlay.clone(), stats.clone(), sh.ui.clone());

        let mut v = Viewer {
            id,
            hwnd,
            video,
            picker,
            buttons,
            video_tx,
            overlay,
            stats,
            scale,
            theme,
            chrome: Chrome::new()?,
            picker_need: 0.0,
            udid: None,
            want,
            devices: Vec::new(),
            restart_on_refresh: false,
            quality,
            mode: Mode::None,
            gen: 0,
            live: None,
            live_opened: false,
            live_fatal: None,
            fallback: None,
            points: None,
            frame: (0, 0),
            landscape: None,
            fitted: None,
            has_picture: false,
            press: None,
            pending_move: None,
            last_move: Instant::now(),
            wheel: Wheel::default(),
            typed: String::new(),
            side_down: None,
            sim_dark: theme.dark,
            recording: None,
            pasteboard_seen: None,
            status: "Connecting to the Mac…".into(),
            dot: Dot::Idle,
            mode_label: String::new(),
            fps_label: String::new(),
            video_size: (0, 0),
            last_active: std::cell::Cell::new(std::time::SystemTime::now()),
        };
        v.apply_theme();
        v.measure_picker();
        v.layout();
        SetTimer(hwnd, T_STATS, 1000, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(video);
        Ok(v)
    }

    // Stops this window's stream and video thread (the window itself is being destroyed).
    pub fn shut_down(&mut self) {
        self.live = None;
        self.fallback = None;
        let _ = self.video_tx.send(VideoCmd::Quit);
    }

    pub fn is_video(&self, hwnd: HWND) -> bool {
        self.video == hwnd
    }

    // ---- window ---------------------------------------------------------------

    // Toolbar metrics: side padding, button size (the picker is as tall), the
    // gap between buttons and between the two rows, and the top margin.
    fn bar_metrics(&self) -> (i32, i32, i32, i32) {
        let s = self.scale;
        let bh = (34.0 * s) as i32;
        ((12.0 * s) as i32, bh, (8.0 * s) as i32, ((54.0 * s).round() as i32 - bh) / 2)
    }

    // Whether a client area `cw` wide puts the buttons on a row below the picker.
    fn stacked_at(&self, cw: i32) -> bool {
        let (pad, bh, gap, _) = self.bar_metrics();
        let room = cw - 2 * pad - self.buttons.len() as i32 * (bh + gap);
        (room as f32) < self.picker_need
    }

    fn toolbar_h_at(&self, cw: i32) -> i32 {
        let (_, bh, gap, top) = self.bar_metrics();
        if self.stacked_at(cw) {
            top + bh + gap + bh + top
        } else {
            top + bh + top
        }
    }

    fn toolbar_h(&self) -> i32 {
        self.toolbar_h_at(self.client().0)
    }

    // The picker's width with nothing cut off: as draw_button lays it out.
    unsafe fn measure_picker(&mut self) {
        let (name, runtime) = self.picker_labels();
        let s = self.scale;
        let mut text = self.chrome.measure(&name, Font::Strong, s);
        if !runtime.is_empty() {
            text += 6.0 * s + self.chrome.measure(&runtime, Font::Body, s);
        }
        // Padding, phone icon and its gap, text, gap, chevron, padding.
        self.picker_need = 12.0 * s + 18.0 * s + 8.0 * s + text + 8.0 * s + 12.0 * s + 12.0 * s;
    }

    // The picker shows another device (or the list arrived). If that moves the
    // buttons onto their own row or back, the window grows or shrinks by the
    // difference so the device screen keeps its size.
    unsafe fn picker_changed(&mut self) {
        let before = self.toolbar_h();
        self.measure_picker();
        let delta = self.toolbar_h() - before;
        if delta != 0 && !IsIconic(self.hwnd).as_bool() && !IsZoomed(self.hwnd).as_bool() {
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            let _ = SetWindowPos(self.hwnd, None, 0, 0, r.right - r.left, r.bottom - r.top + delta, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        }
        self.layout();
        self.sync_picker();
    }

    fn footer_h(&self) -> i32 {
        (30.0 * self.scale).round() as i32
    }

    fn client(&self) -> (i32, i32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (rc.right, rc.bottom)
    }

    // ---- window shape ----------------------------------------------------------
    // Like Simulator.app, the window takes the device's shape: it resizes when the
    // picture's shape changes (another device, rotation) and keeps that ratio while
    // a corner is dragged. Dragging a side changes only that side, and the device
    // fits inside with bands around it.

    fn aspect(&self) -> Option<f32> {
        (self.frame.0 > 0 && self.frame.1 > 0).then(|| self.frame.0 as f32 / self.frame.1 as f32)
    }

    // The window's borders and title bar: its size minus the client area's.
    fn nonclient(&self) -> (i32, i32) {
        let (mut wr, mut cr) = (RECT::default(), RECT::default());
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut wr);
            let _ = GetClientRect(self.hwnd, &mut cr);
        }
        (wr.right - wr.left - cr.right, wr.bottom - wr.top - cr.bottom)
    }

    // Window size minus the device screen's size: borders, toolbar, footer, bezel,
    // with the client area `cw` wide (the toolbar is taller when it's narrow).
    fn extra_at(&self, cw: i32) -> (f32, f32) {
        let (nx, ny) = self.nonclient();
        let (cx, cy) = Layout::chrome(self.overlay.lock().unwrap().is_pad, self.scale);
        (nx as f32 + cx, ny as f32 + cy + (self.toolbar_h_at(cw) + self.footer_h()) as f32)
    }

    fn extra(&self) -> (f32, f32) {
        self.extra_at(self.client().0)
    }

    fn window_for(&self, sw: f32, sh: f32) -> (i32, i32) {
        let (nx, _) = self.nonclient();
        let (ex, _) = self.extra();
        let w = (sw + ex).ceil() as i32;
        let (_, ey) = self.extra_at(w - nx);
        (w, (sh + ey).ceil() as i32)
    }

    // The smallest screen that still leaves room for the toolbar.
    fn min_screen(&self, a: f32) -> (f32, f32) {
        let s = self.scale;
        let (ex, _) = self.extra();
        let mut sw = (300.0 * s - ex).max(1.0);
        let mut sh = sw / a;
        let short = 180.0 * s;
        if sw.min(sh) < short {
            let k = short / sw.min(sh);
            (sw, sh) = (sw * k, sh * k);
        }
        (sw, sh)
    }

    unsafe fn work_area(&self) -> RECT {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
        mi.rcWork
    }

    // Resizes the window around the device when the picture's shape changes. The
    // screen's long side stays the same, so rotating and rotating back is a no-op.
    unsafe fn fit_window(&mut self) {
        let Some(a) = self.aspect() else { return };
        if self.fitted.is_some_and(|(f, _)| (f - a).abs() < 0.01) || IsIconic(self.hwnd).as_bool() || IsZoomed(self.hwnd).as_bool() {
            return;
        }
        // How big the screen is now, in the shape the window was last sized for.
        // A new window starts out phone-shaped.
        let (before, was_pad) = self.fitted.unwrap_or((1206.0 / 2622.0, false));
        let is_pad = self.overlay.lock().unwrap().is_pad;
        let (cx, cy) = Layout::chrome(was_pad, self.scale);
        let (aw, ah) = ((self.video_size.0 as f32 - cx).max(1.0), (self.video_size.1 as f32 - cy).max(1.0));
        let sw0 = aw.min(ah * before);
        let long = sw0.max(sw0 / before);
        self.fitted = Some((a, is_pad));

        let (mut sw, mut sh) = if a <= 1.0 { (long * a, long) } else { (long, long / a) };
        // Stay inside the monitor the window is on, and above the minimum.
        let work = self.work_area();
        let (ex, ey) = self.extra();
        let max_w = (work.right - work.left) as f32 * 0.95 - ex;
        let max_h = (work.bottom - work.top) as f32 * 0.95 - ey;
        let k = (max_w / sw).min(max_h / sh).min(1.0);
        (sw, sh) = (sw * k, sh * k);
        let (mw, mh) = self.min_screen(a);
        if sw < mw || sh < mh {
            (sw, sh) = (mw, mh);
        }
        let (w, h) = self.window_for(sw, sh);
        // Keep the top-left corner unless that would push the window off screen.
        let mut r = RECT::default();
        let _ = GetWindowRect(self.hwnd, &mut r);
        let x = r.left.min(work.right - w).max(work.left);
        let y = r.top.min(work.bottom - h).max(work.top);
        let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        // The WM_SIZE that sends arrives while the app is busy with this event and
        // is dropped, so lay out here (as WM_DPICHANGED does).
        self.layout();
        self.redraw();
    }

    // WM_SIZING on a corner: follow the drag and size the other side to match.
    // The toolbar's height depends on the width, so size for the width the drag
    // proposes, and again if the result lands on the other side of the switch.
    fn keep_aspect(&self, edge: u32, r: &mut RECT, a: f32) {
        let nx = self.nonclient().0;
        let rect = [r.left, r.top, r.right, r.bottom];
        let mut cw = r.right - r.left - nx;
        let mut out = rect;
        for _ in 0..2 {
            out = sizing::keep_aspect(edge, rect, a, self.extra_at(cw), self.min_screen(a));
            let next = out[2] - out[0] - nx;
            if self.stacked_at(next) == self.stacked_at(cw) {
                break;
            }
            cw = next;
        }
        let [left, top, right, bottom] = out;
        *r = RECT { left, top, right, bottom };
    }

    unsafe fn layout(&mut self) {
        let (cw, ch) = self.client();
        let (tb, ft) = (self.toolbar_h(), self.footer_h());
        // Round buttons, and the picker as a pill of the same height.
        let (pad, bh, gap, y) = self.bar_metrics();
        if self.stacked_at(cw) {
            // Too narrow for the device's name beside the buttons: the picker
            // takes the whole first row, the buttons share the second evenly.
            let _ = MoveWindow(self.picker, pad, y, (cw - 2 * pad).max(60), bh, true);
            let y2 = y + bh + gap;
            let n = self.buttons.len() as i32;
            let slot = (cw - 2 * pad) as f32 / n as f32;
            for (i, b) in self.buttons.iter().enumerate() {
                let x = pad + (slot * (i as f32 + 0.5)) as i32 - bh / 2;
                let _ = MoveWindow(*b, x, y2, bh, bh, true);
            }
        } else {
            let mut x = cw - pad;
            for b in self.buttons.iter().rev() {
                x -= bh;
                let _ = MoveWindow(*b, x, y, bh, bh, true);
                x -= gap;
            }
            let _ = MoveWindow(self.picker, pad, y, (x - pad).max(60), bh, true);
        }
        let vh = (ch - tb - ft).max(1);
        let _ = MoveWindow(self.video, 0, tb, cw, vh, true);
        if (cw, vh) != self.video_size {
            self.video_size = (cw, vh);
            let _ = self.video_tx.send(VideoCmd::Resize(cw.max(1) as u32, vh as u32));
        }
        let _ = InvalidateRect(self.hwnd, None, false);
    }

    pub unsafe fn apply_theme(&mut self) {
        self.theme = Theme::new(system_dark());
        let t = self.theme;
        let dark = BOOL::from(t.dark);
        let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const BOOL as *const c_void, std::mem::size_of::<BOOL>() as u32);
        // The title bar takes the toolbar's color so the two read as one bar
        // (Windows 11; earlier versions ignore it).
        for (attr, c) in [(DWMWA_CAPTION_COLOR, t.bar), (DWMWA_TEXT_COLOR, t.text)] {
            let c = COLORREF(c.colorref());
            let _ = DwmSetWindowAttribute(self.hwnd, attr, &c as *const COLORREF as *const c_void, std::mem::size_of::<COLORREF>() as u32);
        }
        self.overlay.lock().unwrap().theme = t;
        self.redraw();
        let _ = InvalidateRect(self.hwnd, None, false);
        for b in std::iter::once(self.picker).chain(self.buttons) {
            let _ = InvalidateRect(b, None, false);
        }
    }

    fn redraw(&self) {
        let _ = self.video_tx.send(VideoCmd::Redraw);
    }

    fn footer_rect(&self) -> RECT {
        let (cw, ch) = self.client();
        RECT { left: 0, top: ch - self.footer_h(), right: cw, bottom: ch }
    }

    fn set_status(&mut self, text: impl Into<String>, dot: Dot) {
        self.status = text.into();
        self.dot = dot;
        let r = self.footer_rect();
        unsafe {
            let _ = InvalidateRect(self.hwnd, Some(&r), false);
        }
    }

    pub fn toast(&self, text: impl Into<String>, err: bool) {
        let until = Instant::now() + Duration::from_millis(if err { 4500 } else { 1600 });
        self.overlay.lock().unwrap().toast = Some(Toast { text: text.into(), err, until });
        self.redraw();
    }

    fn placeholder(&self, text: impl Into<String>) {
        let mut ov = self.overlay.lock().unwrap();
        if !ov.show_phone {
            ov.placeholder = Some(text.into());
        }
        drop(ov);
        self.redraw();
    }

    pub fn device_name(&self, sh: &Shared) -> String {
        self.udid
            .as_ref()
            .and_then(|u| sh.devices.iter().find(|d| &d.udid == u))
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "simulator".into())
    }

    fn layout_now(&self) -> Layout {
        let ov = self.overlay.lock().unwrap();
        Layout::compute(self.video_size.0 as f32, self.video_size.1 as f32, self.frame, ov.is_pad, self.scale)
    }

    unsafe fn update_title(&mut self, sh: &Shared) {
        let title = match &self.udid {
            Some(_) => format!("{} — devbridge", self.device_name(sh)),
            None => "devbridge".to_string(),
        };
        let _ = SetWindowTextW(self.hwnd, &HSTRING::from(title));
        self.picker_changed();
    }

    // The toolbar and footer backgrounds, and the footer's status line.
    unsafe fn paint(&mut self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(self.hwnd, &mut ps);
        let (cw, ch) = self.client();
        let (t, s) = (self.theme, self.scale);
        let (w, h) = (cw as f32, ch as f32);
        let (tb, ft) = (self.toolbar_h() as f32, self.footer_h() as f32);
        let dot = match self.dot {
            Dot::Live => t.ok,
            Dot::Err => t.danger,
            Dot::Idle => t.muted,
        };
        let (status, mode, fps) = (&self.status, &self.mode_label, &self.fps_label);
        let rec = self.recording.map(|at| {
            let secs = at.elapsed().as_secs();
            format!("REC {}:{:02}", secs / 60, secs % 60)
        });
        self.chrome.paint(hdc, &RECT { left: 0, top: 0, right: cw, bottom: ch }, s, |c| {
            let top = h - ft;
            c.rect(RectF::new(0.0, 0.0, w, tb), t.bar, 1.0);
            c.rect(RectF::new(0.0, tb - 1.0, w, 1.0), t.line, 1.0);
            c.rect(RectF::new(0.0, top, w, ft), t.bar, 1.0);
            c.rect(RectF::new(0.0, top, w, 1.0), t.line, 1.0);

            let pad = 14.0 * s;
            let mid = top + ft / 2.0;
            let d = 7.0 * s;
            c.round(RectF::new(pad, mid - d / 2.0, d, d), d / 2.0, dot, 1.0);
            // Right side: fps, then the mode capsule to its left.
            let mut right = w - pad;
            if !fps.is_empty() {
                let fw = c.measure(fps, Font::Small);
                c.text(fps, Font::Small, RectF::new(right - fw, top, fw, ft), t.muted, 1.0, Align::Right);
                right -= fw + 10.0 * s;
            }
            if !mode.is_empty() {
                let label = mode.to_uppercase();
                let (bw, bh) = (c.measure(&label, Font::Badge) + 14.0 * s, 18.0 * s);
                let r = RectF::new(right - bw, (mid - bh / 2.0).round(), bw, bh);
                let tint = if mode == "Live" { t.ok } else { t.warn };
                c.round(r, bh / 2.0, tint, if t.dark { 0.22 } else { 0.15 });
                c.text(&label, Font::Badge, r, tint, 1.0, Align::Center);
                right = r.left - 8.0 * s;
            }
            // While recording: a red capsule with a dot and the running time.
            if let Some(label) = &rec {
                let (dot_d, bh) = (6.0 * s, 18.0 * s);
                let bw = c.measure(label, Font::Badge) + dot_d + 19.0 * s;
                let r = RectF::new(right - bw, (mid - bh / 2.0).round(), bw, bh);
                c.round(r, bh / 2.0, t.danger, 1.0);
                c.round(RectF::new(r.left + 8.0 * s, mid - dot_d / 2.0, dot_d, dot_d), dot_d / 2.0, Rgb(255, 255, 255), 1.0);
                c.text(label, Font::Badge, RectF::new(r.left + dot_d + 12.0 * s, r.top, bw - dot_d - 19.0 * s, bh), Rgb(255, 255, 255), 1.0, Align::Left);
                right = r.left - 8.0 * s;
            }
            let left = pad + d + 8.0 * s;
            c.text(status, Font::Small, RectF::new(left, top, (right - left).max(0.0), ft), t.text, 0.8, Align::Left);
        });
        let _ = EndPaint(self.hwnd, &ps);
    }

    // The picker's two parts: the device's name and its iOS version.
    fn picker_labels(&self) -> (String, String) {
        match self.udid.as_ref().and_then(|u| self.devices.iter().find(|d| &d.udid == u)) {
            Some(d) => (d.name.clone(), d.runtime.clone()),
            None => ("Choose a simulator".into(), String::new()),
        }
    }

    // Toolbar buttons: a filled circle with an icon, and the picker as a pill.
    unsafe fn draw_button(&mut self, di: &DRAWITEMSTRUCT) {
        let (t, s) = (self.theme, self.scale);
        let pressed = di.itemState.0 & ODS_SELECTED.0 != 0;
        let hot = GetWindowLongPtrW(di.hwndItem, GWLP_USERDATA) != 0;
        let rc = di.rcItem;
        let r = RectF::new(0.0, 0.0, (rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
        let id = di.CtlID as i32;
        // The record button turns red while recording, like iOS's Screen Recording control.
        let recording = id == ID_RECORD && self.recording.is_some();
        let fill = if recording { t.danger } else if pressed || hot { t.fill_hover } else { t.fill };
        let labels = (id == ID_DEVICE).then(|| self.picker_labels());
        self.chrome.paint(di.hDC, &rc, s, |c| {
            c.rect(r, t.bar, 1.0);
            c.round(r, r.height() / 2.0, fill, if recording && (pressed || hot) { 0.85 } else { 1.0 });
            if pressed && !recording {
                c.round(r, r.height() / 2.0, t.accent, 0.14);
            }
            match &labels {
                Some((name, runtime)) => {
                    let pad = 12.0 * s;
                    let icon = 18.0 * s;
                    let chevron = 12.0 * s;
                    // Segoe Fluent Icons: CellPhone, ChevronDown.
                    c.text("\u{E8EA}", Font::Icon, RectF::new(pad, 0.0, icon, r.height()), t.accent, 1.0, Align::Center);
                    c.text("\u{E70D}", Font::IconSmall, RectF::new(r.width() - pad - chevron, 0.0, chevron, r.height()), t.muted, 1.0, Align::Center);
                    let left = pad + icon + 8.0 * s;
                    let right = r.width() - pad - chevron - 8.0 * s;
                    let nw = c.measure(name, Font::Strong).min((right - left).max(0.0));
                    c.text(name, Font::Strong, RectF::new(left, 0.0, nw, r.height()), t.text, 1.0, Align::Left);
                    let x = left + nw + 6.0 * s;
                    c.text(runtime, Font::Body, RectF::new(x, 0.0, (right - x).max(0.0), r.height()), t.muted, 1.0, Align::Left);
                }
                None if id == ID_RECORD => {
                    // A red ring around a dot to start, drawn at the other icons'
                    // weight; a white stop square while recording.
                    let (cx, cy) = (r.width() / 2.0, r.height() / 2.0);
                    if recording {
                        let k = 11.0 * s;
                        c.round(RectF::new(cx - k / 2.0, cy - k / 2.0, k, k), 2.5 * s, Rgb(255, 255, 255), 1.0);
                    } else {
                        let (k, dot) = (17.0 * s, 8.0 * s);
                        c.ring(RectF::new(cx - k / 2.0, cy - k / 2.0, k, k), k / 2.0, 1.5 * s, t.danger, 1.0);
                        c.round(RectF::new(cx - dot / 2.0, cy - dot / 2.0, dot, dot), dot / 2.0, t.danger, 1.0);
                    }
                }
                None => {
                    // Segoe Fluent Icons: Home, QuietHours (moon), Camera.
                    let glyph = match id {
                        ID_HOME => "\u{E80F}",
                        ID_DARK => "\u{E708}",
                        _ => "\u{E722}",
                    };
                    c.text(glyph, Font::Icon, r, t.accent, 1.0, Align::Center);
                }
            }
        });
    }

    pub unsafe fn on_main(&mut self, sh: &Shared, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => {
                self.layout();
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                self.paint();
                Some(LRESULT(0))
            }
            WM_DRAWITEM => {
                self.draw_button(&*(lp.0 as *const DRAWITEMSTRUCT));
                Some(LRESULT(1))
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xffff) as u32 != WA_INACTIVE {
                    self.last_active.set(std::time::SystemTime::now());
                    sh.out(Out::Activated);
                } else {
                    // Leaving for another app: bring along anything copied in iOS
                    // (from its Copy menu too, which no key press shows us).
                    self.pull_pasteboard(sh, false);
                }
                None
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xffff) as i32;
                let code = ((wp.0 >> 16) & 0xffff) as u32;
                // A quick second click arrives as a double click; it's still a press
                // (but not a second menu, or a recording stopped as soon as it started).
                if code != BN_CLICKED && !(code == BN_DOUBLECLICKED && id != ID_DEVICE && id != ID_RECORD) {
                    return None;
                }
                match id {
                    // The menu runs its own message loop, so the app shows it once this returns.
                    ID_DEVICE => sh.out(Out::ShowDevices { win: self.id }),
                    ID_HOME => self.press_button(sh, "HOME"),
                    ID_DARK => self.toggle_appearance(sh),
                    ID_SHOT => self.screenshot(sh),
                    ID_RECORD => self.toggle_recording(sh),
                    _ => return None,
                }
                let _ = SetFocus(self.video);
                Some(LRESULT(0))
            }
            WM_TIMER => {
                self.on_timer(sh, wp.0);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                self.on_wheel(sh, msg == WM_MOUSEHWHEEL, wp, lp);
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                let name = if lp.0 != 0 { PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default() } else { String::new() };
                if name == "ImmersiveColorSet" {
                    self.apply_theme();
                }
                None
            }
            WM_DPICHANGED => {
                self.scale = ((wp.0 >> 16) & 0xffff) as f32 / 96.0;
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                self.overlay.lock().unwrap().scale = self.scale;
                self.measure_picker();
                self.layout();
                self.redraw();
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                mmi.ptMinTrackSize = match self.aspect() {
                    Some(a) => {
                        let (w, h) = self.min_screen(a);
                        let (w, h) = self.window_for(w, h);
                        POINT { x: w, y: h }
                    }
                    None => POINT { x: (320.0 * self.scale) as i32, y: (520.0 * self.scale) as i32 },
                };
                Some(LRESULT(0))
            }
            WM_SIZING => {
                // A corner resizes the device with the window, keeping its shape.
                // A side resizes only the window; the device fits the new width
                // or height and leaves gaps on the other axis.
                if matches!(wp.0 as u32, sizing::LEFT | sizing::RIGHT | sizing::TOP | sizing::BOTTOM) {
                    return None;
                }
                let a = self.aspect()?;
                self.keep_aspect(wp.0 as u32, &mut *(lp.0 as *mut RECT), a);
                Some(LRESULT(1))
            }
            _ => None,
        }
    }

    // Whether a picture is (or is about to be) coming through a working connection.
    fn stream_active(&self) -> bool {
        match self.mode {
            Mode::Live => self.live.is_some(),
            Mode::Fallback => self.fallback.is_some(),
            Mode::None => false,
        }
    }

    pub unsafe fn bring_to_front(&self) {
        // Recorded here too: the activation message for a window we bring forward
        // arrives while the app is still busy, so WM_ACTIVATE can't record it.
        self.last_active.set(std::time::SystemTime::now());
        if IsIconic(self.hwnd).as_bool() {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
        }
        if !(SetForegroundWindow(self.hwnd).as_bool() && GetForegroundWindow() == self.hwnd) {
            // Windows limits which processes may take the foreground. Sharing input
            // with the current foreground window for a moment is the usual way round it.
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, None);
            let me = GetCurrentThreadId();
            if fg_thread != 0 && fg_thread != me && AttachThreadInput(fg_thread, me, true).as_bool() {
                let _ = BringWindowToTop(self.hwnd);
                let _ = SetForegroundWindow(self.hwnd);
                let _ = AttachThreadInput(fg_thread, me, false);
            }
            if GetForegroundWindow() != self.hwnd {
                // Still refused: at least make the taskbar button flash.
                let _ = FlashWindowEx(&FLASHWINFO {
                    cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                    hwnd: self.hwnd,
                    dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
                    uCount: 3,
                    dwTimeout: 0,
                });
            }
        }
        let _ = SetFocus(self.video);
    }

    // A later `devbridge view` for this window: keep the connection and a working
    // stream; restart the stream only for a new quality or to retry live view.
    pub fn refresh(&mut self, quality: Option<&str>) {
        if let Some(q) = quality {
            if q != self.quality {
                self.quality = q.to_string();
                self.restart_on_refresh = true;
            }
        }
        if self.mode == Mode::Fallback {
            self.restart_on_refresh = true;
        }
        self.redraw();
    }

    // ---- connection state --------------------------------------------------------

    pub unsafe fn on_mac_online(&mut self, was: Mac) {
        {
            let mut ov = self.overlay.lock().unwrap();
            ov.banner = None;
            ov.offline = false;
        }
        if was == Mac::Offline {
            self.toast("Reconnected to the Mac", false);
        }
        self.redraw();
    }

    pub unsafe fn on_mac_lost(&mut self, refused: bool, msg: &str) {
        self.stop_streams();
        self.cancel_press();
        {
            let mut ov = self.overlay.lock().unwrap();
            ov.offline = true;
            ov.touch = None;
            ov.banner = Some(if refused { msg.to_string() } else { format!("{msg} Reconnecting…") });
        }
        self.set_status(if refused { "Not allowed by the Mac" } else { "Mac disconnected · reconnecting…" }, Dot::Err);
        if self.recording.is_some() {
            // The Mac drops a recording when its viewers go.
            self.recording_ended();
            self.toast("Recording stopped: the Mac disconnected", true);
        }
        if !self.has_picture {
            self.placeholder(if refused { msg.to_string() } else { "Waiting for the Mac…".into() });
        }
        self.redraw();
    }

    pub fn on_devices_error(&mut self, e: &str) {
        self.placeholder(e.to_string());
        self.set_status(format!("Couldn't list simulators: {e}"), Dot::Err);
    }

    // Redraws the picker to show this window's device.
    pub unsafe fn sync_picker(&self) {
        let _ = InvalidateRect(self.picker, None, false);
    }

    // Fills the device picker. `taken` are devices shown in other windows.
    pub unsafe fn fill_picker(&mut self, sh: &Shared, taken: &[String]) {
        self.devices = sh
            .devices
            .iter()
            .map(|d| PickerItem {
                udid: d.udid.clone(),
                name: d.name.clone(),
                runtime: d.runtime.clone(),
                booted: d.state == "Booted",
                taken: taken.contains(&d.udid),
            })
            .collect();
        self.picker_changed();
    }

    // What the device menu needs: where to open it (screen coordinates, under the
    // picker) and each device's udid, label and whether it's this window's.
    pub unsafe fn picker_menu(&self) -> (HWND, POINT, Vec<(String, String, bool)>) {
        let mut r = RECT::default();
        let _ = GetWindowRect(self.picker, &mut r);
        let items = self
            .devices
            .iter()
            .map(|d| {
                let note = if d.taken {
                    " · open in another window"
                } else if d.booted && self.udid.as_ref() != Some(&d.udid) {
                    " · running"
                } else {
                    ""
                };
                // "&" marks a mnemonic in menus; a tab right-aligns the iOS version.
                let label = format!("{}{}\t{}", d.name, note, d.runtime).replace('&', "&&");
                (d.udid.clone(), label, self.udid.as_ref() == Some(&d.udid))
            })
            .collect();
        (self.hwnd, POINT { x: r.left, y: r.bottom + (4.0 * self.scale) as i32 }, items)
    }

    pub unsafe fn focus_video(&self) {
        let _ = SetFocus(self.video);
    }

    // The device list arrived or was refreshed: pick this window's device if it has
    // none, and (re)start its stream if needed.
    pub unsafe fn on_devices(&mut self, sh: &Shared, taken: &[String]) {
        self.fill_picker(sh, taken);
        let free = |d: &&Device| !taken.contains(&d.udid);
        let keep = self.udid.clone().filter(|u| sh.devices.iter().any(|d| &d.udid == u));
        let pick = keep
            .or_else(|| self.want.as_deref().and_then(|q| sh.match_device(q)).filter(|d| !taken.contains(&d.udid)).map(|d| d.udid))
            .or_else(|| sh.devices.iter().filter(free).find(|d| d.state == "Booted").map(|d| d.udid.clone()))
            .or_else(|| sh.devices.iter().filter(free).find(|d| d.name.starts_with("iPhone")).map(|d| d.udid.clone()))
            .or_else(|| sh.devices.iter().find(free).map(|d| d.udid.clone()));
        self.want = None;
        match pick {
            Some(udid) => {
                let restart = std::mem::take(&mut self.restart_on_refresh);
                if self.udid.as_deref() != Some(udid.as_str()) {
                    self.connect(sh, udid);
                } else if restart || !self.stream_active() {
                    // Same device: swap the stream underneath and keep showing the
                    // last picture until the new one arrives.
                    self.live = None;
                    self.fallback = None;
                    let _ = KillTimer(self.hwnd, T_LIVE_RETRY);
                    self.start_live(sh);
                }
                // Otherwise it's a refresh: the connection and stream stay as they are.
                self.update_title(sh);
            }
            None => {
                let msg = if sh.devices.is_empty() { "No iOS simulators on the Mac." } else { "Every simulator is already open in another window." };
                self.placeholder(msg);
                self.set_status("No simulator for this window", Dot::Err);
            }
        }
    }

    unsafe fn stop_streams(&mut self) {
        self.live = None;
        self.fallback = None;
        let _ = KillTimer(self.hwnd, T_LIVE_RETRY);
    }

    // Switch this window to another device and shut the old one down on the Mac.
    pub unsafe fn replace_with(&mut self, sh: &Shared, udid: String) {
        if let Some(old) = self.udid.clone().filter(|o| *o != udid) {
            let name = self.device_name(sh);
            let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
            sh.rt.spawn(async move {
                if let Err(e) = net::post_json(&client, &cfg, "/sim", json!({ "action": "shutdown", "device": old })).await {
                    ui.toast(Some(win), format!("Couldn't shut down {name}: {e}"), true);
                }
            });
        }
        self.connect(sh, udid);
        self.update_title(sh);
    }

    unsafe fn connect(&mut self, sh: &Shared, udid: String) {
        self.stop_streams();
        self.cancel_press();
        self.finish_recording(sh);
        self.udid = Some(udid);
        // Note what's on the new device's pasteboard, so switching away later only
        // brings over what was copied since.
        self.pasteboard_seen = None;
        self.pull_pasteboard(sh, false);
        self.gen = sh.next_gen();
        let _ = self.video_tx.send(VideoCmd::Reset { gen: self.gen });
        self.frame = (0, 0);
        self.landscape = None;
        self.has_picture = false;
        self.points = None;
        let name = self.device_name(sh);
        {
            let mut ov = self.overlay.lock().unwrap();
            ov.show_phone = false;
            ov.is_pad = name.starts_with("iPad");
            ov.placeholder = Some(format!("Connecting to {name}…"));
        }
        self.redraw();
        self.update_title(sh);
        sh.out(Out::DeviceChanged);
        self.start_live(sh);
    }

    fn start_live(&mut self, sh: &Shared) {
        let Some(udid) = self.udid.clone() else { return };
        self.fallback = None;
        self.mode = Mode::Live;
        self.mode_label = "Live".into();
        self.live_opened = false;
        self.live_fatal = None;
        self.live = Some(net::spawn_live(sh.rt.handle(), sh.cfg.clone(), udid, self.quality.clone(), self.gen, sh.ui.clone(), self.video_tx.clone()));
        if !self.has_picture {
            self.set_status(format!("Connecting to {}…", self.device_name(sh)), Dot::Idle);
        }
    }

    fn start_fallback(&mut self, sh: &Shared, reason: &str) {
        let Some(udid) = self.udid.clone() else { return };
        self.live = None;
        self.mode = Mode::Fallback;
        self.mode_label = "Fallback".into();
        self.fallback = Some(net::spawn_fallback(sh.rt.handle(), sh.cfg.clone(), sh.client.clone(), udid, self.gen, sh.ui.clone(), self.video_tx.clone()));
        self.set_status(format!("{} · fallback view ({reason})", self.device_name(sh)), Dot::Idle);
    }

    fn send_live(&self, v: Value) {
        if let Some(l) = &self.live {
            l.send(&v);
        }
    }

    // Returns the reason if the Mac refused this PC (the app then tells every window).
    pub unsafe fn on_live(&mut self, sh: &Shared, ev: LiveEvent) -> Option<String> {
        if self.mode != Mode::Live {
            return None;
        }
        match ev {
            LiveEvent::Opened => self.live_opened = true,
            LiveEvent::Text(v) => {
                let msg = v["msg"].as_str().unwrap_or_default().to_string();
                match v["t"].as_str().unwrap_or_default() {
                    "info" => {
                        let (w, h) = (v["points"]["w"].as_f64().unwrap_or(0.0), v["points"]["h"].as_f64().unwrap_or(0.0));
                        self.points = (w > 0.0 && h > 0.0).then_some((w, h));
                        if !self.has_picture {
                            self.set_status(format!("{} · waiting for the screen", self.device_name(sh)), Dot::Live);
                        }
                    }
                    "status" => {
                        if !self.has_picture {
                            self.placeholder(msg.clone());
                        }
                        self.set_status(msg, Dot::Idle);
                    }
                    "warn" => {
                        if self.has_picture {
                            self.toast(msg, false);
                        } else {
                            self.placeholder(msg);
                        }
                    }
                    "error" => self.toast(msg, true),
                    "fatal" => self.live_fatal = Some(msg),
                    _ => {}
                }
            }
            LiveEvent::Closed { code, reason } => {
                self.live = None;
                if code == 4003 {
                    return Some(reason);
                }
                if code == 4000 || sh.mac != Mac::Online {
                    // The Mac is unreachable: wait for it instead of switching to the fallback view.
                    self.set_status("Mac disconnected · reconnecting…", Dot::Err);
                    SetTimer(self.hwnd, T_LIVE_RETRY, 2000, None);
                } else if self.live_fatal.is_some() || !self.live_opened {
                    let why = self.live_fatal.clone().unwrap_or_else(|| "Live view unavailable.".into());
                    self.toast(format!("{why} Using the slower fallback view."), true);
                    self.start_fallback(sh, &why);
                } else {
                    self.set_status("Reconnecting…", Dot::Err);
                    SetTimer(self.hwnd, T_LIVE_RETRY, 1500, None);
                }
            }
        }
        None
    }

    pub fn on_fallback_error(&mut self, sh: &Shared, msg: &str) {
        if self.mode == Mode::Fallback && sh.mac == Mac::Online {
            self.set_status(format!("Disconnected: {msg}. Retrying…"), Dot::Err);
        }
    }

    pub unsafe fn on_video(&mut self, sh: &Shared, v: VideoEvent) {
        match v {
            VideoEvent::FrameSize { gen, width, height } if gen == self.gen => {
                if (width, height) != self.frame {
                    self.frame = (width, height);
                    self.fit_window();
                    let landscape = width > height;
                    if self.landscape != Some(landscape) {
                        self.landscape = Some(landscape);
                        if self.mode == Mode::Live {
                            self.send_live(json!({ "t": "orientation", "landscape": landscape }));
                        }
                    }
                }
            }
            VideoEvent::FirstFrame { gen } if gen == self.gen => {
                self.has_picture = true;
                {
                    let mut ov = self.overlay.lock().unwrap();
                    ov.show_phone = true;
                    ov.placeholder = None;
                }
                self.redraw();
                let name = self.device_name(sh);
                if self.mode == Mode::Live {
                    self.set_status(name, Dot::Live);
                } else {
                    self.set_status(format!("{name} · fallback view"), Dot::Live);
                }
            }
            VideoEvent::DecodeFailed { gen, msg } if gen == self.gen && self.mode == Mode::Live => {
                let why = format!("This PC couldn't decode the video ({msg}).");
                self.toast(format!("{why} Using the slower fallback view."), true);
                self.start_fallback(sh, &why);
            }
            VideoEvent::InitFailed(msg) => {
                self.placeholder(format!("Couldn't start video on this PC: {msg}"));
                self.set_status("Video unavailable", Dot::Err);
            }
            _ => {}
        }
    }

    unsafe fn on_timer(&mut self, sh: &Shared, id: usize) {
        match id {
            T_STATS => {
                let fps = self.stats.presented.swap(0, std::sync::atomic::Ordering::Relaxed);
                let ms = self.stats.decode_us.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
                let label = if !self.has_picture || sh.mac != Mac::Online {
                    String::new()
                } else if self.mode == Mode::Live {
                    format!("{fps} fps · {ms:.1} ms")
                } else {
                    format!("{fps} fps")
                };
                // The recording time ticks every second too.
                if label != self.fps_label || self.recording.is_some() {
                    self.fps_label = label;
                    let r = self.footer_rect();
                    let _ = InvalidateRect(self.hwnd, Some(&r), false);
                }
            }
            T_MOVE => {
                let _ = KillTimer(self.hwnd, T_MOVE);
                self.flush_move();
            }
            T_WHEEL => {
                let _ = KillTimer(self.hwnd, T_WHEEL);
                self.flush_wheel(sh);
            }
            T_LIVE_RETRY => {
                let _ = KillTimer(self.hwnd, T_LIVE_RETRY);
                if self.mode == Mode::Live && sh.mac == Mac::Online && self.live.is_none() {
                    self.start_live(sh);
                }
            }
            T_TYPED => {
                let _ = KillTimer(self.hwnd, T_TYPED);
                self.flush_typed(sh);
            }
            T_PASTEBOARD => {
                let _ = KillTimer(self.hwnd, T_PASTEBOARD);
                self.pull_pasteboard(sh, true);
            }
            T_HOME_AGAIN => {
                let _ = KillTimer(self.hwnd, T_HOME_AGAIN);
                self.press_button(sh, "HOME");
            }
            _ => {}
        }
    }

    // ---- input ------------------------------------------------------------------

    fn fallback_input(&self, sh: &Shared, mut ev: Value) {
        if let Some(u) = &self.udid {
            ev["device"] = json!(u);
            let _ = sh.input_tx.send(ev);
        }
    }

    fn press_button(&mut self, sh: &Shared, name: &str) {
        if sh.mac != Mac::Online {
            return;
        }
        if self.mode == Mode::Live {
            self.send_live(json!({ "t": "button", "name": name }));
            return;
        }
        let mapped = match name {
            "HOME" => "home",
            "SIDE_BUTTON" => "side-button",
            "LOCK" => "lock",
            "SIRI" => "siri",
            _ => return self.toast("Volume buttons need the live view", true),
        };
        self.fallback_input(sh, json!({ "kind": "button", "button": mapped }));
    }

    // Double Home press, which is how Simulator's own "App Switcher" works.
    fn app_switcher(&mut self, sh: &Shared) {
        self.press_button(sh, "HOME");
        unsafe {
            SetTimer(self.hwnd, T_HOME_AGAIN, 150, None);
        }
    }

    unsafe fn cancel_press(&mut self) {
        if let Some(p) = self.press.take() {
            if self.mode == Mode::Live && !p.edge {
                self.send_live(json!({ "t": "touch", "p": "up", "x": p.nx, "y": p.ny }));
            }
            let _ = ReleaseCapture();
        }
        self.pending_move = None;
        self.overlay.lock().unwrap().touch = None;
    }

    fn flush_move(&mut self) {
        if let (Some((x, y)), true) = (self.pending_move.take(), self.press.is_some()) {
            self.send_live(json!({ "t": "touch", "p": "move", "x": x, "y": y }));
            self.last_move = Instant::now();
        }
    }

    pub unsafe fn on_video_msg(&mut self, sh: &Shared, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                let _ = ValidateRect(self.video, None);
                self.redraw();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let _ = SetFocus(self.video);
                let (x, y) = xy(lp);
                if sh.mac != Mac::Online || !self.has_picture {
                    return Some(LRESULT(0));
                }
                let l = self.layout_now();
                match l.button_at(x, y, self.scale) {
                    Some(HwButton::Side) => self.side_down = Some(Instant::now()),
                    Some(HwButton::VolumeUp) => self.press_button(sh, "VOLUME_UP"),
                    Some(HwButton::VolumeDown) => self.press_button(sh, "VOLUME_DOWN"),
                    None if !l.accepts_touch(x, y, self.scale) => {}
                    None => {
                        SetCapture(self.video);
                        let (nx, ny) = l.normalize(x, y);
                        let edge = l.in_bottom_bezel(x, y, self.scale);
                        let now = Instant::now();
                        self.press = Some(Press { nx, ny, x, y, at: now, edge, last_x: x, last_y: y, last_motion: now });
                        self.overlay.lock().unwrap().touch = Some((x, y));
                        self.redraw();
                        if self.mode == Mode::Live && !edge {
                            self.send_live(json!({ "t": "touch", "p": "down", "x": nx, "y": ny }));
                            self.last_move = Instant::now();
                        }
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if self.press.is_some() {
                    let (x, y) = xy(lp);
                    self.overlay.lock().unwrap().touch = Some((x, y));
                    self.redraw();
                    let threshold = 4.0 * self.scale;
                    let p = self.press.as_mut().unwrap();
                    if p.edge {
                        // Only track whether the pointer is still moving (for "hold" = App Switcher).
                        if (x - p.last_x).hypot(y - p.last_y) > threshold {
                            p.last_x = x;
                            p.last_y = y;
                            p.last_motion = Instant::now();
                        }
                    } else if self.mode == Mode::Live {
                        self.pending_move = Some(self.layout_now().normalize(x, y));
                        let since = self.last_move.elapsed();
                        if since >= MOVE_INTERVAL {
                            self.flush_move();
                        } else {
                            SetTimer(self.hwnd, T_MOVE, (MOVE_INTERVAL - since).as_millis().max(1) as u32, None);
                        }
                    }
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if let Some(t) = self.side_down.take() {
                    let held = t.elapsed();
                    if self.mode == Mode::Live && held > Duration::from_millis(600) {
                        self.send_live(json!({ "t": "button", "name": "SIDE_BUTTON", "hold": held.as_secs_f32() }));
                    } else {
                        self.press_button(sh, "SIDE_BUTTON");
                    }
                    return Some(LRESULT(0));
                }
                if let Some(p) = self.press.take() {
                    let (x, y) = xy(lp);
                    let (nx, ny) = self.layout_now().normalize(x, y);
                    self.overlay.lock().unwrap().touch = None;
                    self.redraw();
                    if p.edge {
                        // Swipe up from the bottom frame: a flick is Home; moving up and
                        // pausing before letting go is App Switcher, like on the phone.
                        if p.y - y > 30.0 * self.scale {
                            if p.last_motion.elapsed() > Duration::from_millis(300) {
                                self.app_switcher(sh);
                            } else {
                                self.press_button(sh, "HOME");
                            }
                        }
                    } else if self.mode == Mode::Live {
                        let _ = KillTimer(self.hwnd, T_MOVE);
                        self.pending_move = None;
                        self.send_live(json!({ "t": "touch", "p": "move", "x": nx, "y": ny }));
                        self.send_live(json!({ "t": "touch", "p": "up", "x": nx, "y": ny }));
                    } else {
                        let ms = p.at.elapsed().as_millis() as u64;
                        let dist = ((x - p.x).powi(2) + (y - p.y).powi(2)).sqrt() / self.scale;
                        if dist < 8.0 {
                            if ms < 450 {
                                self.fallback_input(sh, json!({ "kind": "tap", "nx": p.nx, "ny": p.ny }));
                            } else {
                                self.fallback_input(sh, json!({ "kind": "longpress", "nx": p.nx, "ny": p.ny, "ms": ms }));
                            }
                        } else {
                            self.fallback_input(sh, json!({ "kind": "swipe", "nx": p.nx, "ny": p.ny, "nx2": nx, "ny2": ny, "ms": ms.max(80) }));
                        }
                    }
                    let _ = ReleaseCapture();
                }
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                if HWND(lp.0 as *mut c_void) != self.video && self.press.is_some() {
                    self.cancel_press();
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                self.on_wheel(sh, msg == WM_MOUSEHWHEEL, wp, lp);
                Some(LRESULT(0))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.on_key(sh, wp.0 as u16, lp),
            WM_CHAR => {
                if self.mode == Mode::Fallback {
                    if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                        self.typed.push(c);
                        SetTimer(self.hwnd, T_TYPED, 120, None);
                    }
                }
                Some(LRESULT(0))
            }
            WM_GETDLGCODE => Some(LRESULT(DLGC_WANTALLKEYS as isize)),
            _ => None,
        }
    }

    unsafe fn on_key(&mut self, sh: &Shared, vk: u16, lp: LPARAM) -> Option<LRESULT> {
        let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
        let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
        if alt && vk == VK_F4.0 {
            return None; // let Alt+F4 close the window
        }
        if ctrl && shift && vk == b'H' as u16 {
            self.press_button(sh, "HOME");
            return Some(LRESULT(0));
        }
        if ctrl && shift && vk == b'A' as u16 {
            self.app_switcher(sh);
            return Some(LRESULT(0));
        }
        if ctrl && !shift && vk == b'S' as u16 {
            self.screenshot(sh);
            return Some(LRESULT(0));
        }
        if ctrl && !shift && vk == b'V' as u16 {
            self.paste(sh);
            return Some(LRESULT(0));
        }
        if sh.mac != Mac::Online {
            return Some(LRESULT(0));
        }
        if self.mode == Mode::Live {
            let scan = ((lp.0 >> 16) & 0xff) as u32;
            let extended = (lp.0 >> 24) & 1 == 1;
            if let Some(code) = keys::hid_from_scancode(scan, extended) {
                // Ctrl acts as Command, so Ctrl+A/C/Z work like on a Mac keyboard.
                self.send_live(json!({ "t": "key", "code": code, "shift": shift, "meta": ctrl, "alt": alt }));
            }
            if ctrl && !alt && (vk == b'C' as u16 || vk == b'X' as u16) {
                // Copied in iOS: once the app has put it on the pasteboard, bring it to Windows.
                SetTimer(self.hwnd, T_PASTEBOARD, 400, None);
            }
            return Some(LRESULT(0));
        }
        if ctrl || alt {
            return None;
        }
        if let Some(code) = keys::fallback_key(vk) {
            self.flush_typed(sh);
            self.fallback_input(sh, json!({ "kind": "key", "key": code }));
            return Some(LRESULT(0));
        }
        None // becomes WM_CHAR
    }

    fn flush_typed(&mut self, sh: &Shared) {
        if !self.typed.is_empty() {
            let text = std::mem::take(&mut self.typed);
            self.fallback_input(sh, json!({ "kind": "text", "text": text }));
        }
    }

    pub unsafe fn on_wheel(&mut self, sh: &Shared, horizontal: bool, wp: WPARAM, lp: LPARAM) {
        if sh.mac != Mac::Online || !self.has_picture {
            return;
        }
        let delta = ((wp.0 >> 16) & 0xffff) as u16 as i16 as f32;
        let (sx, sy) = xy(lp);
        let mut pt = POINT { x: sx as i32, y: sy as i32 };
        let _ = ScreenToClient(self.video, &mut pt);
        let l = self.layout_now();
        if !l.screen.contains(pt.x as f32, pt.y as f32) {
            return;
        }
        // One notch is about 100 px of scrolling, as in the browser.
        let d = delta / 120.0 * 100.0 * self.scale;
        if self.wheel.at.is_none() {
            self.wheel.at = Some(l.normalize(pt.x as f32, pt.y as f32));
        }
        if horizontal {
            self.wheel.dx += d;
        } else {
            self.wheel.dy -= d;
        }
        SetTimer(self.hwnd, T_WHEEL, 50, None);
    }

    fn flush_wheel(&mut self, sh: &Shared) {
        let wheel = std::mem::take(&mut self.wheel);
        let Some((x, y)) = wheel.at else { return };
        let l = self.layout_now();
        let (sw, shh) = (l.screen.width(), l.screen.height());
        if self.mode == Mode::Live {
            let Some((w, h)) = self.points else { return };
            let portrait = self.frame.0 <= self.frame.1;
            let (pw, ph) = if portrait { (w.min(h), w.max(h)) } else { (w.max(h), w.min(h)) };
            let dx = wheel.dx as f64 / sw as f64 * pw;
            let dy = wheel.dy as f64 / shh as f64 * ph;
            self.send_live(json!({ "t": "scroll", "x": x, "y": y, "dx": dx, "dy": dy }));
        } else {
            let clamp = |v: f32| v.clamp(-0.45, 0.45);
            let (sx, sy) = (x.clamp(0.1, 0.9), y.clamp(0.15, 0.85));
            self.fallback_input(sh, json!({
                "kind": "swipe", "nx": sx, "ny": sy,
                "nx2": sx - clamp(wheel.dx / sw), "ny2": sy - clamp(wheel.dy / shh), "ms": 200
            }));
        }
    }

    // ---- toolbar actions -----------------------------------------------------------

    fn toggle_appearance(&mut self, sh: &Shared) {
        let Some(udid) = self.udid.clone() else { return };
        self.sim_dark = !self.sim_dark;
        let action = if self.sim_dark { "dark" } else { "light" };
        let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            match net::post_json(&client, &cfg, "/sim", json!({ "action": action, "device": udid })).await {
                Ok(()) => ui.toast(Some(win), if action == "dark" { "Dark mode" } else { "Light mode" }, false),
                Err(e) => ui.toast(Some(win), e, true),
            }
        });
    }

    fn screenshot(&mut self, sh: &Shared) {
        let Some(udid) = self.udid.clone() else { return };
        let file = downloads_dir().join(format!("Simulator {}.png", timestamp()));
        let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            let r = net::get_screenshot(&client, &cfg, &udid).await.and_then(|png| std::fs::write(&file, png).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.toast(Some(win), "Screenshot saved to Downloads", false),
                Err(e) => ui.toast(Some(win), format!("Screenshot failed: {e}"), true),
            }
        });
    }

    // Ctrl+V. Text a US keyboard can type is typed, which iOS takes like any
    // typing. Anything else (emoji, other scripts) goes on the simulator's
    // pasteboard and gets ⌘V; iOS then asks "Allow Paste?" for content from
    // outside the app, unless that app's Paste from Other Apps is set to Allow.
    // Against an agent without the pasteboard, or in the fallback view, it's typed.
    fn paste(&mut self, sh: &Shared) {
        let Some(text) = clipboard_text(self.hwnd).filter(|t| !t.is_empty()) else {
            return self.toast("The Windows clipboard has no text", false);
        };
        // What the agent can type (its US_KEYS), within its 2000-character limit.
        let typeable = text.chars().count() <= 2000 && text.chars().all(|c| matches!(c, ' '..='~' | '\n' | '\r' | '\t'));
        if typeable && self.mode == Mode::Live {
            return self.send_live(json!({ "t": "text", "text": text }));
        }
        let live = self.live.as_ref().filter(|_| self.mode == Mode::Live).map(|l| l.tx.clone());
        let (Some(udid), Some(tx)) = (self.udid.clone(), live) else {
            let text: String = text.chars().take(2000).collect();
            self.flush_typed(sh);
            return self.fallback_input(sh, json!({ "kind": "text", "text": text }));
        };
        // It's on the pasteboard now; don't hand it back to Windows as a new copy.
        self.pasteboard_seen = Some(text.clone());
        let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            let msg = match net::set_pasteboard(&client, &cfg, &udid, &text).await {
                // V is USB HID usage 25.
                Ok(()) => json!({ "t": "key", "code": 25, "shift": false, "meta": true, "alt": false }),
                Err(e) if e == net::OLD_AGENT => json!({ "t": "text", "text": text.chars().take(2000).collect::<String>() }),
                Err(e) => return ui.toast(Some(win), format!("Paste failed: {e}"), true),
            };
            let _ = tx.send(msg.to_string());
        });
    }

    // Reads the simulator's pasteboard for the Windows clipboard; `copied` when the
    // user just copied in the window.
    fn pull_pasteboard(&self, sh: &Shared, copied: bool) {
        let Some(udid) = self.udid.clone().filter(|_| sh.mac == Mac::Online) else { return };
        let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            match net::get_pasteboard(&client, &cfg, &udid).await {
                Ok(text) => ui.send(UiEvent::Pasteboard { win, text, copied }),
                // Background checks stay quiet; an old agent just means no sharing.
                Err(e) if copied && e != net::OLD_AGENT => ui.toast(Some(win), format!("Couldn't read the iOS clipboard: {e}"), true),
                Err(_) => {}
            }
        });
    }

    // Puts new iOS pasteboard text on the Windows clipboard. A background check
    // only passes on a change since the last look, so it never replaces something
    // copied in Windows meanwhile with an old iOS copy; the first look only notes it.
    pub unsafe fn on_pasteboard(&mut self, text: String, copied: bool) {
        let first = self.pasteboard_seen.is_none();
        let changed = self.pasteboard_seen.as_deref() != Some(text.as_str());
        self.pasteboard_seen = Some(text.clone());
        if text.is_empty() || !(copied || (changed && !first)) {
            return;
        }
        if set_clipboard_text(self.hwnd, &text) {
            if copied {
                self.toast("Copied to the Windows clipboard", false);
            }
        } else {
            self.toast("Couldn't put the iOS copy on the Windows clipboard", true);
        }
    }


    fn toggle_recording(&mut self, sh: &Shared) {
        if self.recording.is_some() {
            return self.finish_recording(sh);
        }
        let Some(udid) = self.udid.clone() else { return };
        self.recording = Some(Instant::now());
        self.recording_changed();
        let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            if let Err(e) = net::record(&client, &cfg, &udid, true).await {
                ui.send(UiEvent::RecordingEnded { win });
                ui.toast(Some(win), format!("Couldn't start recording: {e}"), true);
            }
        });
    }

    // Stops a running recording and saves it to Downloads (also when the window
    // switches device or closes, so a recording isn't lost).
    pub fn finish_recording(&mut self, sh: &Shared) {
        let (Some(_), Some(udid)) = (self.recording.take(), self.udid.clone()) else { return };
        self.recording_changed();
        self.toast("Saving the recording…", false);
        let file = downloads_dir().join(format!("Simulator Recording {}.mp4", timestamp()));
        let (client, cfg, ui, win) = (sh.client.clone(), sh.cfg.clone(), sh.ui.clone(), self.id);
        sh.rt.spawn(async move {
            let r = net::record(&client, &cfg, &udid, false).await.and_then(|mp4| std::fs::write(&file, mp4.unwrap_or_default()).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.toast(Some(win), "Recording saved to Downloads", false),
                Err(e) => ui.toast(Some(win), format!("Recording failed: {e}"), true),
            }
        });
    }

    pub fn recording_ended(&mut self) {
        self.recording = None;
        self.recording_changed();
    }

    fn recording_changed(&self) {
        let r = self.footer_rect();
        unsafe {
            let _ = InvalidateRect(GetDlgItem(self.hwnd, ID_RECORD).unwrap_or_default(), None, false);
            let _ = InvalidateRect(self.hwnd, Some(&r), false);
        }
    }
}

// Puts text on the Windows clipboard, owned by `hwnd`.
fn set_clipboard_text(hwnd: HWND, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(hwnd).is_err() {
            return false;
        }
        let ok = (|| {
            EmptyClipboard().ok()?;
            let g = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).ok()?;
            let p = GlobalLock(g) as *mut u16;
            if p.is_null() {
                let _ = GlobalFree(g);
                return None;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
            let _ = GlobalUnlock(g);
            // The clipboard owns the memory once this succeeds.
            if SetClipboardData(CF_UNICODETEXT, HANDLE(g.0)).is_err() {
                let _ = GlobalFree(g);
                return None;
            }
            Some(())
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}
