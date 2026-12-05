// The winit + wgpu app (Windows, macOS and Linux): the process, one connection
// per Mac shared by the sessions on it (gpu/conn.rs), the sessions (one Mac and
// one simulator each, gpu/session.rs) and the windows drawing them
// (gpu/viewer.rs): the main window, with a tab per session, and pop-outs of
// single sessions. Background events are routed to the right session or
// window. New session shows the home screen (gpu/home.rs) in the main window;
// opening a Mac there asks which of its free simulators to start.
// The app doesn't follow or change config.json's current Mac; only pairing sets it.

mod app_ui;
mod chrome;
mod conn;
mod home;
mod platform;
mod render;
mod session;
mod ui;
mod video;
mod viewer;

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::mem;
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
use crate::core::{Request, SessionId};
use app_ui::{MainAction, PopOutClose, SessionRow, SimPick};
use conn::Conns;
use home::{HomeAction, HomeState};
use render::Gpu;
use session::{default_device, free_devices, Session, Sessions};
use ui::MenuItem;
use viewer::{Kind, MainUi, Pick, View};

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
    // The main window's panels and tabs.
    Main(MainAction),
    // A step of New session: the home screen, then the simulator picker.
    NewSession(NewStep),
    // Pop-out `win`'s close question was answered.
    PopOutClose { win: u32, answer: PopOutClose },
    // The quit question: Quit, or Cancel.
    Quit(bool),
    // A window's Expo prompt was answered (`run`: Run, else Not now / OK).
    Expo { win: u32, metro: FoundMetro, run: bool },
}

pub enum NewStep {
    Home(HomeAction),
    Pick(SimPick),
}

// New session, being set up in the main window: the home screen, and once a
// Mac is opened there (`mac`, open in sh.conns), its simulator picker.
pub struct NewSession {
    pub home: HomeState,
    pub mac: Option<String>,
}

impl NewSession {
    fn new(sh: &Shared) -> NewSession {
        NewSession { home: HomeState::new(sh.config_error.clone()), mac: None }
    }
}

/// The sessions some window shows: the main window's tab and the pop-outs.
pub fn visible(selected: Option<SessionId>, popouts: &[SessionId]) -> HashSet<SessionId> {
    selected.into_iter().chain(popouts.iter().copied()).collect()
}

