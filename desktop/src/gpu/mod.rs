// The winit + wgpu window (Windows, macOS and Linux): the process, one connection
// per Mac shared by the windows on it (gpu/conn.rs), routing of background events
// to the right window, and the rules for one device per window on a Mac. With no
// Mac (or one that doesn't answer at start) a window shows the home screen
// (gpu/home.rs); opening a Mac there opens it in that window only. The app
// doesn't follow or change config.json's current Mac; only pairing sets it.
// The device menu and the "this window or a new one" question are
// drawn inside the window with egui (gpu/ui.rs) instead of being OS popups.

mod app_ui;
mod chrome;
mod conn;
mod home;
mod platform;
mod render;
mod ui;
mod video;
mod viewer;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Theme as WinitTheme, Window, WindowId};

use iosway_core::config::key;
use iosway_core::metro::{find_metros, FoundMetro};
use iosway_core::macs::MacList;
use iosway_core::pairing::{pair_error_text, CodePairRequest};
use iosway_core::ConfigStore;

use crate::core::config::{self, Config};
use crate::core::net::{self, MacState};
use crate::core::ui::{UiEvent, UiSink};
use crate::core::Request;
use conn::Conns;
use home::HomeAction;
use render::Gpu;
use viewer::Viewer;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mac {
    Connecting,
    Online,
    Offline,
    Refused,
}

// Things a window asks the app to do, handled once the window's own code returns.
pub enum Out {
    Activated,
    DeviceChanged,
    // A device was picked in the window's menu.
    Choose { win: u32, udid: String },
    // The window's "this window or a new one" question was answered.
    Answer { win: u32, udid: String, choice: Choice },
    // Something done on a window's home screen.
    Home { win: u32, action: HomeAction },
    // A window's Expo prompt was answered (`run`: Run, else Not now / OK).
    Expo { win: u32, metro: FoundMetro, run: bool },
}

pub enum Choice {
    ThisWindow,
    NewWindow,
    Cancel,
}

// State every window uses.
pub struct Shared {
    // The Macs windows show, one connection each.
    pub conns: Conns,
    // The home screen's list, once it has been made.
    pub macs: Option<MacList>,
    // config.json couldn't be read: shown on the home screen.
    pub config_error: Option<String>,
    pub rt: tokio::runtime::Runtime,
    pub ui: UiSink,
    next_gen: Cell<u64>,
    outbox: RefCell<Vec<Out>>,
    // Recordings being saved; the app waits for them before it quits.
    pub saves: RefCell<Vec<tokio::task::JoinHandle<()>>>,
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

}

pub fn is_dark(window: &Window) -> bool {
    match window.theme() {
        Some(t) => t == WinitTheme::Dark,
        None => platform::desktop_dark(),
    }
}

// ---- one copy at a time ----------------------------------------------------------
// The first copy listens on a socket (a named pipe on Windows) named after the
// pairing's folder; later launches hand it their request and exit.

fn agent_hash() -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ConfigStore::from_env().dir().hash(&mut h);
    format!("{:016x}", h.finish())
}

#[cfg_attr(windows, allow(dead_code))]
fn socket_path() -> PathBuf {
    std::env::temp_dir().join(format!("iosway-agent-{}.sock", agent_hash()))
}

#[cfg_attr(unix, allow(dead_code))]
fn pipe_name() -> String {
    format!(r"\\.\pipe\iosway-agent-{}", agent_hash())
}

#[cfg(windows)]
use pipe::{forward_to_running, listen};

#[cfg(unix)]
fn forward_to_running(path: &PathBuf, req: &Request) -> bool {
    let Ok(mut s) = UnixStream::connect(path) else { return false };
    s.write_all(req.to_json().to_string().as_bytes()).is_ok()
}

#[cfg(unix)]
fn listen(path: PathBuf, ui: UiSink) -> Option<()> {
    // Nobody answered, so a socket file left here is from a copy that died.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    std::thread::Builder::new()
        .name("iosway-requests".into())
        .spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = Vec::new();
                if s.read_to_end(&mut buf).is_ok() {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                        ui.send(UiEvent::Request(Request::from_json(&v)));
                    }
                }
            }
        })
        .ok()?;
    Some(())
}

// Windows: a named pipe instead of the socket. Remote clients are refused, and
// the default ACL lets only this user (and admins) write to it.
#[cfg(windows)]
mod pipe {
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::time::Duration;

