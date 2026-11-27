// The process: one connection to the Mac shared by every window, the device
// list, routing of background events to the right window, and the rules for
// one device per window (the popup, and requests from `devbridge view`).

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{channel, Receiver};

use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use windows::core::{w, Result, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::core::config::{self, Config};
use crate::core::net::{self, Device, MacState};
use crate::core::ui::{UiEvent, UiSink};
use crate::core::Request;
use super::ui::{WM_APP_DEFERRED, WM_APP_EVENT};
use super::viewer::{Viewer, VIDEO_CLASS};
use super::{COPYDATA_ARGS, HOST_CLASS, MAIN_CLASS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mac {
    Connecting,
    Online,
    Offline,
    Refused,
}

// Things a window asks the app to do, handled once the window's own code returns.
pub enum Out {
    // The device picker was clicked: show its menu.
    ShowDevices { win: u32 },
    Activated,
    DeviceChanged,
}

// State every window uses.
pub struct Shared {
    pub cfg: Config,
    pub rt: tokio::runtime::Runtime,
    pub client: reqwest::Client,
    pub input_tx: UnboundedSender<Value>,
    pub ui: UiSink,
    pub hinst: HINSTANCE,
    pub mac: Mac,
    lost_msg: String,
    pub devices: Vec<Device>,
    devices_loaded: bool,
    next_gen: Cell<u64>,
    outbox: RefCell<Vec<Out>>,
}

impl Shared {
    // Stream generations are unique across windows, so events find their window.
    pub fn next_gen(&self) -> u64 {
        self.next_gen.set(self.next_gen.get() + 1);
        self.next_gen.get()
    }

    pub fn out(&self, o: Out) {
        self.outbox.borrow_mut().push(o);
    }

    pub fn match_device(&self, query: &str) -> Option<Device> {
        let q = query.to_lowercase();
        self.devices
            .iter()
            .find(|d| d.udid.to_lowercase() == q)
            .or_else(|| self.devices.iter().find(|d| d.name.to_lowercase() == q))
            .or_else(|| self.devices.iter().find(|d| d.name.to_lowercase().contains(&q)))
            .cloned()
    }
}

enum Choice {
    ThisWindow,
    NewWindow,
    Cancel,
}

struct Ask {
    win: u32,
    udid: String,
}

struct App {
    sh: Shared,
    viewers: Vec<Viewer>,
    host: HWND,
    events: Receiver<UiEvent>,
    next_win: u32,
    started: bool,
    // `devbridge view --device …` requests waiting for the device list.
    pending: Vec<Request>,
    asks: Vec<Ask>,
    // Windows whose device menu is waiting to be shown.
    menus: Vec<u32>,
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

// Lets popup menus follow the Windows light/dark setting. Windows has no public
// call for this; uxtheme's SetPreferredAppMode (ordinal 135, "allow dark") is
// what Explorer and Notepad use. Where it's missing, menus just stay light.
unsafe fn allow_dark_menus() {
    let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else { return };
    if let Some(f) = GetProcAddress(uxtheme, PCSTR(135 as *const u8)) {
        let set_preferred_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
        set_preferred_app_mode(1);
    }
}

pub fn run(cfg: Config, req: Request) -> Result<()> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_WIN95_CLASSES,
        });
        allow_dark_menus();
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        // The embedded app icon (resource 1), loaded at the large and small sizes
        // Windows asks for, so the title bar gets the 16 px design rather than a shrunk one.
        let load_icon = |w: SYSTEM_METRICS_INDEX, h: SYSTEM_METRICS_INDEX| {
            LoadImageW(hinst, PCWSTR(1 as *const u16), IMAGE_ICON, GetSystemMetrics(w), GetSystemMetrics(h), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default()
        };
        let (icon, icon_small) = (load_icon(SM_CXICON, SM_CYICON), load_icon(SM_CXSMICON, SM_CYSMICON));
        for (class, proc, with_icon) in [
            (MAIN_CLASS, Some(main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), true),
            (VIDEO_CLASS, Some(video_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), false),
            (HOST_CLASS, Some(host_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), false),
        ] {
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: proc,
                hInstance: hinst,
                hCursor: cursor,
                hIcon: if with_icon { icon } else { HICON::default() },
                hIconSm: if with_icon { icon_small } else { HICON::default() },
                lpszClassName: class,
                ..Default::default()
            });
        }
        // Receives requests from later launches and events from background threads.
        let host = CreateWindowExW(WINDOW_EX_STYLE(0), HOST_CLASS, None, WINDOW_STYLE(0), 0, 0, 0, 0, HWND_MESSAGE, None, hinst, None)?;

        let (tx, events) = channel();
        let ui = super::ui::sink(tx, host);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
        let client = net::http_client(&cfg);
        let input_tx = net::spawn_input_poster(rt.handle(), cfg.clone(), client.clone(), ui.clone());
        let app = App {
            sh: Shared {
                cfg,
                rt,
                client,
                input_tx,
                ui,
                hinst,
                mac: Mac::Connecting,
                lost_msg: String::new(),
                devices: Vec::new(),
                devices_loaded: false,
                next_gen: Cell::new(0),
                outbox: RefCell::new(Vec::new()),
            },
            viewers: Vec::new(),
            host,
            events,
            next_win: 1,
            started: false,
            pending: Vec::new(),
            asks: Vec::new(),
            menus: Vec::new(),
        };
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|a| {
            let (cfg, ui) = (a.sh.cfg.clone(), a.sh.ui.clone());
            a.sh.rt.spawn(net::session_task(cfg, ui));
            a.open_window(req.device, req.quality, None);
            Some(())
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Some(mut app) = APP.with(|a| a.borrow_mut().take()) {
            for v in app.viewers.iter_mut() {
                v.shut_down();
            }
            let _ = std::fs::remove_file(config::windows_file());
            app.sh.rt.shutdown_background();
        }
        Ok(())
    }
}

extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_EVENT => {
            if with_app(|a| unsafe { a.drain_events() }).is_none() {
                // Busy further up the stack; try again once it's done.
                unsafe {
                    let _ = PostMessageW(hwnd, WM_APP_EVENT, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_COPYDATA => {
            let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            if cds.dwData == COPYDATA_ARGS && !cds.lpData.is_null() {
                let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
                if let Ok(v) = serde_json::from_slice::<Value>(bytes) {
                    let req = Request::from_json(&v);
                    with_app(|a| unsafe {
                        a.on_request(req);
                        a.write_state();
                        Some(())
                    });
                }
            }
            LRESULT(1)
        }
        WM_APP_DEFERRED => {
            unsafe {
                run_menus();
                run_asks();
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        with_app(|a| unsafe { a.window_destroyed(hwnd) });
        return LRESULT(0);
    }
    if let Some(r) = with_app(|a| unsafe { a.on_window(hwnd, msg, wp, lp, false) }) {
        return r;
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

extern "system" fn video_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if let Some(r) = with_app(|a| unsafe { a.on_window(hwnd, msg, wp, lp, true) }) {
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

// The device picker's menu. Like the popup below, it runs its own message loop,
// so it's shown with the app free.
unsafe fn run_menus() {
    while let Some((win, (hwnd, at, items))) = with_app(|a| {
        let win = a.menus.pop()?;
        Some((win, a.viewers.iter().find(|v| v.id == win)?.picker_menu()))
    }) {
        let Ok(menu) = CreatePopupMenu() else { return };
        if items.is_empty() {
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w!("No simulators on the Mac"));
        }
        for (i, (_, label, current)) in items.iter().enumerate() {
            let text = wide(label);
            let flags = MF_STRING | if *current { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, flags, i + 1, PCWSTR(text.as_ptr()));
        }
        let picked = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN).0, at.x, at.y, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        with_app(|a| {
            let v = a.viewers.iter().find(|v| v.id == win)?;
            v.focus_video();
            let (udid, _, current) = items.get(picked.checked_sub(1)?)?;
            if !current {
                // One device per window: the app decides (popup, or the window that already shows it).
                a.choose_device(win, udid.clone());
                a.write_state();
            }
            Some(())
        });
    }
}

// The "this window or a new one" popup. It runs its own message loop, so it's
// shown with the app free for the windows to keep working behind it.
unsafe fn run_asks() {
    while let Some((ask, parent, current, new)) = with_app(|a| {
        let ask = a.asks.pop()?;
        let v = a.viewers.iter().find(|v| v.id == ask.win)?;
        let new = a.sh.devices.iter().find(|d| d.udid == ask.udid).map(|d| d.name.clone())?;
        Some((ask, v.hwnd, v.device_name(&a.sh), new))
    }) {
        let choice = ask_where(parent, &current, &new);
        with_app(|a| {
            a.apply_choice(ask, choice);
            Some(())
        });
    }
}

unsafe fn ask_where(parent: HWND, current: &str, new: &str) -> Choice {
    let title = wide("devbridge");
    let main = wide(&format!("Open {new}?"));
    let content = wide(&format!("This window shows {current}. Each window shows one simulator."));
    let same = wide(&format!("Open in this window\nShuts down {current} on the Mac"));
    let other = wide(&format!("Open in a new window\n{current} stays open here"));
    let buttons = [
        TASKDIALOG_BUTTON { nButtonID: 1001, pszButtonText: PCWSTR(same.as_ptr()) },
        TASKDIALOG_BUTTON { nButtonID: 1002, pszButtonText: PCWSTR(other.as_ptr()) },
    ];
    let cfg = TASKDIALOGCONFIG {
        cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: parent,
        dwFlags: TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: PCWSTR(title.as_ptr()),
        pszMainInstruction: PCWSTR(main.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: 1002,
        ..Default::default()
    };
    let mut pressed = 0i32;
    if TaskDialogIndirect(&cfg, Some(&mut pressed), None, None).is_err() {
        return Choice::Cancel;
    }
    match pressed {
        1001 => Choice::ThisWindow,
        1002 => Choice::NewWindow,
        _ => Choice::Cancel,
    }
}

impl App {
    fn index_of(&self, hwnd: HWND, video: bool) -> Option<usize> {
        self.viewers.iter().position(|v| if video { v.is_video(hwnd) } else { v.hwnd == hwnd })
    }

    fn by_id(&mut self, win: u32) -> Option<&mut Viewer> {
        self.viewers.iter_mut().find(|v| v.id == win)
    }

    fn recent(&self) -> Option<usize> {
        (0..self.viewers.len()).max_by_key(|&i| self.viewers[i].last_active.get())
    }

    // Devices shown by windows other than `except`.
    fn taken_except(&self, except: u32) -> Vec<String> {
        self.viewers.iter().filter(|v| v.id != except).filter_map(|v| v.udid.clone()).collect()
    }

    unsafe fn on_window(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, video: bool) -> Option<LRESULT> {
        let i = self.index_of(hwnd, video)?;
        let sh = &self.sh;
        let v = &mut self.viewers[i];
        let r = if video { v.on_video_msg(sh, msg, wp, lp) } else { v.on_main(sh, msg, wp, lp) };
        self.process_outbox();
        r
    }

    unsafe fn window_destroyed(&mut self, hwnd: HWND) -> Option<()> {
        let i = self.index_of(hwnd, false)?;
        let mut v = self.viewers.remove(i);
        // Saved by a background task, which finishes if other windows keep the app running.
        v.finish_recording(&self.sh);
        v.shut_down();
        if self.viewers.is_empty() {
            PostQuitMessage(0);
        } else {
            self.refresh_lists();
        }
        self.write_state();
        Some(())
    }

    unsafe fn process_outbox(&mut self) {
        let outs: Vec<Out> = self.sh.outbox.borrow_mut().drain(..).collect();
        for o in outs {
            match o {
                Out::Activated => self.write_state(),
                Out::DeviceChanged => {
                    self.refresh_lists();
                    self.write_state();
                }
                Out::ShowDevices { win } => {
                    self.menus.push(win);
                    let _ = PostMessageW(self.host, WM_APP_DEFERRED, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    // Updates every window's device list ("open in another window" labels).
    unsafe fn refresh_lists(&mut self) {
        for i in 0..self.viewers.len() {
            let taken = self.taken_except(self.viewers[i].id);
            self.viewers[i].fill_picker(&self.sh, &taken);
        }
    }

    // A window's device list was set to `udid`.
    unsafe fn choose_device(&mut self, win: u32, udid: String) {
        if let Some(other) = self.viewers.iter().find(|v| v.id != win && v.udid.as_deref() == Some(udid.as_str())) {
            // Already open: go to that window instead.
            other.bring_to_front();
            if let Some(v) = self.viewers.iter().find(|v| v.id == win) {
                v.sync_picker();
            }
            return;
        }
        let Some(v) = self.by_id(win) else { return };
        if v.udid.is_none() {
            // Nothing showing yet: no question to ask.
            let sh = &self.sh;
            let v = self.viewers.iter_mut().find(|v| v.id == win).unwrap();
            v.replace_with(sh, udid);
            return self.process_outbox();
        }
        self.asks.push(Ask { win, udid });
        let _ = PostMessageW(self.host, WM_APP_DEFERRED, WPARAM(0), LPARAM(0));
    }

    unsafe fn apply_choice(&mut self, ask: Ask, choice: Choice) {
        let Some(i) = self.viewers.iter().position(|v| v.id == ask.win) else { return };
        // The device may have opened elsewhere while the popup was up.
        if let Some(other) = self.viewers.iter().find(|v| v.udid.as_deref() == Some(ask.udid.as_str())) {
            other.bring_to_front();
            let v = &self.viewers[i];
            v.sync_picker();
            return;
        }
        match choice {
            Choice::ThisWindow => {
                let sh = &self.sh;
                self.viewers[i].replace_with(sh, ask.udid);
                self.viewers[i].bring_to_front();
            }
            Choice::NewWindow => {
                let v = &self.viewers[i];
                v.sync_picker();
                let near = v.hwnd;
                let quality = None;
                self.open_window(Some(ask.udid), quality, Some(near));
            }
            Choice::Cancel => {
                let v = &self.viewers[i];
                v.sync_picker();
            }
        }
        self.process_outbox();
        self.write_state();
    }

    unsafe fn open_window(&mut self, device: Option<String>, quality: Option<String>, near: Option<HWND>) {
        let id = self.next_win;
        self.next_win += 1;
        let quality = quality.unwrap_or_else(|| "balanced".into());
        match Viewer::create(&self.sh, id, device, quality, near) {
            Ok(mut v) => {
                match self.sh.mac {
                    Mac::Online if self.sh.devices_loaded => {
                        let taken: Vec<String> = self.viewers.iter().filter_map(|v| v.udid.clone()).collect();
                        v.on_devices(&self.sh, &taken);
                    }
                    Mac::Offline => v.on_mac_lost(false, &self.sh.lost_msg),
                    Mac::Refused => v.on_mac_lost(true, &self.sh.lost_msg),
                    _ => {}
                }
                v.bring_to_front();
                self.viewers.push(v);
            }
            Err(e) => {
                let msg = format!("Couldn't open a window: {}", e.message());
                match self.recent() {
                    Some(r) => self.viewers[r].toast(msg, true),
                    None => super::error_box(&msg),
                }
            }
        }
        self.process_outbox();
        self.write_state();
    }

    // A later `devbridge view`.
    unsafe fn on_request(&mut self, req: Request) -> Option<()> {
        let Some(r) = self.recent() else {
            self.open_window(req.device, req.quality, None);
            return Some(());
        };
        let Some(query) = req.device.clone() else {
            // No device: the most recently used window comes forward and refreshes.
            self.viewers[r].refresh(req.quality.as_deref());
            self.viewers[r].bring_to_front();
            self.load_devices();
            return Some(());
        };
        if !self.sh.devices_loaded {
            self.viewers[r].bring_to_front();
            self.pending.push(req);
            return Some(());
        }
        let Some(device) = self.sh.match_device(&query) else {
            self.viewers[r].toast(format!("No simulator matches \"{query}\""), true);
            self.viewers[r].bring_to_front();
            return Some(());
        };
        if let Some(v) = self.viewers.iter_mut().find(|v| v.udid.as_deref() == Some(device.udid.as_str())) {
            v.refresh(req.quality.as_deref());
            v.bring_to_front();
            self.load_devices();
            return Some(());
        }
        match req.action.as_deref() {
            Some("new") => {
                let near = self.viewers[r].hwnd;
                self.open_window(Some(device.udid), req.quality, Some(near));
            }
            Some("replace") => {
                let sh = &self.sh;
                let v = &mut self.viewers[r];
                v.refresh(req.quality.as_deref());
                v.replace_with(sh, device.udid);
                v.bring_to_front();
                self.process_outbox();
            }
            _ => {
                self.viewers[r].bring_to_front();
                let win = self.viewers[r].id;
                self.choose_device(win, device.udid);
            }
        }
        Some(())
    }

    fn load_devices(&self) {
        let (client, cfg, ui) = (self.sh.client.clone(), self.sh.cfg.clone(), self.sh.ui.clone());
        self.sh.rt.spawn(async move {
            let r = net::get_devices(&client, &cfg).await;
            ui.send(UiEvent::Devices(r));
        });
    }

    unsafe fn drain_events(&mut self) -> Option<()> {
        while let Ok(ev) = self.events.try_recv() {
            self.on_event(ev);
        }
        self.process_outbox();
        Some(())
    }

    unsafe fn on_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Mac(state) => self.on_mac(state),
            UiEvent::Devices(Ok(list)) => {
                self.sh.devices = list;
                self.sh.devices_loaded = true;
                // One at a time, so a new window picks a device no other window has.
                for i in 0..self.viewers.len() {
                    let taken = self.taken_except(self.viewers[i].id);
                    self.viewers[i].on_devices(&self.sh, &taken);
                }
                self.refresh_lists();
                for req in std::mem::take(&mut self.pending) {
                    self.on_request(req);
                }
                self.write_state();
            }
            UiEvent::Devices(Err(e)) => {
                for v in self.viewers.iter_mut() {
                    v.on_devices_error(&e);
                }
            }
            UiEvent::Live { gen, ev } => {
                let sh = &self.sh;
                let refused = self.viewers.iter_mut().find(|v| v.gen == gen).and_then(|v| v.on_live(sh, ev));
                if let Some(reason) = refused {
                    self.on_mac(MacState::Refused(reason));
                }
            }
            UiEvent::FallbackError { gen, msg } => {
                let sh = &self.sh;
                if let Some(v) = self.viewers.iter_mut().find(|v| v.gen == gen) {
                    v.on_fallback_error(sh, &msg);
                }
            }
            UiEvent::Toast { win, text, err } => {
                let i = win.and_then(|w| self.viewers.iter().position(|v| v.id == w)).or_else(|| self.recent());
                if let Some(i) = i {
                    self.viewers[i].toast(text, err);
                }
            }
            UiEvent::Video { win, ev } => {
                let sh = &self.sh;
                if let Some(v) = self.viewers.iter_mut().find(|v| v.id == win) {
                    v.on_video(sh, ev);
                }
            }
            UiEvent::RecordingEnded { win } => {
                if let Some(v) = self.by_id(win) {
                    v.recording_ended();
                }
            }
            UiEvent::Pasteboard { win, text, copied } => {
                if let Some(v) = self.by_id(win) {
                    v.on_pasteboard(text, copied);
                }
            }
            // Requests arrive as WM_COPYDATA here.
            UiEvent::Request(req) => {
                self.on_request(req);
                self.write_state();
            }
        }
    }

    unsafe fn on_mac(&mut self, state: MacState) {
        match state {
            MacState::Online => {
                let was = self.sh.mac;
                self.sh.mac = Mac::Online;
                for v in self.viewers.iter_mut() {
                    v.on_mac_online(was);
                }
                if !self.started || was != Mac::Online {
                    self.started = true;
                    self.load_devices();
                }
            }
            MacState::Offline(_) | MacState::Refused(_) if self.sh.mac == Mac::Refused => {}
            state @ (MacState::Offline(_) | MacState::Refused(_)) => {
                let refused = matches!(state, MacState::Refused(_));
                let (MacState::Offline(msg) | MacState::Refused(msg)) = state else { unreachable!() };
                self.sh.mac = if refused { Mac::Refused } else { Mac::Offline };
                self.sh.lost_msg = msg.clone();
                // Pooled connections may have died with the network; start clean.
                self.sh.client = net::http_client(&self.sh.cfg);
                self.sh.input_tx = net::spawn_input_poster(self.sh.rt.handle(), self.sh.cfg.clone(), self.sh.client.clone(), self.sh.ui.clone());
                for v in self.viewers.iter_mut() {
                    v.on_mac_lost(refused, &msg);
                }
            }
        }
    }

    // Tells `devbridge view` which windows are open, on which devices, and which
    // was used last, so it can ask before replacing one.
    fn write_state(&self) {
        let ms = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let windows: Vec<Value> = self
            .viewers
            .iter()
            .map(|v| json!({ "udid": v.udid, "name": v.udid.as_ref().map(|_| v.device_name(&self.sh)), "lastActive": ms(v.last_active.get()) }))
            .collect();
        let state = json!({ "pid": std::process::id(), "windows": windows });
        let _ = std::fs::write(config::windows_file(), serde_json::to_string_pretty(&state).unwrap_or_default());
    }
}
