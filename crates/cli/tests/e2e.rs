//! End to end: `devbridge.exe` and the Node CLI (`bin/devbridge.js`) against a
//! real agent (`node bin/devbridge-agent.js serve --port 0`) that runs the fake
//! Mac tools in `test/fakes/`.
//!
//! - **Config compatibility:** pair with either CLI, use it with the other.
//! - **Manifest parity:** the two share the hash cache and the Mac's mirror, so a
//!   sync by one after the other uploads nothing, and what the Rust tar sends
//!   (long, Unicode, empty and big files) lands on the Mac byte for byte.
//! - **Transcripts:** the same commands, run once with each CLI, each against
//!   its own fresh agent ("twin worlds"), must print the same thing once the
//!   parts that have to differ are normalised: timings, temp paths, ports,
//!   tokens, project ids and colour codes.
//! - **Loss and refusal**, `sim screenshot`, `logs` and `stream-test`.
//!
//! The differences PROGRESS.md lists as intentional are kept out of the
//! comparisons, or asserted on their own: `logs` exits 0 when the stream ends
//! (Node hangs), a non-numeric `--port` / `--metro-port` / `--seconds` is a
//! usage error, `sim push` file errors are clearer, `run android` passes every
//! argument through, and the Node CLI's deprecation notice (Windows, `--help`
//! and `doctor`, on stderr) has no Rust counterpart.
//!
//! `DEVBRIDGE_E2E_DUMP=<folder>` writes every transcript there, to read them.
//!
//! Not covered here: `devbridge view` (its 1/2 prompt and the detached window
//! start need a real window; `cmd/view.rs` has unit tests) and `run android`
//! (it starts Expo on this PC).
//!
//! Needs `node` and the repo's `node_modules` (`npm ci`). Without them the tests
//! skip with a message, unless `DEVBRIDGE_E2E=1`, when they fail.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use devbridge_core::sync::project_id;
use serde_json::Value;

/// How long one CLI command may take before the test gives up on it.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(90);

// ---------------------------------------------------------------------------
// Setup
// ---------------------------------------------------------------------------

fn repo() -> PathBuf {
    // crates/cli -> the repo root, without `..` in the paths the tests print.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("repo root")
        .to_path_buf()
}

/// The repo root when node and `node_modules` are there; otherwise None after
/// saying why (or a panic under `DEVBRIDGE_E2E=1`).
fn ready() -> Option<PathBuf> {
    static WHY: OnceLock<Option<&'static str>> = OnceLock::new();
    let repo = repo();
    let why = *WHY.get_or_init(|| {
        let node = Command::new("node")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !node {
            Some("node isn't on PATH")
        } else if !repo.join("node_modules/tar/package.json").exists()
            || !repo.join("node_modules/ws/package.json").exists()
        {
            Some("node_modules is missing (run npm ci)")
        } else {
            None
        }
    });
    match why {
        None => Some(repo),
        Some(why) if std::env::var("DEVBRIDGE_E2E").as_deref() == Ok("1") => {
            panic!("e2e tests need node and node_modules: {why}")
        }
        Some(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// Clears the developer's own DEVBRIDGE_* settings and turns colours off.
fn clean_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if let Some(k) = k.to_str() {
            if k.starts_with("DEVBRIDGE_") && k != "DEVBRIDGE_E2E" {
                cmd.env_remove(k);
            }
        }
    }
    cmd.env("NO_COLOR", "1");
}

/// Kills `pid` and everything it started.
fn kill_tree(child: &mut Child) {
    for _ in 0..10 {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        #[cfg(windows)]
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        // The agent runs in its own process group (see TestAgent::start); kill
        // the whole group, or the tools it started outlive it and hold its
        // pipes open. (CI on Linux showed `kill -KILL -<pgid>` leaving them
        // running, so the group is named in two unambiguous ways.)
        #[cfg(unix)]
        {
            let pgid = child.id().to_string();
            let _ = Command::new("pkill")
                .args(["-KILL", "-g", &pgid])
                .stderr(Stdio::null())
                .status();
            let _ = Command::new("kill")
                .args(["-s", "KILL", "--", &format!("-{pgid}")])
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.kill();
        let end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < end {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
    panic!("couldn't stop process {}", child.id());
}

/// Removes a folder, retrying while Windows still has files in it open.
fn remove_dir(dir: &Path) {
    for i in 0.. {
        match fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if i >= 40 => {
                eprintln!("couldn't remove {}: {e}", dir.display());
                return;
            }
            Err(_) => thread::sleep(Duration::from_millis(250)),
        }
    }
}

// ---------------------------------------------------------------------------
// Processes
// ---------------------------------------------------------------------------

/// What a finished command printed.
#[derive(Clone, Debug)]
struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

/// A running process whose stdout and stderr are being collected.
struct Proc {
    child: Child,
    out: Arc<Mutex<Vec<u8>>>,
    err: Arc<Mutex<Vec<u8>>>,
    readers: Vec<thread::JoinHandle<()>>,
    what: String,
}

fn collect(mut r: impl Read + Send + 'static, buf: Arc<Mutex<Vec<u8>>>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = r.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
    })
}

impl Proc {
    fn spawn(mut cmd: Command, what: impl Into<String>) -> Proc {
        let what = what.into();
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap_or_else(|e| panic!("spawn {what}: {e}"));
        let out = Arc::new(Mutex::new(Vec::new()));
        let err = Arc::new(Mutex::new(Vec::new()));
        let readers = vec![
            collect(child.stdout.take().unwrap(), out.clone()),
            collect(child.stderr.take().unwrap(), err.clone()),
        ];
        Proc {
            child,
            out,
            err,
            readers,
            what,
        }
    }

    fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.err.lock().unwrap()).into_owned()
    }

    /// Waits until stdout or stderr contains `needle`. False after `timeout`.
    fn wait_for(&self, needle: &str, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if self.stdout().contains(needle) || self.stderr().contains(needle) {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }

    /// Waits for the exit (killing it after `timeout`, which fails the test).
    fn wait(mut self, timeout: Duration) -> Out {
        let end = Instant::now() + timeout;
        let status = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s;
            }
            if Instant::now() > end {
                kill_tree(&mut self.child);
                panic!(
                    "{} didn't finish in {timeout:?}\n--- stdout\n{}\n--- stderr\n{}",
                    self.what,
                    self.stdout(),
                    self.stderr()
                );
            }
            thread::sleep(Duration::from_millis(20));
        };
        // A process it started can still hold the pipes open (on Unix nothing
        // kills a child's children with it), so don't wait for EOF forever.
        let end = Instant::now() + Duration::from_secs(5);
        while self.readers.iter().any(|r| !r.is_finished()) && Instant::now() < end {
            thread::sleep(Duration::from_millis(20));
        }
        for r in self.readers.drain(..) {
            if r.is_finished() {
                let _ = r.join();
            }
        }
        Out {
            code: status.code().unwrap_or(-1),
            stdout: self.stdout(),
            stderr: self.stderr(),
        }
    }

    /// Stops it and returns what it printed.
    fn stop(mut self) -> Out {
        kill_tree(&mut self.child);
        self.wait(Duration::from_secs(10))
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if self.running() {
            kill_tree(&mut self.child);
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP helpers and fake Metro servers
// ---------------------------------------------------------------------------

/// A plain GET; the status code, or None when nothing answers.
fn http_status(port: u16, path: &str) -> Option<u16> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut head = [0u8; 12];
    s.read_exact(&mut head).ok()?;
    std::str::from_utf8(&head[9..12]).ok()?.parse().ok()
}

/// A tiny HTTP server on 127.0.0.1 that answers every request with `status` and
/// `body`, for the whole test run. Returns its port.
fn serve_forever(status: &'static str, body: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            thread::spawn(move || {
                let mut conn = conn;
                let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match conn.read(&mut b) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&b[..n]),
                    }
                }
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    port
}

