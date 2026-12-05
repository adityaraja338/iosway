//! `iosway` with no command, in a terminal, from any folder: the server. It
//! opens the window (iosway-agent with `--link`, talking over its stdin and
//! stdout, see [`iosway_core::link`]), runs what the window asks for, prints
//! iosway's own output (window lines, runs, checks, the app's native logs when
//! `l` is on) and keeps a few single keys, like Expo's CLI. Metro keeps
//! running in its own terminal.
//!
//! The terminal is in raw mode for input only (keys arrive without Enter, and
//! Ctrl+C arrives as a key); output stays cooked, so the commands it calls
//! print as they always do. [`RawGuard`] always restores the terminal: on
//! return, on a panic (unwinding, and a panic hook for other threads), and
//! around `a`, which gets the terminal to itself.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::LocalBoxFuture;
use iosway_core::config::ConfigStore;
use iosway_core::link::{decode_to_server, encode, ToServer, ToWindow};
use iosway_core::metro::FoundMetro;
use iosway_core::sync::find_project_root;
use iosway_core::{Error, Result, DEFAULT_METRO_PORT, VERSION};
use tokio::sync::mpsc;

use iosway_core::run_ios::{run_ios, IosOptions, RunLine, Style};

use super::tunnel::CliHelpers;
use crate::out;

/// What a key asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    RunIos,
    RunAndroid,
    Reload,
    View,
    Doctor,
    Logs,
    Clear,
    Help,
    Quit,
}

/// `i a r v d l c ? q`, either case.
pub fn key_for(c: char) -> Option<Key> {
    Some(match c.to_ascii_lowercase() {
        'i' => Key::RunIos,
        'a' => Key::RunAndroid,
        'r' => Key::Reload,
        'v' => Key::View,
        'd' => Key::Doctor,
        'l' => Key::Logs,
        'c' => Key::Clear,
        '?' => Key::Help,
        'q' => Key::Quit,
        _ => return None,
    })
}

/// The line under the session's output.
pub const HINT: &str =
    " i iOS · a Android · r reload · v window · d checks · l logs · ? keys · q quit";

/// What `?` prints.
pub const KEYS: &str = "  i  Run the app on the iOS Simulator (iosway run ios)
  a  Run the app on Android on this PC (iosway run android)
  r  Reload the app (Metro must be running)
  v  Open a new window
  d  Check this PC and the Mac (iosway doctor)
  l  Show or hide the app's native logs (iosway logs)
  c  Clear the screen
  ?  Show these keys
  q  Quit (Ctrl+C too). A build on the Mac keeps going.";

/// Printed when the window process ends, however it ended.
pub const REOPEN: &str = "Window closed. Press v for a new one, q to quit.";

/// Turns the terminal's raw mode on and off.
pub trait Term {
    fn enable(&mut self);
    fn disable(&mut self);
}

/// Raw mode while it lives: on in `new`, off in `Drop` (which also runs when a
/// panic unwinds through it).
pub struct RawGuard<T: Term> {
    term: T,
}

impl<T: Term> RawGuard<T> {
    pub fn new(mut term: T) -> Self {
        term.enable();
        RawGuard { term }
    }

    /// Leaves raw mode until the returned guard drops (for a child that reads
    /// the terminal itself).
    pub fn suspend(&mut self) -> Suspended<'_, T> {
        self.term.disable();
        Suspended(self)
    }
}

impl<T: Term> Drop for RawGuard<T> {
    fn drop(&mut self) {
        self.term.disable();
    }
}

/// From [`RawGuard::suspend`]: re-enters raw mode on drop, panics included.
pub struct Suspended<'a, T: Term>(&'a mut RawGuard<T>);

impl<T: Term> Drop for Suspended<'_, T> {
    fn drop(&mut self) {
        self.0.term.enable();
    }
}

/// The real terminal. While raw mode is off, the key reader stops reading, so
/// a child gets every key.
struct Crossterm {
    reader: Arc<Reader>,
}

#[derive(Default)]
struct Reader {
    /// Set while the terminal isn't ours.
    paused: AtomicBool,
    /// Set by the reader thread once it has stopped polling for `paused`.
    idle: AtomicBool,
}

impl Term for Crossterm {
    fn enable(&mut self) {
        let _ = crossterm::terminal::enable_raw_mode();
        cooked_output();
        self.reader.idle.store(false, Ordering::SeqCst);
        self.reader.paused.store(false, Ordering::SeqCst);
    }
    fn disable(&mut self) {
        self.reader.paused.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if self.reader.idle.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// Raw mode on Unix also stops "\n" from returning to column 0; turn that
/// part back on so everything printed (by us and the commands we call) lines
/// up. Windows' raw mode only changes input.
#[cfg(unix)]
fn cooked_output() {
    // SAFETY: plain termios calls on stdin, which is a terminal here.
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0 {
            t.c_oflag |= libc::OPOST | libc::ONLCR;
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
        }
    }
}

#[cfg(not(unix))]
fn cooked_output() {}

/// What the session loop reacts to.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key(Key),
    /// Ctrl+C.
    Interrupt,
    /// A line from the window process.
    Window(ToServer),
    /// The window process exited or closed its stdout.
    WindowClosed,
}

