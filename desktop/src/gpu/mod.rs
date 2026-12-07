// The winit + wgpu app (Windows, macOS and Linux): the process, one connection
// per Mac shared by the sessions on it (gpu/conn.rs), the sessions (one Mac and
// one simulator each, gpu/session.rs) and the windows drawing them
// (gpu/viewer.rs): the main window, with a tab per session, and pop-outs of
// single sessions. Background events are routed to the right session or
// window. New session shows the home screen (gpu/home.rs) in the main window;
// opening a Mac there asks which of its free simulators to start. A Metro
// started on this PC asks which session it's for, and runs that session's
// project through the CLI's run path (iosway_core::run_ios). `iosway mcp`
// reaches the app on a loopback endpoint (start_endpoint, app.json): AI agents
// list, attach to and start sessions, hand a session their Metro and run it
// through the same run path (gpu/agents.rs keeps who is on which session).
// The app doesn't follow or change config.json's current Mac; only pairing sets it.

mod agents;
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

use iosway_core::app_link::{self, AgentId, AppFile, Reply, ServerEvent, SessionInfo, ToApp};
use iosway_core::config::{key, new_client_id};
use iosway_core::metro::{find_metros, FoundMetro};
use iosway_core::macs::MacList;
use iosway_core::pairing::{pair_error_text, CodePairRequest};
use iosway_core::run_ios::{run_ios, IosOptions, RunLine, Style};
use iosway_core::{tunnel_files, ConfigStore};

use crate::core::config::{self, Config};
use crate::core::net::{self, MacState};
use crate::core::ui::{UiEvent, UiSink};
use crate::core::{Request, SessionId};
use agents::{AgentRun, Agents};
use app_ui::{MainAction, MetroAnswer, MetroState, PopOutClose, SessionRow, SimPick};
use conn::Conns;
use home::{HomeAction, HomeState};
use render::Gpu;
use session::{default_device, free_devices, Metro, Session, Sessions};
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
    // The question Stop asks: Stop, or Cancel.
    Stop(bool),
    // The Metro popup was answered for `metro`.
    Metro { metro: FoundMetro, answer: MetroAnswer },
    // Stop on the agents banner: the agents on that session are told to stop.
    StopAgents(SessionId),
}

pub enum NewStep {
    Home(HomeAction),
    Pick(SimPick),
}

// New session, being set up in the main window: the home screen, and once a
// Mac is opened there (`mac`, open in sh.conns), its simulator picker. Opened
// from the Metro popup's New session, the new session connects `metro`.
pub struct NewSession {
    pub home: HomeState,
    pub mac: Option<String>,
    pub metro: Option<FoundMetro>,
}

impl NewSession {
    fn new(sh: &Shared) -> NewSession {
        NewSession { home: HomeState::new(sh.config_error.clone()), mac: None, metro: None }
    }
}

/// A session's run: its Mac's key, and `run ios` on its simulator with its
/// Metro's port, through the tunnel (the rest as `iosway run ios` with no
/// options). An agent may rebuild, or relaunch (no sync).
pub fn run_options(s: &Session, rebuild: bool, relaunch: bool) -> (String, IosOptions) {
    // ponytail: only called with a Metro connected; 8081 is Metro's own default.
    let port = s.metro.as_ref().map_or(8081, |m| m.port);
    (s.mac.clone(), IosOptions { device: Some(s.udid.clone()), metro_port: port, rebuild, skip_sync: relaunch, ..Default::default() })
}

/// A request waiting for its Mac's simulators: `iosway view --device`, or an
/// agent's start_session (`agent`: who to answer, and the request's id).
pub struct Pending {
    pub mac: String,
    pub req: Request,
    pub agent: Option<(AgentId, u64)>,
}

/// The endpoint `iosway mcp` finds through app.json: loopback, a new token
/// each launch. Its events reach the window thread as UiEvent::Agent.
fn start_endpoint(store: &ConfigStore, rt: &tokio::runtime::Handle, ui: UiSink) -> std::io::Result<AppFile> {
    let listener = rt.block_on(app_link::bind())?;
    let f = AppFile { port: listener.local_addr()?.port(), token: new_client_id(), pid: std::process::id() };
    app_link::write_app_file(store, &f).map_err(|e| std::io::Error::other(e.to_string()))?;
    rt.spawn(app_link::serve(listener, f.token.clone(), move |ev| ui.send(UiEvent::Agent(ev))));
    Ok(f)
}

/// The toast after Stop on the agents banner, naming them as the banner does.
pub fn stopped_text(agents: &[String]) -> Option<String> {
    let text = app_ui::banner_text(agents)?;
    let who = text.trim_end_matches(" is using this session").trim_end_matches(" are using this session");
    Some(format!("Stopped {who}. It may carry on after its next call."))
}

