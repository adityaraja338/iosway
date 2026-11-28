//! `simcast` with no command, in a terminal inside a project: a session
//! driven by single keys, like Expo's CLI. It prints simcast's own output
//! (runs, checks, the app's native logs when `l` is on, the connection to the
//! Mac); Metro keeps running in its own terminal.
//!
//! The terminal is in raw mode for input only (keys arrive without Enter, and
//! Ctrl+C arrives as a key); output stays cooked, so the commands it calls
//! print as they always do. [`RawGuard`] always restores the terminal: on
//! return, on a panic (unwinding, and a panic hook for other threads), and
//! around `a`/`v`, which get the terminal to themselves.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::LocalBoxFuture;
use simcast_core::config::ConfigStore;
use simcast_core::session::{Offline, Reconnect, Session, SessionState};
use simcast_core::sync::find_project_root;
use simcast_core::{Result, DEFAULT_METRO_PORT, VERSION};
use tokio::sync::mpsc;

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
pub const KEYS: &str = "  i  Run the app on the iOS Simulator (simcast run ios)
  a  Run the app on Android on this PC (simcast run android)
  r  Reload the app (Metro must be running)
  v  Open the simulator window
  d  Check this PC and the Mac (simcast doctor)
  l  Show or hide the app's native logs (simcast logs)
  c  Clear the screen
  ?  Show these keys
  q  Quit (Ctrl+C too). A build on the Mac keeps going.";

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
    /// The control connection changed state.
    Conn(SessionState),
    /// Metro on this PC started or stopped answering; `start` is the command
    /// to start it again ([`simcast_core::metro::expo_start_command`]).
    Metro {
        up: bool,
        start: &'static str,
    },
}

/// How often the session checks Metro on this PC.
const METRO_POLL: Duration = Duration::from_secs(3);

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

/// What the keys run. The real ones call the commands; tests use fakes.
pub trait Actions {
    fn run_ios(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn run_android(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn view(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn doctor(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn logs(&mut self) -> LocalBoxFuture<'static, Result<i32>>;
    fn reload(&mut self) -> LocalBoxFuture<'static, Result<()>>;
}

/// The commands, as if typed with no options.
struct Commands;

impl Actions for Commands {
    fn run_ios(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::run::run(vec!["ios".into()]))
    }
    fn run_android(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::run::run(vec!["android".into()]))
    }
    fn view(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::view::run(vec![]))
    }
    fn doctor(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::doctor::run(vec![]))
    }
    fn logs(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
        Box::pin(super::logs::run(vec![]))
    }
    fn reload(&mut self) -> LocalBoxFuture<'static, Result<()>> {
        Box::pin(simcast_core::metro::reload(DEFAULT_METRO_PORT))
    }
}

/// `simcast` with no command (main checks for a terminal and a project).
/// Needs the pairing; keeps a control connection that reconnects by itself.
pub async fn run() -> Result<i32> {
    let cfg = super::ready(&ConfigStore::from_env()).await?;
    let root = find_project_root(&super::cwd()?)?;
    let (tx, mut rx) = mpsc::unbounded_channel();

    let session = Session::open(&cfg, Reconnect::Immediately);
    let mut states = session.watch();
    let conn_tx = tx.clone();
    tokio::spawn(async move {
        while states.changed().await.is_ok() {
            let state = states.borrow_and_update().clone();
            if conn_tx.send(Input::Conn(state)).is_err() {
                return;
            }
        }
    });
    // Metro on this PC: send each change; the loop says when it stops or returns.
    let (metro_tx, start) = (
        tx.clone(),
        simcast_core::metro::expo_start_command(Some(&root)),
    );
    tokio::spawn(async move {
        let mut last = None;
        loop {
            let up = simcast_core::metro::metro_running(DEFAULT_METRO_PORT).await;
            if last != Some(up) {
                last = Some(up);
                if metro_tx.send(Input::Metro { up, start }).is_err() {
                    return;
                }
            }
            tokio::time::sleep(METRO_POLL).await;
        }
    });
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

    let mac = cfg
        .mac_name
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or(cfg.host.clone());
    let project = root.file_name().map_or_else(
        || root.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    println!(
        "{}",
        out::bold(format!("simcast {VERSION} · {project} · {mac}"))
    );

    install_panic_hook();
    let mut raw = RawGuard::new(Crossterm {
        reader: reader.clone(),
    });
    spawn_reader(reader, tx);
    let code = session_loop(&mut rx, &mut Commands, &mut raw, &mut std::io::stdout()).await;
    drop(raw);
    drop(session);
    code
}

/// How the connection reads in the session, once per change of bucket.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Conn {
    Unknown,
    Online,
    Offline,
    Refused,
}