    use serde_json::Value;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    use crate::core::ui::{UiEvent, UiSink};
    use crate::core::Request;

    pub fn forward_to_running(name: &str, req: &Request) -> bool {
        // "All pipe instances are busy" lasts only until the running copy makes the next one.
        let mut pipe = None;
        for _ in 0..20 {
            match OpenOptions::new().write(true).open(name) {
                Ok(f) => {
                    pipe = Some(f);
                    break;
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => return false,
            }
        }
        let Some(mut f) = pipe else { return false };
        let mut pid = 0u32;
        unsafe {
            // We were just started by the user, so we may pass on the right to come to the front.
            if GetNamedPipeServerProcessId(HANDLE(f.as_raw_handle()), &mut pid).is_ok() {
                let _ = AllowSetForegroundWindow(pid);
            }
        }
        f.write_all(req.to_json().to_string().as_bytes()).is_ok()
    }

    // One pipe instance, as a raw handle so the listening thread can own it.
    fn instance(name: &HSTRING, first: bool) -> Option<isize> {
        let open = if first { PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE } else { PIPE_ACCESS_INBOUND };
        let h = unsafe { CreateNamedPipeW(name, open, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 0, 64 * 1024, 0, None) };
        (!h.is_invalid() && h != INVALID_HANDLE_VALUE).then_some(h.0 as isize)
    }

    pub fn listen(name: String, ui: UiSink) -> Option<()> {
        let name = HSTRING::from(name.as_str());
        // Fails if another copy already has the pipe.
        let mut h = instance(&name, true)?;
        std::thread::Builder::new()
            .name("iosway-requests".into())
            .spawn(move || loop {
                let pipe = HANDLE(h as *mut _);
                let connected = unsafe { ConnectNamedPipe(pipe, None) }.map_or_else(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult(), |_| true);
                // The next instance exists before this one is read, so a launch
                // never finds no pipe and starts a second copy.
                let next = instance(&name, false);
                let mut f = unsafe { File::from_raw_handle(pipe.0) };
                let mut buf = Vec::new();
                if connected && f.read_to_end(&mut buf).is_ok() {
                    if let Ok(v) = serde_json::from_slice::<Value>(&buf) {
                        ui.send(UiEvent::Request(Request::from_json(&v)));
                    }
                }
                drop(f);
                let Some(n) = next else { return };
                h = n;
            })
            .ok()?;
        Some(())
    }
}

#[cfg(unix)]
fn sock() -> PathBuf {
    socket_path()
}

#[cfg(windows)]
fn sock() -> String {
    pipe_name()
}

// `iosway-agent start`: a running app gets the request and comes forward.
// Otherwise the app runs detached from the terminal, and this returns at once.
pub fn start(req: Request) {
    if forward_to_running(&sock(), &req) {
        return;
    }
    // On Unix that's a copy of this exe on its own (without `start`).
    #[cfg(unix)]
    {
        let mut args = Vec::new();
        if let Some(d) = &req.device {
            args.extend(["--device", d.as_str()]);
        }
        if let Some(q) = &req.quality {
            args.extend(["--quality", q.as_str()]);
        }
        let spawned = std::env::current_exe().and_then(|exe| platform::spawn_detached(&exe, &args, None));
        if let Err(e) = spawned {
            platform::error_box(&format!("iosway couldn't start: {e}"));
            std::process::exit(1);
        }
    }
    // The Windows exe has no console (windows_subsystem), so it's detached already.
    #[cfg(windows)]
    main(req);
}

pub fn main(req: Request) {
    let sock = sock();
    if forward_to_running(&sock, &req) {
        return;
    }
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            platform::error_box(&format!("iosway couldn't open its window: {e}"));
            std::process::exit(1);
        }
    };
    let proxy = event_loop.create_proxy();
    #[cfg(debug_assertions)]
    let script = std::env::var("IOSWAY_VIEW_SCRIPT").ok().map(|s| run_script(s, event_loop.create_proxy()));
    let (tx, events) = channel();
    let ui = UiSink::new(tx, Arc::new(move || {
        let _ = proxy.send_event(());
    }));
    if listen(sock.clone(), ui.clone()).is_none() {
        // Another copy started at the same moment and has the pipe: hand it the request.
        #[cfg(windows)]
        if forward_to_running(&sock, &req) {
            return;
        }
        #[cfg(unix)]
        eprintln!("iosway-agent: couldn't listen on {} (later launches will open their own copy)", sock.display());
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
    let mut app = App {
        sh: Shared {
            conns: Conns::default(),
            macs: None,
            config_error: None,
            rt,
            ui,
            next_gen: Cell::new(0),
            outbox: RefCell::new(Vec::new()),
            saves: RefCell::new(Vec::new()),
        },
        gpu: None,
        viewers: Vec::new(),
        events,
        next_win: 1,
        pending: Vec::new(),
        first: Some(req),
        at_start: false,
        refreshing: false,
        next_refresh: Instant::now(),
        next_check: Instant::now() + CONFIG_CHECK,
        metros_seen: HashSet::new(),
        dismissed: HashSet::new(),
        polling_metros: false,
        next_metro: Instant::now(),
        #[cfg(debug_assertions)]
        script,
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("iosway-agent: {e}");
    }
    for v in app.viewers.iter_mut() {
        v.finish_recording(&app.sh);
        v.shut_down();
    }
    // Recordings still saving get a little time to land in Downloads.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    for task in app.sh.saves.take() {
        let _ = app.sh.rt.block_on(tokio::time::timeout_at(deadline, task));
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(&sock);
    app.sh.rt.shutdown_background();
}