/// Something on a port that isn't Metro: /status answers 503, so the Metro
/// checks fail at once (a closed port can take seconds to refuse on Windows).
fn dead_metro() -> u16 {
    static PORT: OnceLock<u16> = OnceLock::new();
    *PORT.get_or_init(|| serve_forever("503 Service Unavailable", "not metro"))
}

/// A Metro that says it's running.
fn live_metro() -> u16 {
    static PORT: OnceLock<u16> = OnceLock::new();
    *PORT.get_or_init(|| serve_forever("200 OK", "packager-status:running"))
}

/// A port with nothing listening on it.
fn closed_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

// ---------------------------------------------------------------------------
// The agent
// ---------------------------------------------------------------------------

/// `node bin/devbridge-agent.js serve --port 0` with the fake Mac tools and its
/// own temp folder, holding the agent's home, the fake tools' state and log, and
/// (for the tests) client homes and project copies. Drop kills the process tree
/// and removes the folder.
struct TestAgent {
    proc: Mutex<Option<Proc>>,
    /// Holds the agent and everything it starts, so a kill takes them all at
    /// once: one by one, the agent could see a tool die (a failed build) before
    /// it dies itself.
    job: Job,
    tmp: PathBuf,
    port: u16,
    token: String,
}

/// A Windows job object that kills its processes when closed. Elsewhere the
/// agent runs in its own process group instead, and this does nothing.
struct Job {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
}

// SAFETY: a job handle can be used from any thread.
#[cfg(windows)]
unsafe impl Send for Job {}
#[cfg(windows)]
unsafe impl Sync for Job {}

#[cfg(windows)]
impl Job {
    fn new() -> Job {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        // SAFETY: plain Win32 calls; the struct is plain data, zeroed then filled.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            assert!(!handle.is_null(), "CreateJobObjectW failed");
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            Job { handle }
        }
    }

    /// Puts a just-started process (and so whatever it starts later) in the job.
    fn assign(&self, child: &Child) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        // SAFETY: both handles are open for the duration of the call.
        let ok = unsafe { AssignProcessToJobObject(self.handle, child.as_raw_handle()) };
        assert!(ok != 0, "AssignProcessToJobObject failed");
    }

    fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: the handle is open until Drop.
        unsafe { TerminateJobObject(self.handle, 1) };
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: closing our own handle once; KILL_ON_JOB_CLOSE ends the rest.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
    }
}

#[cfg(not(windows))]
impl Job {
    fn new() -> Job {
        Job {}
    }
    fn assign(&self, _child: &Child) {}
    fn terminate(&self) {}
}

impl TestAgent {
    fn start(repo: &Path, env: &[(&str, &str)]) -> TestAgent {
        let tmp = tempfile::Builder::new()
            .prefix("devbridge-e2e-")
            .tempdir()
            .unwrap()
            .keep();
        let home = tmp.join("home");
        fs::create_dir_all(&home).unwrap();
        // The agent's own tokens are random base64url, and 1 in 64 starts with
        // "-", which `devbridge pair <ip> <token>` then takes for an option (in
        // both CLIs). So each agent here gets a random token that can't.
        let token = format!(
            "e2e{:016x}{:08x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos() as u64,
            std::process::id()
        );
        write(
            &tmp.join("agent"),
            "agent.json",
            serde_json::json!({ "token": token, "port": 7878 }).to_string(),
        );
        let mut cmd = Command::new("node");
        cmd.arg(repo.join("bin/devbridge-agent.js"))
            .args(["serve", "--port", "0"])
            .current_dir(&tmp);
        clean_env(&mut cmd);
        cmd.env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("DEVBRIDGE_HOME", tmp.join("agent"))
            .env("DEVBRIDGE_LOG_FILE", tmp.join("agent.log"))
            .env("DEVBRIDGE_FAKE_TOOLS", repo.join("test/fakes"))
            .env("DEVBRIDGE_FAKE_STATE", tmp.join("fake-state.json"))
            .env("DEVBRIDGE_FAKE_LOG", tmp.join("fake-calls.jsonl"))
            .env_remove("XPC_SERVICE_NAME");
        for (k, v) in env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let proc = Proc::spawn(cmd, "the agent");
        let job = Job::new();
        job.assign(&proc.child);
        let started = proc.wait_for("listening on port ", Duration::from_secs(30));
        let out = proc.stdout();
        assert!(started, "the agent didn't start:\n{out}{}", proc.stderr());
        let mut agent = TestAgent {
            proc: Mutex::new(Some(proc)),
            job,
            tmp,
            port: 0,
            token: String::new(),
        };
        let at = out.find("listening on port ").unwrap() + "listening on port ".len();
        agent.port = out[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap();
        let cfg: Value =
            serde_json::from_slice(&fs::read(agent.tmp.join("agent").join("agent.json")).unwrap())
                .unwrap();
        agent.token = cfg["token"].as_str().unwrap().to_string();
        let end = Instant::now() + Duration::from_secs(20);
        while http_status(agent.port, "/health") != Some(200) {
            assert!(Instant::now() < end, "/health never answered");
            thread::sleep(Duration::from_millis(50));
        }
        agent
    }

    /// The Mac's copy of a project.
    fn mirror(&self, id: &str) -> PathBuf {
        self.tmp.join("agent").join("projects").join(id).join("src")
    }

    /// Writes the fake Mac tools' state (see test/fakes/_lib.js).
    fn set_fake_state(&self, state: Value) {
        fs::write(self.tmp.join("fake-state.json"), state.to_string()).unwrap();
    }

    /// Kills the agent (and the tools it started) as a crash or a cut network would.
    fn kill(&self) {
        if let Some(mut p) = self.proc.lock().unwrap().take() {
            self.job.terminate();
            kill_tree(&mut p.child);
        }
    }

    /// What the agent printed so far (for failure messages).
    fn log(&self) -> String {
        self.proc
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| format!("{}{}", p.stdout(), p.stderr()))
            .unwrap_or_default()
    }
}

impl Drop for TestAgent {
    fn drop(&mut self) {
        self.kill();
        remove_dir(&self.tmp);
    }
}

// ---------------------------------------------------------------------------
// Worlds: an agent, client homes and projects
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cli {
    Node,
    Rust,
}