/// A future that may not be there: pending when it isn't.
async fn maybe<T>(f: &mut Option<LocalBoxFuture<'static, T>>) -> T {
    match f {
        Some(f) => f.await,
        None => std::future::pending().await,
    }
}

/// The loop: one input at a time, until `q` or Ctrl+C; exit code 0.
///
/// `i`, `d` and `r` run in the background so the connection and `q` stay
/// live (the Mac may be slow to answer); other keys wait for them ("Busy"). `a` and `v` get the terminal to themselves (raw mode
/// off) and the loop waits for them. `l` starts or stops the app's logs, which
/// stream alongside everything else. Quitting during a run stops waiting; the
/// Mac keeps building.
pub async fn session_loop<T: Term>(
    rx: &mut mpsc::UnboundedReceiver<Input>,
    actions: &mut dyn Actions,
    raw: &mut RawGuard<T>,
    out: &mut dyn Write,
) -> Result<i32> {
    let mut conn = Conn::Unknown;
    // None until Metro has been seen running: no line for one never started.
    let mut metro_up: Option<bool> = None;
    // The background action and its key.
    let mut busy: Option<LocalBoxFuture<'static, Result<i32>>> = None;
    let mut busy_key = Key::RunIos;
    let mut logs: Option<LocalBoxFuture<'static, Result<i32>>> = None;
    hint(out);
    loop {
        // Biased: a run that has ended is reported before the next key.
        let input = tokio::select! {
            biased;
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
            input = rx.recv() => input,
        };
        let Some(input) = input else { break };
        let key = match input {
            Input::Conn(state) => {
                conn_changed(&mut conn, &state, out);
                continue;
            }
            Input::Metro { up, start } => {
                match (metro_up, up) {
                    (Some(true), false) => say(out, out::yellow(format!(
                        "! Metro stopped on this PC (port {DEFAULT_METRO_PORT}). Start it again: {start}"
                    ))),
                    (Some(false), true) => say(out, out::green(format!(
                        "✓ Metro is running on this PC again (port {DEFAULT_METRO_PORT})."
                    ))),
                    _ => {}
                }
                if up || metro_up.is_some() {
                    metro_up = Some(up);
                }
                continue;
            }
            Input::Interrupt => Key::Quit,
            Input::Key(k) => k,
        };
        if key == Key::Quit {
            if busy.is_some() && busy_key == Key::RunIos {
                say(out, out::dim("Stopped waiting. The build keeps going on the Mac; press i again later to pick it up."));
            }
            break;
        }
        if busy.is_some() {
            say(
                out,
                out::yellow(match busy_key {
                    Key::RunIos => "Busy: iOS run in progress",
                    Key::Doctor => "Busy: checking this PC and the Mac",
                    _ => "Busy: reloading the app",
                }),
            );
            continue;
        }
        match key {
            Key::RunIos | Key::Doctor | Key::Reload => {
                busy_key = key;
                busy = Some(match key {
                    Key::RunIos => actions.run_ios(),
                    Key::Doctor => actions.doctor(),
                    _ => {
                        let reload = actions.reload();
                        Box::pin(async move { reload.await.map(|()| 0) })
                    }
                });
            }
            Key::RunAndroid | Key::View => {
                let r = {
                    let _child = raw.suspend();
                    if key == Key::View {
                        actions.view().await
                    } else {
                        actions.run_android().await
                    }
                };
                report(out, r);
                hint(out);
            }
            Key::Logs if logs.is_some() => {
                logs = None;
                say(out, out::dim("Stopped following the app's logs."));
            }
            Key::Logs => {
                say(
                    out,
                    out::dim("Following the app's native logs. Press l to stop."),
                );
                logs = Some(actions.logs());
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

/// Prints a line when the connection goes from one bucket to another.
fn conn_changed(conn: &mut Conn, state: &SessionState, out: &mut dyn Write) {
    let (next, msg) = match state {
        SessionState::Connecting => return,
        SessionState::Online { .. } if *conn == Conn::Unknown => (Conn::Online, None),
        SessionState::Online { .. } => (
            Conn::Online,
            Some(out::green("✓ Connected to the Mac again.")),
        ),
        SessionState::Offline(Offline::Lost) => (
            Conn::Offline,
            Some(out::yellow("! The Mac stopped answering. Reconnecting…")),
        ),
        SessionState::Offline(Offline::Unreachable(why)) => (
            Conn::Offline,
            Some(out::yellow(format!(
                "! Can't reach the Mac ({why}). Retrying…"
            ))),
        ),
        SessionState::Refused(msg) => (Conn::Refused, Some(out::red(format!("✗ {msg}")))),
    };
    if next != *conn {
        *conn = next;
        if let Some(msg) = msg {
            say(out, msg);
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
    use std::cell::RefCell;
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
    /// (never, without it), printing what `run ios` prints for a lost Mac.
    struct Fake {
        out: Buf,
        ios_done: Option<oneshot::Receiver<()>>,
        android_code: i32,
        doctor_hangs: bool,
    }
    impl Actions for Fake {
        fn run_ios(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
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
        fn view(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
            Box::pin(async { Ok(0) })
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
        fn logs(&mut self) -> LocalBoxFuture<'static, Result<i32>> {
            Box::pin(std::future::pending())
        }
        fn reload(&mut self) -> LocalBoxFuture<'static, Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn fake(out: &Buf) -> Fake {
        Fake {
            out: out.clone(),
            ios_done: None,
            android_code: 0,
            doctor_hangs: false,
        }
    }

    #[tokio::test]
    async fn lost_host_keeps_session() {
        let out = Buf::default();
        let (done_tx, done_rx) = oneshot::channel();
        let mut actions = Fake {
            ios_done: Some(done_rx),
            ..fake(&out)
        };
        let mut raw = RawGuard::new(FakeTerm::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let online = SessionState::Online {
            version: Some("0.9.0".into()),
            protocol: 2,
        };
        tx.send(Input::Conn(online)).unwrap();
        tx.send(Input::Key(Key::RunIos)).unwrap();
        // The Mac drops mid-build: the session says so, and the run ends.
        tx.send(Input::Conn(SessionState::Offline(Offline::Lost)))
            .unwrap();
        done_tx.send(()).unwrap();
        tx.send(Input::Key(Key::Doctor)).unwrap();
        tx.send(Input::Key(Key::Quit)).unwrap();
        let code = session_loop(&mut rx, &mut actions, &mut raw, &mut out.clone())
            .await
            .unwrap();
        assert_eq!(code, 0);
        let text = out.text();
        let lost = text.find("The Mac stopped answering").expect(&text);
        let checks = text.find("The Mac (Studio)").expect(&text);
        assert!(lost < checks, "{text}");
        assert!(!text.contains("Busy"), "{text}");
    }

    #[tokio::test]
    async fn keys_wait_while_ios_runs_but_q_quits() {
        let out = Buf::default();
        let mut actions = fake(&out);
        let mut raw = RawGuard::new(FakeTerm::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        for k in [Key::RunIos, Key::Doctor, Key::Quit] {
            tx.send(Input::Key(k)).unwrap();
        }
        let code = session_loop(&mut rx, &mut actions, &mut raw, &mut out.clone())
            .await
            .unwrap();
        assert_eq!(code, 0);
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
        let code = session_loop(&mut rx, &mut actions, &mut raw, &mut out.clone())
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
        let mut raw = RawGuard::new(FakeTerm::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        for k in [Key::Doctor, Key::Reload, Key::Quit] {
            tx.send(Input::Key(k)).unwrap();
        }
        let mut sink = out.clone();
        let run = session_loop(&mut rx, &mut actions, &mut raw, &mut sink);
        let code = tokio::time::timeout(Duration::from_secs(5), run).await;
        assert_eq!(code.expect("q was stuck behind the checks").unwrap(), 0);
        assert!(
            out.text().contains("Busy: checking this PC and the Mac"),
            "{}",
            out.text()
        );
    }

    /// One line when Metro stops, none while it stays down, one when it's back;
    /// nothing for a Metro that was never running.
    #[tokio::test]
    async fn metro_stopping_and_coming_back_is_said_once_each() {
        let out = Buf::default();
        let mut actions = fake(&out);
        let mut raw = RawGuard::new(FakeTerm::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let start = "npx expo start";
        for up in [false, true, false, false, true, true] {
            tx.send(Input::Metro { up, start }).unwrap();
        }
        tx.send(Input::Key(Key::Quit)).unwrap();
        session_loop(&mut rx, &mut actions, &mut raw, &mut out.clone())
            .await
            .unwrap();
        let text = out.text();
        let stopped = format!(
            "Metro stopped on this PC (port {DEFAULT_METRO_PORT}). Start it again: npx expo start"
        );
        assert_eq!(text.matches(&stopped).count(), 1, "{text}");
        assert_eq!(
            text.matches("Metro is running on this PC again").count(),
            1,
            "{text}"
        );
        assert!(
            text.find(&stopped) < text.find("running on this PC again"),
            "{text}"
        );
    }

    #[test]
    fn ctrl_c_is_swallowed_only_while_a_child_has_the_terminal() {
        assert_eq!(sigint_input(true), None);
        assert_eq!(sigint_input(false), Some(Input::Interrupt));
    }
}