// The home screen's list is made again this often while it shows.
const REFRESH: Duration = Duration::from_secs(5);
// config.json is read this often to notice a Mac paired again or unpaired in a terminal.
const CONFIG_CHECK: Duration = Duration::from_secs(3);
// Metro is looked for this often while a window shows a Mac (8081-8085, 500 ms each, at once).
const METRO_POLL: Duration = Duration::from_secs(3);

type MetroKey = (u16, PathBuf);

fn metro_key(m: &FoundMetro) -> MetroKey {
    (m.port, m.root.clone())
}

// The Metros of this poll to ask about: not in the last poll (`prev`) and not
// dismissed with "Not now". The app forgets a dismissal once that Metro is
// missing from a poll, so a restarted Metro is asked about again.
fn should_ask(prev: &HashSet<MetroKey>, dismissed: &HashSet<MetroKey>, now: &[FoundMetro]) -> Vec<FoundMetro> {
    now.iter().filter(|m| !prev.contains(&metro_key(m)) && !dismissed.contains(&metro_key(m))).cloned().collect()
}

struct App {
    sh: Shared,
    gpu: Option<Gpu>,
    viewers: Vec<Viewer>,
    events: Receiver<UiEvent>,
    next_win: u32,
    // `iosway view --device …` requests waiting for the device list.
    pending: Vec<Request>,
    // The launch's own request, until the event loop can open windows.
    first: Option<Request>,
    // Until the Mac first answers: if it doesn't, windows go to the home screen.
    at_start: bool,
    // The home screen's list is being made; when to make it again.
    refreshing: bool,
    next_refresh: Instant,
    // When to look at config.json again for a current Mac changed elsewhere.
    next_check: Instant,
    // Metros in the last poll (less those no window could ask about yet), and
    // those answered "Not now"; a poll is running; when the next one is due.
    metros_seen: HashSet<MetroKey>,
    dismissed: HashSet<MetroKey>,
    polling_metros: bool,
    next_metro: Instant,
    #[cfg(debug_assertions)]
    script: Option<Receiver<String>>,
}

// Feeds IOSWAY_VIEW_SCRIPT's steps (separated by ';') to the first window,
// sleeping on "wait MS".
#[cfg(debug_assertions)]
fn run_script(script: String, proxy: winit::event_loop::EventLoopProxy<()>) -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            match step.strip_prefix("wait ") {
                Some(ms) => std::thread::sleep(Duration::from_millis(ms.trim().parse().unwrap_or(0))),
                None => {
                    let _ = tx.send(step.to_string());
                    let _ = proxy.send_event(());
                }
            }
        }
    });
    rx
}