/// Reads keys on its own thread (crossterm's reads block) and sends them on.
/// Ends when the session loop is gone.
fn spawn_reader(reader: Arc<Reader>, tx: mpsc::UnboundedSender<Input>) {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    std::thread::spawn(move || loop {
        if tx.is_closed() {
            return;
        }
        if reader.paused.load(Ordering::SeqCst) {
            reader.idle.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        if !event::poll(Duration::from_millis(50)).unwrap_or(false) {
            continue;
        }
        let Ok(Event::Key(k)) = event::read() else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        let input = match k.code {
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => Input::Interrupt,
            KeyCode::Char(c) => match key_for(c) {
                Some(key) => Input::Key(key),
                None => continue,
            },
            _ => continue,
        };
        if tx.send(input).is_err() {
            return;
        }
    });
}

/// What a SIGINT means: nothing while a child has the terminal (it's the
/// child's), else quit.
fn sigint_input(paused: bool) -> Option<Input> {
    (!paused).then_some(Input::Interrupt)
}

/// Restores the terminal before any panic message, whichever thread panics.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::terminal::disable_raw_mode();
        prev(info);
    }));
}

/// What the keys and the window's requests run. The real ones call the
/// commands; tests use fakes.
pub(crate) trait Actions {
    fn run_ios(&mut self, root: PathBuf, metro_port: u16) -> LocalBoxFuture<'static, Result<i32>>;
    fn run_android(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn doctor(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn logs(&mut self, root: PathBuf) -> LocalBoxFuture<'static, Result<i32>>;
    fn reload(&mut self, metro_port: u16) -> LocalBoxFuture<'static, Result<()>>;
    /// The run a window asked for: every line goes to `lines`; Err is what the
    /// window shows.
    fn run_for_window(
        &mut self,
        project: PathBuf,
        device: String,
        metro_port: u16,
        lines: mpsc::UnboundedSender<RunLine>,
    ) -> LocalBoxFuture<'static, std::result::Result<(), String>>;
    /// Whether a Mac is current (read at each key press).
    fn has_mac(&mut self) -> bool;
    /// The project in the current folder.
    fn project_here(&mut self) -> Option<PathBuf>;
    fn find_metros(&mut self) -> LocalBoxFuture<'static, Vec<FoundMetro>>;
}

/// A window process's lines (ending when it exits or closes its stdout), and
/// its stdin (sends fail once it's gone).
pub(crate) type WindowLink = (
    mpsc::UnboundedReceiver<ToServer>,
    mpsc::UnboundedSender<ToWindow>,
);

/// Starts window processes.
pub(crate) trait Windows {
    fn spawn_window(&mut self) -> Result<WindowLink>;
}

/// The commands, as if typed with no options.
struct Commands;

impl Actions for Commands {
    fn run_ios(&mut self, root: PathBuf, metro_port: u16) -> LocalBoxFuture<'static, Result<i32>> {
        let opts = IosOptions {
            metro_port,
            ..Default::default()
        };
        Box::pin(async move { super::run::ios(&root, opts).await })
    }
    fn run_android(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::run::run(vec!["android".into()]))
    }
    fn doctor(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::doctor::run(vec![]))
    }
    fn logs(&mut self, root: PathBuf) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::logs::run_in(vec![], Some(root)))
    }
    fn reload(&mut self, metro_port: u16) -> LocalBoxFuture<'static, Result<()>> {
        Box::pin(iosway_core::metro::reload(metro_port))
    }
    fn run_for_window(
        &mut self,
        project: PathBuf,
        device: String,
        metro_port: u16,
        lines: mpsc::UnboundedSender<RunLine>,
    ) -> LocalBoxFuture<'static, std::result::Result<(), String>> {
        let opts = IosOptions {
            device: Some(device),
            metro_port,
            ..Default::default()
        };
        Box::pin(async move {
            let mut sink = |l: RunLine| {
                let _ = lines.send(l);
            };
            let store = ConfigStore::from_env();
            match run_ios(&store, None, &project, opts, &CliHelpers, &mut sink).await {
                Ok(Some(o)) if o.done.ok => Ok(()),
                Ok(Some(o)) => Err(o.done.error.unwrap_or_else(|| "The run failed.".into())),
                Ok(None) => Err("Lost the connection to the Mac.".into()),
                Err(e) => {
                    sink(RunLine::new(Style::Red, format!("✗ {e}")));
                    for t in e.tail() {
                        sink(RunLine::new(Style::Dim, t));
                    }
                    Err(e.to_string())
                }
            }
        })
    }
    fn has_mac(&mut self) -> bool {
        ConfigStore::from_env().load().is_some()
    }
    fn project_here(&mut self) -> Option<PathBuf> {
        project_here()
    }
    fn find_metros(&mut self) -> LocalBoxFuture<'static, Vec<FoundMetro>> {
        Box::pin(iosway_core::metro::find_metros())
    }
}

fn project_here() -> Option<PathBuf> {
    find_project_root(&super::cwd().ok()?).ok()
}

/// iosway-agent `--link --action new`, with piped stdin/stdout and our stderr.
struct AgentWindows;