/// A session's Metro as the left panel shows it: running if the last poll found it.
pub fn metro_state(m: Option<&Metro>, last_poll: &HashSet<MetroKey>) -> MetroState {
    match m {
        None => MetroState::None,
        Some(m) if last_poll.contains(&(m.port, m.root.clone())) => MetroState::Running { port: m.port, mac_port: m.mac_port },
        Some(m) => MetroState::Stopped { port: m.port },
    }
}

/// Whether a session other than `except` on Mac `mac` has a Metro on `port`
/// (then its tunnel port stays when `except` stops).
pub fn port_still_used(sessions: &Sessions, mac: &str, port: u16, except: SessionId) -> bool {
    sessions.on_mac(mac).any(|s| s.id != except && s.metro.as_ref().is_some_and(|m| m.port == port))
}

/// The sessions some window shows: the main window's tab and the pop-outs.
pub fn visible(selected: Option<SessionId>, popouts: &[SessionId]) -> HashSet<SessionId> {
    selected.into_iter().chain(popouts.iter().copied()).collect()
}

/// Whether a session other than `except` on Mac `mac` shows simulator `udid`
/// (then Stop leaves it on).
pub fn sim_still_used(sessions: &Sessions, mac: &str, udid: &str, except: SessionId) -> bool {
    sessions.on_mac(mac).any(|s| s.id != except && s.udid == udid)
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
    let store = ConfigStore::from_env();
    if let Err(e) = start_endpoint(&store, rt.handle(), ui.clone()) {
        eprintln!("iosway-agent: couldn't open the endpoint for AI agents ({e}); iosway mcp won't find this app");
    }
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
        stop_asked: None,
        shutting_down: Vec::new(),
        pending: Vec::new(),
        agents: Agents::default(),
        events,
        next_win: 1,
        first: Some(req),
        refreshing: false,
        next_refresh: Instant::now(),
        next_check: Instant::now() + CONFIG_CHECK,
        metros_seen: HashSet::new(),
        dismissed: HashSet::new(),
        metro_asks: Vec::new(),
        polling_metros: false,
        next_metro: Instant::now(),
        #[cfg(debug_assertions)]
        script,
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("iosway-agent: {e}");
    }
    // Quitting, however the event loop ended, shuts down every simulator this app
    // has a session on, whoever booted it; the calls get about 3 s in all to go out.
    let mut shutdowns: Vec<_> = app.sessions.iter().filter_map(|s| s.shut_down_simulator(&app.sh)).collect();
    shutdowns.extend(app.shutting_down.drain(..).map(|(_, t)| t));
    wait_for(&app.sh.rt, shutdowns, Duration::from_secs(3));
    for s in app.sessions.iter_mut() {
        s.stop(&app.sh);
    }
    // Recordings still saving get a little time to land in Downloads.
    wait_for(&app.sh.rt, app.sh.saves.take(), Duration::from_secs(15));
    #[cfg(unix)]
    let _ = std::fs::remove_file(&sock);
    app_link::remove_app_file(&store, std::process::id());
    app.sh.rt.shutdown_background();
}

// The home screen's list is made again this often while it shows.
const REFRESH: Duration = Duration::from_secs(5);
// config.json is read this often to notice a Mac paired again or unpaired in a terminal.
const CONFIG_CHECK: Duration = Duration::from_secs(3);
// Metro is looked for this often (8081-8085, 500 ms each, at once).
const METRO_POLL: Duration = Duration::from_secs(3);

pub type MetroKey = (u16, PathBuf);

fn metro_key(m: &FoundMetro) -> MetroKey {
    (m.port, m.root.clone())
}

// A Metro's project as the app names it: its folder's name.
pub fn project_name(root: &std::path::Path) -> String {
    root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned())
}

// The Metros of this poll to ask about: not in the last poll (`prev`) and not
// dismissed with "Not now". The app forgets a dismissal once that Metro is
// missing from a poll, so a restarted Metro is asked about again.
fn should_ask(prev: &HashSet<MetroKey>, dismissed: &HashSet<MetroKey>, now: &[FoundMetro]) -> Vec<FoundMetro> {
    now.iter().filter(|m| !prev.contains(&metro_key(m)) && !dismissed.contains(&metro_key(m))).cloned().collect()
}

// Waits for `tasks`, up to `limit` in all. The timer is made inside block_on:
// tokio's timers need the runtime, and main() isn't in it (made outside, it panics).
fn wait_for<T>(rt: &tokio::runtime::Runtime, tasks: Vec<tokio::task::JoinHandle<T>>, limit: Duration) {
    rt.block_on(async move {
        let _ = tokio::time::timeout(limit, async {
            for t in tasks {
                let _ = t.await;
            }
        })
        .await;
    });
}