impl ApplicationHandler for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if let Some(req) = self.first.take() {
            // No Mac, an old single-Mac file or one that can't be read: the home screen.
            let mac = self.current_mac();
            self.at_start = mac.is_some();
            self.open_window(el, mac, req.device, req.quality, None);
            if self.viewers.is_empty() {
                el.exit();
            }
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, _: ()) {
        while let Ok(ev) = self.events.try_recv() {
            self.on_event(el, ev);
        }
        #[cfg(debug_assertions)]
        while let Some(step) = self.script.as_ref().and_then(|r| r.try_recv().ok()) {
            if let (Some(v), Some(gpu)) = (self.viewers.first_mut(), self.gpu.as_mut()) {
                v.script(&self.sh, gpu, &step);
            }
        }
        self.process_outbox(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        let Some(i) = self.viewers.iter().position(|v| v.window.id() == id) else { return };
        let close = match ev {
            WindowEvent::CloseRequested => true,
            ev => {
                let Some(gpu) = self.gpu.as_mut() else { return };
                self.viewers[i].on_event(&self.sh, gpu, ev)
            }
        };
        if close {
            let mut v = self.viewers.remove(i);
            // Saved by a background task, which the app waits for before quitting.
            v.finish_recording(&self.sh);
            v.shut_down();
            if self.viewers.is_empty() {
                el.exit();
            } else {
                self.refresh_lists();
            }
        }
        self.process_outbox(el);
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        for v in self.viewers.iter_mut() {
            v.tick(&self.sh, now);
        }
        if self.next_check <= now {
            self.next_check = now + CONFIG_CHECK;
            self.check_config();
        }
        // A window closed or went home: its Mac's connection goes if no other window uses it.
        self.drop_unused_macs();
        let home = self.viewers.iter().any(|v| v.home.is_some());
        if home && !self.refreshing && self.next_refresh <= now {
            self.refresh_macs();
        }
        let metro = self.any_mac() && !self.polling_metros;
        if metro && self.next_metro <= now {
            self.poll_metros();
        }
        self.process_outbox(el);
        let timers = [Some(self.next_check), (home && !self.refreshing).then_some(self.next_refresh), (metro && !self.polling_metros).then_some(self.next_metro)];
        match self.viewers.iter().filter_map(|v| v.next_deadline()).chain(timers.into_iter().flatten()).min() {
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t.max(now + Duration::from_millis(1)))),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl App {
    fn by_id(&mut self, win: u32) -> Option<&mut Viewer> {
        self.viewers.iter_mut().find(|v| v.id == win)
    }

    fn recent(&self) -> Option<usize> {
        (0..self.viewers.len()).max_by_key(|&i| self.viewers[i].last_active)
    }

    // Devices on Mac `mac` shown by windows other than `except`.
    fn taken(&self, mac: &Option<String>, except: u32) -> Vec<String> {
        self.viewers.iter().filter(|v| v.id != except && v.mac.is_some() && &v.mac == mac).filter_map(|v| v.udid.clone()).collect()
    }

    fn taken_except(&self, except: u32) -> Vec<String> {
        let mac = self.viewers.iter().find(|v| v.id == except).and_then(|v| v.mac.clone());
        self.taken(&mac, except)
    }

    fn any_mac(&self) -> bool {
        self.viewers.iter().any(|v| v.mac.is_some())
    }

    // Connections no window uses any more are closed.
    fn drop_unused_macs(&mut self) {
        let used: HashSet<String> = self.viewers.iter().filter_map(|v| v.mac.clone()).collect();
        self.sh.conns.retain(|k| used.contains(k));
    }

    // config.json's current Mac, opened (or reused) for a new window.
    fn current_mac(&mut self) -> Option<String> {
        match config::load() {
            Ok(cfg) => {
                self.sh.config_error = None;
                Some(self.sh.conns.open(self.sh.rt.handle(), cfg?, &self.sh.ui).key.clone())
            }
            Err(e) => {
                self.sh.config_error = Some(e);
                None
            }
        }
    }

    fn process_outbox(&mut self, el: &ActiveEventLoop) {
        loop {
            let outs: Vec<Out> = self.sh.outbox.borrow_mut().drain(..).collect();
            if outs.is_empty() {
                return;
            }
            for o in outs {
                match o {
                    Out::Activated => {}
                    Out::DeviceChanged => self.refresh_lists(),
                    Out::Choose { win, udid } => self.choose_device(win, udid),
                    Out::Answer { win, udid, choice } => self.apply_choice(el, win, udid, choice),
                    Out::Home { win, action } => self.on_home(win, action),
                    Out::Expo { win, metro, run } => self.on_expo(win, metro, run),
                }
            }
        }
    }

    // Updates every window's device list ("open in another window" labels).
    fn refresh_lists(&mut self) {
        for i in 0..self.viewers.len() {
            let taken = self.taken_except(self.viewers[i].id);
            self.viewers[i].fill_picker(&self.sh, &taken);
        }
    }

    // A window's menu picked `udid`.
    fn choose_device(&mut self, win: u32, udid: String) {
        let mac = self.viewers.iter().find(|v| v.id == win).and_then(|v| v.mac.clone());
        if let Some(other) = self.viewers.iter_mut().find(|v| v.id != win && v.mac == mac && v.udid.as_deref() == Some(udid.as_str())) {
            // Already open: go to that window instead.
            return other.bring_to_front();
        }
        let sh = &self.sh;
        let Some(v) = self.viewers.iter_mut().find(|v| v.id == win) else { return };
        if v.udid.is_none() {
            // Nothing showing yet: no question to ask.
            v.replace_with(sh, udid);
        } else {
            v.open_ask(sh, udid);
        }
    }

    fn apply_choice(&mut self, el: &ActiveEventLoop, win: u32, udid: String, choice: Choice) {
        let Some(i) = self.viewers.iter().position(|v| v.id == win) else { return };
        let mac = self.viewers[i].mac.clone();
        // The device may have opened elsewhere while the question was up.
        if let Some(other) = self.viewers.iter_mut().find(|v| v.mac == mac && v.udid.as_deref() == Some(udid.as_str())) {
            return other.bring_to_front();
        }
        match choice {
            Choice::ThisWindow => {
                let sh = &self.sh;
                self.viewers[i].replace_with(sh, udid);
                self.viewers[i].bring_to_front();
            }
            Choice::NewWindow => {
                let near = self.viewers[i].window.clone();
                self.open_window(el, mac, Some(udid), None, Some(&near));
            }
            Choice::Cancel => {}
        }
    }

    // A window on Mac `mac` (a key in sh.conns, opened already), or on the home screen.
    fn open_window(&mut self, el: &ActiveEventLoop, mac: Option<String>, device: Option<String>, quality: Option<String>, near: Option<&Window>) {
        let home = mac.is_none();
        let id = self.next_win;
        self.next_win += 1;
        let quality = quality.unwrap_or_else(|| "balanced".into());
        let made = el.create_window(viewer::attributes(el, near, home)).map_err(|e| e.to_string()).and_then(|w| {
            let window = Arc::new(w);
            let surface = match self.gpu.as_mut() {
                Some(gpu) => gpu.surface(window.clone())?,
                None => {
                    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(Box::new(el.owned_display_handle())));
                    let (gpu, surface) = Gpu::new(instance, window.clone(), &self.sh.rt)?;
                    self.gpu = Some(gpu);
                    surface
                }
            };
            Ok((window, surface))
        });
        match made {
            Ok((window, surface)) => {
                let taken = self.taken(&mac, id);
                let mut v = Viewer::new(&self.sh, id, mac, window, surface, device, quality);
                self.catch_up(&mut v, &taken);
                v.bring_to_front();
                self.viewers.push(v);
            }
            Err(e) => {
                let msg = format!("Couldn't open a window: {e}");
                match self.recent() {
                    Some(r) => self.viewers[r].toast(msg, true),
                    None => platform::error_box(&format!("iosway-agent: {msg}")),
                }
            }
        }
    }

    // A window that just came up (or left the home screen) gets its Mac's state so far.
    fn catch_up(&self, v: &mut Viewer, taken: &[String]) {
        let Some(c) = v.mac.as_deref().and_then(|k| self.sh.conns.get(k)) else { return };
        match c.state {
            Mac::Online if c.devices_loaded => v.on_devices(&self.sh, taken),
            Mac::Offline => v.on_mac_lost(&self.sh, false, &c.lost_msg),
            Mac::Refused => v.on_mac_lost(&self.sh, true, &c.lost_msg),
            _ => {}
        }
    }

    // A later `iosway view`.
    fn on_request(&mut self, el: &ActiveEventLoop, req: Request) {
        let Some(r) = self.recent() else {
            let mac = self.current_mac();
            return self.open_window(el, mac, req.device, req.quality, None);
        };
        // The device is looked for on the most recently used window's Mac.
        let mac = self.viewers[r].mac.clone();
        let Some(query) = req.device.clone() else {
            // No device: the most recently used window comes forward and refreshes.
            self.viewers[r].refresh(req.quality.as_deref());
            self.viewers[r].bring_to_front();
            return self.load_devices(mac.as_deref());
        };
        let conn = mac.as_deref().and_then(|k| self.sh.conns.get(k)).filter(|c| c.devices_loaded);
        let Some(conn) = conn else {
            // Not loaded yet, or the window is on the home screen: tried again with the next list.
            self.viewers[r].bring_to_front();
            return self.pending.push(req);
        };
        let Some(device) = conn.match_device(&query) else {
            self.viewers[r].toast(format!("No simulator matches \"{query}\""), true);
            return self.viewers[r].bring_to_front();
        };
        if let Some(v) = self.viewers.iter_mut().find(|v| v.mac == mac && v.udid.as_deref() == Some(device.udid.as_str())) {
            v.refresh(req.quality.as_deref());
            v.bring_to_front();
            return self.load_devices(mac.as_deref());
        }
        self.viewers[r].bring_to_front();
        let win = self.viewers[r].id;
        self.choose_device(win, device.udid);
    }

    fn load_devices(&self, mac: Option<&str>) {
        let Some(c) = mac.and_then(|k| self.sh.conns.get(k)) else { return };
        let (client, cfg, ui, mac, epoch) = (c.client.clone(), c.cfg.clone(), self.sh.ui.clone(), c.key.clone(), c.epoch);
        self.sh.rt.spawn(async move {
            let result = net::get_devices(&client, &cfg).await;
            ui.send(UiEvent::Devices { mac, epoch, result });
        });
    }

    // ---- the home screen and switching Macs ------------------------------------------

    // Makes the home screen's list again (macs::list: /health on each saved
    // Mac, and a Bonjour browse); it comes back as UiEvent::Macs.
    fn refresh_macs(&mut self) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        let ui = self.sh.ui.clone();
        self.sh.rt.spawn(async move {
            let list = iosway_core::macs::list(&ConfigStore::from_env()).await;
            ui.send(UiEvent::Macs(list));
        });
    }

    fn on_home(&mut self, win: u32, action: HomeAction) {
        let store = ConfigStore::from_env();
        match action {
            HomeAction::Refresh => self.refresh_macs(),
            HomeAction::Open(k) => match store.macs().into_iter().find(|c| key(c) == k) {
                Some(cfg) => self.open_mac(win, cfg),
                None => self.toast(win, "Couldn't open that Mac: it isn't paired any more.".into()),
            },
            HomeAction::Pair { host, port, code } => {
                let ui = self.sh.ui.clone();
                self.sh.rt.spawn(async move {
                    let result = iosway_core::pairing::pair_with_code(&store, CodePairRequest { host, port, code }).await.map(|_| ());
                    ui.send(UiEvent::Paired { win, result });
                });
            }
            HomeAction::Wake(k) => {
                let Some(cfg) = store.macs().into_iter().find(|c| key(c) == k) else { return };
                let Some(info) = cfg.wake.clone() else { return };
                self.toast(win, format!("Waking {}… It shows under Paired once it answers.", home::name(&cfg)));
                let ui = self.sh.ui.clone();
                self.sh.rt.spawn(async move {
                    if let Err(e) = iosway_core::wake::send(&info).await {
                        ui.toast(Some(win), format!("Couldn't wake {}: {e}", home::name(&cfg)), true);
                    }
                });
                self.refresh_macs();
            }
            HomeAction::Forget(k) => {
                if let Err(e) = store.remove_mac(&k) {
                    self.toast(win, format!("Couldn't forget that Mac: {e}"));
                }
                self.refresh_macs();
            }
        }
    }

    // ---- Expo's Metro -------------------------------------------------------------------

    // find_metros on the runtime; the result comes back as UiEvent::Metros.
    // ponytail: it never stops or restarts a Metro, only reads /status.
    fn poll_metros(&mut self) {
        self.polling_metros = true;
        let ui = self.sh.ui.clone();
        self.sh.rt.spawn(async move { ui.send(UiEvent::Metros(find_metros().await)) });
    }

    fn on_metros(&mut self, found: Vec<FoundMetro>) {
        self.polling_metros = false;
        self.next_metro = Instant::now() + METRO_POLL;
        let ask = should_ask(&self.metros_seen, &self.dismissed, &found);
        self.metros_seen = found.iter().map(metro_key).collect();
        self.dismissed.retain(|k| self.metros_seen.contains(k));
        if !self.any_mac() {
            return;
        }
        for m in ask {
            // The window in front that shows a simulator and has nothing else open asks.
            let free = self.viewers.iter_mut().filter(|v| v.can_prompt()).max_by_key(|v| v.last_active);
            match free {
                Some(v) => v.expo_prompt(m),
                // No window to ask in: asked at a later poll.
                None => _ = self.metros_seen.remove(&metro_key(&m)),
            }
        }
    }

    // Nothing here runs it yet (Task 9): not asked about again while it runs.
    fn on_expo(&mut self, _win: u32, metro: FoundMetro, _run: bool) {
        self.dismissed.insert(metro_key(&metro));
    }

    fn toast(&mut self, win: u32, text: String) {
        if let Some(v) = self.by_id(win) {
            v.toast(text, true);
        }
    }

    // Window `win` leaves its home screen for Mac `cfg` (opened there, or just
    // paired); other windows keep their Macs. A changed saved Mac is
    // reconnected first, so its other windows don't keep the old address or token.
    fn open_mac(&mut self, win: u32, cfg: Config) {
        self.check_config();
        let k = self.sh.conns.open(self.sh.rt.handle(), cfg, &self.sh.ui).key.clone();
        let Some(i) = self.viewers.iter().position(|v| v.id == win) else { return };
        let mut v = self.viewers.remove(i);
        v.mac = Some(k);
        v.leave_home();
        let taken = self.taken(&v.mac, v.id);
        self.catch_up(&mut v, &taken);
        self.viewers.insert(i, v);
        self.refresh_lists();
    }

    // A Mac paired again (a new address or token) or unpaired in a terminal:
    // only that Mac's windows reconnect, or show it's gone. A file that can't
    // be read changes nothing (its error shows on home screens opened later).
    fn check_config(&mut self) {
        if let Err(e) = config::load() {
            self.sh.config_error = Some(e);
            return;
        }
        self.sh.config_error = None;
        let saved = ConfigStore::from_env().macs();
        for k in self.sh.conns.refresh(self.sh.rt.handle(), &saved, &self.sh.ui) {
            let Some(c) = self.sh.conns.get(&k) else { continue };
            let (refused, msg) = (c.state == Mac::Refused, c.lost_msg.clone());
            for v in self.viewers.iter_mut().filter(|v| v.mac.as_deref() == Some(k.as_str())) {
                if refused {
                    v.on_mac_lost(&self.sh, true, &msg);
                } else {
                    // Wanted back once the Mac answers again (Viewer::forget_device).
                    v.forget_device(&self.sh);
                }
            }
        }
    }

    fn on_event(&mut self, el: &ActiveEventLoop, ev: UiEvent) {
        match ev {
            UiEvent::Mac { mac, epoch, state } => {
                if self.sh.conns.current(&mac, epoch).is_some() {
                    self.on_mac(&mac, state);
                }
            }
            UiEvent::Devices { mac, epoch, result } => {
                let Some(c) = self.sh.conns.current(&mac, epoch) else { return };
                match result {
                    Ok(list) => {
                        c.devices = list;
                        c.devices_loaded = true;
                        // One at a time, so a new window picks a device no other window on this Mac has.
                        for i in 0..self.viewers.len() {
                            if self.viewers[i].mac.as_deref() == Some(mac.as_str()) {
                                let taken = self.taken_except(self.viewers[i].id);
                                self.viewers[i].on_devices(&self.sh, &taken);
                            }
                        }
                        self.refresh_lists();
                        for req in std::mem::take(&mut self.pending) {
                            self.on_request(el, req);
                        }
                    }
                    Err(e) => {
                        for v in self.viewers.iter_mut().filter(|v| v.mac.as_deref() == Some(mac.as_str())) {
                            v.on_devices_error(&e);
                        }
                    }
                }
            }
            UiEvent::Macs(list) => {
                self.sh.macs = Some(list);
                self.refreshing = false;
                self.next_refresh = Instant::now() + REFRESH;
                for v in self.viewers.iter().filter(|v| v.home.is_some()) {
                    v.window.request_redraw();
                }
            }
            UiEvent::Paired { win, result } => match result {
                // Pairing saved the Mac and made it current.
                Ok(()) => match config::load() {
                    Ok(Some(cfg)) => self.open_mac(win, cfg),
                    Ok(None) => self.toast(win, "Paired, but config.json lists no current Mac.".into()),
                    Err(e) => self.toast(win, e),
                },
                Err(e) => {
                    if let Some(h) = self.by_id(win).and_then(|v| v.home.as_mut()) {
                        h.pair_failed(pair_error_text(&e), e.to_string());
                    }
                    if let Some(v) = self.by_id(win) {
                        v.window.request_redraw();
                    }
                }
            },
            UiEvent::Metros(found) => self.on_metros(found),
            UiEvent::Live { gen, ev } => {
                let sh = &self.sh;
                let refused = self.viewers.iter_mut().find(|v| v.gen == gen).and_then(|v| Some((v.on_live(sh, ev)?, v.mac.clone()?)));
                if let Some((reason, mac)) = refused {
                    self.on_mac(&mac, MacState::Refused(reason));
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
            UiEvent::Request(req) => self.on_request(el, req),
        }
    }

    fn on_mac(&mut self, key: &str, state: MacState) {
        let Some(c) = self.sh.conns.get_mut(key) else { return };
        let mine = |v: &&mut Viewer| v.mac.as_deref() == Some(key);
        match state {
            MacState::Online => {
                self.at_start = false;
                let was = std::mem::replace(&mut c.state, Mac::Online);
                for v in self.viewers.iter_mut().filter(mine) {
                    v.on_mac_online(&self.sh, was);
                }
                if was != Mac::Online {
                    self.load_devices(Some(key));
                }
            }
            MacState::Offline(_) | MacState::Refused(_) if c.state == Mac::Refused => {}
            state => {
                let refused = matches!(state, MacState::Refused(_));
                let (MacState::Offline(msg) | MacState::Refused(msg)) = state else { return };
                c.state = if refused { Mac::Refused } else { Mac::Offline };
                c.lost_msg = msg.clone();
                c.renew_client(self.sh.rt.handle(), &self.sh.ui);
                for v in self.viewers.iter_mut().filter(mine) {
                    v.on_mac_lost(&self.sh, refused, &msg);
                }
                // The Mac didn't answer at start: the home screen, saying why.
                if std::mem::take(&mut self.at_start) {
                    for v in self.viewers.iter_mut().filter(mine).filter(|v| v.home.is_none()) {
                        v.go_home(&self.sh);
                        v.toast(msg.clone(), true);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iosway_core::metro::FoundMetro;
    use std::collections::HashSet;

    #[test]
    fn metro_seen_rules() {
        let m = FoundMetro { port: 8082, root: PathBuf::from("/p/app") };
        let k = (m.port, m.root.clone());
        let none = HashSet::new();
        // New: asked once; still there next poll: not again.
        assert_eq!(should_ask(&none, &none, std::slice::from_ref(&m)), vec![m.clone()]);
        assert!(should_ask(&HashSet::from([k.clone()]), &none, std::slice::from_ref(&m)).is_empty());
        // "Not now": not again while dismissed, even if it wasn't in the last poll.
        assert!(should_ask(&none, &HashSet::from([k.clone()]), std::slice::from_ref(&m)).is_empty());
        // Gone for a poll (the app drops it from both sets), then back: asked again.
        assert_eq!(should_ask(&none, &none, std::slice::from_ref(&m)), vec![m.clone()]);
        // The same port with another project is another Metro.
        let other = FoundMetro { port: 8082, root: PathBuf::from("/p/other") };
        assert_eq!(should_ask(&HashSet::from([k.clone()]), &HashSet::from([k]), std::slice::from_ref(&other)), vec![other]);
    }

    #[test]
    fn pipe_name_matches_socket_hash() {
        let pipe = super::pipe_name();
        let sock = super::socket_path();
        let stem = sock.file_stem().unwrap().to_str().unwrap();
        let hash = stem.strip_prefix("iosway-agent-").unwrap();
        assert_eq!(hash.len(), 16);
        assert!(pipe.starts_with(r"\\.\pipe\iosway-agent-"));
        assert!(pipe.ends_with(hash));
    }
}