impl Windows for AgentWindows {
    fn spawn_window(&mut self) -> Result<WindowLink> {
        let exe = super::view::agent_exe()?;
        let mut cmd = Command::new(&exe);
        cmd.args(["--link", "--action", "new"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        // Its own process group: a Ctrl+C meant for `a` doesn't end the window.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd
            .spawn()
            .map_err(|e| Error::Other(format!("Couldn't start {}: {e}", exe.display())))?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Error::Other("The window's pipes didn't open.".into()));
        };
        let (line_tx, lines) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(m) = decode_to_server(&line) {
                    if line_tx.send(m).is_err() {
                        break;
                    }
                }
            }
            // Its stdout closing is the window gone, whether or not it exited.
            drop(line_tx);
            let _ = child.wait();
        });
        let (to, mut to_rx) = mpsc::unbounded_channel::<ToWindow>();
        std::thread::spawn(move || {
            // A write that fails (the window is gone) ends this; later sends fail.
            while let Some(m) = to_rx.blocking_recv() {
                if stdin
                    .write_all(encode(&m).as_bytes())
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok((lines, to))
    }
}

/// `iosway` with no command (main checks for a terminal). Needs neither a
/// pairing nor a project.
pub async fn run() -> Result<i32> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    // In raw mode Ctrl+C is a key. A SIGINT while a child has the terminal is
    // the child's; any other (the terminal lost raw mode) quits the session.
    let reader = Arc::new(Reader::default());
    let (sig_reader, sig_tx) = (reader.clone(), tx.clone());
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if let Some(input) = sigint_input(sig_reader.paused.load(Ordering::SeqCst)) {
                let _ = sig_tx.send(input);
            }
        }
    });

    let project = project_here().map_or_else(
        || "no project".to_string(),
        |root| {
            root.file_name().map_or_else(
                || root.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        },
    );
    let mac = ConfigStore::from_env().load().map_or_else(
        || "no Mac yet".to_string(),
        |c| c.mac_name.filter(|n| !n.is_empty()).unwrap_or(c.host),
    );
    println!(
        "{}",
        out::bold(format!("iosway {VERSION} · {project} · {mac}"))
    );

    install_panic_hook();
    let mut raw = RawGuard::new(Crossterm {
        reader: reader.clone(),
    });
    spawn_reader(reader, tx);
    let code = session_loop(
        &mut rx,
        &mut Commands,
        &mut AgentWindows,
        &mut raw,
        &mut std::io::stdout(),
    )
    .await;
    drop(raw);
    code
}

/// A future that may not be there: pending when it isn't.
async fn maybe<T>(f: &mut Option<LocalBoxFuture<'static, T>>) -> T {
    match f {
        Some(f) => f.await,
        None => std::future::pending().await,
    }
}

/// The open window process.
struct Window {
    lines: mpsc::UnboundedReceiver<ToServer>,
    to: mpsc::UnboundedSender<ToWindow>,
}

/// The window's next line; [`Input::WindowClosed`] when it's gone.
async fn from_window(w: &mut Option<Window>) -> Input {
    match w {
        Some(w) => w
            .lines
            .recv()
            .await
            .map_or(Input::WindowClosed, Input::Window),
        None => std::future::pending().await,
    }
}

/// Opens a window; one that can't start is said, and v tries again.
fn open_window(windows: &mut dyn Windows, out: &mut dyn Write) -> Option<Window> {
    match windows.spawn_window() {
        Ok((lines, to)) => Some(Window { lines, to }),
        Err(e) => {
            report(out, Err(e));
            None
        }
    }
}

/// A line of the window's run: printed, and sent to that window while it's
/// there (a send to a closed one is dropped).
fn run_line(out: &mut dyn Write, to: Option<&mpsc::UnboundedSender<ToWindow>>, l: RunLine) {
    if let Some(to) = to {
        let _ = to.send(ToWindow::RunLine(l.text.clone()));
    }
    say(out, super::run::paint(l.style, l.text));
}

/// What the background action is doing.
fn busy_text(key: Key) -> &'static str {
    match key {
        Key::RunIos => "Busy: iOS run in progress",
        Key::Doctor => "Busy: checking this PC and the Mac",
        _ => "Busy: reloading the app",
    }
}