/// An agent with a temp folder for PCs (client homes) and project copies.
struct World {
    repo: PathBuf,
    agent: TestAgent,
    /// Project roots made with `project`, whose ids the transcripts normalise.
    projects: Mutex<Vec<PathBuf>>,
}

impl World {
    fn new(repo: &Path) -> World {
        World::with_env(repo, &[])
    }

    fn with_env(repo: &Path, env: &[(&str, &str)]) -> World {
        World {
            repo: repo.to_path_buf(),
            agent: TestAgent::start(repo, env),
            projects: Mutex::new(Vec::new()),
        }
    }

    fn tmp(&self) -> &Path {
        &self.agent.tmp
    }

    /// A client home (`DEVBRIDGE_CLIENT_HOME`) for one PC.
    fn pc(&self, name: &str) -> PathBuf {
        self.tmp().join("pcs").join(name)
    }

    /// A folder that isn't inside any project.
    fn outside(&self) -> PathBuf {
        let d = self.tmp().join("elsewhere");
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A fresh copy of `test/fixtures/<fixture>` at `work/<name>`.
    fn project(&self, fixture: &str, name: &str) -> PathBuf {
        let dest = self.tmp().join("work").join(name);
        copy_dir(&self.repo.join("test/fixtures").join(fixture), &dest);
        self.projects.lock().unwrap().push(dest.clone());
        dest
    }

    /// An empty project folder (just a package.json) at `work/<name>`.
    fn empty_project(&self, name: &str) -> PathBuf {
        let dest = self.tmp().join("work").join(name);
        write(&dest, "package.json", r#"{"name":"e2e"}"#);
        self.projects.lock().unwrap().push(dest.clone());
        dest
    }

    fn command(&self, cli: Cli, pc: &Path, cwd: &Path, args: &[&str]) -> Command {
        let mut cmd = match cli {
            Cli::Node => {
                let mut c = Command::new("node");
                c.arg(self.repo.join("bin/devbridge.js"));
                c
            }
            Cli::Rust => Command::new(env!("CARGO_BIN_EXE_devbridge")),
        };
        cmd.args(args).current_dir(cwd);
        clean_env(&mut cmd);
        cmd.env("DEVBRIDGE_CLIENT_HOME", pc);
        cmd
    }

    /// Runs one CLI command to the end.
    fn run(&self, cli: Cli, pc: &Path, cwd: &Path, args: &[&str]) -> Out {
        self.spawn(cli, pc, cwd, args).wait(COMMAND_TIMEOUT)
    }

    /// Starts a CLI command (for the long-running ones).
    fn spawn(&self, cli: Cli, pc: &Path, cwd: &Path, args: &[&str]) -> Proc {
        Proc::spawn(
            self.command(cli, pc, cwd, args),
            format!("{cli:?} devbridge {}", args.join(" ")),
        )
    }

    /// The words of `devbridge pair` for this agent.
    fn pair_args(&self) -> Vec<String> {
        vec![
            "pair".into(),
            "127.0.0.1".into(),
            self.agent.token.clone(),
            "--port".into(),
            self.agent.port.to_string(),
        ]
    }

    /// Pairs `pc` with `cli`; panics if that fails.
    fn pair(&self, cli: Cli, pc: &Path, extra: &[&str]) -> Out {
        let mut args = self.pair_args();
        args.extend(extra.iter().map(|s| s.to_string()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.run(cli, pc, &self.outside(), &args);
        assert_eq!(out.code, 0, "{cli:?} pair failed:\n{}", out.all());
        out
    }

    /// Runs a command and adds it to a transcript.
    fn step(&self, t: &mut String, cli: Cli, pc: &Path, cwd: &Path, args: &[&str]) -> Out {
        let out = self.run(cli, pc, cwd, args);
        record(t, args, &out);
        out
    }

    /// Takes out what has to differ between two worlds or two runs.
    fn normalise(&self, text: &str) -> String {
        let mut s = strip_ansi(text);
        let mut ids: Vec<(String, &str)> = self
            .projects
            .lock()
            .unwrap()
            .iter()
            .map(|p| (project_id(p), "<ID>"))
            .collect();
        ids.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
        let tmp = self.tmp().to_string_lossy().into_owned();
        s = s.replace(&tmp, "<TMP>");
        s = s.replace(&tmp.replace('\\', "/"), "<TMP>");
        for (id, with) in ids {
            s = s.replace(&id, with);
        }
        s = s.replace(&self.agent.token, "<TOKEN>");
        s = replace_number(&s, self.agent.port, "<PORT>");
        s = mask_run_logs(&s);
        mask_timings(&s)
    }
}

/// The Node CLI's deprecation notice (on Windows, on stderr, for `--help` and
/// `doctor`) has no Rust counterpart: checks it's there and takes it out.
fn drop_deprecation(cli: Cli, out: &mut Out) {
    const NOTICE: &str = "! The Node CLI is deprecated and will be removed in 0.8 (M4).";
    if cli == Cli::Node && cfg!(windows) {
        let line = out
            .stderr
            .lines()
            .find(|l| strip_ansi(l).starts_with(NOTICE))
            .unwrap_or_else(|| panic!("no deprecation notice in:\n{}", out.stderr))
            .to_string();
        out.stderr = out.stderr.replacen(&format!("{line}\n"), "", 1);
    }
    assert!(!out.all().contains("deprecated"), "{cli:?}: {}", out.all());
}

/// `$ devbridge <args>`, the exit code, then stdout and stderr, prefixed.
fn record(t: &mut String, args: &[&str], out: &Out) {
    t.push_str(&format!(
        "$ devbridge {}\n[exit {}]\n",
        args.join(" "),
        out.code
    ));
    for l in out.stdout.lines() {
        t.push_str(&format!("out| {l}\n"));
    }
    for l in out.stderr.lines() {
        t.push_str(&format!("err| {l}\n"));
    }
}

/// Runs `script` twice in parallel: with the Node CLI in one fresh world and with
/// the Rust CLI in another, then asserts the normalised transcripts are equal.
/// Returns them (Node's, Rust's) for further checks.
fn twins<F>(name: &str, env: &[(&str, &str)], script: F) -> (String, String)
where
    F: Fn(&World, Cli) -> String + Sync,
{
    let (node, rust) = twin_transcripts(name, env, script);
    assert_transcripts_eq(name, &node, &rust);
    (node, rust)
}

/// [`twins`] without the comparison.
fn twin_transcripts<F>(name: &str, env: &[(&str, &str)], script: F) -> (String, String)
where
    F: Fn(&World, Cli) -> String + Sync,
{
    let Some(repo) = ready() else {
        return (String::new(), String::new());
    };
    let run = |cli: Cli| {
        let w = World::with_env(&repo, env);
        let t = script(&w, cli);
        w.normalise(&t)
    };
    let (node, rust) = thread::scope(|s| {
        let node = s.spawn(|| run(Cli::Node));
        let rust = s.spawn(|| run(Cli::Rust));
        let join = |h: thread::ScopedJoinHandle<'_, String>| {
            h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
        };
        (join(node), join(rust))
    });
    // DEVBRIDGE_E2E_DUMP=<folder> keeps the transcripts, to read them.
    if let Some(dir) = std::env::var_os("DEVBRIDGE_E2E_DUMP") {
        let dir = PathBuf::from(dir);
        fs::create_dir_all(&dir).unwrap();
        let file = name.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        fs::write(dir.join(format!("{file}.node.txt")), &node).unwrap();
        fs::write(dir.join(format!("{file}.rust.txt")), &rust).unwrap();
    }
    (node, rust)
}

fn assert_transcripts_eq(name: &str, node: &str, rust: &str) {
    if node == rust {
        return;
    }
    let (n, r): (Vec<&str>, Vec<&str>) = (node.lines().collect(), rust.lines().collect());
    let first = (0..n.len().max(r.len()))
        .find(|&i| n.get(i) != r.get(i))
        .unwrap_or(0);
    panic!(
        "{name}: the Node and Rust transcripts differ at line {}:\n  node: {:?}\n  rust: {:?}\n\n--- node\n{node}\n--- rust\n{rust}",
        first + 1,
        n.get(first),
        r.get(first)
    );
}

// ---------------------------------------------------------------------------
// Normalising
// ---------------------------------------------------------------------------

/// Drops `ESC [ ... m` colour codes.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Replaces `n` where it stands as a whole number.
fn replace_number(s: &str, n: u16, with: &str) -> String {
    let needle = n.to_string();
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while let Some(at) = s[i..].find(&needle) {
        let start = i + at;
        let end = start + needle.len();
        let before = start > 0 && b[start - 1].is_ascii_digit();
        let after = end < b.len() && b[end].is_ascii_digit();
        out.push_str(&s[i..start]);
        out.push_str(if before || after { &needle } else { with });
        i = end;
    }
    out.push_str(&s[i..]);
    out
}

/// `run-2026-10-20T12-00-00-000Z.log` (the agent's run logs) becomes `run-<TIME>.log`.
fn mask_run_logs(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find("run-") {
        out.push_str(&rest[..at + 4]);
        rest = &rest[at + 4..];
        let stamp: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | 'T' | 'Z'))
            .collect();
        if stamp.len() >= 20 && rest[stamp.len()..].starts_with(".log") {
            out.push_str("<TIME>");
            rest = &rest[stamp.len()..];
        }
    }
    out.push_str(rest);
    out
}

/// Numbers that are timings: `1.3s`, `12 ms`, `4.5 fps`, become `<T>`.
fn mask_timings(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    loop {
        let Some(at) = rest.find(|c: char| c.is_ascii_digit()) else {
            out.push_str(rest);
            return out;
        };
        let prev_ok = !rest[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '.' || c == '_');
        let len = rest[at..]
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len() - at);
        let num = &rest[at..at + len];
        let after = &rest[at + len..];
        let unit = ["s", " ms", " fps"].into_iter().find(|u| {
            after.starts_with(u)
                && !after[u.len()..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
        });
        out.push_str(&rest[..at]);
        match unit {
            Some(_) if prev_ok => out.push_str("<T>"),
            _ => out.push_str(num),
        }
        rest = after;
    }
}

/// On lines containing `needle`, every number (`12`, `7.5`) becomes `#`
/// (counts and amounts that vary from run to run).
fn mask_digits_on(s: &str, needle: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for l in s.lines() {
        if !l.contains(needle) {
            out.push(l.to_string());
            continue;
        }
        let mut m = String::new();
        let mut chars = l.chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_ascii_digit() {
                if !m.ends_with('#') {
                    m.push('#');
                }
            } else if c == '.' && m.ends_with('#') && chars.peek().is_some_and(char::is_ascii_digit)
            {
                // a decimal point inside a number
            } else {
                m.push(c);
            }
        }
        out.push(m);
    }
    let mut joined = out.join("\n");
    if s.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn write(root: &Path, rel: &str, data: impl AsRef<[u8]>) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            fs::copy(e.path(), dest).unwrap();
        }
    }
}

