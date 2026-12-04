// The winit + wgpu window (Windows, macOS and Linux): the process, one connection to the
// Mac shared by every window, the device list, routing of background events to
// the right window, and the rules for one device per window. With no Mac (or
// one that doesn't answer at start) a window shows the home screen
// (gpu/home.rs); opening a Mac there moves every window to it. The device menu and the "this window or a new one" question are
// drawn inside the window with egui (gpu/ui.rs) instead of being OS popups.
// Started by the server (`--link`, gpu/link.rs): Expo's Metro is run through
// it, and closing the last window asks whether to stop it too.

mod chrome;
mod home;
mod link;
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

use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Theme as WinitTheme, Window, WindowId};

use iosway_core::config::key;
use iosway_core::link::{ToServer, ToWindow};
use iosway_core::metro::{find_metros, FoundMetro};
use iosway_core::macs::MacList;
use iosway_core::pairing::{pair_error_text, CodePairRequest};
use iosway_core::ConfigStore;

use crate::core::config::{self, Config};
use crate::core::net::{self, Device, MacState, TaskHandle};
use crate::core::ui::{UiEvent, UiSink};
use crate::core::Request;
use home::{HomeAction, HomeState};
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
    // The close question was answered.
    Close(ui::CloseAnswer),
}

pub enum Choice {
    ThisWindow,
    NewWindow,
    Cancel,
}

// State every window uses.
pub struct Shared {
    // The current Mac; None until one is paired.
    pub cfg: Option<Config>,
    // The current Mac's /session; dropping it stops it.
    session: Option<TaskHandle>,
    // Bumped when the current Mac changes; events tagged with an older one are dropped.
    pub epoch: u64,
    // The home screen's list, once it has been made.
    pub macs: Option<MacList>,
    // config.json couldn't be read: shown on the home screen.
    pub config_error: Option<String>,
    pub rt: tokio::runtime::Runtime,
    pub client: reqwest::Client,
    pub input_tx: UnboundedSender<Value>,
    pub ui: UiSink,
    pub mac: Mac,
    lost_msg: String,
    pub devices: Vec<Device>,
    devices_loaded: bool,
    next_gen: Cell<u64>,
    outbox: RefCell<Vec<Out>>,
    // Recordings being saved; the app waits for them before it quits.
    pub saves: RefCell<Vec<tokio::task::JoinHandle<()>>>,
    // Started by the server and it's still there (its stdin is open).
    pub linked: bool,
    // The server's run: its last line, shown under every simulator window's toolbar.
    pub run_line: Option<String>,
}