/// The loop: one input at a time, until `q`, Ctrl+C or the window's Stop;
/// exit code 0. It opens the window first.
///
/// `i`, `d` and `r` run in the background so the window and `q` stay live (the
/// Mac may be slow to answer); the keys that run something wait for them
/// ("Busy"). A run the window asks for also runs in the background: its lines
/// print here and go back to that window, then `RunDone`. When the window
/// goes, the run goes on here. `a` gets the terminal to itself (raw mode off)
/// and the loop waits for it. `l` starts or stops the app's logs, which stream
/// alongside everything else. Quitting during a run stops waiting; the Mac
/// keeps building.
pub(crate) async fn session_loop<T: Term>(
    rx: &mut mpsc::UnboundedReceiver<Input>,
    actions: &mut dyn Actions,
    windows: &mut dyn Windows,
    raw: &mut RawGuard<T>,
    out: &mut dyn Write,
) -> Result<i32> {
    // The background action and its key.
    let mut busy: Option<LocalBoxFuture<'static, Result<i32>>> = None;
    let mut busy_key = Key::RunIos;
    let mut logs: Option<LocalBoxFuture<'static, Result<i32>>> = None;
    // The window's run, its lines, and the window that asked.
    let mut run: Option<LocalBoxFuture<'static, std::result::Result<(), String>>> = None;
    let (line_tx, mut line_rx) = mpsc::unbounded_channel::<RunLine>();
    let mut run_to: Option<mpsc::UnboundedSender<ToWindow>> = None;
    // The project and port of the last Metro a window ran.
    let mut last_metro: Option<(PathBuf, u16)> = None;
    let mut window = open_window(windows, out);
    hint(out);
    loop {
        // Biased: a run's lines before its end, an ended run before the next
        // key, and the window before the keys.
        let input = tokio::select! {
            biased;
            Some(l) = line_rx.recv() => {
                run_line(out, run_to.as_ref(), l);
                continue;
            }
            r = maybe(&mut run) => {
                run = None;
                while let Ok(l) = line_rx.try_recv() {
                    run_line(out, run_to.as_ref(), l);
                }
                if let Some(to) = run_to.take() {
                    let (ok, error) = match r {
                        Ok(()) => (true, None),
                        Err(e) => (false, Some(e)),
                    };
                    let _ = to.send(ToWindow::RunDone { ok, error });
                }
                hint(out);
                continue;
            }
            r = maybe(&mut busy) => {
                busy = None;
                match (busy_key, r) {
                    (Key::Reload, Ok(_)) => say(out, out::green("✓ Reloaded the app")),
                    (_, r) => {
                        report(out, r);
                        hint(out);
                    }
                }
                continue;
            }
            r = maybe(&mut logs) => {
                logs = None;
                report(out, r);
                say(out, out::dim("The app's logs stopped. Press l to follow them again."));
                continue;
            }
            input = from_window(&mut window) => input,
            input = rx.recv() => match input {
                Some(input) => input,
                None => break,
            },
        };
        let key = match input {
            Input::Window(ToServer::Log(line)) => {
                say(out, out::dim(line));
                continue;
            }
            Input::Window(ToServer::Run {
                project,
                device,
                metro_port,
            }) => {
                let Some(w) = &window else { continue };
                if run.is_some() || busy.is_some() {
                    let error = if run.is_some() || busy_key == Key::RunIos {
                        "A run is already going; wait for it to finish."
                    } else {
                        busy_text(busy_key)
                    };
                    let _ = w.to.send(ToWindow::RunDone {
                        ok: false,
                        error: Some(error.into()),
                    });
                    continue;
                }
                last_metro = Some((project.clone(), metro_port));
                run_to = Some(w.to.clone());
                run = Some(actions.run_for_window(project, device, metro_port, line_tx.clone()));
                continue;
            }
            Input::WindowClosed => {
                window = None;
                say(out, out::dim(REOPEN));
                continue;
            }
            Input::Window(ToServer::Stop) | Input::Interrupt => Key::Quit,
            Input::Key(k) => k,
        };
        if key == Key::Quit {
            if run.is_some() || (busy.is_some() && busy_key == Key::RunIos) {
                say(out, out::dim("Stopped waiting. The build keeps going on the Mac; press i again later to pick it up."));
            }
            break;
        }
        let waits = match key {
            Key::RunIos | Key::RunAndroid | Key::Reload | Key::Doctor => true,
            Key::Logs => logs.is_none(),
            _ => false,
        };
        if waits && (run.is_some() || busy.is_some()) {
            let doing = if run.is_some() { Key::RunIos } else { busy_key };
            say(out, out::yellow(busy_text(doing)));
            continue;
        }
        match key {
            Key::View => {
                let sent = window
                    .as_ref()
                    .is_some_and(|w| w.to.send(ToWindow::NewWindow).is_ok());
                if !sent {
                    window = open_window(windows, out);
                }
            }
            Key::Logs if logs.is_some() => {
                logs = None;
                say(out, out::dim("Stopped following the app's logs."));
            }
            Key::RunIos | Key::Reload | Key::Logs | Key::Doctor if !actions.has_mac() => {
                say(out, out::yellow("Pick a Mac in the window first."));
            }
            Key::Doctor => {
                busy_key = key;
                busy = Some(actions.doctor());
            }
            Key::RunIos | Key::Reload | Key::Logs => {
                // The project here, else the last Metro a window ran, else one
                // answering now.
                let target = match (actions.project_here(), last_metro.clone()) {
                    (Some(root), _) => Some((root, DEFAULT_METRO_PORT)),
                    (None, Some(m)) => Some(m),
                    (None, None) => actions
                        .find_metros()
                        .await
                        .into_iter()
                        .next()
                        .map(|m| (m.root, m.port)),
                };
                let Some((root, port)) = target else {
                    say(out, out::yellow("Start Expo in your project first."));
                    continue;
                };
                match key {
                    Key::Logs => {
                        say(
                            out,
                            out::dim("Following the app's native logs. Press l to stop."),
                        );
                        logs = Some(actions.logs(root));
                    }
                    Key::RunIos => {
                        busy_key = key;
                        busy = Some(actions.run_ios(root, port));
                    }
                    _ => {
                        busy_key = key;
                        let reload = actions.reload(port);
                        busy = Some(Box::pin(async move { reload.await.map(|()| 0) }));
                    }
                }
            }
            Key::RunAndroid => {
                let r = {
                    let _child = raw.suspend();
                    actions.run_android().await
                };
                report(out, r);
                hint(out);
            }
            Key::Help => {
                say(out, KEYS);
                hint(out);
            }
            Key::Clear => {
                let _ = write!(out, "\x1b[2J\x1b[3J\x1b[H");
                hint(out);
            }
            Key::Quit => unreachable!(),
        }
    }
    Ok(0)
}

