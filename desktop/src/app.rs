// The main window: toolbar (device picker and buttons), the video area, the
// footer, all input handling, and the connection state machine (live view,
// fallback view, Mac online/offline).

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, Result, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard, COPYDATASTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Downloads, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::Config;
use crate::keys;
use crate::layout::{HwButton, Layout, Rgb, Theme};
use crate::net::{self, Device, LiveEvent, LiveHandle, MacState, TaskHandle};
use crate::ui::{UiEvent, UiSink, WM_APP_EVENT};
use crate::video::{self, Overlay, Stats, Toast, VideoCmd, VideoEvent};
use crate::{Args, COPYDATA_ARGS, MAIN_CLASS};

const VIDEO_CLASS: PCWSTR = w!("DevbridgeVideo");
const ID_DEVICE: i32 = 100;
const ID_HOME: i32 = 101;
const ID_DARK: i32 = 102;
const ID_SHOT: i32 = 103;
const ID_PASTE: i32 = 104;
const T_STATS: usize = 1;
const T_MOVE: usize = 2;
const T_WHEEL: usize = 3;
const T_LIVE_RETRY: usize = 4;
const T_TYPED: usize = 5;
const CF_UNICODETEXT: u32 = 13;
// Drag moves go out at most this often (a mouse can report at 1000 Hz).
const MOVE_INTERVAL: Duration = Duration::from_millis(8);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mac {
    Connecting,
    Online,
    Offline,
    Refused,
}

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
}

#[derive(Default)]
struct Wheel {
    dx: f32,
    dy: f32,
    at: Option<(f32, f32)>,
}

struct Fonts {
    ui: HFONT,
    icons: HFONT,
}

pub struct App {
    hwnd: HWND,
    video: HWND,
    combo: HWND,
    buttons: [HWND; 4],
    cfg: Config,
    rt: tokio::runtime::Runtime,
    client: reqwest::Client,
    ui: UiSink,
    events: Receiver<UiEvent>,
    video_tx: Sender<VideoCmd>,
    overlay: Arc<Mutex<Overlay>>,
    stats: Arc<Stats>,
    input_tx: UnboundedSender<Value>,
    scale: f32,
    theme: Theme,
    fonts: Fonts,
    list_brush: HBRUSH,
    devices: Vec<Device>,
    udid: Option<String>,
    want_device: Option<String>,
    asked_device: Option<String>,
    restart_on_refresh: bool,
    quality: String,
    mac: Mac,
    started: bool,
    mode: Mode,
    gen: u64,
    live: Option<LiveHandle>,
    live_opened: bool,
    live_fatal: Option<String>,
    fallback: Option<TaskHandle>,
    points: Option<(f64, f64)>,
    frame: (u32, u32),
    landscape: Option<bool>,
    has_picture: bool,
    press: Option<Press>,
    pending_move: Option<(f32, f32)>,
    last_move: Instant,
    wheel: Wheel,
    typed: String,
    side_down: Option<Instant>,
    sim_dark: bool,
    status: String,
    dot: Dot,
    mode_label: String,
    fps_label: String,
    video_size: (i32, i32),
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

// Runs `f` on the app unless it's already in use further up the stack (a
// message sent synchronously while handling another); those fall back to
// default handling.
fn with_app<R>(f: impl FnOnce(&mut App) -> Option<R>) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().and_then(f)))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn xy(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xffff) as u16 as i16 as f32, ((lp.0 >> 16) & 0xffff) as u16 as i16 as f32)
}

fn colorref(c: Rgb) -> COLORREF {
    COLORREF(c.colorref())
}