/// Every file under `root` as `/`-separated relative path -> bytes, skipping
/// top-level folders named in `skip`.
fn files(root: &Path, skip: &[&str]) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, rel: &str, skip: &[&str], out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if skip.contains(&r.as_str()) {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &r, skip, out);
            } else {
                out.insert(r, fs::read(e.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, "", skip, &mut out);
    out
}

/// Asserts the Mac's mirror holds exactly `expected`, byte for byte.
fn assert_mirror(mirror: &Path, expected: &BTreeMap<String, Vec<u8>>) {
    let got = files(mirror, &[]);
    let names = |m: &BTreeMap<String, Vec<u8>>| m.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&got), names(expected), "files in the Mac's mirror");
    for (rel, data) in expected {
        assert!(got[rel] == *data, "{rel} differs on the Mac");
    }
}

/// Bytes that don't compress (xorshift).
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x2545_f491_u32;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect()
}

/// A rel path over 100 characters and bytes, with non-ASCII and emoji in it,
/// so the tar needs GNU/PAX long-name headers.
const LONG_UNICODE: &str = "src/ünïcødé-ordner/日本語のフォルダ/😀-emoji-sub/a-file-name-that-keeps-going-past-one-hundred-bytes-ünïcødé-✓.txt";

/// Files a sync has to get right, added to a project. Returns the rel paths
/// that sync must skip.
fn add_tricky_files(root: &Path) -> Vec<&'static str> {
    write(root, LONG_UNICODE, "long and unicode\n");
    write(
        root,
        &format!("{}.js", "a".repeat(97)),
        "exactly 100 chars\n",
    );
    write(root, &format!("{}.js", "b".repeat(98)), "101 chars\n");
    write(root, "Café/naïve résumé.js", "export const café = 1;\n");
    write(root, "😀.txt", "emoji\n");
    write(root, "with space/and more.txt", "spaces\n");
    write(root, "empty.txt", "");
    write(root, "assets/big.bin", noise(3 * 1024 * 1024));
    write(root, "deep/a/b/c/d/e/f/g/leaf.json", "{}\n");
    // Skipped by sync.
    write(root, "node_modules/x/index.js", "skip");
    write(root, ".git/HEAD", "skip");
    write(root, "src/.DS_Store", "skip");
    vec!["node_modules", ".git", "src/.DS_Store"]
}