/// A command's error, as main prints it (it printed its own failures).
fn report(out: &mut dyn Write, r: Result<i32>) {
    if let Err(e) = r {
        say(out, out::red(format!("✗ {e}")));
        let tail = e.tail();
        if !tail.is_empty() {
            say(out, tail.join("\n"));
        }
    }
}

fn say(out: &mut dyn Write, line: impl std::fmt::Display) {
    let _ = writeln!(out, "{}", out::marks(line));
    let _ = out.flush();
}

fn hint(out: &mut dyn Write) {
    say(out, out::dim(HINT));
}

#[cfg(test)]
mod tests {
    use super::*;
    use iosway_core::metro::FoundMetro;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use tokio::sync::oneshot;

    #[test]
    fn keys() {
        assert_eq!(key_for('I'), Some(Key::RunIos));
        assert_eq!(key_for('i'), Some(Key::RunIos));
        assert_eq!(key_for('a'), Some(Key::RunAndroid));
        assert_eq!(key_for('r'), Some(Key::Reload));
        assert_eq!(key_for('v'), Some(Key::View));
        assert_eq!(key_for('D'), Some(Key::Doctor));
        assert_eq!(key_for('l'), Some(Key::Logs));
        assert_eq!(key_for('c'), Some(Key::Clear));
        assert_eq!(key_for('?'), Some(Key::Help));
        assert_eq!(key_for('q'), Some(Key::Quit));
        assert_eq!(key_for('x'), None);
    }