/// What answering a pop-out's close question does: (close the window, stop the session).
pub fn after_popout_close(a: PopOutClose) -> (bool, bool) {
    match a {
        PopOutClose::BackToApp => (true, false),
        PopOutClose::CloseSession => (true, true),
        PopOutClose::Cancel => (false, false),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Select(SessionId),
    Start,
}

/// A request for simulator `udid` on Mac `mac`: the tab already showing it there, else a new session.
pub fn request_target(sessions: &Sessions, mac: &str, udid: &str) -> Target {
    match sessions.on_mac(mac).find(|s| s.udid == udid) {
        Some(s) => Target::Select(s.id),
        None => Target::Start,
    }
}

// State every session and window uses.
pub struct Shared {
    // The Macs sessions use, one connection each.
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
    // Stream generations are unique across sessions, so events find their session.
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
        sessions: Sessions::default(),
        main: None,
        popouts: Vec::new(),
        selected: None,
        new_session: None,
        quitting: false,
        pending: Vec::new(),
        events,
        next_win: 1,
        first: Some(req),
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
    for s in app.sessions.iter_mut() {
        s.stop(&app.sh);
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
    sessions: Sessions,
    // The main window (None before the event loop starts and once quitting) and the pop-outs.
    main: Option<View>,
    popouts: Vec<View>,
    // The main window's tab.
    selected: Option<SessionId>,
    // New session is being set up; with no sessions it always is.
    new_session: Option<NewSession>,
    // The main window asks whether to quit.
    quitting: bool,
    // `iosway view --device` requests on a Mac (its key) whose simulators aren't known yet.
    pending: Vec<(String, Request)>,
    events: Receiver<UiEvent>,
    next_win: u32,
    // The launch's own request, until the event loop can open windows.
    first: Option<Request>,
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

// Feeds IOSWAY_VIEW_SCRIPT's steps (separated by ';') to the main window,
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
            self.open_main(el);
            if self.main.is_none() {
                return el.exit();
            }
            self.update_main();
            self.on_request(req);
            self.process_outbox(el);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, _: ()) {
        while let Ok(ev) = self.events.try_recv() {
            self.on_event(ev);
        }
        #[cfg(debug_assertions)]
        while let Some(step) = self.script.as_ref().and_then(|r| r.try_recv().ok()) {
            if !self.app_step(&step) {
                self.with_view(None, |v, sh, gpu, sess, main| v.script(sh, gpu, sess, main, &step));
            }
            self.process_outbox(el);
        }
        self.process_outbox(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        let pop = match self.popouts.iter().position(|v| v.window.id() == id) {
            Some(i) => Some(i),
            None if self.main.as_ref().is_some_and(|v| v.window.id() == id) => None,
            None => return,
        };
        let close = match ev {
            WindowEvent::CloseRequested => true,
            ev => self.with_view(pop, |v, sh, gpu, sess, main| v.on_event(sh, gpu, sess, main, ev)).unwrap_or(false),
        };
        // Closing (the window's button, or ⌘W) asks first.
        if close {
            match pop {
                Some(i) => self.popouts[i].closing = true,
                None => self.quitting = true,
            }
            self.redraw_window(pop);
        }
        self.process_outbox(el);
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        for s in self.sessions.iter_mut() {
            s.tick(&self.sh, now);
        }
        for v in self.main.iter_mut().chain(self.popouts.iter_mut()) {
            let sess = v.session().and_then(|id| self.sessions.get_mut(id));
            v.tick(&self.sh, sess, now);
        }
        if self.next_check <= now {
            self.next_check = now + CONFIG_CHECK;
            self.check_config();
        }
        // A session stopped or New session left a Mac: its connection goes if nothing else uses it.
        self.drop_unused_macs();
        let home = self.new_session.as_ref().is_some_and(|n| n.mac.is_none());
        if home && !self.refreshing && self.next_refresh <= now {
            self.refresh_macs();
        }
        let metro = self.sessions.iter().next().is_some() && !self.polling_metros;
        if metro && self.next_metro <= now {
            self.poll_metros();
        }
        self.process_outbox(el);
        let timers = [Some(self.next_check), (home && !self.refreshing).then_some(self.next_refresh), (metro && !self.polling_metros).then_some(self.next_metro)];
        let views = self.main.iter().chain(self.popouts.iter()).filter_map(|v| v.next_deadline());
        match self.sessions.iter().filter_map(|s| s.next_deadline()).chain(views).chain(timers.into_iter().flatten()).min() {
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t.max(now + Duration::from_millis(1)))),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl App {
    // Runs `f` on the main window (`pop` None) or pop-out `pop`, with the
    // session it shows and, for the main window, what its egui shows.
    fn with_view<R>(&mut self, pop: Option<usize>, f: impl FnOnce(&mut View, &Shared, &mut Gpu, Option<&mut Session>, Option<&mut MainUi>) -> R) -> Option<R> {
        let parts = pop.is_none().then(|| self.main_parts());
        let gpu = self.gpu.as_mut()?;
        let v = match pop {
            None => self.main.as_mut()?,
            Some(i) => self.popouts.get_mut(i)?,
        };
        let sess = v.session().and_then(|id| self.sessions.get_mut(id));
        let mut main = parts.map(|(rows, pick)| MainUi { rows, selected: self.selected, new_session: self.new_session.as_mut(), pick, quitting: self.quitting });
        Some(f(v, &self.sh, gpu, sess, main.as_mut()))
    }

    // The main window's session rows, and the simulator picker once New
    // session's Mac lists its simulators. The shown session's output is made
    // one slice for the output panel.
    fn main_parts(&mut self) -> (Vec<SessionRow>, Option<Pick>) {
        if let Some(s) = self.main_shows().and_then(|id| self.sessions.get_mut(id)) {
            s.output.make_contiguous();
        }
        let mac_name = |k: &str| self.sh.conns.get(k).map_or_else(|| k.to_string(), |c| home::name(&c.cfg));
        let names: Vec<(String, String)> = self.sessions.iter().map(|s| (s.name.clone(), mac_name(&s.mac))).collect();
        let rows = self
            .sessions
            .iter()
            .zip(app_ui::tab_labels(&names))
            .zip(names)
            .map(|((s, tab), (sim, mac))| SessionRow {
                id: s.id,
                tab,
                mac,
                sim,
                project: s.metro.as_ref().and_then(|m| m.root.file_name()).map(|n| n.to_string_lossy().into_owned()),
                metro: match &s.metro {
                    Some(m) => app_ui::MetroState::Running { port: m.port, mac_port: m.mac_port },
                    None => app_ui::MetroState::None,
                },
                running: s.running,
            })
            .collect();
        let pick = self.new_session.as_ref().and_then(|n| n.mac.as_deref()).and_then(|k| self.sh.conns.get(k)).filter(|c| c.devices_loaded).map(|c| {
            let free = free_devices(&c.devices, &self.sessions, &c.key);
            Pick {
                mac: home::name(&c.cfg),
                default: default_device(&free).map(|d| d.udid.clone()),
                items: free.iter().map(|d| MenuItem { udid: d.udid.clone(), name: d.name.clone(), runtime: d.runtime.clone(), note: if d.state == "Booted" { " · running" } else { "" } }).collect(),
            }
        });
        (rows, pick)
    }

    fn redraw_window(&self, pop: Option<usize>) {
        match pop {
            Some(i) => self.popouts[i].redraw_now(),
            None => self.redraw_main(),
        }
    }

    fn redraw_main(&self) {
        if let Some(m) = &self.main {
            m.redraw_now();
        }
    }

    // What the main window's central part shows: the selected tab, or none
    // (the home screen) while a new session is set up.
    fn main_shows(&self) -> Option<SessionId> {
        self.selected.filter(|_| self.new_session.is_none())
    }

    // After a select, start, stop or New session: the main window shows what
    // it should (with no sessions, New session), and only shown sessions stream.
    fn update_main(&mut self) {
        if self.sessions.iter().next().is_none() && self.new_session.is_none() {
            self.new_session = Some(NewSession::new(&self.sh));
            self.refresh_macs();
        }
        let shows = self.main_shows();
        if let Some(m) = self.main.as_mut() {
            if m.session() != shows {
                m.show(&self.sh, &mut self.sessions, shows);
            }
            m.redraw_now();
        }
        self.sync_visibility();
    }

    // Only sessions some window shows get video; the others pause (and keep their last frame).
    fn sync_visibility(&mut self) {
        let popouts: Vec<SessionId> = self.popouts.iter().filter_map(|v| v.session()).collect();
        let shown = visible(self.main_shows(), &popouts);
        for s in self.sessions.iter_mut() {
            s.set_visible(&self.sh, shown.contains(&s.id));
        }
    }

    // Connections no session, New session or waiting request uses any more are closed.
    fn drop_unused_macs(&mut self) {
        let waiting = self.new_session.iter().filter_map(|n| n.mac.clone()).chain(self.pending.iter().map(|(m, _)| m.clone()));
        let used: HashSet<String> = self.sessions.iter().map(|s| s.mac.clone()).chain(waiting).collect();
        self.sh.conns.retain(|k| used.contains(k));
    }

    // config.json's current Mac, opened (or reused).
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
                    Out::Main(MainAction::Select(id)) => {
                        self.selected = Some(id);
                        self.new_session = None;
                        self.update_main();
                    }
                    Out::Main(MainAction::New) => {
                        if self.new_session.is_none() {
                            self.new_session = Some(NewSession::new(&self.sh));
                            self.refresh_macs();
                        }
                        self.update_main();
                    }
                    Out::Main(MainAction::Stop(id)) => self.stop_session(id),
                    Out::Main(MainAction::PopOut(id)) => self.pop_out(el, id),
                    Out::NewSession(NewStep::Home(action)) => self.on_home(action),
                    Out::NewSession(NewStep::Pick(pick)) => self.on_pick(pick),
                    Out::PopOutClose { win, answer } => self.on_popout_close(win, answer),
                    Out::Quit(true) => {
                        // The sessions stop (and recordings are saved) once the event loop returns, in main().
                        self.popouts.clear();
                        self.main = None;
                        el.exit();
                    }
                    Out::Quit(false) => {
                        self.quitting = false;
                        self.redraw_main();
                    }
                    Out::Expo { win, metro, run } => self.on_expo(win, metro, run),
                }
            }
        }
    }

    // A new window of `kind`, beside `near`; the GPU is set up with the first.
    fn new_window(&mut self, el: &ActiveEventLoop, kind: Kind, near: Option<&Window>) -> Result<View, String> {
        let window = Arc::new(el.create_window(viewer::attributes(el, near, kind)).map_err(|e| e.to_string())?);
        let surface = match self.gpu.as_mut() {
            Some(gpu) => gpu.surface(window.clone())?,
            None => {
                let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(Box::new(el.owned_display_handle())));
                let (gpu, surface) = Gpu::new(instance, window.clone(), &self.sh.rt)?;
                self.gpu = Some(gpu);
                surface
            }
        };
        let id = self.next_win;
        self.next_win += 1;
        Ok(View::new(id, kind, window, surface))
    }

    fn open_main(&mut self, el: &ActiveEventLoop) {
        match self.new_window(el, Kind::Main, None) {
            Ok(mut v) => {
                v.bring_to_front();
                self.main = Some(v);
            }
            Err(e) => platform::error_box(&format!("iosway couldn't open its window: {e}")),
        }
    }

    // Session `id` in its own window (one already open comes to the front).
    fn pop_out(&mut self, el: &ActiveEventLoop, id: SessionId) {
        if let Some(v) = self.popouts.iter_mut().find(|v| v.session() == Some(id)) {
            return v.bring_to_front();
        }
        let near = self.main.as_ref().map(|m| m.window.clone());
        match self.new_window(el, Kind::PopOut(id), near.as_deref()) {
            Ok(mut v) => {
                v.show(&self.sh, &mut self.sessions, Some(id));
                v.bring_to_front();
                self.popouts.push(v);
                self.sync_visibility();
            }
            Err(e) => self.toast_app(format!("Couldn't open a window: {e}"), true),
        }
    }

    fn on_popout_close(&mut self, win: u32, answer: PopOutClose) {
        let Some(i) = self.popouts.iter().position(|v| v.id == win) else { return };
        let (close, stop) = after_popout_close(answer);
        if !close {
            return self.popouts[i].redraw_now();
        }
        let v = self.popouts.remove(i);
        let id = v.session();
        if let Some(s) = id.and_then(|id| self.sessions.get(id)) {
            s.unwatch(&v.window);
        }
        match id.filter(|_| stop) {
            Some(id) => self.stop_session(id),
            None => self.sync_visibility(),
        }
    }

    /// A session on `mac` (a key in sh.conns, its simulators known) with
    /// `device` (a query, or the default free one); its tab is selected.
    pub fn start_session(&mut self, mac: String, device: Option<String>) -> Result<SessionId, String> {
        self.start_on(mac, device, "balanced".into())
    }

    fn start_on(&mut self, mac: String, device: Option<String>, quality: String) -> Result<SessionId, String> {
        let c = self.sh.conns.get(&mac).ok_or("That Mac isn't open.")?;
        if !c.devices_loaded {
            return Err(format!("{}'s simulators aren't listed yet.", home::name(&c.cfg)));
        }
        let free = free_devices(&c.devices, &self.sessions, &mac);
        let device = match &device {
            Some(q) => match c.match_device(q) {
                Some(d) if free.iter().any(|f| f.udid == d.udid) => d,
                Some(d) => return Err(format!("{} is already open in another session.", d.name)),
                None => return Err(format!("No simulator matches \"{q}\".")),
            },
            None => default_device(&free).cloned().ok_or_else(|| {
                if c.devices.is_empty() { "No iOS simulators on the Mac." } else { "Every simulator on this Mac is already open in another session." }.to_string()
            })?,
        };
        let id = self.sessions.next_id();
        let s = Session::start(&self.sh, id, mac, &device, quality);
        self.sessions.add(s);
        self.selected = Some(id);
        self.new_session = None;
        self.update_main();
        Ok(id)
    }

    /// Stops session `id`: its pop-out closes, the next tab is selected, and
    /// its Mac's connection goes if nothing else uses it.
    pub fn stop_session(&mut self, id: SessionId) {
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        let Some(i) = ids.iter().position(|x| *x == id) else { return };
        if let Some(mut s) = self.sessions.remove(id) {
            s.stop(&self.sh);
        }
        self.popouts.retain(|v| v.session() != Some(id));
        if self.selected == Some(id) {
            self.selected = ids.get(i + 1).or(i.checked_sub(1).and_then(|j| ids.get(j))).copied();
        }
        self.update_main();
    }

    // A later `iosway view` (or the launch's own request) brings the main
    // window forward. With a device, on the current Mac: its tab, else a new
    // session, once the Mac's simulators are known.
    fn on_request(&mut self, req: Request) {
        if let Some(m) = self.main.as_mut() {
            m.bring_to_front();
        }
        if req.device.is_none() {
            if let Some(s) = self.main_shows().and_then(|id| self.sessions.get_mut(id)) {
                s.refresh(&self.sh, req.quality.as_deref());
            }
            return;
        }
        match self.current_mac() {
            Some(mac) => {
                if let Some(c) = self.sh.conns.get(&mac).filter(|c| !c.devices_loaded) {
                    let name = home::name(&c.cfg);
                    self.note(format!("Connecting to {name}…"));
                }
                self.pending.push((mac, req));
                self.run_pending();
            }
            None => self.toast_app("No current Mac to open that simulator on. Pair one here.".into(), true),
        }
    }

    // Requests whose Mac's simulators are now known (or whose Mac is gone).
    fn run_pending(&mut self) {
        for (mac, req) in mem::take(&mut self.pending) {
            let Some(c) = self.sh.conns.get(&mac) else { continue };
            if c.state == Mac::Refused {
                let msg = c.lost_msg.clone();
                self.toast_app(msg, true);
                continue;
            }
            if !c.devices_loaded {
                self.pending.push((mac, req));
                continue;
            }
            let query = req.device.clone().unwrap_or_default();
            let Some(d) = c.match_device(&query) else {
                self.toast_app(format!("No simulator matches \"{query}\"."), true);
                continue;
            };
            match request_target(&self.sessions, &mac, &d.udid) {
                Target::Select(id) => {
                    if let Some(s) = self.sessions.get_mut(id) {
                        s.refresh(&self.sh, req.quality.as_deref());
                    }
                    self.sh.out(Out::Main(MainAction::Select(id)));
                }
                Target::Start => {
                    let quality = req.quality.unwrap_or_else(|| "balanced".into());
                    if let Err(e) = self.start_on(mac, Some(d.udid), quality) {
                        self.toast_app(e, true);
                    }
                }
            }
        }
    }

    fn load_devices(&self, mac: &str) {
        let Some(c) = self.sh.conns.get(mac) else { return };
        let (client, cfg, ui, mac, epoch) = (c.client.clone(), c.cfg.clone(), self.sh.ui.clone(), c.key.clone(), c.epoch);
        self.sh.rt.spawn(async move {
            let result = net::get_devices(&client, &cfg).await;
            ui.send(UiEvent::Devices { mac, epoch, result });
        });
    }

    // ---- New session ---------------------------------------------------------------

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

    fn on_home(&mut self, action: HomeAction) {
        let store = ConfigStore::from_env();
        match action {
            HomeAction::Refresh => self.refresh_macs(),
            HomeAction::Open(k) => match store.macs().into_iter().find(|c| key(c) == k) {
                Some(cfg) => self.open_mac(cfg),
                None => self.note("Couldn't open that Mac: it isn't paired any more."),
            },
            HomeAction::Pair { host, port, code } => {
                let ui = self.sh.ui.clone();
                self.sh.rt.spawn(async move {
                    let result = iosway_core::pairing::pair_with_code(&store, CodePairRequest { host, port, code }).await.map(|_| ());
                    ui.send(UiEvent::Paired { result });
                });
            }
            HomeAction::Wake(k) => {
                let Some(cfg) = store.macs().into_iter().find(|c| key(c) == k) else { return };
                let Some(info) = cfg.wake.clone() else { return };
                self.note(format!("Waking {}… It shows under Paired once it answers.", home::name(&cfg)));
                let ui = self.sh.ui.clone();
                self.sh.rt.spawn(async move {
                    if let Err(e) = iosway_core::wake::send(&info).await {
                        ui.toast(None, format!("Couldn't wake {}: {e}", home::name(&cfg)), true);
                    }
                });
                self.refresh_macs();
            }
            HomeAction::Forget(k) => {
                if let Err(e) = store.remove_mac(&k) {
                    self.note(format!("Couldn't forget that Mac: {e}"));
                }
                self.refresh_macs();
            }
        }
    }

    // New session moves on to Mac `cfg` (opened on the home screen, or just
    // paired): its simulator picker shows once the Mac lists them. A changed
    // saved Mac is reconnected first, so its sessions don't keep the old address or token.
    fn open_mac(&mut self, cfg: Config) {
        self.check_config();
        let c = self.sh.conns.open(self.sh.rt.handle(), cfg, &self.sh.ui);
        let (k, state, msg, name) = (c.key.clone(), c.state, c.lost_msg.clone(), home::name(&c.cfg));
        let Some(ns) = self.new_session.as_mut() else { return };
        if state == Mac::Refused {
            ns.home.note = Some(msg);
        } else {
            ns.home.note = Some(format!("Connecting to {name}…"));
            ns.mac = Some(k.clone());
            // A Mac other sessions use already: its list again, for simulators added since.
            if state == Mac::Online {
                self.load_devices(&k);
            }
        }
        self.redraw_main();
    }

    fn on_pick(&mut self, pick: SimPick) {
        let Some(ns) = self.new_session.as_mut() else { return };
        match pick {
            SimPick::Start(udid) => {
                let Some(mac) = ns.mac.clone() else { return };
                if let Err(e) = self.start_session(mac, Some(udid)) {
                    self.note(e);
                }
            }
            SimPick::Back => {
                ns.mac = None;
                ns.home.note = None;
            }
            // With no sessions there's nothing else to show: back to the Macs.
            SimPick::Cancel if self.sessions.iter().next().is_none() => {
                ns.mac = None;
                ns.home.note = None;
            }
            SimPick::Cancel => self.new_session = None,
        }
        self.update_main();
    }

    // A line on the home screen.
    fn note(&mut self, text: impl Into<String>) {
        if let Some(ns) = self.new_session.as_mut() {
            ns.home.note = Some(text.into());
        }
        self.redraw_main();
    }

    // On the main window's session, or its home screen.
    fn toast_app(&mut self, text: String, err: bool) {
        match self.main_shows().and_then(|id| self.sessions.get_mut(id)) {
            Some(s) => s.toast(text, err),
            None => self.note(text),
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
        if self.sessions.iter().next().is_none() {
            return;
        }
        for m in ask {
            // The window in front that shows a simulator and has nothing else open asks.
            let free = self.main.iter_mut().chain(self.popouts.iter_mut()).filter(|v| v.can_prompt()).max_by_key(|v| v.last_active);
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

    // A Mac paired again (a new address or token) or unpaired in a terminal:
    // only that Mac's sessions reconnect, or show it's gone. A file that can't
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
            for s in self.sessions.iter_mut().filter(|s| s.mac == k) {
                if refused {
                    s.on_mac_lost(true, &msg);
                } else {
                    s.on_mac_changed(&self.sh);
                }
            }
            if refused {
                self.mac_lost_views(&k, &msg);
            }
        }
    }

    // Mac `key` went away: windows on its sessions let go of a gesture, New
    // session stops waiting for it and says why, and requests for it are dropped.
    fn mac_lost_views(&mut self, key: &str, msg: &str) {
        for v in self.main.iter_mut().chain(self.popouts.iter_mut()) {
            if v.session().and_then(|id| self.sessions.get(id)).is_some_and(|s| s.mac == key) {
                v.drop_gesture();
            }
        }
        if let Some(ns) = self.new_session.as_mut().filter(|n| n.mac.as_deref() == Some(key)) {
            ns.mac = None;
            ns.home.note = Some(msg.to_string());
            self.redraw_main();
        }
        self.pending.retain(|(m, _)| m != key);
    }

    fn on_event(&mut self, ev: UiEvent) {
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
                        self.run_pending();
                        // New session's picker, if it waits for this Mac.
                        self.redraw_main();
                    }
                    Err(e) => {
                        let msg = format!("Couldn't list simulators: {e}");
                        if self.pending.iter().any(|(m, _)| *m == mac) {
                            self.toast_app(msg.clone(), true);
                        }
                        self.mac_lost_views(&mac, &msg);
                    }
                }
            }
            UiEvent::Macs(list) => {
                self.sh.macs = Some(list);
                self.refreshing = false;
                self.next_refresh = Instant::now() + REFRESH;
                if self.new_session.is_some() {
                    self.redraw_main();
                }
            }
            UiEvent::Paired { result } => match result {
                // Pairing saved the Mac and made it current.
                Ok(()) => match config::load() {
                    Ok(Some(cfg)) => self.open_mac(cfg),
                    Ok(None) => self.note("Paired, but config.json lists no current Mac."),
                    Err(e) => self.note(e),
                },
                Err(e) => {
                    if let Some(ns) = self.new_session.as_mut() {
                        ns.home.pair_failed(pair_error_text(&e), e.to_string());
                    }
                    self.redraw_main();
                }
            },
            UiEvent::Metros(found) => self.on_metros(found),
            UiEvent::Live { gen, ev } => {
                let sh = &self.sh;
                let refused = self.sessions.by_gen(gen).and_then(|s| Some((s.on_live(sh, ev)?, s.mac.clone())));
                if let Some((reason, mac)) = refused {
                    self.on_mac(&mac, MacState::Refused(reason));
                }
            }
            UiEvent::FallbackError { gen, msg } => {
                if let Some(s) = self.sessions.by_gen(gen) {
                    s.on_fallback_error(&self.sh, &msg);
                }
            }
            UiEvent::Toast { session, text, err } => match session {
                Some(id) => {
                    if let Some(s) = self.sessions.get_mut(id) {
                        s.toast(text, err);
                    }
                }
                None => self.toast_app(text, err),
            },
            UiEvent::Video { session, ev } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.on_video(&self.sh, ev);
                }
            }
            UiEvent::RecordingEnded { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.recording_ended();
                }
            }
            UiEvent::Pasteboard { session, text, copied } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.on_pasteboard(text, copied);
                }
            }
            UiEvent::Request(req) => self.on_request(req),
        }
    }

    fn on_mac(&mut self, key: &str, state: MacState) {
        let Some(c) = self.sh.conns.get_mut(key) else { return };
        match state {
            MacState::Online => {
                let was = std::mem::replace(&mut c.state, Mac::Online);
                for s in self.sessions.iter_mut().filter(|s| s.mac == key) {
                    s.on_mac_online(&self.sh, was);
                }
                if was != Mac::Online {
                    self.load_devices(key);
                }
            }
            MacState::Offline(_) | MacState::Refused(_) if c.state == Mac::Refused => {}
            state => {
                let refused = matches!(state, MacState::Refused(_));
                let (MacState::Offline(msg) | MacState::Refused(msg)) = state else { return };
                c.state = if refused { Mac::Refused } else { Mac::Offline };
                c.lost_msg = msg.clone();
                c.renew_client(self.sh.rt.handle(), &self.sh.ui);
                for s in self.sessions.iter_mut().filter(|s| s.mac == key) {
                    s.on_mac_lost(refused, &msg);
                }
                self.mac_lost_views(key, &msg);
            }
        }
    }

    // Debug builds: the app's own script steps (the main window's buttons and
    // questions, by name): new, tab N (from 1), stop, popout (the selected
    // tab), pick [NAME] (in the simulator picker; the default without a
    // name), closepop back|close|cancel (the first pop-out), quit yes|no.
    // False for a step the main window takes (viewer.rs View::script).
    #[cfg(debug_assertions)]
    fn app_step(&mut self, step: &str) -> bool {
        let w: Vec<&str> = step.split_whitespace().collect();
        let no = |m: &str| {
            eprintln!("iosway-agent: script: {m}");
            true
        };
        let out = match (w.first().copied(), w.get(1).copied()) {
            (Some("new"), _) => Out::Main(MainAction::New),
            (Some("tab"), n) => match n.and_then(|n| n.parse::<usize>().ok()).and_then(|n| self.sessions.iter().nth(n.wrapping_sub(1))) {
                Some(s) => Out::Main(MainAction::Select(s.id)),
                None => return no(&format!("no tab {n:?}")),
            },
            (Some("stop"), _) => match self.selected {
                Some(id) => Out::Main(MainAction::Stop(id)),
                None => return no("no session to stop"),
            },
            (Some("popout"), _) => match self.main_shows() {
                Some(id) => Out::Main(MainAction::PopOut(id)),
                None => return no("no session to pop out"),
            },
            (Some("pick"), _) => {
                let Some(pick) = self.main_parts().1 else { return no("no simulator picker") };
                let q = w[1..].join(" ").to_lowercase();
                let udid = match q.is_empty() {
                    true => pick.default,
                    false => pick.items.iter().find(|i| i.name.to_lowercase() == q || i.udid.to_lowercase() == q).map(|i| i.udid.clone()),
                };
                match udid {
                    Some(u) => Out::NewSession(NewStep::Pick(SimPick::Start(u))),
                    None => return no(&format!("no free simulator {q:?}")),
                }
            }
            (Some("closepop"), a) => {
                let Some(win) = self.popouts.first().map(|v| v.id) else { return no("no pop-out") };
                let answer = match a {
                    Some("back") => PopOutClose::BackToApp,
                    Some("close") => PopOutClose::CloseSession,
                    _ => PopOutClose::Cancel,
                };
                Out::PopOutClose { win, answer }
            }
            (Some("quit"), a) => Out::Quit(a == Some("yes")),
            _ => return false,
        };
        self.sh.out(out);
        true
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

    const S1: SessionId = SessionId(1);
    const S3: SessionId = SessionId(3);

    #[test]
    fn visible_is_the_selected_tab_and_the_popouts() {
        assert_eq!(visible(Some(S1), &[S3]), HashSet::from([S1, S3]));
        assert_eq!(visible(Some(S1), &[S1]), HashSet::from([S1]));
        assert!(visible(None, &[]).is_empty());
    }

    #[test]
    fn after_popout_close_keeps_or_stops() {
        assert_eq!(after_popout_close(PopOutClose::BackToApp), (true, false));
        assert_eq!(after_popout_close(PopOutClose::CloseSession), (true, true));
        assert_eq!(after_popout_close(PopOutClose::Cancel), (false, false));
    }

    #[test]
    fn request_target_selects_an_open_simulator_on_that_mac_only() {
        let d = crate::core::net::Device { udid: "X".into(), name: "iPhone 17".into(), state: "Booted".into(), runtime: "iOS 26.0".into(), rank: 0 };
        let mut sessions = Sessions::default();
        let id = sessions.next_id();
        sessions.add(Session::new(id, "mac-a".into(), &d, "balanced".into()));
        assert_eq!(request_target(&sessions, "mac-a", "X"), Target::Select(id));
        assert_eq!(request_target(&sessions, "mac-b", "X"), Target::Start);
        assert_eq!(request_target(&sessions, "mac-a", "Y"), Target::Start);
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