/// "Synced N files (U uploaded, D removed)" from a sync's output: (N, U, D).
fn synced(out: &Out) -> (u64, u64, u64) {
    let line = out
        .stdout
        .lines()
        .find(|l| l.contains("Synced "))
        .unwrap_or_else(|| panic!("no Synced line in:\n{}", out.all()));
    let nums: Vec<u64> = line
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(3)
        .map(|s| s.parse().unwrap())
        .collect();
    (nums[0], nums[1], nums[2])
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

// ---------------------------------------------------------------------------
// Config compatibility and manifest parity (one world, both CLIs)
// ---------------------------------------------------------------------------

#[test]
#[ignore = "M3: Rust pair swaps to an own token (plan 5); W7 rewrites this twin"]
fn config_pairs_with_either_cli_and_works_with_the_other() {
    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let elsewhere = w.outside();
    for (pairer, user) in [(Cli::Node, Cli::Rust), (Cli::Rust, Cli::Node)] {
        let pc = w.pc(&format!("paired-by-{pairer:?}"));
        w.pair(pairer, &pc, &["--force"]);
        // The keys, in the order Node writes them.
        let text = fs::read_to_string(pc.join("config.json")).unwrap();
        let at: Vec<usize> = ["\"host\"", "\"port\"", "\"token\"", "\"clientId\""]
            .iter()
            .map(|k| text.find(k).unwrap_or_else(|| panic!("{k} in {text}")))
            .collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{pairer:?}: {text}");
        let cfg = read_json(&pc.join("config.json"));
        assert_eq!(cfg.as_object().unwrap().len(), 4, "{text}");
        let id = cfg["clientId"].as_str().unwrap().to_string();

        let out = w.run(user, &pc, &elsewhere, &["devices"]);
        assert_eq!(
            out.code,
            0,
            "{user:?} devices with {pairer:?}'s config:\n{}",
            out.all()
        );
        assert!(out.stdout.contains("iPhone 17 Pro"), "{}", out.stdout);
        let out = w.run(user, &pc, &elsewhere, &["doctor"]);
        assert!(
            out.stdout
                .contains(&format!("Paired with 127.0.0.1:{}", w.agent.port)),
            "{}",
            out.all()
        );

        // Pairing again with the other CLI keeps the client id and writes the
        // file byte for byte the same.
        let before = fs::read_to_string(pc.join("config.json")).unwrap();
        let out = w.pair(user, &pc, &[]);
        assert!(
            !out.stdout.contains("The Mac was paired with"),
            "{}",
            out.stdout
        );
        let after = fs::read_to_string(pc.join("config.json")).unwrap();
        assert_eq!(
            after, before,
            "{user:?} rewrote {pairer:?}'s config differently"
        );
        assert_eq!(read_json(&pc.join("config.json"))["clientId"], id.as_str());

        // Pairing writes a fresh config with just these keys, in both CLIs.
        let mut cfg = read_json(&pc.join("config.json"));
        cfg["futureKey"] = serde_json::json!({ "x": [1, 2] });
        fs::write(
            pc.join("config.json"),
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();
        w.pair(user, &pc, &[]);
        let cfg = read_json(&pc.join("config.json"));
        assert_eq!(
            cfg["futureKey"],
            Value::Null,
            "{user:?} pair kept an unknown key"
        );
        assert_eq!(cfg["clientId"], id.as_str());
    }

    // A config without a clientId (from before pairing records) gets one from
    // either CLI, keeping keys it doesn't know; the other CLI then uses it.
    for (cli, other) in [(Cli::Node, Cli::Rust), (Cli::Rust, Cli::Node)] {
        let pc = w.pc(&format!("no-id-{cli:?}"));
        fs::create_dir_all(&pc).unwrap();
        let cfg = serde_json::json!({
            "host": "127.0.0.1", "port": w.agent.port, "token": w.agent.token, "futureKey": [1, 2]
        });
        fs::write(
            pc.join("config.json"),
            serde_json::to_string_pretty(&cfg).unwrap(),
        )
        .unwrap();
        let out = w.run(cli, &pc, &elsewhere, &["devices"]);
        let cfg = read_json(&pc.join("config.json"));
        let id = cfg["clientId"].as_str().unwrap_or_default().to_string();
        assert!(
            id.len() >= 16
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{cli:?}: {id:?}\n{}",
            out.all()
        );
        assert_eq!(cfg["futureKey"][1], 2, "{cli:?} dropped an unknown key");
        // The Mac is paired with another PC, so both are told so (with this id).
        assert!(
            out.stderr.contains("This Mac is paired with "),
            "{cli:?}:\n{}",
            out.all()
        );
        let out = w.run(other, &pc, &elsewhere, &["devices"]);
        assert!(
            out.stderr.contains("This Mac is paired with "),
            "{other:?}:\n{}",
            out.all()
        );
        assert_eq!(read_json(&pc.join("config.json"))["clientId"], id.as_str());
    }
}

#[test]
fn node_and_rust_syncs_share_the_cache_and_the_mirror() {
    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let pc = w.pc("pc");
    w.pair(Cli::Node, &pc, &[]);

    // Rust first: what its tar sends must land byte for byte (node-tar extracts it).
    let a = w.project("expo-cng", "rust-first");
    let skip = add_tricky_files(&a);
    let id = project_id(&a);
    let expected = files(&a, &skip);
    let out = w.run(Cli::Rust, &pc, &a, &["sync"]);
    assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
    let n = expected.len() as u64;
    assert_eq!(synced(&out), (n, n, 0), "{}", out.stdout);
    assert_mirror(&w.agent.mirror(&id), &expected);
    let out = w.run(Cli::Node, &pc, &a, &["sync"]);
    assert_eq!(synced(&out), (n, 0, 0), "Node after Rust:\n{}", out.all());
    let out = w.run(Cli::Rust, &pc, &a, &["sync"]);
    assert_eq!(synced(&out), (n, 0, 0), "Rust again:\n{}", out.all());

    // Node first, then Rust uploads nothing; changes made after go both ways.
    let b = w.project("expo-cng", "node-first");
    let skip = add_tricky_files(&b);
    let id = project_id(&b);
    let out = w.run(Cli::Node, &pc, &b, &["sync"]);
    let n = files(&b, &skip).len() as u64;
    assert_eq!(synced(&out), (n, n, 0), "{}", out.all());
    let out = w.run(Cli::Rust, &pc, &b, &["sync"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(synced(&out), (n, 0, 0), "Rust after Node:\n{}", out.all());

    write(
        &b,
        "App.js",
        "export default function App() { return null; }\n",
    );
    write(&b, LONG_UNICODE, "changed\n");
    write(&b, "new/ñew file.txt", "new\n");
    fs::remove_file(b.join("empty.txt")).unwrap();
    let out = w.run(Cli::Rust, &pc, &b, &["sync"]);
    assert_eq!(synced(&out), (n, 3, 1), "{}", out.all());
    assert!(
        out.stdout.contains("  Uploading 3 changed files"),
        "{}",
        out.stdout
    );
    assert_mirror(&w.agent.mirror(&id), &files(&b, &skip));
    let out = w.run(Cli::Node, &pc, &b, &["sync"]);
    assert_eq!(
        synced(&out),
        (n, 0, 0),
        "Node after Rust's change:\n{}",
        out.all()
    );

    write(&b, "App.js", "export default 2;\n");
    let out = w.run(Cli::Node, &pc, &b, &["sync"]);
    assert_eq!(synced(&out), (n, 1, 0), "{}", out.all());
    let out = w.run(Cli::Rust, &pc, &b, &["sync"]);
    assert_eq!(
        synced(&out),
        (n, 0, 0),
        "Rust after Node's change:\n{}",
        out.all()
    );
    assert_mirror(&w.agent.mirror(&id), &files(&b, &skip));

    // One project folder on the Mac per project: no re-sync under a new id.
    let mut on_mac: Vec<String> = fs::read_dir(w.tmp().join("agent/projects"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    on_mac.sort();
    let mut want = vec![project_id(&a), id];
    want.sort();
    assert_eq!(on_mac, want);
}

// ---------------------------------------------------------------------------
// Transcripts: the same commands, Node vs Rust
// ---------------------------------------------------------------------------

#[test]
fn transcript_basics() {
    twins("basics", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        let here = w.outside();
        let project = w.empty_project("app");
        for args in [
            &["--version"][..],
            &["-v"],
            &["--help"],
            &[],
            &["frobnicate"],
            &["agent", "serve"],
            &["install-agent"],
            &["uninstall-agent"],
            &["token"],
            &["pair"],
            &["pair", "127.0.0.1"],
            &["pair", "h", "t", "--bogus"],
            &["devices"],
            &["sync"],
            &["sim"],
            &["sim", "dark"],
            &["logs"],
            &["stream-test"],
            &["run", "ios"],
            &["run", "--bogus"],
            &["run", "tvos"],
            // Unpaired, so no window is started.
            &["view"],
            &["view", "--browser"],
            &["view", "--no-open"],
            &["view", "--bogus"],
        ] {
            let mut out = w.run(cli, &pc, &here, args);
            if args == ["--help"] {
                drop_deprecation(cli, &mut out);
            }
            record(&mut t, args, &out);
        }
        // Inside a project but not paired.
        for args in [&["sync"][..], &["run", "ios"], &["run", "tvos"], &["logs"]] {
            w.step(&mut t, cli, &pc, &project, args);
        }
        t
    });
}

#[test]
#[ignore = "M3: Rust pair swaps to an own token (plan 5); W7 rewrites this twin"]
fn transcript_pair() {
    twins("pair", &[], |w, cli| {
        let mut t = String::new();
        let here = w.outside();
        let pc = w.pc("pc");
        let port = w.agent.port.to_string();
        let closed = closed_port().to_string();
        w.step(
            &mut t,
            cli,
            &pc,
            &here,
            &["pair", "127.0.0.1", "not-the-token", "--port", &port],
        );
        assert!(
            !pc.join("config.json").exists(),
            "a failed pair saved a config"
        );
        let out = w.step(
            &mut t,
            cli,
            &pc,
            &here,
            &["pair", "127.0.0.1", "x", "--port", &closed],
        );
        assert!(
            out.stderr.contains("(ECONNREFUSED). Is it running?"),
            "{}",
            out.all()
        );
        t = t.replace(&closed, "<CLOSED>");
        let mut args = w.pair_args();
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        w.step(&mut t, cli, &pc, &here, &a);
        w.step(&mut t, cli, &pc, &here, &a);
        // Another PC takes over: it's told who had the Mac.
        let other = w.pc("other");
        args.push("--force".into());
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = w.step(&mut t, cli, &other, &here, &a);
        assert!(
            out.stdout.contains("The Mac was paired with "),
            "{}",
            out.stdout
        );
        // The first PC is now refused.
        w.step(&mut t, cli, &pc, &here, &["devices"]);
        w.step(&mut t, cli, &other, &here, &["devices"]);
        t
    });
}

#[test]
fn transcript_devices_and_sim() {
    twins("devices and sim", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let here = w.outside();
        let project = w.project("expo-cng", "sim-app");
        w.step(&mut t, cli, &pc, &here, &["devices"]);
        w.step(&mut t, cli, &pc, &here, &["devices", "--all"]);
        for (cwd, args) in [
            (&here, &["sim", "boot"][..]),
            (&project, &["sim", "boot", "-d", "iPad"]),
            (&project, &["sim", "dark"]),
            (&project, &["sim", "light", "--device", "iPhone 16"]),
            (&project, &["sim", "show"]),
            (&project, &["sim", "url", "exp://127.0.0.1:8081"]),
            (&project, &["sim", "url"]),
            (&project, &["sim", "location", "51.5,-0.12"]),
            (&project, &["sim", "location", "clear"]),
            (&project, &["sim", "location", "nowhere"]),
            (&project, &["sim", "push"]),
            (
                &project,
                &["sim", "erase", "-d", "AAAAAAAA-0000-4000-8000-000000000003"],
            ),
            (&project, &["sim", "shutdown"]),
            (&project, &["sim", "frobnicate"]),
            (&project, &["sim", "boot", "-d", "Pixel 9"]),
            (&project, &["sim", "boot", "--bogus"]),
        ] {
            w.step(&mut t, cli, &pc, cwd, args);
        }
        // An empty simulator list.
        w.agent.set_fake_state(serde_json::json!({ "devices": {} }));
        w.step(&mut t, cli, &pc, &here, &["devices"]);
        t
    });
}

#[test]
fn transcript_sync() {
    twins("sync", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let root = w.project("expo-cng", "sync-app");
        add_tricky_files(&root);
        w.step(&mut t, cli, &pc, &root, &["sync"]);
        w.step(&mut t, cli, &pc, &root, &["sync"]);
        write(&root, "App.js", "export default 3;\n");
        fs::remove_file(root.join("😀.txt")).unwrap();
        let sub = root.join("deep/a");
        w.step(&mut t, cli, &pc, &sub, &["sync", "--ignored-arg"]);
        // A .devbridgeignore drops files from the Mac's copy.
        write(&root, ".devbridgeignore", "assets/\n*.json\n");
        w.step(&mut t, cli, &pc, &root, &["sync"]);
        // A synced ios/ (not prebuild mode).
        let native = w.project("expo-synced-ios", "native-app");
        w.step(&mut t, cli, &pc, &native, &["sync"]);
        t
    });
}

#[test]
fn transcript_run_ios_and_logs() {
    let metro = dead_metro().to_string();
    let (node, _) = twins("run ios", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let root = w.project("expo-cng", "run-app");
        let m = &["--metro-port", metro.as_str()][..];
        let args = |extra: &[&'static str]| -> Vec<&str> {
            let mut a = vec!["run"];
            a.extend_from_slice(extra);
            a.extend_from_slice(m);
            a
        };
        let out = w.step(&mut t, cli, &pc, &root, &args(&["ios"]));
        assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
        // The second run reuses the build.
        w.step(&mut t, cli, &pc, &root, &args(&[]));
        w.step(
            &mut t,
            cli,
            &pc,
            &root,
            &args(&["ios", "--rebuild", "-d", "iPad", "--skip-sync"]),
        );
        w.step(
            &mut t,
            cli,
            &pc,
            &root,
            &args(&["ios", "--verbose", "--rebuild"]),
        );
        w.step(&mut t, cli, &pc, &root, &args(&["ios", "-d", "Pixel 9"]));
        // The Mac reaches Metro at the address given.
        let mut a = args(&["ios", "--skip-sync"]);
        a.extend(["--metro-host", "localhost"]);
        w.step(&mut t, cli, &pc, &root, &a);
        // A project the Mac has never seen, without syncing it.
        let fresh = w.project("expo-synced-ios", "never-synced");
        w.step(&mut t, cli, &pc, &fresh, &args(&["ios", "--skip-sync"]));
        // After a run, push knows the app's bundle id.
        w.step(&mut t, cli, &pc, &root, &["sim", "push"]);
        write(&root, "push.json", r#"{"aps":{"alert":"hi"}}"#);
        w.step(
            &mut t,
            cli,
            &pc,
            &root,
            &["sim", "push", "push.json", "--bundle", "com.example.x"],
        );

        // logs follows the app that ran last.
        let logs = w.spawn(cli, &pc, &root, &["logs"]);
        assert!(
            logs.wait_for("fake log line 3", Duration::from_secs(30)),
            "{cli:?} logs:\n{}{}",
            logs.stdout(),
            logs.stderr()
        );
        let out = logs.stop();
        assert!(out.stdout.contains("DevbridgeCng[4242:"), "{}", out.stdout);
        t.push_str("$ devbridge logs (until killed)\n");
        for l in out.stdout.lines() {
            t.push_str(&format!("out| {l}\n"));
        }
        t
    });
    if !node.is_empty() {
        assert!(
            node.contains("✓ Running on the simulator (<T>s)."),
            "{node}"
        );
    }
}

#[test]
fn transcript_run_ios_failing_build() {
    let metro = dead_metro().to_string();
    twins(
        "run ios, xcodebuild fails",
        &[("DEVBRIDGE_FAKE_FAIL", "xcodebuild")],
        |w, cli| {
            let mut t = String::new();
            let pc = w.pc("pc");
            w.pair(cli, &pc, &[]);
            let root = w.project("expo-cng", "broken-app");
            let out = w.step(
                &mut t,
                cli,
                &pc,
                &root,
                &["run", "ios", "--metro-port", &metro],
            );
            assert_eq!(out.code, 1, "{}", out.all());
            assert!(
                out.stdout.contains("fake xcodebuild was told to fail"),
                "{}",
                out.stdout
            );
            assert!(
                out.stdout.contains("  Full log on the Mac: "),
                "{}",
                out.stdout
            );
            w.step(
                &mut t,
                cli,
                &pc,
                &root,
                &["run", "ios", "--verbose", "--metro-port", &metro],
            );
            t
        },
    );
}

#[test]
fn transcript_doctor() {
    let dead = dead_metro().to_string();
    let live = live_metro().to_string();
    twins("doctor", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        let here = w.outside();
        let mut doctor = |cwd: &Path, args: &[&str]| {
            let mut out = w.run(cli, &pc, cwd, args);
            drop_deprecation(cli, &mut out);
            // Free memory changes from one moment to the next.
            out.stdout = mask_digits_on(&out.stdout, "GB free right now");
            // Each client gets the protocol it negotiated: the Node client
            // sends no x-devbridge-protocol header (protocol 1), Rust sends 2.
            let theirs = if cli == Cli::Node { 1 } else { 2 };
            out.stdout = out.stdout.replace(
                &format!("Protocol {theirs} on the Mac and on this PC"),
                "Protocol <P> on the Mac and on this PC",
            );
            record(&mut t, args, &out);
        };
        doctor(&here, &["doctor"]);
        w.pair(cli, &pc, &[]);
        doctor(&here, &["doctor", "--metro-port", &dead]);
        let cng = w.project("expo-cng", "doctor-cng");
        doctor(&cng, &["doctor", "--metro-port", &live]);
        let native = w.project("expo-synced-ios", "doctor-native");
        doctor(&native, &["doctor", "--metro-port", &dead]);
        // A Mac without CocoaPods and with little disk space.
        w.agent.set_fake_state(serde_json::json!({
            "podInstalled": false, "diskFreeKB": 10 * 1024 * 1024
        }));
        doctor(&here, &["doctor", "--metro-port", &dead]);
        t
    });
}

#[test]
fn transcript_screenshot_and_stream_test() {
    let (node, rust) = twins("sim screenshot and stream-test", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let project = w.project("expo-cng", "shot-app");
        let out = w.step(
            &mut t,
            cli,
            &pc,
            &project,
            &["sim", "screenshot", "shot.png"],
        );
        assert_eq!(out.code, 0, "{}", out.all());
        let png = fs::read(project.join("shot.png")).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "not a PNG");
        let sub = project.join("sub");
        fs::create_dir_all(&sub).unwrap();
        w.step(
            &mut t,
            cli,
            &pc,
            &sub,
            &["sim", "screenshot", "../up.png", "-d", "iPad"],
        );
        assert_eq!(fs::read(project.join("up.png")).unwrap(), png);
        w.step(
            &mut t,
            cli,
            &pc,
            &project,
            &["sim", "screenshot", "-d", "Pixel 9"],
        );
        w.step(
            &mut t,
            cli,
            &pc,
            &project,
            &["sim", "screenshot", "no/such/dir/x.png"],
        );

        // No file name: screenshot-<UTC time>.png in the current folder.
        let here = w.outside();
        let out = w.run(cli, &pc, &here, &["sim", "screenshot"]);
        assert_eq!(out.code, 0, "{}", out.all());
        let shots: Vec<String> = fs::read_dir(&here)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(shots.len(), 1, "{shots:?}");
        let name = &shots[0];
        let stamp = name
            .strip_prefix("screenshot-")
            .and_then(|s| s.strip_suffix("Z.png"))
            .unwrap_or_else(|| panic!("{cli:?} named it {name}"));
        let shape: String = stamp
            .chars()
            .map(|c| if c.is_ascii_digit() { 'd' } else { c })
            .collect();
        assert_eq!(shape, "dddd-dd-ddTdd-dd-dd-ddd", "{name}");
        assert_eq!(fs::read(here.join(name)).unwrap(), png);
        let mut shown = out.clone();
        shown.stdout = out.stdout.replace(stamp, "<STAMP>");
        record(&mut t, &["sim", "screenshot"], &shown);

        let out = w.run(cli, &pc, &project, &["stream-test", "--seconds", "2"]);
        assert_eq!(
            out.code,
            0,
            "{cli:?} stream-test:\n{}\n{}",
            out.all(),
            w.agent.log()
        );
        // The fake's JPEG frames say 1206x2622.
        assert!(out.stdout.contains(", 1206x2622\n"), "{}", out.stdout);
        let mut out2 = out.clone();
        out2.stdout = mask_digits_on(&out.stdout, "Received ");
        out2.stdout = mask_digits_on(&out2.stdout, "frames produced:");
        record(&mut t, &["stream-test", "--seconds", "2"], &out2);
        w.step(
            &mut t,
            cli,
            &pc,
            &project,
            &["stream-test", "-d", "Pixel 9"],
        );
        t
    });
    for t in [node, rust] {
        if !t.is_empty() {
            assert!(
                t.contains("✓ Received # frames (# fps), first after # ms, #x#"),
                "{t}"
            );
        }
    }
}