    /// Records what was called on it.
    #[derive(Clone, Default)]
    struct FakeTerm(Arc<Mutex<Vec<&'static str>>>);
    impl Term for FakeTerm {
        fn enable(&mut self) {
            self.0.lock().unwrap().push("enable");
        }
        fn disable(&mut self) {
            self.0.lock().unwrap().push("disable");
        }
    }

    #[test]
    fn raw_guard_restores_on_panic() {
        let term = FakeTerm::default();
        let calls = term.0.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = RawGuard::new(term);
            panic!("boom");
        }));
        assert!(r.is_err());
        assert_eq!(*calls.lock().unwrap(), ["enable", "disable"]);
    }

    #[test]
    fn suspend_leaves_raw_mode_and_comes_back() {
        let term = FakeTerm::default();
        let calls = term.0.clone();
        {
            let mut guard = RawGuard::new(term);
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _s = guard.suspend();
                panic!("the child failed");
            }));
            assert!(r.is_err());
            assert_eq!(*calls.lock().unwrap(), ["enable", "disable", "enable"]);
        }
        assert_eq!(
            *calls.lock().unwrap(),
            ["enable", "disable", "enable", "disable"]
        );
    }

    /// Output shared by the loop and the fake actions.
    #[derive(Clone, Default)]
    struct Buf(Rc<RefCell<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Buf {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.borrow()).into_owned()
        }
        fn say(&self, s: &str) {
            self.0
                .borrow_mut()
                .extend_from_slice(format!("{s}\n").as_bytes());
        }
    }

    /// Actions that print what they did. `ios` ends when `ios_done` fires
    /// (never, without it), printing what `run ios` prints for a lost Mac. A
    /// run for the window sends `run_before`, waits for `run_gate` (if any),
    /// then sends `run_after`.
    struct Fake {
        out: Buf,
        ios_done: Option<oneshot::Receiver<()>>,
        android_code: i32,
        doctor_hangs: bool,
        mac: bool,
        here: Option<PathBuf>,
        metros: Vec<FoundMetro>,
        /// `(root, metro port)` of each `i`.
        ios_runs: Rc<RefCell<Vec<(PathBuf, u16)>>>,
        /// `(project, device, metro port)` of each run for the window.
        window_runs: Rc<RefCell<Vec<(PathBuf, String, u16)>>>,
        run_before: Vec<&'static str>,
        run_gate: Option<oneshot::Receiver<()>>,
        run_after: Vec<&'static str>,
    }
    impl Actions for Fake {
        fn run_ios(
            &mut self,
            root: PathBuf,
            metro_port: u16,
        ) -> LocalBoxFuture<'static, Result<i32>> {
            self.ios_runs.borrow_mut().push((root, metro_port));
            let out = self.out.clone();
            let done = self.ios_done.take();
            Box::pin(async move {
                match done {
                    Some(rx) => {
                        let _ = rx.await;
                    }
                    None => std::future::pending::<()>().await,
                }
                out.say("✗ Lost the connection to the Mac.");
                Ok(1)
            })
        }
        fn run_android(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
            let (out, code) = (self.out.clone(), self.android_code);
            Box::pin(async move {
                out.say("npx expo run:android");
                Ok(code)
            })
        }
        fn doctor(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
            let (out, hangs) = (self.out.clone(), self.doctor_hangs);
            Box::pin(async move {
                if hangs {
                    std::future::pending::<()>().await;
                }
                out.say("This PC\n✓ Paired\nThe Mac (Studio)\n✓ Xcode");
                Ok(0)
            })
        }
        fn logs(&mut self, _root: PathBuf) -> LocalBoxFuture<'static, Result<i32>> {
            Box::pin(std::future::pending())
        }
        fn reload(&mut self, _metro_port: u16) -> LocalBoxFuture<'static, Result<()>> {
            Box::pin(async { Ok(()) })
        }
        fn run_for_window(
            &mut self,
            project: PathBuf,
            device: String,
            metro_port: u16,
            lines: mpsc::UnboundedSender<RunLine>,
        ) -> LocalBoxFuture<'static, std::result::Result<(), String>> {
            self.window_runs
                .borrow_mut()
                .push((project, device, metro_port));
            let (before, gate, after) = (
                self.run_before.clone(),
                self.run_gate.take(),
                self.run_after.clone(),
            );
            Box::pin(async move {
                for l in before {
                    let _ = lines.send(RunLine::new(Style::Plain, l));
                }
                if let Some(gate) = gate {
                    let _ = gate.await;
                }
                for l in after {
                    let _ = lines.send(RunLine::new(Style::Plain, l));
                }
                Ok(())
            })
        }
        fn has_mac(&mut self) -> bool {
            self.mac
        }
        fn project_here(&mut self) -> Option<PathBuf> {
            self.here.clone()
        }
        fn find_metros(&mut self) -> LocalBoxFuture<'static, Vec<FoundMetro>> {
            let m = self.metros.clone();
            Box::pin(async move { m })
        }
    }

    fn fake(out: &Buf) -> Fake {
        Fake {
            out: out.clone(),
            ios_done: None,
            android_code: 0,
            doctor_hangs: false,
            mac: true,
            here: Some(PathBuf::from("/work/app")),
            metros: Vec::new(),
            ios_runs: Rc::default(),
            window_runs: Rc::default(),
            run_before: Vec::new(),
            run_gate: None,
            run_after: Vec::new(),
        }
    }

    /// Window processes. Each spawn takes the next script (none: a window that
    /// stays open and says nothing): the lines it sends at once, and whether it
    /// then exits (its stdin closing too).
    #[derive(Default)]
    struct FakeWindows {
        scripts: VecDeque<(Vec<ToServer>, bool)>,
        spawned: Rc<RefCell<usize>>,
        /// The open windows' ends: kept so they stay open.
        alive: Vec<mpsc::UnboundedSender<ToServer>>,
        /// What each window received, in spawn order (None once it exited).
        got: Rc<RefCell<Vec<Option<mpsc::UnboundedReceiver<ToWindow>>>>>,
    }
    impl Windows for FakeWindows {
        fn spawn_window(
            &mut self,
        ) -> Result<(
            mpsc::UnboundedReceiver<ToServer>,
            mpsc::UnboundedSender<ToWindow>,
        )> {
            *self.spawned.borrow_mut() += 1;
            let (lines, script) = self.scripts.pop_front().unwrap_or_default();
            let (tx, rx) = mpsc::unbounded_channel();
            let (to, from_server) = mpsc::unbounded_channel();
            for l in lines {
                tx.send(l).unwrap();
            }
            if script {
                self.got.borrow_mut().push(None);
            } else {
                self.alive.push(tx);
                self.got.borrow_mut().push(Some(from_server));
            }
            Ok((rx, to))
        }
    }
    impl FakeWindows {
        fn with(scripts: Vec<(Vec<ToServer>, bool)>) -> Self {
            FakeWindows {
                scripts: scripts.into(),
                ..Default::default()
            }
        }
        /// What window `i` has received so far.
        fn received(&self, i: usize) -> Vec<ToWindow> {
            let mut got = self.got.borrow_mut();
            let rx = got[i].as_mut().expect("an open window");
            std::iter::from_fn(|| rx.try_recv().ok()).collect()
        }
    }

    /// Runs the loop on `keys` (queued up front) to the end.
    async fn drive(keys: &[Input], actions: &mut Fake, windows: &mut FakeWindows) -> i32 {
        let mut raw = RawGuard::new(FakeTerm::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        for k in keys {
            tx.send(k.clone()).unwrap();
        }
        let mut sink = actions.out.clone();
        let run = session_loop(&mut rx, actions, windows, &mut raw, &mut sink);
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("the session didn't end")
            .unwrap()
    }

    fn run_msg() -> ToServer {
        ToServer::Run {
            project: PathBuf::from("/work/expo-app"),
            device: "AAAA".into(),
            metro_port: 8082,
        }
    }

    #[tokio::test]
    async fn ios_run_that_ends_frees_the_keys() {
        let out = Buf::default();
        let (done_tx, done_rx) = oneshot::channel();
        let mut actions = Fake {
            ios_done: Some(done_rx),
            ..fake(&out)
        };
        done_tx.send(()).unwrap();
        let keys = [
            Input::Key(Key::RunIos),
            Input::Key(Key::Doctor),
            Input::Key(Key::Quit),
        ];
        assert_eq!(
            drive(&keys, &mut actions, &mut FakeWindows::default()).await,
            0
        );
        let text = out.text();
        let lost = text.find("Lost the connection").expect(&text);
        let checks = text.find("The Mac (Studio)").expect(&text);
        assert!(lost < checks, "{text}");
        assert!(!text.contains("Busy"), "{text}");
        assert_eq!(
            *actions.ios_runs.borrow(),
            [(PathBuf::from("/work/app"), DEFAULT_METRO_PORT)]
        );
    }

    #[tokio::test]
    async fn keys_wait_while_ios_runs_but_q_quits() {
        let out = Buf::default();
        let mut actions = fake(&out);
        let keys = [
            Input::Key(Key::RunIos),
            Input::Key(Key::Doctor),
            Input::Key(Key::Quit),
        ];
        assert_eq!(
            drive(&keys, &mut actions, &mut FakeWindows::default()).await,
            0
        );
        let text = out.text();
        assert!(text.contains("Busy: iOS run in progress"), "{text}");
        assert!(!text.contains("The Mac (Studio)"), "{text}");
    }

    #[tokio::test]
    async fn android_gets_the_terminal_and_gives_it_back_after_a_failure() {
        let out = Buf::default();
        let mut actions = Fake {
            android_code: 3,
            ..fake(&out)
        };
        let term = FakeTerm::default();
        let calls = term.0.clone();
        let mut raw = RawGuard::new(term);
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(Input::Key(Key::RunAndroid)).unwrap();
        tx.send(Input::Interrupt).unwrap();
        let mut windows = FakeWindows::default();
        let code = session_loop(
            &mut rx,
            &mut actions,
            &mut windows,
            &mut raw,
            &mut out.clone(),
        )
        .await
        .unwrap();
        assert_eq!(code, 0);
        assert_eq!(*calls.lock().unwrap(), ["enable", "disable", "enable"]);
        drop(raw);
        assert_eq!(
            *calls.lock().unwrap(),
            ["enable", "disable", "enable", "disable"]
        );
        assert!(out.text().contains("npx expo run:android"));
    }

    /// A Mac that never answers the checks mustn't hold the keys: q still quits.
    #[tokio::test]
    async fn q_quits_while_checks_hang() {
        let out = Buf::default();
        let mut actions = Fake {
            doctor_hangs: true,
            ..fake(&out)
        };
        let keys = [
            Input::Key(Key::Doctor),
            Input::Key(Key::Reload),
            Input::Key(Key::Quit),
        ];
        assert_eq!(
            drive(&keys, &mut actions, &mut FakeWindows::default()).await,
            0
        );
        assert!(
            out.text().contains("Busy: checking this PC and the Mac"),
            "{}",
            out.text()
        );
    }

    #[tokio::test]
    async fn v_with_a_live_window_sends_new_window_not_a_spawn() {
        let out = Buf::default();
        let mut windows = FakeWindows::default();
        let keys = [Input::Key(Key::View), Input::Key(Key::Quit)];
        drive(&keys, &mut fake(&out), &mut windows).await;
        assert_eq!(*windows.spawned.borrow(), 1);
        assert_eq!(windows.received(0), [ToWindow::NewWindow]);
    }

    #[tokio::test]
    async fn server_prints_window_logs() {
        let out = Buf::default();
        let log = ToServer::Log("Now using Studio".into());
        let mut windows = FakeWindows::with(vec![(vec![log], false)]);
        drive(&[Input::Key(Key::Quit)], &mut fake(&out), &mut windows).await;
        assert!(out.text().contains("Now using Studio"), "{}", out.text());
    }

    #[tokio::test]
    async fn window_exit_prints_the_reopen_line() {
        let out = Buf::default();
        let mut windows = FakeWindows::with(vec![(vec![], true)]);
        drive(&[Input::Key(Key::Quit)], &mut fake(&out), &mut windows).await;
        let text = out.text();
        assert_eq!(text.matches(REOPEN).count(), 1, "{text}");
        assert_eq!(REOPEN, "Window closed. Press v for a new one, q to quit.");
    }

    #[tokio::test]
    async fn run_from_window_streams_lines_back_and_done() {
        let out = Buf::default();
        let mut actions = Fake {
            run_before: vec!["Building…", "Installed"],
            ..fake(&out)
        };
        let mut windows = FakeWindows::with(vec![(vec![run_msg()], false)]);
        drive(&[Input::Key(Key::Quit)], &mut actions, &mut windows).await;
        assert_eq!(
            windows.received(0),
            [
                ToWindow::RunLine("Building…".into()),
                ToWindow::RunLine("Installed".into()),
                ToWindow::RunDone {
                    ok: true,
                    error: None
                },
            ]
        );
        assert_eq!(
            *actions.window_runs.borrow(),
            [(PathBuf::from("/work/expo-app"), "AAAA".to_string(), 8082)]
        );
        let text = out.text();
        assert!(
            text.contains("Building…") && text.contains("Installed"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn second_run_while_busy_is_refused() {
        let out = Buf::default();
        let (_never, gate) = oneshot::channel();
        let mut actions = Fake {
            run_gate: Some(gate),
            ..fake(&out)
        };
        let mut windows = FakeWindows::with(vec![(vec![run_msg(), run_msg()], false)]);
        drive(&[Input::Key(Key::Quit)], &mut actions, &mut windows).await;
        assert_eq!(
            windows.received(0),
            [ToWindow::RunDone {
                ok: false,
                error: Some("A run is already going; wait for it to finish.".into())
            }]
        );
        assert_eq!(actions.window_runs.borrow().len(), 1);
    }

    #[tokio::test]
    async fn i_without_a_mac_says_pick_a_mac() {
        let out = Buf::default();
        let mut actions = Fake {
            mac: false,
            ..fake(&out)
        };
        let keys = [
            Input::Key(Key::RunIos),
            Input::Key(Key::Reload),
            Input::Key(Key::Logs),
            Input::Key(Key::Doctor),
            Input::Key(Key::Quit),
        ];
        drive(&keys, &mut actions, &mut FakeWindows::default()).await;
        let text = out.text();
        assert_eq!(
            text.matches("Pick a Mac in the window first.").count(),
            4,
            "{text}"
        );
        assert!(actions.ios_runs.borrow().is_empty());
    }

    #[tokio::test]
    async fn i_without_project_or_metro_says_start_expo() {
        let out = Buf::default();
        let mut actions = Fake {
            here: None,
            ..fake(&out)
        };
        drive(
            &[Input::Key(Key::RunIos), Input::Key(Key::Quit)],
            &mut actions,
            &mut FakeWindows::default(),
        )
        .await;
        assert!(
            out.text().contains("Start Expo in your project first."),
            "{}",
            out.text()
        );
        assert!(actions.ios_runs.borrow().is_empty());

        // A Metro seen now: its project, on its port.
        let mut actions = Fake {
            here: None,
            metros: vec![FoundMetro {
                port: 8083,
                root: PathBuf::from("/work/other"),
            }],
            ..fake(&out)
        };
        drive(
            &[Input::Key(Key::RunIos), Input::Key(Key::Quit)],
            &mut actions,
            &mut FakeWindows::default(),
        )
        .await;
        assert_eq!(
            *actions.ios_runs.borrow(),
            [(PathBuf::from("/work/other"), 8083)]
        );
    }

    #[tokio::test]
    async fn stop_from_window_quits_0() {
        let out = Buf::default();
        let mut windows = FakeWindows::with(vec![(vec![ToServer::Stop], false)]);
        // No keys: only the window's Stop ends the loop.
        let mut raw = RawGuard::new(FakeTerm::default());
        let (_keys, mut rx) = mpsc::unbounded_channel();
        let (mut actions, mut sink) = (fake(&out), out.clone());
        let run = session_loop(&mut rx, &mut actions, &mut windows, &mut raw, &mut sink);
        let code = tokio::time::timeout(Duration::from_secs(5), run).await;
        assert_eq!(code.expect("Stop didn't end the server").unwrap(), 0);
    }

    /// Review Focus 5: the window dies mid-run. The run's lines keep printing
    /// (their copies to the dead window are dropped), the reopen line comes
    /// once, and v opens a new window.
    #[tokio::test]
    async fn window_killed_mid_run_keeps_the_run_and_prints_reopen() {
        let out = Buf::default();
        let (go, gate) = oneshot::channel();
        let mut actions = Fake {
            run_before: vec!["Building…"],
            run_gate: Some(gate),
            run_after: vec!["✓ Running on the simulator"],
            ..fake(&out)
        };
        let mut windows = FakeWindows::with(vec![(vec![run_msg()], true)]);
        let spawned = windows.spawned.clone();
        let mut raw = RawGuard::new(FakeTerm::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut sink = out.clone();
        let session = session_loop(&mut rx, &mut actions, &mut windows, &mut raw, &mut sink);
        let until = |what: &'static str| {
            let out = out.clone();
            async move {
                while !out.text().contains(what) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        };
        let driver = async {
            until(REOPEN).await;
            go.send(()).unwrap();
            until("Running on the simulator").await;
            tx.send(Input::Key(Key::View)).unwrap();
            while *spawned.borrow() < 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tx.send(Input::Key(Key::Quit)).unwrap();
        };
        let both = async { tokio::join!(session, driver).0 };
        let code = tokio::time::timeout(Duration::from_secs(5), both)
            .await
            .expect("the session got stuck")
            .unwrap();
        assert_eq!(code, 0);
        let text = out.text();
        assert_eq!(text.matches(REOPEN).count(), 1, "{text}");
        let reopen = text.find(REOPEN).unwrap();
        assert!(text.find("Building…").is_some(), "{text}");
        assert!(
            text.find("Running on the simulator").unwrap() > reopen,
            "{text}"
        );
        assert_eq!(*spawned.borrow(), 2);
    }

    #[test]
    fn ctrl_c_is_swallowed_only_while_a_child_has_the_terminal() {
        assert_eq!(sigint_input(true), None);
        assert_eq!(sigint_input(false), Some(Input::Interrupt));
    }
}