fn system_dark() -> bool {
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

unsafe fn create_fonts(scale: f32) -> Fonts {
    let font = |px: f32, face: PCWSTR| {
        CreateFontW(
            -(px * scale).round() as i32,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            0,
            face,
        )
    };
    Fonts { ui: font(12.0, w!("Segoe UI")), icons: font(15.0, w!("Segoe MDL2 Assets")) }
}

pub fn run(cfg: Config, args: Args) -> Result<()> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_WIN95_CLASSES,
        });
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        let icon = LoadIconW(None, IDI_APPLICATION)?;
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: hinst,
            hCursor: cursor,
            hIcon: icon,
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        });
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(video_proc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: VIDEO_CLASS,
            ..Default::default()
        });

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
            hinst,
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        // 460 x 960 at 100%, kept inside the screen's work area.
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut RECT as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let height = ((960.0 * scale) as i32).min(((work.bottom - work.top) as f32 * 0.95) as i32);
        let width = (460.0 * scale) as i32;
        let _ = SetWindowPos(hwnd, None, work.left + ((work.right - work.left) - width) / 2, work.top + ((work.bottom - work.top) - height) / 2, width, height, SWP_NOZORDER);

        let child = |class: PCWSTR, style: WINDOW_STYLE, id: i32| {
            CreateWindowExW(WINDOW_EX_STYLE(0), class, None, WS_CHILD | WS_VISIBLE | style, 0, 0, 10, 10, hwnd, HMENU(id as isize as *mut c_void), hinst, None)
        };
        let combo = child(w!("COMBOBOX"), WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), ID_DEVICE)?;
        let button = |id| child(w!("BUTTON"), WINDOW_STYLE(BS_OWNERDRAW as u32), id);
        let buttons = [button(ID_HOME)?, button(ID_DARK)?, button(ID_SHOT)?, button(ID_PASTE)?];
        let video = child(VIDEO_CLASS, WS_CLIPSIBLINGS, 0)?;

        // Tooltips for the icon buttons.
        let tip = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP), CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, hwnd, None, hinst, None)?;
        for (b, text) in buttons.iter().zip(["Home (Ctrl+Shift+H)", "Toggle dark mode", "Screenshot (Ctrl+S)", "Paste text from Windows (Ctrl+V)"]) {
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

        let (tx, events) = channel();
        let ui = UiSink::new(tx, hwnd);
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
        let video_tx = video::spawn(video, overlay.clone(), stats.clone(), ui.clone());
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
        let client = net::http_client(&cfg);
        let input_tx = net::spawn_input_poster(rt.handle(), cfg.clone(), client.clone(), ui.clone());

        let app = App {
            hwnd,
            video,
            combo,
            buttons,
            cfg,
            rt,
            client,
            ui,
            events,
            video_tx,
            overlay,
            stats,
            input_tx,
            scale,
            theme,
            fonts: create_fonts(scale),
            list_brush: HBRUSH::default(),
            devices: Vec::new(),
            udid: None,
            want_device: args.device.clone(),
            asked_device: None,
            restart_on_refresh: false,
            quality: args.quality.clone().unwrap_or_else(|| "balanced".into()),
            mac: Mac::Connecting,
            started: false,
            mode: Mode::None,
            gen: 0,
            live: None,
            live_opened: false,
            live_fatal: None,
            fallback: None,
            points: None,
            frame: (0, 0),
            landscape: None,
            has_picture: false,
            press: None,
            pending_move: None,
            last_move: Instant::now(),
            wheel: Wheel::default(),
            typed: String::new(),
            side_down: None,
            sim_dark: theme.dark,
            status: "Connecting to the Mac…".into(),
            dot: Dot::Idle,
            mode_label: String::new(),
            fps_label: String::new(),
            video_size: (0, 0),
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| {
            a.apply_fonts();
            a.apply_theme();
            a.layout();
            a.start();
            Some(())
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(video);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(app) = APP.with(|a| a.borrow_mut().take()) {
            let _ = app.video_tx.send(VideoCmd::Quit);
            drop(app.live);
            drop(app.fallback);
            app.rt.shutdown_background();
        }
        Ok(())
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    if let Some(r) = with_app(|a| unsafe { a.on_main(msg, wp, lp) }) {
        return r;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

extern "system" fn video_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if let Some(r) = with_app(|a| unsafe { a.on_video_msg(msg, wp, lp) }) {
        return r;
    }
    if msg == WM_PAINT {
        unsafe {
            let _ = ValidateRect(hwnd, None);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl App {
    // ---- window ---------------------------------------------------------------

    fn toolbar_h(&self) -> i32 {
        (46.0 * self.scale).round() as i32
    }

    fn footer_h(&self) -> i32 {
        (28.0 * self.scale).round() as i32
    }

    fn client(&self) -> (i32, i32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (rc.right, rc.bottom)
    }

    unsafe fn layout(&mut self) {
        let (cw, ch) = self.client();
        let s = self.scale;
        let (tb, ft) = (self.toolbar_h(), self.footer_h());
        let pad = (8.0 * s) as i32;
        let bh = (30.0 * s) as i32;
        let bw = (34.0 * s) as i32;
        let gap = (6.0 * s) as i32;
        let y = (tb - bh) / 2;
        let mut x = cw - pad;
        for b in self.buttons.iter().rev() {
            x -= bw;
            let _ = MoveWindow(*b, x, y, bw, bh, true);
            x -= gap;
        }
        let _ = MoveWindow(self.combo, pad, y, (x - pad).max(60), (320.0 * s) as i32, true);
        SendMessageW(self.combo, CB_SETITEMHEIGHT, WPARAM(usize::MAX), LPARAM((bh - (8.0 * s) as i32) as isize));
        let vh = (ch - tb - ft).max(1);
        let _ = MoveWindow(self.video, 0, tb, cw, vh, true);
        if (cw, vh) != self.video_size {
            self.video_size = (cw, vh);
            let _ = self.video_tx.send(VideoCmd::Resize(cw.max(1) as u32, vh as u32));
        }
        let _ = InvalidateRect(self.hwnd, None, false);
    }

    unsafe fn apply_fonts(&mut self) {
        for f in [self.fonts.ui, self.fonts.icons] {
            let _ = DeleteObject(f);
        }
        self.fonts = create_fonts(self.scale);
        SendMessageW(self.combo, WM_SETFONT, WPARAM(self.fonts.ui.0 as usize), LPARAM(1));
    }

    unsafe fn apply_theme(&mut self) {
        self.theme = Theme::new(system_dark());
        let dark = BOOL::from(self.theme.dark);
        let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const BOOL as *const c_void, std::mem::size_of::<BOOL>() as u32);
        let _ = SetWindowTheme(self.combo, if self.theme.dark { w!("DarkMode_CFD") } else { w!("CFD") }, None);
        if !self.list_brush.is_invalid() {
            let _ = DeleteObject(self.list_brush);
        }
        self.list_brush = CreateSolidBrush(colorref(self.theme.panel));
        self.overlay.lock().unwrap().theme = self.theme;
        self.redraw();
        let _ = InvalidateRect(self.hwnd, None, true);
        for b in self.buttons {
            let _ = InvalidateRect(b, None, true);
        }
        let _ = InvalidateRect(self.combo, None, true);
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

    fn toast(&self, text: impl Into<String>, err: bool) {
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

    fn device_name(&self) -> String {
        self.udid
            .as_ref()
            .and_then(|u| self.devices.iter().find(|d| &d.udid == u))
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "simulator".into())
    }

    fn layout_now(&self) -> Layout {
        let ov = self.overlay.lock().unwrap();
        Layout::compute(self.video_size.0 as f32, self.video_size.1 as f32, self.frame, ov.is_pad, self.scale)
    }

    unsafe fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(self.hwnd, &mut ps);
        let (cw, ch) = self.client();
        let t = self.theme;
        let (tb, ft) = (self.toolbar_h(), self.footer_h());
        let fill = |r: RECT, c: Rgb| {
            let b = CreateSolidBrush(colorref(c));
            FillRect(hdc, &r, b);
            let _ = DeleteObject(b);
        };
        fill(RECT { left: 0, top: 0, right: cw, bottom: tb }, t.panel);
        fill(RECT { left: 0, top: tb - 1, right: cw, bottom: tb }, t.line);
        fill(RECT { left: 0, top: ch - ft, right: cw, bottom: ch }, t.panel);
        fill(RECT { left: 0, top: ch - ft, right: cw, bottom: ch - ft + 1 }, t.line);

        let s = self.scale;
        let old_font = SelectObject(hdc, self.fonts.ui);
        SetBkMode(hdc, TRANSPARENT);
        let pad = (10.0 * s) as i32;
        let mid = ch - ft / 2;
        let d = (8.0 * s) as i32;
        let dot = match self.dot {
            Dot::Live => t.ok,
            Dot::Err => t.danger,
            Dot::Idle => t.muted,
        };
        let brush = CreateSolidBrush(colorref(dot));
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let _ = Ellipse(hdc, pad, mid - d / 2, pad + d + 1, mid + d / 2 + 1);
        SelectObject(hdc, old_brush);
        let _ = DeleteObject(brush);

        // Right side: fps, then the mode badge to its left.
        SetTextColor(hdc, colorref(t.muted));
        let mut right = cw - pad;
        if !self.fps_label.is_empty() {
            let mut text = wide(&self.fps_label);
            let mut r = RECT { left: 0, top: ch - ft, right, bottom: ch };
            DrawTextW(hdc, &mut text, &mut r, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(hdc, &text[..text.len() - 1], &mut size);
            right -= size.cx + pad;
        }
        if !self.mode_label.is_empty() {
            let text16 = wide(&self.mode_label);
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(hdc, &text16[..text16.len() - 1], &mut size);
            let (bw, bh) = (size.cx + (12.0 * s) as i32, size.cy + (2.0 * s) as i32);
            let badge = RECT { left: right - bw, top: mid - bh / 2, right, bottom: mid + bh / 2 };
            let pen = CreatePen(PS_SOLID, 1, colorref(t.line));
            SelectObject(hdc, pen);
            SelectObject(hdc, GetStockObject(NULL_BRUSH));
            let rr = (6.0 * s) as i32;
            let _ = RoundRect(hdc, badge.left, badge.top, badge.right, badge.bottom, rr, rr);
            SelectObject(hdc, GetStockObject(NULL_PEN));
            let _ = DeleteObject(pen);
            let mut text = text16;
            let mut r = badge;
            DrawTextW(hdc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            right = badge.left - pad;
        }
        let mut text = wide(&self.status);
        let mut r = RECT { left: pad + d + (8.0 * s) as i32, top: ch - ft, right, bottom: ch };
        DrawTextW(hdc, &mut text, &mut r, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_font);
        let _ = EndPaint(self.hwnd, &ps);
    }

    unsafe fn draw_button(&self, di: &DRAWITEMSTRUCT) {
        let t = self.theme;
        let hdc = di.hDC;
        let pressed = di.itemState.0 & ODS_SELECTED.0 != 0;
        let bg = CreateSolidBrush(colorref(if pressed { t.bg } else { t.panel }));
        FillRect(hdc, &di.rcItem, bg);
        let _ = DeleteObject(bg);
        let pen = CreatePen(PS_SOLID, 1, colorref(t.line));
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let r = (12.0 * self.scale) as i32;
        let rc = di.rcItem;
        let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, r, r);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(pen);
        // Segoe MDL2 Assets glyphs: Home, QuietHours (moon), Camera, Paste.
        let glyph = match di.CtlID as i32 {
            ID_HOME => "\u{E80F}",
            ID_DARK => "\u{E708}",
            ID_SHOT => "\u{E722}",
            _ => "\u{E77F}",
        };
        let old_font = SelectObject(hdc, self.fonts.icons);
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, colorref(if pressed { t.accent } else { t.text }));
        let mut text = wide(glyph);
        let mut rc = di.rcItem;
        DrawTextW(hdc, &mut text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(hdc, old_font);
    }

    unsafe fn on_main(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_EVENT => {
                while let Ok(ev) = self.events.try_recv() {
                    self.on_event(ev);
                }
                Some(LRESULT(0))
            }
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
            WM_CTLCOLORLISTBOX | WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as *mut c_void);
                SetTextColor(hdc, colorref(self.theme.text));
                SetBkColor(hdc, colorref(self.theme.panel));
                Some(LRESULT(self.list_brush.0 as isize))
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xffff) as i32;
                let code = ((wp.0 >> 16) & 0xffff) as u32;
                match (id, code) {
                    (ID_DEVICE, CBN_SELCHANGE) => {
                        let i = SendMessageW(self.combo, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                        if let Some(d) = self.devices.get(i as usize).cloned() {
                            self.connect(d.udid);
                        }
                        let _ = SetFocus(self.video);
                    }
                    (ID_HOME, _) => self.press_button("HOME"),
                    (ID_DARK, _) => self.toggle_appearance(),
                    (ID_SHOT, _) => self.screenshot(),
                    (ID_PASTE, _) => self.paste(),
                    _ => return None,
                }
                if id != ID_DEVICE {
                    let _ = SetFocus(self.video);
                }
                Some(LRESULT(0))
            }
            WM_TIMER => {
                self.on_timer(wp.0);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                self.on_wheel(msg == WM_MOUSEHWHEEL, wp, lp);
                Some(LRESULT(0))
            }
            WM_COPYDATA => {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == COPYDATA_ARGS && !cds.lpData.is_null() {
                    let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
                        self.on_args(&v);
                    }
                }
                Some(LRESULT(1))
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
                self.apply_fonts();
                self.overlay.lock().unwrap().scale = self.scale;
                self.layout();
                self.redraw();
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                mmi.ptMinTrackSize = POINT { x: (320.0 * self.scale) as i32, y: (520.0 * self.scale) as i32 };
                Some(LRESULT(0))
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

    // A second `devbridge view` handed us its arguments: come to the front and
    // refresh, keeping the Mac connection and a working stream as they are.
    unsafe fn bring_to_front(&self) {
        if IsIconic(self.hwnd).as_bool() {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(self.hwnd).as_bool() && GetForegroundWindow() == self.hwnd {
            return;
        }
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

    unsafe fn on_args(&mut self, v: &Value) {
        self.bring_to_front();
        let _ = SetFocus(self.video);
        if let Some(query) = v["device"].as_str() {
            self.asked_device = Some(query.to_string());
        }
        let quality_changed = matches!(v["quality"].as_str(), Some(q) if q != self.quality);
        if let Some(q) = v["quality"].as_str() {
            self.quality = q.to_string();
        }
        // Quality is fixed per stream, and a fallback view deserves a fresh try at
        // the live view; a working live view on the same device is left alone.
        self.restart_on_refresh |= quality_changed || self.mode == Mode::Fallback;
        if self.mac != Mac::Online {
            // The device list reloads, and the asked-for device is picked, once the Mac is back.
            return;
        }
        // Picks up newly booted or added simulators, and switches device if one was asked for.
        self.load_devices();
        self.redraw();
    }

    // ---- connection state --------------------------------------------------------

    fn start(&mut self) {
        let (cfg, ui) = (self.cfg.clone(), self.ui.clone());
        self.rt.spawn(net::session_task(cfg, ui));
        unsafe {
            SetTimer(self.hwnd, T_STATS, 1000, None);
        }
    }

    fn load_devices(&self) {
        let (client, cfg, ui) = (self.client.clone(), self.cfg.clone(), self.ui.clone());
        self.rt.spawn(async move {
            let r = net::get_devices(&client, &cfg).await;
            ui.send(UiEvent::Devices(r));
        });
    }

    unsafe fn on_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Mac(state) => self.on_mac(state),
            UiEvent::Devices(Ok(list)) => self.on_devices(list),
            UiEvent::Devices(Err(e)) => {
                self.placeholder(e.clone());
                self.set_status(format!("Couldn't list simulators: {e}"), Dot::Err);
            }
            UiEvent::Live { gen, ev } if gen == self.gen && self.mode == Mode::Live => self.on_live(ev),
            UiEvent::FallbackError { gen, msg } if gen == self.gen && self.mode == Mode::Fallback && self.mac == Mac::Online => {
                self.set_status(format!("Disconnected: {msg}. Retrying…"), Dot::Err);
            }
            UiEvent::Toast(text, err) => self.toast(text, err),
            UiEvent::Video(v) => self.on_video(v),
            _ => {}
        }
    }

    unsafe fn on_mac(&mut self, state: MacState) {
        match state {
            MacState::Online => {
                let was = self.mac;
                self.mac = Mac::Online;
                {
                    let mut ov = self.overlay.lock().unwrap();
                    ov.banner = None;
                    ov.offline = false;
                }
                self.redraw();
                if !self.started {
                    self.started = true;
                    self.load_devices();
                } else if was != Mac::Online {
                    self.toast("Reconnected to the Mac", false);
                    self.load_devices();
                }
            }
            MacState::Offline(msg) | MacState::Refused(msg) if self.mac == Mac::Refused => {
                let _ = msg;
            }
            MacState::Offline(msg) => self.lost(false, msg),
            MacState::Refused(msg) => self.lost(true, msg),
        }
    }

    unsafe fn lost(&mut self, refused: bool, msg: String) {
        self.mac = if refused { Mac::Refused } else { Mac::Offline };
        self.stop_streams();
        self.cancel_press();
        // Pooled connections may have died with the network; start clean.
        self.client = net::http_client(&self.cfg);
        self.input_tx = net::spawn_input_poster(self.rt.handle(), self.cfg.clone(), self.client.clone(), self.ui.clone());
        {
            let mut ov = self.overlay.lock().unwrap();
            ov.offline = true;
            ov.touch = None;
            ov.banner = Some(if refused { msg.clone() } else { format!("{msg} Reconnecting…") });
        }
        self.set_status(if refused { "Not allowed by the Mac" } else { "Mac disconnected · reconnecting…" }, Dot::Err);
        if !self.has_picture {
            self.placeholder(if refused { msg } else { "Waiting for the Mac…".into() });
        }
        self.redraw();
    }

    fn match_device(&self, query: &str) -> Option<Device> {
        let q = query.to_lowercase();
        self.devices
            .iter()
            .find(|d| d.udid.to_lowercase() == q)
            .or_else(|| self.devices.iter().find(|d| d.name.to_lowercase() == q))
            .or_else(|| self.devices.iter().find(|d| d.name.to_lowercase().contains(&q)))
            .cloned()
    }

    unsafe fn select_in_combo(&self, udid: &str) {
        if let Some(i) = self.devices.iter().position(|d| d.udid == udid) {
            SendMessageW(self.combo, CB_SETCURSEL, WPARAM(i), LPARAM(0));
        }
    }

    unsafe fn on_devices(&mut self, list: Vec<Device>) {
        self.devices = list;
        SendMessageW(self.combo, CB_RESETCONTENT, WPARAM(0), LPARAM(0));
        for d in &self.devices {
            let label = format!("{} · {}{}", d.name, d.runtime, if d.state == "Booted" { " · running" } else { "" });
            let text = wide(&label);
            SendMessageW(self.combo, CB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
        }
        // A device asked for by a second `devbridge view` wins once.
        let asked = self.asked_device.take();
        let asked_match = asked.as_deref().and_then(|q| self.match_device(q)).map(|d| d.udid);
        if let (Some(q), None) = (&asked, &asked_match) {
            self.toast(format!("No simulator matches \"{q}\""), true);
        }
        let keep = self.udid.clone().filter(|u| self.devices.iter().any(|d| &d.udid == u));
        let pick = asked_match
            .or(keep)
            .or_else(|| self.want_device.as_deref().and_then(|q| self.match_device(q)).map(|d| d.udid))
            .or_else(|| self.devices.iter().find(|d| d.state == "Booted").map(|d| d.udid.clone()))
            .or_else(|| self.devices.iter().find(|d| d.name.starts_with("iPhone")).map(|d| d.udid.clone()))
            .or_else(|| self.devices.first().map(|d| d.udid.clone()));
        match pick {
            Some(udid) => {
                self.select_in_combo(&udid);
                let restart = std::mem::take(&mut self.restart_on_refresh);
                if self.udid.as_deref() != Some(udid.as_str()) {
                    self.connect(udid);
                } else if restart || !self.stream_active() {
                    // Same device: swap the stream underneath and keep showing the
                    // last picture until the new one arrives.
                    self.live = None;
                    self.fallback = None;
                    let _ = KillTimer(self.hwnd, T_LIVE_RETRY);
                    self.start_live();
                }
                // Otherwise it's a refresh: the connection and stream stay as they are.
            }
            None => {
                self.placeholder("No iOS simulators on the Mac.");
                self.set_status("No simulators", Dot::Err);
            }
        }
    }

    unsafe fn stop_streams(&mut self) {
        self.live = None;
        self.fallback = None;
        let _ = KillTimer(self.hwnd, T_LIVE_RETRY);
    }

    unsafe fn connect(&mut self, udid: String) {
        self.stop_streams();
        self.cancel_press();
        self.udid = Some(udid);
        self.gen += 1;
        let _ = self.video_tx.send(VideoCmd::Reset { gen: self.gen });
        self.frame = (0, 0);
        self.landscape = None;
        self.has_picture = false;
        self.points = None;
        let name = self.device_name();
        {
            let mut ov = self.overlay.lock().unwrap();
            ov.show_phone = false;
            ov.is_pad = name.starts_with("iPad");
            ov.placeholder = Some(format!("Connecting to {name}…"));
        }
        self.redraw();
        self.start_live();
    }

    fn start_live(&mut self) {
        let Some(udid) = self.udid.clone() else { return };
        self.fallback = None;
        self.mode = Mode::Live;
        self.mode_label = "Live".into();
        self.live_opened = false;
        self.live_fatal = None;
        self.live = Some(net::spawn_live(self.rt.handle(), self.cfg.clone(), udid, self.quality.clone(), self.gen, self.ui.clone(), self.video_tx.clone()));
        if !self.has_picture {
            self.set_status(format!("Connecting to {}…", self.device_name()), Dot::Idle);
        }
    }

    fn start_fallback(&mut self, reason: &str) {
        let Some(udid) = self.udid.clone() else { return };
        self.live = None;
        self.mode = Mode::Fallback;
        self.mode_label = "Fallback".into();
        self.fallback = Some(net::spawn_fallback(self.rt.handle(), self.cfg.clone(), self.client.clone(), udid, self.gen, self.ui.clone(), self.video_tx.clone()));
        self.set_status(format!("{} · fallback view ({reason})", self.device_name()), Dot::Idle);
    }

    fn send_live(&self, v: Value) {
        if let Some(l) = &self.live {
            l.send(&v);
        }
    }

    unsafe fn on_live(&mut self, ev: LiveEvent) {
        match ev {
            LiveEvent::Opened => self.live_opened = true,
            LiveEvent::Text(v) => {
                let msg = v["msg"].as_str().unwrap_or_default().to_string();
                match v["t"].as_str().unwrap_or_default() {
                    "info" => {
                        let (w, h) = (v["points"]["w"].as_f64().unwrap_or(0.0), v["points"]["h"].as_f64().unwrap_or(0.0));
                        self.points = (w > 0.0 && h > 0.0).then_some((w, h));
                        if !self.has_picture {
                            self.set_status(format!("{} · waiting for the screen", self.device_name()), Dot::Live);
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
                    return self.lost(true, reason);
                }
                if code == 4000 || self.mac != Mac::Online {
                    // The Mac is unreachable: wait for it instead of switching to the fallback view.
                    self.set_status("Mac disconnected · reconnecting…", Dot::Err);
                    SetTimer(self.hwnd, T_LIVE_RETRY, 2000, None);
                } else if self.live_fatal.is_some() || !self.live_opened {
                    let why = self.live_fatal.clone().unwrap_or_else(|| "Live view unavailable.".into());
                    self.toast(format!("{why} Using the slower fallback view."), true);
                    self.start_fallback(&why);
                } else {
                    self.set_status("Reconnecting…", Dot::Err);
                    SetTimer(self.hwnd, T_LIVE_RETRY, 1500, None);
                }
            }
        }
    }

    unsafe fn on_video(&mut self, v: VideoEvent) {
        match v {
            VideoEvent::FrameSize { gen, width, height } if gen == self.gen => {
                if (width, height) != self.frame {
                    self.frame = (width, height);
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
                let name = self.device_name();
                if self.mode == Mode::Live {
                    self.set_status(name, Dot::Live);
                } else {
                    self.set_status(format!("{name} · fallback view"), Dot::Live);
                }
            }
            VideoEvent::DecodeFailed { gen, msg } if gen == self.gen && self.mode == Mode::Live => {
                let why = format!("This PC couldn't decode the video ({msg}).");
                self.toast(format!("{why} Using the slower fallback view."), true);
                self.start_fallback(&why);
            }
            VideoEvent::InitFailed(msg) => {
                self.placeholder(format!("Couldn't start video on this PC: {msg}"));
                self.set_status("Video unavailable", Dot::Err);
            }
            _ => {}
        }
    }

    unsafe fn on_timer(&mut self, id: usize) {
        match id {
            T_STATS => {
                let fps = self.stats.presented.swap(0, std::sync::atomic::Ordering::Relaxed);
                let ms = self.stats.decode_us.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
                let label = if !self.has_picture || self.mac != Mac::Online {
                    String::new()
                } else if self.mode == Mode::Live {
                    format!("{fps} fps · {ms:.1} ms")
                } else {
                    format!("{fps} fps")
                };
                if label != self.fps_label {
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
                self.flush_wheel();
            }
            T_LIVE_RETRY => {
                let _ = KillTimer(self.hwnd, T_LIVE_RETRY);
                if self.mode == Mode::Live && self.mac == Mac::Online && self.live.is_none() {
                    self.start_live();
                }
            }
            T_TYPED => {
                let _ = KillTimer(self.hwnd, T_TYPED);
                self.flush_typed();
            }
            _ => {}
        }
    }

    // ---- input ------------------------------------------------------------------

    fn fallback_input(&self, mut ev: Value) {
        if let Some(u) = &self.udid {
            ev["device"] = json!(u);
            let _ = self.input_tx.send(ev);
        }
    }

    fn press_button(&mut self, name: &str) {
        if self.mac != Mac::Online {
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
        self.fallback_input(json!({ "kind": "button", "button": mapped }));
    }

    unsafe fn cancel_press(&mut self) {
        if let Some(p) = self.press.take() {
            if self.mode == Mode::Live {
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

    unsafe fn on_video_msg(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                let _ = ValidateRect(self.video, None);
                self.redraw();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let _ = SetFocus(self.video);
                let (x, y) = xy(lp);
                if self.mac != Mac::Online || !self.has_picture {
                    return Some(LRESULT(0));
                }
                let l = self.layout_now();
                match l.button_at(x, y, self.scale) {
                    Some(HwButton::Side) => self.side_down = Some(Instant::now()),
                    Some(HwButton::VolumeUp) => self.press_button("VOLUME_UP"),
                    Some(HwButton::VolumeDown) => self.press_button("VOLUME_DOWN"),
                    None => {
                        SetCapture(self.video);
                        let (nx, ny) = l.normalize(x, y);
                        self.press = Some(Press { nx, ny, x, y, at: Instant::now() });
                        self.overlay.lock().unwrap().touch = Some((x, y));
                        self.redraw();
                        if self.mode == Mode::Live {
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
                    if self.mode == Mode::Live {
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
                        self.press_button("SIDE_BUTTON");
                    }
                    return Some(LRESULT(0));
                }
                if let Some(p) = self.press.take() {
                    let (x, y) = xy(lp);
                    let (nx, ny) = self.layout_now().normalize(x, y);
                    self.overlay.lock().unwrap().touch = None;
                    self.redraw();
                    if self.mode == Mode::Live {
                        let _ = KillTimer(self.hwnd, T_MOVE);
                        self.pending_move = None;
                        self.send_live(json!({ "t": "touch", "p": "move", "x": nx, "y": ny }));
                        self.send_live(json!({ "t": "touch", "p": "up", "x": nx, "y": ny }));
                    } else {
                        let ms = p.at.elapsed().as_millis() as u64;
                        let dist = ((x - p.x).powi(2) + (y - p.y).powi(2)).sqrt() / self.scale;
                        if dist < 8.0 {
                            if ms < 450 {
                                self.fallback_input(json!({ "kind": "tap", "nx": p.nx, "ny": p.ny }));
                            } else {
                                self.fallback_input(json!({ "kind": "longpress", "nx": p.nx, "ny": p.ny, "ms": ms }));
                            }
                        } else {
                            self.fallback_input(json!({ "kind": "swipe", "nx": p.nx, "ny": p.ny, "nx2": nx, "ny2": ny, "ms": ms.max(80) }));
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
                self.on_wheel(msg == WM_MOUSEHWHEEL, wp, lp);
                Some(LRESULT(0))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.on_key(wp.0 as u16, lp),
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

    unsafe fn on_key(&mut self, vk: u16, lp: LPARAM) -> Option<LRESULT> {
        let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
        let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
        if alt && vk == VK_F4.0 {
            return None; // let Alt+F4 close the window
        }
        if ctrl && shift && vk == b'H' as u16 {
            self.press_button("HOME");
            return Some(LRESULT(0));
        }
        if ctrl && !shift && vk == b'S' as u16 {
            self.screenshot();
            return Some(LRESULT(0));
        }
        if ctrl && !shift && vk == b'V' as u16 {
            self.paste();
            return Some(LRESULT(0));
        }
        if self.mac != Mac::Online {
            return Some(LRESULT(0));
        }
        if self.mode == Mode::Live {
            let scan = ((lp.0 >> 16) & 0xff) as u32;
            let extended = (lp.0 >> 24) & 1 == 1;
            if let Some(code) = keys::hid_from_scancode(scan, extended) {
                // Ctrl acts as Command, so Ctrl+A/C/Z work like on a Mac keyboard.
                self.send_live(json!({ "t": "key", "code": code, "shift": shift, "meta": ctrl, "alt": alt }));
            }
            return Some(LRESULT(0));
        }
        if ctrl || alt {
            return None;
        }
        if let Some(code) = keys::fallback_key(vk) {
            self.flush_typed();
            self.fallback_input(json!({ "kind": "key", "key": code }));
            return Some(LRESULT(0));
        }
        None // becomes WM_CHAR
    }

    fn flush_typed(&mut self) {
        if !self.typed.is_empty() {
            let text = std::mem::take(&mut self.typed);
            self.fallback_input(json!({ "kind": "text", "text": text }));
        }
    }

    unsafe fn on_wheel(&mut self, horizontal: bool, wp: WPARAM, lp: LPARAM) {
        if self.mac != Mac::Online || !self.has_picture {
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

    fn flush_wheel(&mut self) {
        let wheel = std::mem::take(&mut self.wheel);
        let Some((x, y)) = wheel.at else { return };
        let l = self.layout_now();
        let (sw, sh) = (l.screen.width(), l.screen.height());
        if self.mode == Mode::Live {
            let Some((w, h)) = self.points else { return };
            let portrait = self.frame.0 <= self.frame.1;
            let (pw, ph) = if portrait { (w.min(h), w.max(h)) } else { (w.max(h), w.min(h)) };
            let dx = wheel.dx as f64 / sw as f64 * pw;
            let dy = wheel.dy as f64 / sh as f64 * ph;
            self.send_live(json!({ "t": "scroll", "x": x, "y": y, "dx": dx, "dy": dy }));
        } else {
            let clamp = |v: f32| v.clamp(-0.45, 0.45);
            let (sx, sy) = (x.clamp(0.1, 0.9), y.clamp(0.15, 0.85));
            self.fallback_input(json!({
                "kind": "swipe", "nx": sx, "ny": sy,
                "nx2": sx - clamp(wheel.dx / sw), "ny2": sy - clamp(wheel.dy / sh), "ms": 200
            }));
        }
    }

    // ---- toolbar actions -----------------------------------------------------------

    fn toggle_appearance(&mut self) {
        let Some(udid) = self.udid.clone() else { return };
        self.sim_dark = !self.sim_dark;
        let action = if self.sim_dark { "dark" } else { "light" };
        let (client, cfg, ui) = (self.client.clone(), self.cfg.clone(), self.ui.clone());
        self.rt.spawn(async move {
            match net::post_json(&client, &cfg, "/sim", json!({ "action": action, "device": udid })).await {
                Ok(()) => ui.send(UiEvent::Toast(if action == "dark" { "Dark mode".into() } else { "Light mode".into() }, false)),
                Err(e) => ui.send(UiEvent::Toast(e, true)),
            }
        });
    }

    fn screenshot(&mut self) {
        let Some(udid) = self.udid.clone() else { return };
        let file = downloads_dir().join(format!("Simulator {}.png", timestamp()));
        let (client, cfg, ui) = (self.client.clone(), self.cfg.clone(), self.ui.clone());
        self.rt.spawn(async move {
            let r = net::get_screenshot(&client, &cfg, &udid).await.and_then(|png| std::fs::write(&file, png).map_err(|e| e.to_string()));
            match r {
                Ok(()) => ui.send(UiEvent::Toast("Screenshot saved to Downloads".into(), false)),
                Err(e) => ui.send(UiEvent::Toast(format!("Screenshot failed: {e}"), true)),
            }
        });
    }

    fn paste(&mut self) {
        let Some(text) = clipboard_text(self.hwnd).filter(|t| !t.is_empty()) else {
            return self.toast("The Windows clipboard has no text", false);
        };
        let text: String = text.chars().take(2000).collect();
        if self.mode == Mode::Live {
            self.send_live(json!({ "t": "text", "text": text }));
        } else {
            self.flush_typed();
            self.fallback_input(json!({ "kind": "text", "text": text }));
        }
    }
}