#[test]
fn transcript_logs() {
    let (node, _) = twins("logs", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let project = w.project("expo-cng", "logs-app");
        // No run yet, so no device to follow.
        w.step(&mut t, cli, &pc, &project, &["logs"]);
        w.step(&mut t, cli, &pc, &project, &["logs", "-d", "Pixel 9"]);
        w.step(&mut t, cli, &pc, &project, &["logs", "extra"]);
        for args in [
            &["logs", "-d", "iPhone 17 Pro"][..],
            &["logs", "--all", "--device", "iPad"],
        ] {
            let logs = w.spawn(cli, &pc, &project, args);
            assert!(
                logs.wait_for("fake log line 3", Duration::from_secs(30)),
                "{cli:?} logs:\n{}{}",
                logs.stdout(),
                logs.stderr()
            );
            // It keeps going while the Mac does.
            thread::sleep(Duration::from_millis(500));
            let mut logs = logs;
            assert!(logs.running(), "{cli:?} logs stopped:\n{}", logs.stdout());
            let mut out = logs.stop();
            out.code = 0; // killed
            out.stderr.clear();
            record(&mut t, args, &out);
        }

        // When the Mac's log stream ends, devbridge.exe exits 0; the Node CLI
        // keeps waiting (a known difference).
        w.agent
            .set_fake_state(serde_json::json!({ "logStreamExits": true }));
        let mut logs = w.spawn(cli, &pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        assert!(logs.wait_for("fake log line 3", Duration::from_secs(30)));
        match cli {
            Cli::Rust => {
                let out = logs.wait(Duration::from_secs(15));
                assert_eq!(out.code, 0, "{}", out.all());
            }
            Cli::Node => {
                thread::sleep(Duration::from_secs(1));
                assert!(
                    logs.running(),
                    "the Node CLI used to hang here; did it change?"
                );
            }
        }
        t
    });
    if !node.is_empty() {
        assert!(node.contains("FakeApp[4242:"), "{node}");
    }
}