impl Shared {
    // The current Mac's config. Only streams and calls for a device use it, and
    // a window has a device only while there's a Mac.
    // ponytail: an empty config (calls to it fail) rather than an Option at every call site.
    pub fn cfg(&self) -> Config {
        self.cfg.clone().unwrap_or_else(|| Config::new("", 0, "", ""))
    }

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

pub fn is_dark(window: &Window) -> bool {
    match window.theme() {
        Some(t) => t == WinitTheme::Dark,
        None => platform::desktop_dark(),
    }
}

// ---- one copy at a time ----------------------------------------------------------
// The first copy listens on a socket (a named pipe on Windows) named after the
// pairing's folder; later launches hand it their request and exit. The
// server's window (`--link`) does neither: it would hand off and exit at once,
// and `iosway view` copies may run beside it.

fn single_instance(req: &Request) -> bool {
    !req.link
}

fn agent_hash() -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    config::windows_file().hash(&mut h);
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

pub fn main(req: Request) {
    #[cfg(unix)]
    let sock = socket_path();
    #[cfg(windows)]
    let sock = pipe_name();
    let single = single_instance(&req);
    if single && forward_to_running(&sock, &req) {
        return;
    }
    // No Mac, an old single-Mac file or one that can't be read: the home screen.
    let (cfg, config_error) = match config::load() {
        Ok(c) => (c, None),
        Err(e) => (None, Some(e)),
    };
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
    if req.link {
        link::listen(ui.clone());
    } else if listen(sock.clone(), ui.clone()).is_none() {
        // Another copy started at the same moment and has the pipe: hand it the request.
        #[cfg(windows)]
        if forward_to_running(&sock, &req) {
            return;
        }
        #[cfg(unix)]
        eprintln!("iosway-agent: couldn't listen on {} (later launches will open their own copy)", sock.display());
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
    let any = cfg.clone().unwrap_or_else(|| Config::new("", 0, "", ""));
    let client = net::http_client(&any);
    let input_tx = net::spawn_input_poster(rt.handle(), any, client.clone(), ui.clone());
    let session = cfg.clone().map(|c| net::session_task(rt.handle(), c, 0, ui.clone()));
    let home_first = cfg.is_none();
    let mut app = App {
        sh: Shared {
            cfg,
            session,
            epoch: 0,
            macs: None,
            config_error,
            rt,
            client,
            input_tx,
            ui,
            mac: Mac::Connecting,
            lost_msg: String::new(),
            devices: Vec::new(),
            devices_loaded: false,
            next_gen: Cell::new(0),
            outbox: RefCell::new(Vec::new()),
            saves: RefCell::new(Vec::new()),
            linked: req.link,
            run_line: None,
        },
        gpu: None,
        viewers: Vec::new(),
        events,
        next_win: 1,
        started: false,
        pending: Vec::new(),
        first: Some(req),
        home_first,
        at_start: !home_first,
        refreshing: false,
        next_refresh: Instant::now(),
        next_check: Instant::now() + CONFIG_CHECK,
        metros_seen: HashSet::new(),
        dismissed: HashSet::new(),
        polling_metros: false,
        next_metro: Instant::now(),
        run_win: None,
        single,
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
    // The window list and socket are the single copy's (a linked one has neither).
    if single {
        let _ = std::fs::remove_file(config::windows_file());
        #[cfg(unix)]
        let _ = std::fs::remove_file(&sock);
    }
    app.sh.rt.shutdown_background();
}

// The home screen's list is made again this often while it shows.
const REFRESH: Duration = Duration::from_secs(5);
// config.json is read this often to notice `iosway macs use` (or pair, unpair) in a terminal.
const CONFIG_CHECK: Duration = Duration::from_secs(3);
// Metro is looked for this often while a Mac is current (8081-8085, 500 ms each, at once).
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
    started: bool,
    // `iosway view --device …` requests waiting for the device list.
    pending: Vec<Request>,
    // The launch's own request, until the event loop can open windows.
    first: Option<Request>,
    // The first window opens on the home screen (no Mac).
    home_first: bool,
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
    // The window whose Run the server is doing (its errors go there).
    run_win: Option<u32>,
    // This is the one `iosway view` copy (not the server's window).
    single: bool,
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
            let home = self.home_first.then(|| HomeState::new(self.sh.config_error.clone()));
            self.open_window(el, req.device, req.quality, None, home);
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
        if close && self.sh.linked && self.viewers.len() == 1 {
            // The server's last window: close it, stop iosway, or neither.
            self.viewers[i].ask_close();
        } else if close {
            let mut v = self.viewers.remove(i);
            // Saved by a background task, which the app waits for before quitting.
            v.finish_recording(&self.sh);
            v.shut_down();
            if self.viewers.is_empty() {
                el.exit();
            } else {
                self.refresh_lists();
            }
            self.write_state();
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
            self.check_current();
        }
        let home = self.viewers.iter().any(|v| v.home.is_some());
        if home && !self.refreshing && self.next_refresh <= now {
            self.refresh_macs();
        }
        let metro = self.sh.cfg.is_some() && !self.polling_metros;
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

    // Devices shown by windows other than `except`.
    fn taken_except(&self, except: u32) -> Vec<String> {
        self.viewers.iter().filter(|v| v.id != except).filter_map(|v| v.udid.clone()).collect()
    }

    fn process_outbox(&mut self, el: &ActiveEventLoop) {
        loop {
            let outs: Vec<Out> = self.sh.outbox.borrow_mut().drain(..).collect();
            if outs.is_empty() {
                return;
            }
            for o in outs {
                match o {
                    Out::Activated => self.write_state(),
                    Out::DeviceChanged => {
                        self.refresh_lists();
                        self.write_state();
                    }
                    Out::Choose { win, udid } => {
                        self.choose_device(win, udid);
                        self.write_state();
                    }
                    Out::Answer { win, udid, choice } => self.apply_choice(el, win, udid, choice),
                    Out::Home { win, action } => self.on_home(win, action),
                    Out::Expo { win, metro, run } => self.on_expo(win, metro, run),
                    Out::Close(answer) => match answer {
                        ui::CloseAnswer::Cancel => {}
                        ui::CloseAnswer::Close => el.exit(),
                        ui::CloseAnswer::Stop => {
                            link::send(&ToServer::Stop);
                            el.exit();
                        }
                    },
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
        if let Some(other) = self.viewers.iter_mut().find(|v| v.id != win && v.udid.as_deref() == Some(udid.as_str())) {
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
        // The device may have opened elsewhere while the question was up.
        if let Some(other) = self.viewers.iter_mut().find(|v| v.udid.as_deref() == Some(udid.as_str())) {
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
                self.open_window(el, Some(udid), None, Some(&near), None);
            }
            Choice::Cancel => {}
        }
        self.write_state();
    }

    fn open_window(&mut self, el: &ActiveEventLoop, device: Option<String>, quality: Option<String>, near: Option<&Window>, home: Option<HomeState>) {
        let id = self.next_win;
        self.next_win += 1;
        let quality = quality.unwrap_or_else(|| "balanced".into());
        let made = el.create_window(viewer::attributes(el, near, home.is_some())).map_err(|e| e.to_string()).and_then(|w| {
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
                let mut v = Viewer::new(&self.sh, id, window, surface, device, quality, home);
                let taken: Vec<String> = self.viewers.iter().filter_map(|v| v.udid.clone()).collect();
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
        self.write_state();
    }

    // A window that just came up (or left the home screen) gets the Mac's state so far.
    fn catch_up(&self, v: &mut Viewer, taken: &[String]) {
        match self.sh.mac {
            Mac::Online if self.sh.devices_loaded => v.on_devices(&self.sh, taken),
            Mac::Offline => v.on_mac_lost(&self.sh, false, &self.sh.lost_msg),
            Mac::Refused => v.on_mac_lost(&self.sh, true, &self.sh.lost_msg),
            _ => {}
        }
    }

    // A later `iosway view`.
    fn on_request(&mut self, el: &ActiveEventLoop, req: Request) {
        let Some(r) = self.recent() else {
            let home = self.sh.cfg.is_none().then(|| HomeState::new(self.sh.config_error.clone()));
            return self.open_window(el, req.device, req.quality, None, home);
        };
        let Some(query) = req.device.clone() else {
            // No device: the most recently used window comes forward and refreshes.
            self.viewers[r].refresh(req.quality.as_deref());
            self.viewers[r].bring_to_front();
            return self.load_devices();
        };
        if !self.sh.devices_loaded {
            self.viewers[r].bring_to_front();
            return self.pending.push(req);
        }
        let Some(device) = self.sh.match_device(&query) else {
            self.viewers[r].toast(format!("No simulator matches \"{query}\""), true);
            return self.viewers[r].bring_to_front();
        };
        if let Some(v) = self.viewers.iter_mut().find(|v| v.udid.as_deref() == Some(device.udid.as_str())) {
            v.refresh(req.quality.as_deref());
            v.bring_to_front();
            return self.load_devices();
        }
        match req.action.as_deref() {
            Some("new") => {
                let near = self.viewers[r].window.clone();
                self.open_window(el, Some(device.udid), req.quality, Some(&near), None);
            }
            Some("replace") => {
                let sh = &self.sh;
                let v = &mut self.viewers[r];
                v.refresh(req.quality.as_deref());
                v.replace_with(sh, device.udid);
                v.bring_to_front();
            }
            _ => {
                self.viewers[r].bring_to_front();
                let win = self.viewers[r].id;
                self.choose_device(win, device.udid);
            }
        }
    }

    fn load_devices(&self) {
        if self.sh.cfg.is_none() {
            return;
        }
        let (client, cfg, ui, epoch) = (self.sh.client.clone(), self.sh.cfg(), self.sh.ui.clone(), self.sh.epoch);
        self.sh.rt.spawn(async move {
            let r = net::get_devices(&client, &cfg).await;
            ui.send(UiEvent::Devices(epoch, r));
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
            HomeAction::Open(k) => match store.use_mac(&k).and_then(|_| store.require()) {
                Ok(cfg) => self.switch_mac(Some(cfg), Some(win)),
                Err(e) => self.toast(win, format!("Couldn't open that Mac: {e}")),
            },
            HomeAction::Pair { host, port, code, force } => {
                let ui = self.sh.ui.clone();
                self.sh.rt.spawn(async move {
                    let result = iosway_core::pairing::pair_with_code(&store, CodePairRequest { host, port, code, force }).await.map(|_| ());
                    ui.send(UiEvent::Paired { win, force, result });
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

    // ---- Expo's Metro and the server's runs --------------------------------------------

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
        if self.sh.cfg.is_none() {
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

    fn on_expo(&mut self, win: u32, metro: FoundMetro, run: bool) {
        let device = self.by_id(win).and_then(|v| v.udid.clone());
        match device.filter(|_| run && self.sh.linked) {
            Some(device) => {
                self.run_win = Some(win);
                link::send(&ToServer::Run { project: metro.root, device, metro_port: metro.port });
                self.set_run_line(Some("Starting the run…".into()));
            }
            None => _ = self.dismissed.insert(metro_key(&metro)),
        }
    }

    fn set_run_line(&mut self, line: Option<String>) {
        self.sh.run_line = line;
        for v in self.viewers.iter() {
            v.window.request_redraw();
        }
    }

    fn on_link(&mut self, m: ToWindow) {
        match m {
            ToWindow::RunLine(line) => self.set_run_line(Some(line)),
            ToWindow::RunDone { ok, error } => {
                self.set_run_line(None);
                if !ok {
                    let text = error.unwrap_or_else(|| "The run failed.".into());
                    self.sh.ui.toast(self.run_win.take(), text, true);
                }
            }
            // Handled in on_event (it needs the event loop).
            ToWindow::NewWindow => {}
        }
    }

    fn toast(&mut self, win: u32, text: String) {
        if let Some(v) = self.by_id(win) {
            v.toast(text, true);
        }
    }

    // The current Mac is now `cfg` (picked on window `from`'s home screen, or
    // changed in config.json by a terminal). A different Mac, or the same one
    // at another address or with another token: the session, HTTP client and
    // input poster are replaced (the old ones stop) and every simulator window
    // reconnects. `from` leaves the home screen. No Mac: every window goes home.
    fn switch_mac(&mut self, cfg: Option<Config>, from: Option<u32>) {
        let same = |a: &Config, b: &Config| key(a) == key(b) && a.host == b.host && a.port == b.port && a.token == b.token;
        let changed = match (&cfg, &self.sh.cfg) {
            (Some(a), Some(b)) => !same(a, b),
            (None, None) => false,
            _ => true,
        };
        if !changed && from.is_none() {
            return;
        }
        if changed {
            for v in self.viewers.iter_mut() {
                // Recordings are saved from the old Mac before its config goes.
                v.forget_device(&self.sh);
            }
            if let Some(c) = &cfg {
                self.sh.ui.send(UiEvent::Log(format!("Now using {}", home::name(c))));
            }
            self.sh.epoch += 1;
            self.sh.session = None;
            self.sh.cfg = cfg;
            self.sh.client = net::http_client(&self.sh.cfg());
            self.sh.input_tx = net::spawn_input_poster(self.sh.rt.handle(), self.sh.cfg(), self.sh.client.clone(), self.sh.ui.clone());
            self.sh.session = self.sh.cfg.clone().map(|c| net::session_task(self.sh.rt.handle(), c, self.sh.epoch, self.sh.ui.clone()));
            self.sh.mac = Mac::Connecting;
            self.sh.lost_msg.clear();
            self.sh.devices.clear();
            self.sh.devices_loaded = false;
            self.started = false;
            self.at_start = false;
            self.pending.clear();
            if self.sh.cfg.is_none() {
                for v in self.viewers.iter_mut().filter(|v| v.home.is_none()) {
                    v.go_home(&self.sh);
                }
            }
        }
        if let Some(i) = from.and_then(|w| self.viewers.iter().position(|v| v.id == w)).filter(|_| self.sh.cfg.is_some()) {
            let mut v = self.viewers.remove(i);
            v.leave_home();
            let taken: Vec<String> = self.viewers.iter().filter_map(|v| v.udid.clone()).collect();
            self.catch_up(&mut v, &taken);
            self.viewers.insert(i, v);
        }
        self.refresh_lists();
        self.write_state();
    }

    // `iosway macs use` (or pair, unpair) in a terminal changed the current
    // Mac: the windows follow, so none keeps talking to the old one. A file
    // that can't be read changes nothing (its error shows on home screens opened later).
    fn check_current(&mut self) {
        match config::load() {
            Ok(cfg) => {
                self.sh.config_error = None;
                self.switch_mac(cfg, None);
            }
            Err(e) => self.sh.config_error = Some(e),
        }
    }

    fn on_event(&mut self, el: &ActiveEventLoop, ev: UiEvent) {
        match ev {
            UiEvent::Mac(epoch, _) | UiEvent::Devices(epoch, _) if epoch != self.sh.epoch => {}
            UiEvent::Mac(_, state) => self.on_mac(state),
            UiEvent::Devices(_, Ok(list)) => {
                self.sh.devices = list;
                self.sh.devices_loaded = true;
                // One at a time, so a new window picks a device no other window has.
                for i in 0..self.viewers.len() {
                    let taken = self.taken_except(self.viewers[i].id);
                    self.viewers[i].on_devices(&self.sh, &taken);
                }
                self.refresh_lists();
                for req in std::mem::take(&mut self.pending) {
                    self.on_request(el, req);
                }
                self.write_state();
            }
            UiEvent::Devices(_, Err(e)) => {
                for v in self.viewers.iter_mut().filter(|v| v.home.is_none()) {
                    v.on_devices_error(&e);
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
            UiEvent::Paired { win, force, result } => match result {
                // Pairing saved the Mac and made it current.
                Ok(()) => match config::load() {
                    Ok(Some(cfg)) => self.switch_mac(Some(cfg), Some(win)),
                    Ok(None) => self.toast(win, "Paired, but config.json lists no current Mac.".into()),
                    Err(e) => self.toast(win, e),
                },
                Err(e) => {
                    if let Some(h) = self.by_id(win).and_then(|v| v.home.as_mut()) {
                        h.pair_failed(pair_error_text(&e, force), e.to_string());
                    }
                    if let Some(v) = self.by_id(win) {
                        v.window.request_redraw();
                    }
                }
            },
            UiEvent::Log(line) => {
                if self.sh.linked {
                    link::send(&ToServer::Log(line));
                }
            }
            UiEvent::Metros(found) => self.on_metros(found),
            UiEvent::Link(ToWindow::NewWindow) => {
                // A fresh window: the home screen, or a simulator if a Mac is current.
                let home = self.sh.cfg.is_none().then(|| HomeState::new(self.sh.config_error.clone()));
                self.open_window(el, None, None, None, home);
            }
            UiEvent::Link(m) => self.on_link(m),
            UiEvent::LinkClosed => {
                // The server is gone: the window stays, without what needed it.
                self.sh.linked = false;
                self.set_run_line(None);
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
            UiEvent::Request(req) => {
                self.on_request(el, req);
                self.write_state();
            }
        }
    }

    fn on_mac(&mut self, state: MacState) {
        match state {
            MacState::Online => {
                self.at_start = false;
                let was = self.sh.mac;
                self.sh.mac = Mac::Online;
                for v in self.viewers.iter_mut() {
                    v.on_mac_online(&self.sh, was);
                }
                if !self.started || was != Mac::Online {
                    self.started = true;
                    self.load_devices();
                }
            }
            MacState::Offline(_) | MacState::Refused(_) if self.sh.mac == Mac::Refused => {}
            state => {
                let refused = matches!(state, MacState::Refused(_));
                let (MacState::Offline(msg) | MacState::Refused(msg)) = state else { return };
                self.sh.mac = if refused { Mac::Refused } else { Mac::Offline };
                self.sh.lost_msg = msg.clone();
                // Pooled connections may have died with the network; start clean.
                self.sh.client = net::http_client(&self.sh.cfg());
                self.sh.input_tx = net::spawn_input_poster(self.sh.rt.handle(), self.sh.cfg(), self.sh.client.clone(), self.sh.ui.clone());
                for v in self.viewers.iter_mut() {
                    v.on_mac_lost(&self.sh, refused, &msg);
                }
                // The Mac didn't answer at start: the home screen, saying why.
                if std::mem::take(&mut self.at_start) {
                    for v in self.viewers.iter_mut().filter(|v| v.home.is_none()) {
                        v.go_home(&self.sh);
                        v.toast(msg.clone(), true);
                    }
                }
            }
        }
    }

    // Tells `iosway view` which windows are open, on which devices, and which
    // was used last, so it can ask before replacing one.
    fn write_state(&self) {
        // That's the single copy's list; the server's window isn't in it.
        if !self.single {
            return;
        }
        let ms = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let windows: Vec<Value> = self
            .viewers
            .iter()
            .map(|v| json!({ "udid": v.udid, "name": v.udid.as_ref().map(|_| v.device_name(&self.sh)), "lastActive": ms(v.last_active) }))
            .collect();
        let state = json!({ "pid": std::process::id(), "windows": windows });
        let _ = std::fs::write(config::windows_file(), serde_json::to_string_pretty(&state).unwrap_or_default());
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
    fn linked_launch_skips_forwarding() {
        assert!(single_instance(&Request::default()));
        assert!(!single_instance(&Request { link: true, ..Default::default() }));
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