/// should_ask, minus Metros a session already has (an agent's handoff included).
fn to_ask(prev: &HashSet<MetroKey>, dismissed: &HashSet<MetroKey>, now: &[FoundMetro], connected: &HashSet<MetroKey>) -> Vec<FoundMetro> {
    should_ask(prev, dismissed, now).into_iter().filter(|m| !connected.contains(&metro_key(m))).collect()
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
    // Simulator shutdowns still on their way, by Mac: that Mac's connection stays
    // until they land, since the host ends a PC's requests when its last connection goes.
    shutting_down: Vec<(String, tokio::task::JoinHandle<()>)>,
    // The main window asks whether to stop this session (its Stop).
    stop_asked: Option<SessionId>,
    // `iosway view --device` and agents' start requests on a Mac whose simulators aren't known yet.
    pending: Vec<Pending>,
    // AI agents on the endpoint, and their sessions.
    agents: Agents,
    events: Receiver<UiEvent>,
    next_win: u32,
    // The launch's own request, until the event loop can open windows.
    first: Option<Request>,
    // The home screen's list is being made; when to make it again.
    refreshing: bool,
    next_refresh: Instant,
    // When to look at config.json again for a current Mac changed elsewhere.
    next_check: Instant,
    // Metros in the last poll, and those answered (not asked about again
    // until they restart); a poll is running; when the next one is due.
    metros_seen: HashSet<MetroKey>,
    dismissed: HashSet<MetroKey>,
    // Metros to ask about in the main window, one popup at a time.
    metro_asks: Vec<FoundMetro>,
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
        // An agent's banner linger ended: its banner goes.
        for id in self.agents.linger_over(now) {
            self.redraw_session(id);
        }
        // A session stopped or New session left a Mac: its connection goes if nothing else uses it.
        self.drop_unused_macs();
        let home = self.new_session.as_ref().is_some_and(|n| n.mac.is_none());
        if home && !self.refreshing && self.next_refresh <= now {
            self.refresh_macs();
        }
        if !self.polling_metros && self.next_metro <= now {
            self.poll_metros();
        }
        self.process_outbox(el);
        let timers = [Some(self.next_check), (home && !self.refreshing).then_some(self.next_refresh), (!self.polling_metros).then_some(self.next_metro)];
        let views = self.main.iter().chain(self.popouts.iter()).filter_map(|v| v.next_deadline());
        let timers = timers.into_iter().flatten().chain(self.agents.next_deadline());
        match self.sessions.iter().filter_map(|s| s.next_deadline()).chain(views).chain(timers).min() {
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
        // ponytail: the banner's text is worked out per event; a few names, cheap.
        v.agents = v.session().and_then(|id| app_ui::banner_text(&self.agents.acting_on(id, Instant::now())));
        let sess = v.session().and_then(|id| self.sessions.get_mut(id));
        // The Metro popup waits while another question is open.
        let metro = self.metro_asks.first().filter(|_| !self.quitting && self.stop_asked.is_none() && parts.as_ref().is_some_and(|p| p.1.is_none())).cloned();
        let mut main = parts.map(|(rows, pick)| MainUi { rows, selected: self.selected, new_session: self.new_session.as_mut(), pick, quitting: self.quitting, stop: self.stop_asked, metro });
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
                project: s.metro.as_ref().map(|m| project_name(&m.root)),
                metro: metro_state(s.metro.as_ref(), &self.metros_seen),
                running: s.running,
                agents: self.agents.names_on(s.id),
            })
            .collect();
        let pick = self.new_session.as_ref().and_then(|n| n.mac.as_deref()).and_then(|k| self.sh.conns.get(k)).filter(|c| c.devices_loaded).map(|c| {
            let free = free_devices(&c.devices, &self.sessions, &c.key);
            Pick {
                mac: home::name(&c.cfg),
                default: default_device(&free).map(|d| d.udid.clone()),
                items: free.iter().map(|d| MenuItem { udid: d.udid.clone(), name: d.name.clone(), runtime: d.runtime.clone(), note: if d.state == "Booted" { " · running" } else { "" }, in_use_by: d.in_use_by.clone() }).collect(),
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
        let waiting = self.new_session.iter().filter_map(|n| n.mac.clone()).chain(self.pending.iter().map(|p| p.mac.clone()));
        self.shutting_down.retain(|(_, t)| !t.is_finished());
        let shutting = self.shutting_down.iter().map(|(mac, _)| mac.clone());
        let used: HashSet<String> = self.sessions.iter().map(|s| s.mac.clone()).chain(waiting).chain(shutting).collect();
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
                    // Stop asks first; only its answer stops the session.
                    Out::Main(MainAction::Stop(id)) => {
                        self.stop_asked = Some(id);
                        self.redraw_main();
                    }
                    Out::Stop(yes) => {
                        if let Some(id) = self.stop_asked.take().filter(|_| yes) {
                            self.stop_and_shut_down(id);
                        }
                        self.redraw_main();
                    }
                    Out::Main(MainAction::PopOut(id)) => self.pop_out(el, id),
                    Out::NewSession(NewStep::Home(action)) => self.on_home(action),
                    Out::NewSession(NewStep::Pick(pick)) => self.on_pick(pick),
                    Out::PopOutClose { win, answer } => self.on_popout_close(win, answer),
                    Out::Quit(true) => {
                        // The sessions stop (and recordings are saved) once the event loop returns, in main().
                        // Their Metros' tunnel ports go now, so the helpers can exit.
                        for s in self.sessions.iter() {
                            self.drop_port(s);
                        }
                        self.popouts.clear();
                        self.main = None;
                        el.exit();
                    }
                    Out::Quit(false) => {
                        self.quitting = false;
                        self.redraw_main();
                    }
                    Out::Metro { metro, answer } => self.on_metro_answer(metro, answer),
                    Out::StopAgents(id) => self.stop_agents(id),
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
            Some(id) => self.stop_and_shut_down(id),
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
                Some(d) if d.in_use_by.is_some() => return Err(format!("{} is in use by {}.", d.name, d.in_use_by.as_deref().unwrap_or_default())),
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

    /// Stop in the main window, or a pop-out's Close the session, answered: the
    /// session stops and its simulator shuts down now, unless another session
    /// here shows it. Quitting shuts them all down (in main()).
    fn stop_and_shut_down(&mut self, id: SessionId) {
        if let Some(s) = self.sessions.get(id).filter(|s| !sim_still_used(&self.sessions, &s.mac, &s.udid, id)) {
            if let Some(task) = s.shut_down_simulator(&self.sh) {
                self.shutting_down.push((s.mac.clone(), task));
            }
        }
        self.stop_session(id);
    }

    /// Stops session `id`: its pop-out closes, the next tab is selected, and
    /// its Mac's connection goes if nothing else uses it.
    pub fn stop_session(&mut self, id: SessionId) {
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        let Some(i) = ids.iter().position(|x| *x == id) else { return };
        self.release_port(id);
        if let Some(mut s) = self.sessions.remove(id) {
            // An agent waiting on its run hears now; the run's end finds no session.
            if let Some(r) = s.agent_run.take() {
                self.agents.reply(r.agent, Reply { id: r.id, error: Some("The session was stopped in iosway.".into()), ..Default::default() });
            }
            s.stop(&self.sh);
        }
        // Its agents keep erroring until they attach to or start another.
        self.agents.forget_session(id);
        // Stopped another way while Stop asked: the question goes.
        if self.stop_asked == Some(id) {
            self.stop_asked = None;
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
                self.pending.push(Pending { mac, req, agent: None });
                self.run_pending();
            }
            None => self.toast_app("No current Mac to open that simulator on. Pair one here.".into(), true),
        }
    }

    // Requests whose Mac's simulators are now known (or whose Mac is gone).
    // An agent's is answered instead of toasted.
    fn run_pending(&mut self) {
        for Pending { mac, req, agent } in mem::take(&mut self.pending) {
            let Some(c) = self.sh.conns.get(&mac) else {
                self.fail(agent, "That Mac isn't open.".into());
                continue;
            };
            if c.state == Mac::Refused {
                let msg = c.lost_msg.clone();
                self.fail(agent, msg);
                continue;
            }
            if !c.devices_loaded {
                self.pending.push(Pending { mac, req, agent });
                continue;
            }
            // Only an agent's start has no device: a free one is taken.
            let udid = match req.device.as_deref() {
                None => None,
                Some(q) => match c.match_device(q) {
                    Some(d) => Some(d.udid),
                    None => {
                        self.fail(agent, format!("No simulator matches \"{q}\"."));
                        continue;
                    }
                },
            };
            match udid.as_deref().map_or(Target::Start, |u| request_target(&self.sessions, &mac, u)) {
                Target::Select(id) => match agent {
                    Some((a, rid)) => self.reply_attached(a, rid, id),
                    None => {
                        if let Some(s) = self.sessions.get_mut(id) {
                            s.refresh(&self.sh, req.quality.as_deref());
                        }
                        self.sh.out(Out::Main(MainAction::Select(id)));
                    }
                },
                Target::Start => {
                    let quality = req.quality.unwrap_or_else(|| "balanced".into());
                    match self.start_on(mac, udid, quality) {
                        Ok(id) => {
                            if let Some((a, rid)) = agent {
                                self.reply_attached(a, rid, id);
                            }
                        }
                        Err(e) => self.fail(agent, e),
                    }
                }
            }
        }
    }

    // Why a request failed: to the agent that asked, else as a toast.
    fn fail(&mut self, agent: Option<(AgentId, u64)>, msg: String) {
        match agent {
            Some((a, id)) => self.agents.reply(a, Reply { id, error: Some(msg), ..Default::default() }),
            None => self.toast_app(msg, true),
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
                let metro = ns.metro.clone();
                match self.start_session(mac, Some(udid)) {
                    Ok(id) => {
                        if let Some(m) = metro {
                            self.connect_metro(id, m);
                        }
                    }
                    Err(e) => self.note(e),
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

    // ---- Metro ------------------------------------------------------------------------

    // find_metros on the runtime; the result comes back as UiEvent::Metros.
    // ponytail: it never starts, stops or restarts a Metro, only reads /status.
    fn poll_metros(&mut self) {
        self.polling_metros = true;
        let ui = self.sh.ui.clone();
        self.sh.rt.spawn(async move { ui.send(UiEvent::Metros(find_metros().await)) });
    }

    // A new Metro, not answered and not a session's already, is asked about;
    // one that stopped isn't any more. The left panel's Metro states follow the poll.
    fn on_metros(&mut self, found: Vec<FoundMetro>) {
        self.polling_metros = false;
        self.next_metro = Instant::now() + METRO_POLL;
        let connected: HashSet<MetroKey> = self.sessions.iter().filter_map(|s| s.metro.as_ref()).map(|m| (m.port, m.root.clone())).collect();
        let ask = to_ask(&self.metros_seen, &self.dismissed, &found, &connected);
        let seen: HashSet<MetroKey> = found.iter().map(metro_key).collect();
        let asked = self.metro_asks.clone();
        let changed = seen != self.metros_seen;
        self.metros_seen = seen;
        self.dismissed.retain(|k| self.metros_seen.contains(k));
        // A Metro a session got since it was queued (an agent's handoff) isn't asked about.
        self.metro_asks.retain(|m| self.metros_seen.contains(&metro_key(m)) && !connected.contains(&metro_key(m)));
        self.metro_asks.extend(ask);
        if changed || self.metro_asks != asked {
            self.redraw_main();
        }
    }

    fn on_metro_answer(&mut self, metro: FoundMetro, answer: MetroAnswer) {
        // Answered: not asked about again until it restarts.
        self.metro_asks.retain(|m| metro_key(m) != metro_key(&metro));
        self.dismissed.insert(metro_key(&metro));
        match answer {
            MetroAnswer::Connect(id) => self.connect_metro(id, metro),
            MetroAnswer::New => {
                let ns = self.new_session.get_or_insert_with(|| NewSession::new(&self.sh));
                ns.metro = Some(metro);
                self.refresh_macs();
                self.update_main();
            }
            MetroAnswer::NotNow => self.redraw_main(),
        }
    }

    // Session `id` gets `metro` and runs its project on its simulator. With a
    // run already going, the Metro is only set (the next run uses it).
    fn connect_metro(&mut self, id: SessionId, metro: FoundMetro) {
        if self.sessions.get(id).and_then(|s| s.metro.as_ref()).is_some_and(|m| m.port != metro.port) {
            self.release_port(id);
        }
        let Some(s) = self.sessions.get_mut(id) else { return };
        s.metro = Some(Metro { port: metro.port, root: metro.root, mac_port: None });
        if s.running {
            s.push_output(RunLine::new(Style::Yellow, "! A run is already going; this Metro is used from the next run."));
            return self.redraw_main();
        }
        self.start_run(id, false, false, None);
    }

    // `run ios` for session `id` on the runtime, its lines and end coming
    // back as UiEvent::RunLine and RunDone. `for_agent`: the agent and request
    // the end is answered to, with the run's lines.
    fn start_run(&mut self, id: SessionId, rebuild: bool, relaunch: bool, for_agent: Option<(AgentId, u64)>) {
        let Some(s) = self.sessions.get_mut(id) else { return };
        let Some(root) = s.metro.as_ref().map(|m| m.root.clone()) else { return };
        s.running = true;
        s.agent_run = for_agent.map(|(agent, id)| AgentRun { agent, id, lines: Vec::new() });
        let (mac, opts) = run_options(s, rebuild, relaunch);
        let ui = self.sh.ui.clone();
        self.sh.rt.spawn(async move {
            let lines = ui.clone();
            let mut sink = move |line: RunLine| lines.send(UiEvent::RunLine { session: id, line });
            let store = ConfigStore::from_env();
            let result = run_ios(&store, Some(&mac), &root, opts, &platform::AppHelpers, &mut sink).await;
            if let Err(e) = &result {
                sink(RunLine::new(Style::Red, format!("✗ {e}")));
                for t in e.tail() {
                    sink(RunLine::new(Style::Dim, t));
                }
            }
            ui.send(UiEvent::RunDone { session: id, run: app_link::run_reply(&result) });
        });
        self.redraw_main();
    }

    fn on_run_done(&mut self, id: SessionId, run: app_link::RunReply) {
        let Some(s) = self.sessions.get_mut(id) else { return };
        s.running = false;
        // A failed run without a port leaves the last one shown (the tunnel keeps it).
        if run.ok || run.mac_port.is_some() {
            if let Some(m) = s.metro.as_mut() {
                m.mac_port = run.mac_port;
            }
        }
        if !run.ok {
            let why = if run.lost { Some("Lost the connection to the Mac.".to_string()) } else { run.error.clone() };
            if let Some(why) = why {
                s.toast(why, true);
            }
        }
        if let Some(r) = s.agent_run.take() {
            self.agents.reply(r.agent, Reply { id: r.id, run: Some(app_link::RunReply { lines: r.lines, ..run }), ..Default::default() });
        }
        self.redraw_main();
    }

    // Session `id`'s Metro port leaves its Mac's tunnel, unless another session there uses it.
    fn release_port(&self, id: SessionId) {
        let Some(s) = self.sessions.get(id) else { return };
        if s.metro.as_ref().is_some_and(|m| !port_still_used(&self.sessions, &s.mac, m.port, id)) {
            self.drop_port(s);
        }
    }

    // ponytail: a run still going when its session stops can add the port back;
    // `iosway tunnel stop` clears it.
    fn drop_port(&self, s: &Session) {
        let Some(m) = &s.metro else { return };
        let Some(agent_id) = self.sh.conns.get(&s.mac).and_then(|c| c.cfg.agent_id.clone()).filter(|id| !id.is_empty()) else { return };
        if let Err(e) = tunnel_files::remove_port(&ConfigStore::from_env(), &agent_id, m.port) {
            eprintln!("iosway-agent: couldn't remove Metro port {} from the tunnel: {e}", m.port);
        }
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
        let (lost, keep): (Vec<Pending>, Vec<Pending>) = mem::take(&mut self.pending).into_iter().partition(|p| p.mac == key);
        self.pending = keep;
        for p in lost.into_iter().filter(|p| p.agent.is_some()) {
            self.fail(p.agent, msg.to_string());
        }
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
                        if self.pending.iter().any(|p| p.mac == mac && p.agent.is_none()) {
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
            UiEvent::RunLine { session, line } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.push_output(line);
                    if self.main_shows() == Some(session) {
                        self.redraw_main();
                    }
                }
            }
            UiEvent::RunDone { session, run } => self.on_run_done(session, run),
            UiEvent::Agent(ev) => self.on_agent(ev),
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

    // ---- AI agents --------------------------------------------------------------------

    // Stop on the banner: each agent's call in flight returns now, and its
    // next one says the person pressed Stop (at this time). The banner hides
    // until an agent's next call; the agents stay attached.
    fn stop_agents(&mut self, id: SessionId) {
        let text = stopped_text(&self.agents.names_on(id));
        if self.agents.stop(id, &agents::clock(&platform::timestamp())) == 0 {
            return;
        }
        if let (Some(s), Some(t)) = (self.sessions.get_mut(id), text) {
            s.toast(t, false);
        }
        self.redraw_session(id);
    }

    // A session as agents see it.
    fn info(&self, s: &Session) -> SessionInfo {
        let mac = self.sh.conns.get(&s.mac).map_or_else(|| s.mac.clone(), |c| home::name(&c.cfg));
        agents::session_info(s, &mac, self.agents.names_on(s.id))
    }

    fn infos(&self) -> Vec<SessionInfo> {
        self.sessions.iter().map(|s| self.info(s)).collect()
    }

    // Agents on a session show in the main window's rows and tab, and over its picture.
    fn redraw_session(&self, id: SessionId) {
        self.redraw_main();
        if let Some(s) = self.sessions.get(id) {
            s.redraw();
        }
    }

    // Agent `agent` is on session `id` now; request `rid` gets the session.
    fn reply_attached(&mut self, agent: AgentId, rid: u64, id: SessionId) {
        self.agents.attach(agent, id);
        let info = self.sessions.get(id).map(|s| self.info(s));
        self.agents.reply(agent, Reply { id: rid, session: info, ..Default::default() });
        self.redraw_session(id);
    }

    fn on_agent(&mut self, ev: ServerEvent) {
        match ev {
            ServerEvent::Joined { agent, client, tx } => self.agents.join(agent, client, tx),
            ServerEvent::Left { agent } => {
                if let Some(id) = self.agents.leave(agent) {
                    self.redraw_session(id);
                }
            }
            // Only Action and Busy come without an id, and they get no reply.
            ServerEvent::Message { agent, id, msg } => self.on_agent_msg(agent, id.unwrap_or_default(), msg),
        }
    }

    fn on_agent_msg(&mut self, agent: AgentId, rid: u64, msg: ToApp) {
        let reply = |error: &str| Reply { id: rid, error: Some(error.into()), ..Default::default() };
        match msg {
            ToApp::Hello { .. } => {}
            ToApp::List => self.agents.reply(agent, Reply { id: rid, sessions: Some(self.infos()), ..Default::default() }),
            ToApp::Attach { session } => {
                if self.sessions.get(SessionId(session)).is_some() {
                    self.agents.attach(agent, SessionId(session));
                    self.redraw_session(SessionId(session));
                }
                self.agents.reply(agent, agents::attach_reply(rid, self.infos(), session));
            }
            ToApp::Start { mac, device } => {
                let mac = match mac {
                    None => self.current_mac().ok_or_else(|| self.sh.config_error.clone().unwrap_or_else(|| "No current Mac. Pair one in iosway first.".into())),
                    Some(q) => ConfigStore::from_env().find_mac(&q).map(|cfg| self.sh.conns.open(self.sh.rt.handle(), cfg, &self.sh.ui).key.clone()).map_err(|e| e.to_string()),
                };
                match mac {
                    Ok(mac) => {
                        self.pending.push(Pending { mac, req: Request { device, ..Default::default() }, agent: Some((agent, rid)) });
                        self.run_pending();
                    }
                    Err(e) => self.agents.reply(agent, reply(&e)),
                }
            }
            ToApp::Metro { session, port, root } => {
                if let Some(s) = self.sessions.get_mut(SessionId(session)) {
                    if agents::metro_for_agent(s, port, root) {
                        self.redraw_main();
                    }
                }
                self.agents.reply(agent, agents::attach_reply(rid, self.infos(), session));
            }
            ToApp::Run { session, rebuild, relaunch } => match self.sessions.get(SessionId(session)) {
                None => self.agents.reply(agent, agents::attach_reply(rid, self.infos(), session)),
                Some(s) if s.running => self.agents.reply(agent, reply(agents::BUSY)),
                Some(s) if s.metro.is_none() => self.agents.reply(agent, reply(agents::NO_PROJECT)),
                Some(_) => self.start_run(SessionId(session), rebuild, relaunch, Some((agent, rid))),
            },
            ToApp::Action { session, x: Some(x), y: Some(y), .. } => {
                if let Some(s) = self.sessions.get_mut(SessionId(session)) {
                    s.tap = Some((x, y, Instant::now()));
                    // Only windows showing it redraw.
                    s.redraw();
                }
            }
            ToApp::Action { .. } => {}
            ToApp::Busy { busy, .. } => {
                if let Some(id) = self.agents.set_busy(agent, busy, Instant::now()) {
                    self.redraw_session(id);
                }
            }
        }
    }

    // Debug builds: the app's own script steps (the main window's buttons and
    // questions, by name): new, tab N (from 1), stop (asks), stop yes|no (answers), popout, agentstop (the
    // agents banner's Stop; these on the selected tab), pick [NAME] (in the simulator picker; the default without a
    // name), closepop back|close|cancel (the first pop-out), quit yes|no,
    // metro connect [N]|new|no (the Metro popup: tab N, else the preselected one).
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
            (Some("stop"), Some(a)) => Out::Stop(a == "yes"),
            (Some("stop"), None) => match self.selected {
                Some(id) => Out::Main(MainAction::Stop(id)),
                None => return no("no session to stop"),
            },
            (Some("agentstop"), _) => match self.selected {
                Some(id) => Out::StopAgents(id),
                None => return no("no session to stop agents on"),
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
            (Some("metro"), a) => {
                let Some(metro) = self.metro_asks.first().cloned() else { return no("no Metro popup") };
                let answer = match a {
                    Some("new") => MetroAnswer::New,
                    Some("connect") => {
                        let tab = w.get(2).and_then(|n| n.parse::<usize>().ok()).and_then(|n| self.sessions.iter().nth(n.wrapping_sub(1))).map(|s| s.id);
                        match tab.or_else(|| app_ui::preselect(&self.main_parts().0)) {
                            Some(id) => MetroAnswer::Connect(id),
                            None => return no("no session to connect the Metro to"),
                        }
                    }
                    _ => MetroAnswer::NotNow,
                };
                Out::Metro { metro, answer }
            }
            _ => return false,
        };
        self.sh.out(out);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_waits_for_its_tasks_outside_the_runtime() {
        // Quit runs in main(), outside the runtime: this used to panic ("no reactor running").
        let rt = tokio::runtime::Runtime::new().unwrap();
        let done = rt.spawn(async {});
        let slow = rt.spawn(async { tokio::time::sleep(Duration::from_secs(60)).await });
        let t = Instant::now();
        wait_for(&rt, vec![done, slow], Duration::from_millis(200));
        assert!(t.elapsed() < Duration::from_secs(2));
    }
    use iosway_core::metro::FoundMetro;
    use std::collections::HashSet;

    #[test]
    fn stop_toast_names_the_agents_as_the_banner_does() {
        assert_eq!(stopped_text(&[]), None);
        assert_eq!(stopped_text(&["claude-code".into()]).unwrap(), "Stopped claude-code. It may carry on after its next call.");
        assert_eq!(stopped_text(&["a".into(), "b".into(), "c".into()]).unwrap(), "Stopped a and 2 other agents. It may carry on after its next call.");
    }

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
        let d = crate::core::net::Device { udid: "X".into(), name: "iPhone 17".into(), state: "Booted".into(), runtime: "iOS 26.0".into(), rank: 0, in_use_by: None };
        let mut sessions = Sessions::default();
        let id = sessions.next_id();
        sessions.add(Session::new(id, "mac-a".into(), &d, "balanced".into()));
        assert_eq!(request_target(&sessions, "mac-a", "X"), Target::Select(id));
        assert_eq!(request_target(&sessions, "mac-b", "X"), Target::Start);
        assert_eq!(request_target(&sessions, "mac-a", "Y"), Target::Start);
    }

    const MAC_A: &str = "mac-a";
    const MAC_B: &str = "mac-b";

    fn session_with(sessions: &mut Sessions, mac: &str, udid: &str, metro: Option<Metro>) -> SessionId {
        let d = crate::core::net::Device { udid: udid.into(), name: "iPhone 17".into(), state: "Booted".into(), runtime: "iOS 26.0".into(), rank: 0, in_use_by: None };
        let id = sessions.next_id();
        let mut s = Session::new(id, mac.into(), &d, "balanced".into());
        s.metro = metro;
        sessions.add(s);
        id
    }

    fn metro(port: u16, root: &str) -> Metro {
        Metro { port, root: root.into(), mac_port: None }
    }

    #[test]
    fn run_options_use_the_sessions_simulator_and_metro_port() {
        let mut sessions = Sessions::default();
        let id = session_with(&mut sessions, MAC_B, "UDID-2", Some(metro(8082, "/p/app")));
        let (mac, o) = run_options(sessions.get(id).unwrap(), false, false);
        assert_eq!(mac, MAC_B);
        assert_eq!(o, IosOptions { device: Some("UDID-2".into()), metro_port: 8082, ..Default::default() });
        // An agent's rebuild, and its relaunch (no sync).
        let (_, o) = run_options(sessions.get(id).unwrap(), true, true);
        assert_eq!(o, IosOptions { device: Some("UDID-2".into()), metro_port: 8082, rebuild: true, skip_sync: true, ..Default::default() });
    }

    #[test]
    fn a_session_metro_is_never_asked_about() {
        let m = FoundMetro { port: 8081, root: PathBuf::from("/p/app") };
        let none = HashSet::new();
        // New and not dismissed, but a session has it (an agent handed it over): not asked.
        assert!(to_ask(&none, &none, std::slice::from_ref(&m), &HashSet::from([metro_key(&m)])).is_empty());
        assert_eq!(to_ask(&none, &none, std::slice::from_ref(&m), &none), vec![m]);
    }

    #[test]
    fn endpoint_accepts_the_token_in_app_json() {
        let dir = std::env::temp_dir().join(format!("iosway-agent-endpoint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = ConfigStore::at(&dir);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let (tx, rx) = channel();
        let f = start_endpoint(&store, rt.handle(), UiSink::new(tx, Arc::new(|| {}))).unwrap();
        assert_eq!(iosway_core::app_link::read_app_file(&store), Some(f));
        let link = rt.block_on(iosway_core::app_link::AppLink::connect(&store, "x", |_| true));
        assert!(link.is_some());
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            UiEvent::Agent(ServerEvent::Joined { client, .. }) => assert_eq!(client, "x"),
            ev => panic!("{ev:?}"),
        }
        drop(link);
        rt.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn metro_state_follows_the_last_poll() {
        let m = Metro { port: 8081, root: "/p/app".into(), mac_port: Some(18081) };
        let poll = HashSet::from([(8081, PathBuf::from("/p/app"))]);
        assert_eq!(metro_state(Some(&m), &poll), MetroState::Running { port: 8081, mac_port: Some(18081) });
        assert_eq!(metro_state(Some(&m), &HashSet::new()), MetroState::Stopped { port: 8081 });
        // Another project on that port isn't this session's Metro.
        assert_eq!(metro_state(Some(&m), &HashSet::from([(8081, PathBuf::from("/p/other"))])), MetroState::Stopped { port: 8081 });
        assert_eq!(metro_state(None, &poll), MetroState::None);
    }

    #[test]
    fn a_port_another_session_uses_stays() {
        let mut sessions = Sessions::default();
        let s1 = session_with(&mut sessions, MAC_A, "X", Some(metro(8081, "/p/app")));
        let s2 = session_with(&mut sessions, MAC_A, "Y", Some(metro(8081, "/p/app")));
        let s3 = session_with(&mut sessions, MAC_B, "X", Some(metro(8082, "/p/two")));
        assert!(port_still_used(&sessions, MAC_A, 8081, s1));
        assert!(port_still_used(&sessions, MAC_A, 8081, s2));
        // Mac B's :8082 doesn't count for Mac A, nor its own session for itself.
        assert!(!port_still_used(&sessions, MAC_A, 8082, s1));
        assert!(!port_still_used(&sessions, MAC_B, 8082, s3));
        let s4 = session_with(&mut sessions, MAC_B, "Y", Some(metro(8081, "/p/app")));
        assert!(!port_still_used(&sessions, MAC_B, 8081, s4));
    }

    #[test]
    fn a_simulator_another_session_shows_stays_on() {
        let mut sessions = Sessions::default();
        let s1 = session_with(&mut sessions, MAC_A, "X", None);
        let s2 = session_with(&mut sessions, MAC_B, "X", None);
        // Mac B's X is another simulator.
        assert!(!sim_still_used(&sessions, MAC_A, "X", s1));
        assert!(!sim_still_used(&sessions, MAC_B, "X", s2));
        let s3 = session_with(&mut sessions, MAC_A, "X", None);
        assert!(sim_still_used(&sessions, MAC_A, "X", s1));
        assert!(sim_still_used(&sessions, MAC_A, "X", s3));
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