// ---------------------------------------------------------------------------
// Loss and refusal
// ---------------------------------------------------------------------------

#[test]
fn transcript_lost_connection() {
    twins("lost connection", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let project = w.project("expo-cng", "lost-app");
        let logs = w.spawn(cli, &pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        assert!(
            logs.wait_for("fake log line 3", Duration::from_secs(30)),
            "{}{}",
            logs.stdout(),
            logs.stderr()
        );
        let killed = Instant::now();
        w.agent.kill();
        let out = logs.wait(Duration::from_secs(20));
        let took = killed.elapsed();
        assert!(
            out.stdout.contains("✗ Lost the connection to the Mac."),
            "{cli:?}:\n{}",
            out.all()
        );
        assert!(
            took < Duration::from_secs(5),
            "{cli:?} noticed after {took:?}"
        );
        record(&mut t, &["logs", "-d", "iPhone 17 Pro"], &out);
        // And with the agent gone:
        let here = w.outside();
        w.step(&mut t, cli, &pc, &here, &["devices"]);
        w.step(&mut t, cli, &pc, &project, &["stream-test"]);
        w.step(&mut t, cli, &pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        w.step(&mut t, cli, &pc, &project, &["sync"]);
        let m = dead_metro().to_string();
        let args = ["run", "ios", "--metro-port", m.as_str()];
        let out = w.run(cli, &pc, &project, &args);
        record(&mut t, &args, &out);
        let mut out = w.run(cli, &pc, &project, &["doctor"]);
        drop_deprecation(cli, &mut out);
        record(&mut t, &["doctor"], &out);
        t
    });
}

#[test]
fn transcript_lost_during_a_build() {
    let metro = dead_metro().to_string();
    let (node, rust) = twin_transcripts("lost during a build", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let root = w.project("expo-cng", "slow-app");
        w.agent
            .set_fake_state(serde_json::json!({ "delay": { "xcodebuild": 120_000 } }));
        let args = ["run", "ios", "--metro-port", metro.as_str()];
        let run = w.spawn(cli, &pc, &root, &args);
        assert!(
            run.wait_for("Compiling with xcodebuild", Duration::from_secs(60)),
            "{}{}",
            run.stdout(),
            run.stderr()
        );
        thread::sleep(Duration::from_millis(300));
        let killed = Instant::now();
        w.agent.kill();
        let out = run.wait(Duration::from_secs(20));
        let took = killed.elapsed();
        assert!(
            took < Duration::from_secs(5),
            "{cli:?} noticed after {took:?}"
        );
        assert_eq!(out.code, 1, "{cli:?}:\n{}", out.all());
        record(&mut t, &args, &out);
        t
    });
    if rust.is_empty() {
        return; // skipped
    }
    let lost = "out| \nout| ✗ Lost the connection to the Mac.\nout|   If a build was running, it keeps going on the Mac; run \"devbridge run ios\" again to pick it up.\n";
    assert!(rust.ends_with(lost), "{rust}");
    assert_transcripts_eq("lost during a build", &node, &rust);
}

#[test]
#[ignore = "M3: Rust pair swaps to an own token (plan 5); W7 rewrites this twin"]
fn transcript_paired_elsewhere() {
    twins("paired elsewhere", &[], |w, cli| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(cli, &pc, &[]);
        let project = w.project("expo-cng", "refused-app");
        let logs = w.spawn(cli, &pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        assert!(
            logs.wait_for("fake log line 3", Duration::from_secs(30)),
            "{}{}",
            logs.stdout(),
            logs.stderr()
        );
        // Another PC (whichever CLI) takes the Mac over.
        let other = w.pc("other");
        let out = w.pair(Cli::Rust, &other, &["--force"]);
        assert!(
            out.stdout.contains("The Mac was paired with "),
            "{}",
            out.stdout
        );
        let out = logs.wait(Duration::from_secs(10));
        assert!(
            out.stdout.contains("✗ This Mac was paired with "),
            "{cli:?}:\n{}",
            out.all()
        );
        record(&mut t, &["logs", "-d", "iPhone 17 Pro"], &out);
        // Refused before connecting, too.
        let here = w.outside();
        w.step(&mut t, cli, &pc, &here, &["devices"]);
        w.step(&mut t, cli, &pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        w.step(&mut t, cli, &pc, &project, &["sync"]);
        let m = dead_metro().to_string();
        w.step(
            &mut t,
            cli,
            &pc,
            &project,
            &["run", "ios", "--metro-port", &m],
        );
        t
    });
}

// ---------------------------------------------------------------------------
// The normalisers themselves
// ---------------------------------------------------------------------------

#[test]
fn normalisers() {
    assert_eq!(strip_ansi("\x1b[31m✗ x\x1b[0m"), "✗ x");
    assert_eq!(
        mask_timings("in 1.3s. (12.0s) in 45 ms, 4.5 fps, 10 files, v1.2s, 3sx"),
        "in <T>s. (<T>s) in <T> ms, <T> fps, 10 files, v1.2s, 3sx"
    );
    assert_eq!(
        replace_number("a:7878 17878 7878", 7878, "<P>"),
        "a:<P> 17878 <P>"
    );
    assert_eq!(
        mask_run_logs("log: /x/run-2026-10-20T12-00-00-000Z.log, run-ios"),
        "log: /x/run-<TIME>.log, run-ios"
    );
    assert_eq!(
        mask_digits_on("a 1\nb 2 (12.5). 3x4\n", "b"),
        "a 1\nb # (#). #x#\n"
    );
}
