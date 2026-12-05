//! End to end: `iosway` (this crate's binary) against a real 0.8 host
//! (`node bin/iosway-host.js serve --port 0`) that runs the fake Mac tools
//! in `test/fakes/`. Every PC pairs with a code: [`World::pair`] opens a
//! pairing window through the host's admin API and runs `iosway pair
//! 127.0.0.1 --port <p> --code <code>`.
//!
//! - **Transcripts** (`transcript_*`): a script of commands in a fresh world,
//!   recorded (`$ iosway …`, `[exit N]`, `out| ` / `err| ` lines) and
//!   normalised (temp paths, the host's port, project ids, timings), then
//!   checked for key lines and exit codes ([`assert_has`]). Host wording that
//!   may change is matched by stable prefixes only.
//! - **doctor:** "This PC" and its checks, then the Mac's own block ("The Mac
//!   (Test Mac)", from `GET /doctor`) when the Mac answers.
//! - **Sync:** what the Rust tar sends (long, Unicode, empty and big files)
//!   lands on the Mac byte for byte.
//! - **Loss and refusal**, `sim screenshot`, `logs`, `stream-test`, and `view`
//!   starting its window off Windows.
//! - **M3** (`m3_*`, docs/plans/m3-connect.md section 7): pairing with a code
//!   through discovery, wrong codes, the tunnel, `reverse`, unpairing on the
//!   Mac and two PCs.
//!
//! iosway always runs with `IOSWAY_MDNS_TARGET=off`,
//! `IOSWAY_WAKE_TARGET=off` (e2e never browses or wakes the real network)
//! and `IOSWAY_NETWORK=direct`; a test can override them
//! (`World::run_env`). Each host gets `IOSWAY_TUNNEL_PORT_OFFSET`, so a
//! tunnel port P listens on another free port on this machine (the "Mac")
//! rather than P itself. Dropping a [`World`] stops every tunnel helper its PCs
//! started.
//!
//! `IOSWAY_E2E_DUMP=<folder>` writes every transcript there, to read them.
//!
//! Not covered here: `iosway view`'s 1/2 prompt (it needs a terminal;
//! `cmd/view.rs` has unit tests) and `run android` (it starts Expo on this PC).
//!
//! Needs `node` and the repo's `node_modules` (`npm ci`). Without them the tests
//! skip with a message, unless `IOSWAY_E2E=1`, when they fail.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use iosway_core::macs::format_host_id;
use iosway_core::sync::project_id;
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
/// saying why (or a panic under `IOSWAY_E2E=1`).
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
        Some(why) if std::env::var("IOSWAY_E2E").as_deref() == Ok("1") => {
            panic!("e2e tests need node and node_modules: {why}")
        }
        Some(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// Clears the developer's own IOSWAY_* settings, turns colours off and keeps
/// the Unicode marks the transcripts expect (piped stdout on Windows would get
/// ASCII ones).
fn clean_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        if let Some(k) = k.to_str() {
            if k.starts_with("IOSWAY_") && k != "IOSWAY_E2E" {
                cmd.env_remove(k);
            }
        }
    }
    cmd.env("NO_COLOR", "1");
    cmd.env("IOSWAY_UNICODE_MARKS", "1");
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

/// A plain GET (HTTP/1.0, so never chunked); the whole response, or None when
/// nothing answers.
fn http_get(port: u16, path: &str) -> Option<String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n").ok()?;
    let mut res = String::new();
    s.read_to_string(&mut res).ok()?;
    Some(res)
}

/// A plain GET; the status code, or None when nothing answers.
fn http_status(port: u16, path: &str) -> Option<u16> {
    http_get(port, path)?.get(9..12)?.parse().ok()
}

/// A POST (HTTP/1.0, so never chunked) with a JSON body and one more header
/// (`name: value`); the status and the JSON that came back (null when it
/// isn't JSON).
fn post_json(port: u16, path: &str, header: &str, body: &Value) -> (u16, Value) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let body = body.to_string();
    write!(
        s,
        "POST {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n{header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut res = String::new();
    s.read_to_string(&mut res).unwrap();
    let status = res[9..12].parse().unwrap();
    let json = res.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (status, serde_json::from_str(json).unwrap_or(Value::Null))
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

/// `node bin/iosway-host.js serve --port 0` with the fake Mac tools and its
/// own temp folder, holding the agent's home, the fake tools' state and log, and
/// (for the tests) client homes and project copies. Drop kills the process tree
/// and removes the folder.
struct TestAgent {
    proc: Mutex<Option<Proc>>,
    /// Holds the agent and everything it starts, so a kill takes them all at
    /// once: one by one, the agent could see a tool die (a failed build) before
    /// it dies itself.
    job: Job,
    repo: PathBuf,
    tmp: PathBuf,
    port: u16,
    /// `IOSWAY_TUNNEL_PORT_OFFSET`: a tunnel port P listens on P + offset on
    /// the "Mac" (this machine), so it doesn't collide with P itself.
    offset: i32,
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

/// `node bin/iosway-host.js <args>` with the agent's home and fake tools in
/// `tmp`: the agent itself, and its CLI (`pair --json`, `unpair`, …).
fn agent_command(repo: &Path, tmp: &Path, args: &[&str]) -> Command {
    let home = tmp.join("home");
    let mut cmd = Command::new("node");
    cmd.arg(repo.join("bin/iosway-host.js"))
        .args(args)
        .current_dir(tmp);
    clean_env(&mut cmd);
    cmd.env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("IOSWAY_HOME", tmp.join("agent"))
        .env("IOSWAY_LOG_FILE", tmp.join("agent.log"))
        .env("IOSWAY_FAKE_TOOLS", repo.join("test/fakes"))
        .env("IOSWAY_FAKE_STATE", tmp.join("fake-state.json"))
        .env("IOSWAY_FAKE_LOG", tmp.join("fake-calls.jsonl"))
        .env_remove("XPC_SERVICE_NAME");
    cmd
}

impl TestAgent {
    /// Starts an agent. `env` adds to (or overrides) its environment; without
    /// `IOSWAY_TUNNEL_PORT_OFFSET` there, it gets an offset that puts a reverse
    /// 8081 on a free port, and without `IOSWAY_TUNNEL_METRO_BASE` a Metro
    /// range starting on a free port (not the real 18081). The Mac is called `name` (the fake scutil's
    /// `computerName`; "Test Mac" by default).
    fn start_named(repo: &Path, env: &[(&str, &str)], name: &str) -> TestAgent {
        let tmp = tempfile::Builder::new()
            .prefix("iosway-e2e-")
            .tempdir()
            .unwrap()
            .keep();
        let home = tmp.join("home");
        fs::create_dir_all(&home).unwrap();
        // Each test Mac has its own hardware UUID (fake ioreg), so its own host ID.
        let uuid = tmp.file_name().unwrap().to_string_lossy().into_owned();
        let state = serde_json::json!({ "computerName": name, "platformUUID": uuid });
        fs::write(tmp.join("fake-state.json"), state.to_string()).unwrap();
        let mut cmd = agent_command(repo, &tmp, &["serve", "--port", "0"]);
        let offset = match env.iter().find(|(k, _)| *k == "IOSWAY_TUNNEL_PORT_OFFSET") {
            Some((_, v)) => v.parse().unwrap(),
            None => i32::from(closed_port()) - 8081,
        };
        cmd.env("IOSWAY_TUNNEL_PORT_OFFSET", offset.to_string());
        cmd.env("IOSWAY_TUNNEL_METRO_BASE", closed_port().to_string());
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
            repo: repo.to_path_buf(),
            tmp,
            port: 0,
            offset,
        };
        let at = out.find("listening on port ").unwrap() + "listening on port ".len();
        agent.port = out[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        // Until the fake scutil answers, the agent calls itself by this
        // machine's host name; wait for `name`.
        let said = format!("\"macName\":\"{name}\"");
        while !http_get(agent.port, "/health").is_some_and(|r| r.contains(&said)) {
            assert!(Instant::now() < end, "/health never said {name}");
            thread::sleep(Duration::from_millis(50));
        }
        agent
    }

    /// The host ID (`agentId` in /health).
    fn agent_id(&self) -> String {
        let res = http_get(self.port, "/health").unwrap();
        let (_, body) = res.split_once("\r\n\r\n").unwrap();
        let health: Value = serde_json::from_str(body).unwrap();
        health["agentId"].as_str().unwrap().to_string()
    }

    /// Runs the agent's CLI (`iosway-host <args>`) against this agent.
    fn cli(&self, args: &[&str]) -> Out {
        let mut cmd = agent_command(&self.repo, &self.tmp, args);
        cmd.env("IOSWAY_PORT", self.port.to_string());
        Proc::spawn(cmd, format!("iosway-host {}", args.join(" "))).wait(COMMAND_TIMEOUT)
    }

    /// Opens a pairing window through the admin API (`POST /admin/pairing`
    /// with agent.json's admin token, as `iosway-host pair` does) and gives
    /// its code.
    fn pairing_code(&self) -> String {
        let cfg = read_json(&self.tmp.join("agent").join("agent.json"));
        let admin = format!(
            "authorization: Bearer {}",
            cfg["adminToken"].as_str().unwrap()
        );
        let (status, v) = post_json(self.port, "/admin/pairing", &admin, &serde_json::json!({}));
        assert_eq!(status, 200, "POST /admin/pairing: {v}");
        v["code"]
            .as_str()
            .unwrap_or_else(|| panic!("no code in {v}"))
            .to_string()
    }

    /// The port a tunnel port `port` listens on, on the "Mac".
    fn mac_port(&self, port: u16) -> u16 {
        u16::try_from(i32::from(port) + self.offset).unwrap()
    }

    /// The agent's clients.json.
    fn clients(&self) -> Value {
        read_json(&self.tmp.join("agent").join("clients.json"))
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
        World::named(repo, env, "Test Mac")
    }

    /// A world whose Mac is called `name`.
    fn named(repo: &Path, env: &[(&str, &str)], name: &str) -> World {
        World {
            repo: repo.to_path_buf(),
            agent: TestAgent::start_named(repo, env, name),
            projects: Mutex::new(Vec::new()),
        }
    }

    fn tmp(&self) -> &Path {
        &self.agent.tmp
    }

    /// A client home (`IOSWAY_CLIENT_HOME`) for one PC.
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

    /// A iosway command for the PC whose config folder is `pc`, with
    /// `IOSWAY_MDNS_TARGET=off` (e2e never browses the real network),
    /// `IOSWAY_WAKE_TARGET=off` (nor sends Wake-on-LAN to it) and
    /// `IOSWAY_NETWORK=direct` (no tunnel unless a test asks); `env` adds
    /// to or overrides those.
    fn command(&self, pc: &Path, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_iosway"));
        cmd.args(args).current_dir(cwd);
        clean_env(&mut cmd);
        cmd.env("IOSWAY_CLIENT_HOME", pc)
            .env("IOSWAY_MDNS_TARGET", "off")
            .env("IOSWAY_WAKE_TARGET", "off")
            .env("IOSWAY_NETWORK", "direct");
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd
    }

    /// Runs one command to the end.
    fn run(&self, pc: &Path, cwd: &Path, args: &[&str]) -> Out {
        self.run_env(pc, cwd, args, &[])
    }

    /// [`World::run`] with more environment (see [`World::command`]).
    fn run_env(&self, pc: &Path, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Out {
        self.spawn_env(pc, cwd, args, env).wait(COMMAND_TIMEOUT)
    }

    /// Starts a command (for the long-running ones).
    fn spawn(&self, pc: &Path, cwd: &Path, args: &[&str]) -> Proc {
        self.spawn_env(pc, cwd, args, &[])
    }

    fn spawn_env(&self, pc: &Path, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Proc {
        Proc::spawn(
            self.command(pc, cwd, args, env),
            format!("iosway {}", args.join(" ")),
        )
    }

    /// Pairs `pc` with a code: opens a window on the agent (the admin API, as
    /// `iosway-host pair` does), then `iosway pair 127.0.0.1 --port <p>
    /// --code <code> <extra>`. Panics if that fails.
    fn pair(&self, pc: &Path, extra: &[&str]) -> Out {
        let code = self.agent.pairing_code();
        let port = self.agent.port.to_string();
        let mut args = vec!["pair", "127.0.0.1", "--port", &port, "--code", &code];
        args.extend_from_slice(extra);
        let out = self.run(pc, &self.outside(), &args);
        assert_eq!(
            out.code,
            0,
            "pair with a code failed:\n{}\n{}",
            out.all(),
            self.agent.log()
        );
        out
    }

    /// The tunnel helper of `pc`: the pid in its `tunnel.lock`, when alive.
    fn helper_pid(&self, pc: &Path) -> Option<u32> {
        let pid = fs::read_to_string(pc.join("tunnel.lock"))
            .ok()?
            .trim()
            .parse()
            .ok()?;
        pid_alive(pid).then_some(pid)
    }

    /// Stops every tunnel helper the PCs of this world started: `iosway
    /// tunnel stop` for each PC folder that has tunnel files, then a kill of
    /// any pid still alive in `tunnel-state.json` or `tunnel.lock`. Never
    /// panics (it runs in Drop).
    fn stop_helpers(&self) {
        let Ok(dirs) = fs::read_dir(self.tmp().join("pcs")) else {
            return;
        };
        for pc in dirs.flatten().map(|e| e.path()) {
            let files = ["tunnel.json", "tunnel.lock", "tunnel-state.json"];
            if !files.iter().any(|f| pc.join(f).exists()) {
                continue;
            }
            let mut cmd = self.command(&pc, self.tmp(), &["tunnel", "stop"], &[]);
            run_quietly(&mut cmd, Duration::from_secs(20));
            let mut pids = Vec::new();
            if let Ok(text) = fs::read_to_string(pc.join("tunnel-state.json")) {
                if let Some(pid) = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v["pid"].as_u64())
                {
                    pids.push(pid as u32);
                }
            }
            if let Some(pid) = fs::read_to_string(pc.join("tunnel.lock"))
                .ok()
                .and_then(|t| t.trim().parse().ok())
            {
                pids.push(pid);
            }
            for pid in pids {
                if pid_alive(pid) {
                    eprintln!(
                        "the tunnel helper {pid} of {} was still running; killing it",
                        pc.display()
                    );
                    kill_pid(pid);
                }
            }
        }
    }

    /// Runs a command and adds it to a transcript.
    fn step(&self, t: &mut String, pc: &Path, cwd: &Path, args: &[&str]) -> Out {
        let out = self.run(pc, cwd, args);
        record(t, args, &out);
        out
    }

    /// Takes out what has to differ between two worlds or two runs.
    fn normalise(&self, text: &str) -> String {
        let mut s = strip_ansi(text);
        // The CLI sees the real path (on macOS the temp folder is under a
        // symlink, /var -> /private/var), so that one goes first.
        let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let mut ids: Vec<String> = Vec::new();
        for p in self.projects.lock().unwrap().iter() {
            ids.push(project_id(&real(p)));
            ids.push(project_id(p));
        }
        ids.sort_by_key(|id| std::cmp::Reverse(id.len()));
        for tmp in [real(self.tmp()), self.tmp().to_path_buf()] {
            let tmp = tmp.to_string_lossy().into_owned();
            s = s.replace(&tmp, "<TMP>");
            s = s.replace(&tmp.replace('\\', "/"), "<TMP>");
        }
        s = slash_tmp_paths(&s);
        for id in ids {
            s = s.replace(&id, "<ID>");
        }
        s = replace_number(&s, self.agent.port, "<PORT>");
        s = mask_run_logs(&s);
        s = mask_machine(&s);
        mask_timings(&s)
    }
}

impl Drop for World {
    /// The helpers first, while the agent still runs (their tunnel then closes
    /// cleanly); TestAgent's Drop then kills the agent and removes the folder.
    fn drop(&mut self) {
        self.stop_helpers();
    }
}

/// Runs a command with no stdio, killing it after `timeout`. Never panics.
fn run_quietly(cmd: &mut Command, timeout: Duration) {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Whether a process runs (a zombie counts as gone).
#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is checked and closed here.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        return !stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'));
    }
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Kills a process and waits (up to 5 s) for it to be gone. Never panics.
fn kill_pid(pid: u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, TerminateProcess, PROCESS_TERMINATE,
        };
        // SAFETY: the handle is checked and closed here.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-s", "KILL", &pid.to_string()])
            .stderr(Stdio::null())
            .status();
    }
    let end = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) && Instant::now() < end {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Waits up to `timeout` for `cond`.
fn eventually(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// `$ iosway <args>`, the exit code, then stdout and stderr, prefixed.
fn record(t: &mut String, args: &[&str], out: &Out) {
    t.push_str(&format!(
        "$ iosway {}\n[exit {}]\n",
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

/// `<TMP>\\a\\b` (a Windows path) as `<TMP>/a/b`, up to the next space.
fn slash_tmp_paths(s: &str) -> String {
    let mut parts = s.split("<TMP>");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let end = p.find(char::is_whitespace).unwrap_or(p.len());
        out.push_str("<TMP>");
        out.push_str(&p[..end].replace('\\', "/"));
        out.push_str(&p[end..]);
    }
    out
}

/// The test agent reports the real machine's architecture and memory.
fn mask_machine(s: &str) -> String {
    let s = s
        .replace(" (arm64)\n", " (<ARCH>)\n")
        .replace(" (x64)\n", " (<ARCH>)\n");
    let mut parts: Vec<&str> = s.split(" GB RAM").collect();
    let last = parts.pop().unwrap_or_default();
    let mut out = String::new();
    for p in parts {
        out.push_str(p.trim_end_matches(|c: char| c.is_ascii_digit() || c == '#'));
        out.push_str("# GB RAM");
    }
    out + last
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

/// The current Mac's entry in a PC's config.json (`{clientId, current, macs}`).
fn current_mac(pc: &Path) -> Value {
    let cfg = read_json(&pc.join("config.json"));
    let current = cfg["current"].clone();
    cfg["macs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["agentId"] == current)
        .unwrap_or_else(|| panic!("no current Mac in {cfg}"))
        .clone()
}

/// The PC's record in the agent's clients.json.
fn pc_record(w: &World, id: &str) -> Value {
    let db = w.agent.clients();
    db["pcs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pc| pc["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("no PC {id} in {db}"))
}

// ---------------------------------------------------------------------------
// Transcripts
// ---------------------------------------------------------------------------

/// Runs `script` in a fresh world and returns its transcript, normalised
/// (temp paths, the agent's port, project ids, timings). None when the tests
/// skip. `IOSWAY_E2E_DUMP=<folder>` keeps it there, to read it.
fn transcript(
    name: &str,
    env: &[(&str, &str)],
    script: impl FnOnce(&World) -> String,
) -> Option<String> {
    let repo = ready()?;
    let w = World::with_env(&repo, env);
    let t = w.normalise(&script(&w));
    if let Some(dir) = std::env::var_os("IOSWAY_E2E_DUMP") {
        let dir = PathBuf::from(dir);
        fs::create_dir_all(&dir).unwrap();
        let file = name.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
        fs::write(dir.join(format!("{file}.txt")), &t).unwrap();
    }
    Some(t)
}

/// Asserts the transcript has each snippet (whole `record`ed lines, such as
/// "$ iosway sim\n[exit 1]\nerr| ✗ …").
fn assert_has(name: &str, t: &str, snippets: &[&str]) {
    for s in snippets {
        assert!(t.contains(s), "{name}: no\n{s}\n--- in the transcript\n{t}");
    }
}

#[test]
fn transcript_basics() {
    let Some(t) = transcript("basics", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        let here = w.outside();
        let project = w.empty_project("app");
        for args in [
            &["--version"][..],
            &["-v"],
            &["--help"],
            &["frobnicate"],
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
            w.step(&mut t, &pc, &here, args);
        }
        // Inside a project but not paired.
        for args in [&["sync"][..], &["run", "ios"], &["run", "tvos"], &["logs"]] {
            w.step(&mut t, &pc, &project, args);
        }
        t
    }) else {
        return;
    };
    let not_paired = "[exit 1]\nerr| ✗ Not paired with a Mac yet. Run: iosway pair\n";
    let no_terminal = "[exit 1]\nerr| ✗ There's no terminal to type the code in. Give it with --code: iosway pair [<mac-ip>] --code <digits>\n";
    let usage = |cmd: &str| format!("$ iosway {cmd}\n[exit 1]\nerr| ✗ Unknown option '--bogus'");
    assert_has(
        "basics",
        &t,
        &[
            "$ iosway --version\n[exit 0]\nout| 0.14.0\n",
            "$ iosway -v\n[exit 0]\nout| 0.14.0\n",
            "$ iosway --help\n[exit 0]\nout| iosway 0.14.0 — ",
            "out|   iosway pair                      Find the Mac on this network and pair with the code that\n",
            "out|   iosway doctor                    Check the Mac, Metro and the network\n",
            "$ iosway frobnicate\n[exit 1]\nerr| ✗ Unknown command 'frobnicate'. Run iosway --help for the list.\n",
            &format!("$ iosway pair\n{no_terminal}"),
            &format!("$ iosway pair 127.0.0.1\n{no_terminal}"),
            &usage("pair h t --bogus"),
            &format!("$ iosway devices\n{not_paired}"),
            &format!("$ iosway sync\n{not_paired}"),
            "$ iosway sim\n[exit 1]\nerr| ✗ Usage: iosway sim <boot|",
            &format!("$ iosway sim dark\n{not_paired}"),
            &format!("$ iosway logs\n{not_paired}"),
            &format!("$ iosway stream-test\n{not_paired}"),
            "$ iosway run ios\n[exit 1]\nerr| ✗ No package.json found here or in any parent folder.",
            &usage("run --bogus"),
            "$ iosway run tvos\n[exit 1]\nerr| ✗ No package.json found here",
            &format!("$ iosway view\n{not_paired}"),
            "$ iosway view --browser\n[exit 1]\nerr| ✗ The browser window was removed in iosway 0.6.",
            "$ iosway view --no-open\n[exit 1]\nerr| ✗ The browser window was removed in iosway 0.6.",
            &usage("view --bogus"),
            // Inside the project.
            &format!("$ iosway sync\n{not_paired}$ iosway run ios\n{not_paired}$ iosway run tvos\n[exit 1]\nerr| ✗ Unknown platform \"tvos\". Use ios or android.\n$ iosway logs\n{not_paired}"),
        ],
    );
}

/// Off Windows, `iosway view` starts the window (any exe that runs, here
/// `true`) instead of saying the window is Windows-only.
#[cfg(unix)]
#[test]
fn view_starts_the_window_off_windows() {
    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let pc = w.pc("pc");
    w.pair(&pc, &[]);
    // macOS has only /usr/bin/true; a missing override would start the real window next to the CLI.
    let truth = ["/bin/true", "/usr/bin/true"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .expect("a true command");
    let out = w.run_env(&pc, &w.outside(), &["view"], &[("IOSWAY_AGENT_EXE", truth)]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(!out.all().contains("Windows-only"), "{}", out.all());
    assert!(
        strip_ansi(&out.stdout).contains("Opened the simulator window."),
        "{}",
        out.all()
    );
}

/// Pairing by address with a code, the errors around it, and a second PC
/// taking over. The Mac switches to an idle paired PC by itself (M3, plan 2.3
/// step 8), so the first PC isn't refused after the takeover. A second
/// argument (the old `pair <ip> <token>`) is a usage error.
#[test]
fn transcript_pair() {
    let Some(t) = transcript("pair", &[], |w| {
        let mut t = String::new();
        let here = w.outside();
        let pc = w.pc("pc");
        let port = w.agent.port.to_string();
        let closed = closed_port().to_string();
        w.step(
            &mut t,
            &pc,
            &here,
            &["pair", "127.0.0.1", "a-token", "--port", &port],
        );
        assert!(
            !pc.join("config.json").exists(),
            "a failed pair saved a config"
        );
        let out = w.step(
            &mut t,
            &pc,
            &here,
            &["pair", "127.0.0.1", "--port", &closed, "--code", "123456"],
        );
        assert_eq!(out.code, 1, "{}", out.all());
        t = t.replace(&closed, "<CLOSED>");
        let out = w.pair(&pc, &[]);
        record(
            &mut t,
            &["pair", "127.0.0.1", "--port", &port, "--code", "<CODE>"],
            &out,
        );
        let cfg = current_mac(&pc);
        assert_eq!(cfg["tokenKind"], "pc", "{cfg}");
        assert!(
            cfg["agentId"].as_str().is_some_and(|s| !s.is_empty()),
            "{cfg}"
        );
        assert_eq!(cfg["macName"], "Test Mac");
        let id = read_json(&pc.join("config.json"))["clientId"].clone();
        // Pairing again keeps the client id.
        let out = w.pair(&pc, &[]);
        record(
            &mut t,
            &["pair", "127.0.0.1", "--port", &port, "--code", "<CODE>"],
            &out,
        );
        assert_eq!(read_json(&pc.join("config.json"))["clientId"], id);
        // Another PC takes over: it's told who had the Mac.
        let other = w.pc("other");
        let out = w.pair(&other, &["--force"]);
        record(
            &mut t,
            &[
                "pair",
                "127.0.0.1",
                "--port",
                &port,
                "--code",
                "<CODE>",
                "--force",
            ],
            &out,
        );
        // The other PC is idle, so the first one's command switches the Mac
        // back to it, and the other way round.
        let out = w.step(&mut t, &pc, &here, &["devices"]);
        assert_eq!(out.code, 0, "{}", out.all());
        let out = w.step(&mut t, &other, &here, &["devices"]);
        assert_eq!(out.code, 0, "{}", out.all());
        let db = w.agent.clients();
        let pcs = db["pcs"].as_array().unwrap();
        assert_eq!(pcs.len(), 2, "{db}");
        assert!(pcs.iter().all(|pc| pc["tokenHash"].is_string()), "{db}");
        t
    }) else {
        return;
    };
    let paired = "[exit 0]\nout| Paired with Test Mac at 127.0.0.1 (host 0.14.0).\nout|   macOS 26.0, Xcode 26.0, # GB RAM\nout|   Saved to <TMP>/pcs/pc/config.json\n";
    assert_has(
        "pair",
        &t,
        &[
            "$ iosway pair 127.0.0.1 a-token --port <PORT>\n[exit 1]\nerr| ✗ Usage: iosway pair [<mac-ip>] [--code <digits>] [--port 7878] [--force]\n",
            "$ iosway pair 127.0.0.1 --port <CLOSED> --code 123456\n[exit 1]\nerr| ✗ Can't reach the Mac host at 127.0.0.1:<CLOSED> (ECONNREFUSED). Is it running?\n",
            &format!("$ iosway pair 127.0.0.1 --port <PORT> --code <CODE>\n{paired}$ iosway pair 127.0.0.1 --port <PORT> --code <CODE>\n{paired}"),
            "$ iosway pair 127.0.0.1 --port <PORT> --code <CODE> --force\n[exit 0]\nout| Paired with Test Mac at 127.0.0.1 (host 0.14.0).\nout|   The Mac was paired with ",
            "out|   Saved to <TMP>/pcs/other/config.json\n",
            "$ iosway devices\n[exit 0]\nout| iPad Air 13-inch (M3)  iOS 26.0    Shutdown  AAAAAAAA-0000-4000-8000-000000000002\n",
        ],
    );
    assert!(!t.contains("own token"), "{t}");
}

#[test]
fn transcript_devices_and_sim() {
    let Some(t) = transcript("devices and sim", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let here = w.outside();
        let project = w.project("expo-cng", "sim-app");
        w.step(&mut t, &pc, &here, &["devices"]);
        w.step(&mut t, &pc, &here, &["devices", "--all"]);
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
            w.step(&mut t, &pc, cwd, args);
        }
        // An empty simulator list.
        w.agent.set_fake_state(serde_json::json!({ "devices": {} }));
        w.step(&mut t, &pc, &here, &["devices"]);
        t
    }) else {
        return;
    };
    let no_pixel =
        "[exit 1]\nerr| ✗ No simulator matches \"Pixel 9\". Run \"iosway devices\" to list them.\n";
    assert_has(
        "devices and sim",
        &t,
        &[
            "$ iosway devices\n[exit 0]\n\
             out| iPad Air 13-inch (M3)  iOS 26.0    Shutdown  AAAAAAAA-0000-4000-8000-000000000002\n\
             out| iPhone 17 Pro          iOS 26.0    Shutdown  AAAAAAAA-0000-4000-8000-000000000001\n\
             out| iPhone 16              iOS 18.6    Shutdown  AAAAAAAA-0000-4000-8000-000000000003\n",
            "$ iosway devices --all\n[exit 0]\n\
             out| Apple Watch Series 11 (46mm)  watchOS 26.0  Shutdown  AAAAAAAA-0000-4000-8000-000000000004\n",
            "$ iosway sim boot\n[exit 0]\nout| ✓ boot on iPhone 17 Pro\n",
            "$ iosway sim boot -d iPad\n[exit 0]\nout| ✓ boot on iPad Air 13-inch (M3)\n",
            "$ iosway sim dark\n[exit 0]\nout| ✓ dark on iPhone 17 Pro\n",
            "$ iosway sim light --device iPhone 16\n[exit 0]\nout| ✓ light on iPhone 16\n",
            "$ iosway sim show\n[exit 0]\nout| ✓ show on iPhone 17 Pro\n",
            "$ iosway sim url exp://127.0.0.1:8081\n[exit 0]\nout| ✓ url on iPhone 17 Pro\n",
            "$ iosway sim url\n[exit 1]\nerr| ✗ Missing URL\n",
            "$ iosway sim location 51.5,-0.12\n[exit 0]\nout| ✓ location on iPhone 17 Pro\n",
            "$ iosway sim location clear\n[exit 0]\nout| ✓ location on iPhone 17 Pro\n",
            "$ iosway sim location nowhere\n[exit 1]\nerr| ✗ Location must be \"lat,lon\" or \"clear\"\n",
            "$ iosway sim push\n[exit 1]\nerr| ✗ Run the app first (iosway run ios, or run_app from an AI agent), so iosway knows which app this is.\n",
            "$ iosway sim erase -d AAAAAAAA-0000-4000-8000-000000000003\n[exit 0]\nout| ✓ erase on iPhone 16\n",
            "$ iosway sim shutdown\n[exit 0]\nout| ✓ shutdown on iPhone 17 Pro\n",
            "$ iosway sim frobnicate\n[exit 1]\nerr| ✗ Unknown action \"frobnicate\"\n",
            &format!("$ iosway sim boot -d Pixel 9\n{no_pixel}"),
            "$ iosway sim boot --bogus\n[exit 1]\nerr| ✗ Unknown option '--bogus'",
            "$ iosway devices\n[exit 0]\nout| No simulators found.\n",
        ],
    );
}

#[test]
fn transcript_sync() {
    let Some(t) = transcript("sync", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let root = w.project("expo-cng", "sync-app");
        add_tricky_files(&root);
        w.step(&mut t, &pc, &root, &["sync"]);
        w.step(&mut t, &pc, &root, &["sync"]);
        write(&root, "App.js", "export default 3;\n");
        fs::remove_file(root.join("😀.txt")).unwrap();
        let sub = root.join("deep/a");
        w.step(&mut t, &pc, &sub, &["sync", "--ignored-arg"]);
        // A .ioswayignore drops files from the Mac's copy.
        write(&root, ".ioswayignore", "assets/\n*.json\n");
        w.step(&mut t, &pc, &root, &["sync"]);
        // A synced ios/ (not prebuild mode).
        let native = w.project("expo-synced-ios", "native-app");
        w.step(&mut t, &pc, &native, &["sync"]);
        t
    }) else {
        return;
    };
    assert_has(
        "sync",
        &t,
        &[
            "$ iosway sync\n[exit 0]\nout|   Uploading 14 changed files\nout| ✓ Synced 14 files (14 uploaded, 0 removed) in <T>s\n\
             $ iosway sync\n[exit 0]\nout| ✓ Synced 14 files (0 uploaded, 0 removed) in <T>s\n",
            // From a subfolder: App.js changed, 😀.txt removed.
            "$ iosway sync --ignored-arg\n[exit 0]\nout|   Uploading 1 changed file\nout| ✓ Synced 13 files (1 uploaded, 1 removed) in <T>s\n",
            // .ioswayignore (uploaded) drops assets/ and the .json files.
            "out|   Uploading 1 changed file\nout| ✓ Synced 9 files (1 uploaded, 5 removed) in <T>s\n",
            // The synced ios/ project.
            "out|   Uploading 7 changed files\nout| ✓ Synced 7 files (7 uploaded, 0 removed) in <T>s\n",
        ],
    );
}

/// What the Rust tar sends (long, Unicode, empty and big files) lands on the
/// Mac byte for byte (node-tar extracts it); a second sync uploads nothing,
/// and changes upload only what changed.
#[test]
fn sync_lands_on_the_mac_byte_for_byte() {
    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let pc = w.pc("pc");
    w.pair(&pc, &[]);
    let root = w.project("expo-cng", "tar-app");
    let skip = add_tricky_files(&root);
    let expected = files(&root, &skip);
    let out = w.run(&pc, &root, &["sync"]);
    assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
    // The one project on the Mac (its id is of the path the CLI saw, which on
    // macOS is the temp folder's real path, so not `project_id(&root)`).
    let ids: Vec<_> = fs::read_dir(w.tmp().join("agent/projects"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let [id] = &ids[..] else {
        panic!("projects on the Mac: {ids:?}")
    };
    let n = expected.len() as u64;
    assert_eq!(synced(&out), (n, n, 0), "{}", out.stdout);
    assert_mirror(&w.agent.mirror(id), &expected);
    let out = w.run(&pc, &root, &["sync"]);
    assert_eq!(synced(&out), (n, 0, 0), "again:\n{}", out.all());

    write(
        &root,
        "App.js",
        "export default function App() { return null; }\n",
    );
    write(&root, LONG_UNICODE, "changed\n");
    write(&root, "new/ñew file.txt", "new\n");
    fs::remove_file(root.join("empty.txt")).unwrap();
    let out = w.run(&pc, &root, &["sync"]);
    assert_eq!(synced(&out), (n, 3, 1), "{}", out.all());
    assert!(
        out.stdout.contains("  Uploading 3 changed files"),
        "{}",
        out.stdout
    );
    assert_mirror(&w.agent.mirror(id), &files(&root, &skip));
}

#[test]
fn transcript_run_ios_and_logs() {
    let metro = dead_metro().to_string();
    let Some(t) = transcript("run ios", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let root = w.project("expo-cng", "run-app");
        let m = &["--metro-port", metro.as_str()][..];
        let args = |extra: &[&'static str]| -> Vec<&str> {
            let mut a = vec!["run"];
            a.extend_from_slice(extra);
            a.extend_from_slice(m);
            a
        };
        let out = w.step(&mut t, &pc, &root, &args(&["ios"]));
        assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
        // The second run reuses the build.
        w.step(&mut t, &pc, &root, &args(&[]));
        w.step(
            &mut t,
            &pc,
            &root,
            &args(&["ios", "--rebuild", "-d", "iPad", "--skip-sync"]),
        );
        w.step(
            &mut t,
            &pc,
            &root,
            &args(&["ios", "--verbose", "--rebuild"]),
        );
        w.step(&mut t, &pc, &root, &args(&["ios", "-d", "Pixel 9"]));
        // The Mac reaches Metro at the address given.
        let mut a = args(&["ios", "--skip-sync"]);
        a.extend(["--metro-host", "localhost"]);
        w.step(&mut t, &pc, &root, &a);
        // A project the Mac has never seen, without syncing it.
        let fresh = w.project("expo-synced-ios", "never-synced");
        w.step(&mut t, &pc, &fresh, &args(&["ios", "--skip-sync"]));
        // After a run, push knows the app's bundle id.
        w.step(&mut t, &pc, &root, &["sim", "push"]);
        write(&root, "push.json", r#"{"aps":{"alert":"hi"}}"#);
        w.step(
            &mut t,
            &pc,
            &root,
            &["sim", "push", "push.json", "--bundle", "com.example.x"],
        );

        // logs follows the app that ran last.
        let logs = w.spawn(&pc, &root, &["logs"]);
        assert!(
            logs.wait_for("fake log line 3", Duration::from_secs(30)),
            "logs:\n{}{}",
            logs.stdout(),
            logs.stderr()
        );
        let out = logs.stop();
        assert!(out.stdout.contains("IoswayCng[4242:"), "{}", out.stdout);
        t.push_str("$ iosway logs (until killed)\n");
        for l in out.stdout.lines() {
            t.push_str(&format!("out| {l}\n"));
        }
        t
    }) else {
        return;
    };
    let running = "out| ✓ Running on the simulator (<T>s). Edit on this PC and Fast Refresh will update it.\n";
    let opened = format!("out|   Opened exp+iosway-cng://expo-development-client/?url=http%3A%2F%2F127.0.0.1%3A{metro}\n{running}");
    let built =
        "out| ▸ Compiling with xcodebuild (scheme IoswayCng)\nout|     ** BUILD SUCCEEDED **\n";
    let first = t.split("$ iosway run --metro-port").next().unwrap();
    assert_has(
        "run ios",
        &t,
        &[
            &format!("$ iosway run ios --metro-port {metro}\n[exit 0]\nout| ! Metro isn't running on port {metro}. Start it in another terminal: npx expo start --dev-client\nout|   Uploading 5 changed files\n"),
            &format!("{built}out| ▸ Installing app\nout| ▸ Launching\n"),
            &opened,
            // The second run reuses the build.
            &format!("$ iosway run --metro-port {metro}\n[exit 0]\n"),
            "out|   Native code unchanged, reusing the cached build\n",
            &format!("$ iosway run ios --rebuild -d iPad --skip-sync --metro-port {metro}\n[exit 0]\n"),
            "out|   iPad Air 13-inch (M3) (iOS 26.0)\n",
            &format!("$ iosway run ios -d Pixel 9 --metro-port {metro}\n[exit 1]\n"),
            "out| ✗ No simulator matches \"Pixel 9\". Run \"iosway devices\" to list them.\nout|   Full log on the Mac: <TMP>/agent/projects/<ID>/logs/run-<TIME>.log\n",
            &format!("out|   Opened exp+iosway-cng://expo-development-client/?url=http%3A%2F%2Flocalhost%3A{metro}\n{running}"),
            &format!("$ iosway run ios --skip-sync --metro-port {metro}\n[exit 1]\n"),
            "err| ✗ Project has not been synced yet\n",
            "$ iosway sim push\n[exit 0]\nout| ✓ push on iPhone 17 Pro\n",
            "$ iosway sim push push.json --bundle com.example.x\n[exit 0]\nout| ✓ push on iPhone 17 Pro\n",
            // The predicate names the app (the fake logs as that process); simctl's
            // getpwuid_r line and the "Filtering the log data" header are dropped.
            "$ iosway logs (until killed)\nout| These are the app's native logs. JavaScript console.log output appears in the Metro terminal on this PC.\nout| Timestamp               Ty Process[PID:TID]\nout| 2026-10-20 12:00:01.000 Df IoswayCng[4242:1001]",
        ],
    );
    assert!(first.contains(built) && first.ends_with(&opened), "{first}");
    assert_eq!(t.matches(built).count(), 3, "{t}");
}

#[test]
fn transcript_run_ios_failing_build() {
    let metro = dead_metro().to_string();
    let Some(t) = transcript(
        "run ios, xcodebuild fails",
        &[("IOSWAY_FAKE_FAIL", "xcodebuild")],
        |w| {
            let mut t = String::new();
            let pc = w.pc("pc");
            w.pair(&pc, &[]);
            let root = w.project("expo-cng", "broken-app");
            let out = w.step(&mut t, &pc, &root, &["run", "ios", "--metro-port", &metro]);
            assert_eq!(out.code, 1, "{}", out.all());
            w.step(
                &mut t,
                &pc,
                &root,
                &["run", "ios", "--verbose", "--metro-port", &metro],
            );
            t
        },
    ) else {
        return;
    };
    let failed = "out| ▸ Compiling with xcodebuild (scheme IoswayCng)\n\
                  out|     error: fake xcodebuild was told to fail\n\
                  out| ✗ xcodebuild -workspace <TMP>/agent/projects/<ID>/src/ios/IoswayCng.xcworkspace failed with exit code 1\n";
    let log = "out|   Full log on the Mac: <TMP>/agent/projects/<ID>/logs/run-<TIME>.log\n";
    // The tail of the build's output after the error, unless --verbose
    // already showed it all.
    assert_has(
        "run ios, xcodebuild fails",
        &t,
        &[
            &format!("$ iosway run ios --metro-port {metro}\n[exit 1]\n"),
            &format!("{failed}out|     error: fake xcodebuild was told to fail\n{log}"),
            &format!("$ iosway run ios --verbose --metro-port {metro}\n[exit 1]\n"),
        ],
    );
    assert!(t.ends_with(&format!("{failed}{log}")), "{t}");
}

/// doctor: "This PC" and its checks, then (when the Mac answers) "The Mac
/// (<name>)" and the Mac's own checks (`GET /doctor`).
#[test]
fn transcript_doctor() {
    let dead = dead_metro().to_string();
    let live = live_metro().to_string();
    let Some(t) = transcript("doctor", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        let here = w.outside();
        let doctor = |t: &mut String, cwd: &Path, args: &[&str]| {
            let out = w.run(&pc, cwd, args);
            record(t, args, &out);
        };
        doctor(&mut t, &here, &["doctor"]);
        w.pair(&pc, &[]);
        doctor(&mut t, &here, &["doctor", "--metro-port", &dead]);
        let cng = w.project("expo-cng", "doctor-cng");
        doctor(&mut t, &cng, &["doctor", "--metro-port", &live]);
        let native = w.project("expo-synced-ios", "doctor-native");
        doctor(&mut t, &native, &["doctor", "--metro-port", &dead]);
        // A Mac without CocoaPods and with little disk space.
        w.agent.set_fake_state(serde_json::json!({
            "podInstalled": false, "diskFreeKB": 10 * 1024 * 1024
        }));
        doctor(&mut t, &here, &["doctor", "--metro-port", &dead]);
        t
    }) else {
        return;
    };
    let runs: Vec<&str> = t.split("$ iosway doctor").skip(1).collect();
    assert_eq!(runs.len(), 5, "{t}");
    // Not paired: this PC's line, no Mac block.
    assert_eq!(
        runs[0],
        "\n[exit 1]\nout| This PC\nout| ✗ Not paired with a Mac yet. Run: iosway pair\n"
    );
    // A ✗ line makes doctor exit 1; warnings don't.
    for run in &runs {
        let exit = if run.contains("out| ✗") {
            "\n[exit 1]\n"
        } else {
            "\n[exit 0]\n"
        };
        assert!(run.contains(exit), "doctor: {run}");
    }
    for run in &runs[1..] {
        assert_has(
            "doctor",
            run,
            &[
                "]\nout| This PC\nout| ✓ Paired with 127.0.0.1:<PORT>\n\
                 out| ✓ Host 0.14.0 on macOS 26.0 (<ARCH>)\n\
                 out| ✓ Protocol 4 on the Mac and on this PC\n",
                // ✓ or ! (little memory) depending on the machine.
                " # GB RAM",
                "out| ! Bonjour: Test Mac isn't advertising on this network; pairing by address still works\n\
                 out| ✓ Network: direct (IOSWAY_NETWORK=direct)\n\
                 out| ! No Wake-on-LAN address saved\n\
                 out| \nout| The Mac (Test Mac)\n",
                // The Mac's own checks (GET /doctor).
                "out| ✓ Host version: 0.14.0\n",
            ],
        );
    }
    let dead_line = format!("out| ! Metro isn't running on this PC (port {dead}). Start it in your project: npx expo start\n");
    assert_has(
        "doctor",
        runs[1],
        &[
            &dead_line,
            "out| ! Not inside a project folder, so project checks were skipped.\n",
        ],
    );
    assert_has(
        "doctor",
        runs[2],
        &[
            &format!("out| ✓ Metro is running on this PC (port {live})\nout| ✓ The Mac can reach Metro at http://127.0.0.1:{live}\n"),
            "out| ✓ Project: <TMP>/work/doctor-cng (prebuild mode, ios/ is generated on the Mac)\n",
        ],
    );
    assert_has(
        "doctor",
        runs[3],
        &["out| ✓ Project: <TMP>/work/doctor-native (ios/ folder is synced from this PC)\n"],
    );
    // No CocoaPods and little disk: both blocks say so.
    assert_has(
        "doctor",
        runs[4],
        &[
            "out| ✗ CocoaPods not found on the Mac.",
            "out| ! Only 10 GB free on the Mac.",
            "out| ✗ CocoaPods: ",
            "out| ! Free disk space: Only 10 GB free",
        ],
    );
}

#[test]
fn transcript_screenshot_and_stream_test() {
    let Some(t) = transcript("sim screenshot and stream-test", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let project = w.project("expo-cng", "shot-app");
        let out = w.step(&mut t, &pc, &project, &["sim", "screenshot", "shot.png"]);
        assert_eq!(out.code, 0, "{}", out.all());
        let png = fs::read(project.join("shot.png")).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "not a PNG");
        let sub = project.join("sub");
        fs::create_dir_all(&sub).unwrap();
        w.step(
            &mut t,
            &pc,
            &sub,
            &["sim", "screenshot", "../up.png", "-d", "iPad"],
        );
        assert_eq!(fs::read(project.join("up.png")).unwrap(), png);
        w.step(
            &mut t,
            &pc,
            &project,
            &["sim", "screenshot", "-d", "Pixel 9"],
        );
        w.step(
            &mut t,
            &pc,
            &project,
            &["sim", "screenshot", "no/such/dir/x.png"],
        );

        // No file name: screenshot-<UTC time>.png in the current folder.
        let here = w.outside();
        let out = w.run(&pc, &here, &["sim", "screenshot"]);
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
            .unwrap_or_else(|| panic!("named it {name}"));
        let shape: String = stamp
            .chars()
            .map(|c| if c.is_ascii_digit() { 'd' } else { c })
            .collect();
        assert_eq!(shape, "dddd-dd-ddTdd-dd-dd-ddd", "{name}");
        assert_eq!(fs::read(here.join(name)).unwrap(), png);
        let mut shown = out.clone();
        shown.stdout = out.stdout.replace(stamp, "<STAMP>");
        record(&mut t, &["sim", "screenshot"], &shown);

        let out = w.run(&pc, &project, &["stream-test", "--seconds", "2"]);
        assert_eq!(
            out.code,
            0,
            "stream-test:\n{}\n{}",
            out.all(),
            w.agent.log()
        );
        // The fake's JPEG frames say 1206x2622.
        assert!(out.stdout.contains(", 1206x2622\n"), "{}", out.stdout);
        let mut out2 = out.clone();
        out2.stdout = mask_digits_on(&out.stdout, "Received ");
        out2.stdout = mask_digits_on(&out2.stdout, "frames produced:");
        record(&mut t, &["stream-test", "--seconds", "2"], &out2);
        w.step(&mut t, &pc, &project, &["stream-test", "-d", "Pixel 9"]);
        t
    }) else {
        return;
    };
    let no_pixel =
        "[exit 1]\nerr| ✗ No simulator matches \"Pixel 9\". Run \"iosway devices\" to list them.\n";
    assert_has(
        "sim screenshot and stream-test",
        &t,
        &[
            "$ iosway sim screenshot shot.png\n[exit 0]\nout| ✓ Saved <TMP>/work/shot-app/shot.png\n",
            "$ iosway sim screenshot ../up.png -d iPad\n[exit 0]\nout| ✓ Saved <TMP>/work/shot-app/up.png\n",
            &format!("$ iosway sim screenshot -d Pixel 9\n{no_pixel}"),
            "$ iosway sim screenshot no/such/dir/x.png\n[exit 1]\nerr| ✗ ",
            "$ iosway sim screenshot\n[exit 0]\nout| ✓ Saved <TMP>/elsewhere/screenshot-<STAMP>Z.png\n",
            "$ iosway stream-test --seconds 2\n[exit 0]\nout| ✓ Device: iPhone 17 Pro (iOS 26.0, Shutdown)\n\
             out| ✓ The Mac answered the stream request in <T> ms\n\
             out|   Watching for <T>s…\n\
             out| ✓ Received # frames (# fps), first after # ms, #x#\n",
            &format!("$ iosway stream-test -d Pixel 9\n{no_pixel}"),
        ],
    );
}

#[test]
fn transcript_logs() {
    let Some(t) = transcript("logs", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let project = w.project("expo-cng", "logs-app");
        // No run yet, so no device to follow.
        w.step(&mut t, &pc, &project, &["logs"]);
        w.step(&mut t, &pc, &project, &["logs", "-d", "Pixel 9"]);
        w.step(&mut t, &pc, &project, &["logs", "extra"]);
        for args in [
            &["logs", "-d", "iPhone 17 Pro"][..],
            &["logs", "--all", "--device", "iPad"],
        ] {
            let logs = w.spawn(&pc, &project, args);
            assert!(
                logs.wait_for("fake log line 3", Duration::from_secs(30)),
                "logs:\n{}{}",
                logs.stdout(),
                logs.stderr()
            );
            // It keeps going while the Mac does.
            thread::sleep(Duration::from_millis(500));
            let mut logs = logs;
            assert!(logs.running(), "logs stopped:\n{}", logs.stdout());
            let mut out = logs.stop();
            out.code = 0; // killed
            out.stderr.clear();
            record(&mut t, args, &out);
        }

        // When the Mac's log stream ends, iosway exits 0.
        w.agent
            .set_fake_state(serde_json::json!({ "logStreamExits": true }));
        let logs = w.spawn(&pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        assert!(logs.wait_for("fake log line 3", Duration::from_secs(30)));
        let out = logs.wait(Duration::from_secs(15));
        assert_eq!(out.code, 0, "{}", out.all());
        t
    }) else {
        return;
    };
    let lines = |udid: &str| {
        format!("out| These are the app's native logs. JavaScript console.log output appears in the Metro terminal on this PC.\nout| Timestamp               Ty Process[PID:TID]\nout| 2026-10-20 12:00:01.000 Df FakeApp[4242:1001] [{udid}] fake log line 1\n")
    };
    assert_has(
        "logs",
        &t,
        &[
            "$ iosway logs\n[exit 1]\nerr| ✗ No device. Run the app once first, or pass --device.\n",
            "$ iosway logs -d Pixel 9\n[exit 1]\nerr| ✗ No simulator matches \"Pixel 9\".",
            "$ iosway logs extra\n[exit 1]\nerr| ✗ Unexpected argument 'extra'.",
            &format!("$ iosway logs -d iPhone 17 Pro\n[exit 0]\n{}", lines("AAAAAAAA-0000-4000-8000-000000000001")),
            &format!("$ iosway logs --all --device iPad\n[exit 0]\n{}", lines("AAAAAAAA-0000-4000-8000-000000000002")),
        ],
    );
}

// ---------------------------------------------------------------------------
// Loss and refusal
// ---------------------------------------------------------------------------

#[test]
fn transcript_lost_connection() {
    let Some(t) = transcript("lost connection", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let project = w.project("expo-cng", "lost-app");
        let logs = w.spawn(&pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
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
        assert!(took < Duration::from_secs(5), "noticed after {took:?}");
        record(&mut t, &["logs", "-d", "iPhone 17 Pro"], &out);
        // And with the agent gone:
        let here = w.outside();
        w.step(&mut t, &pc, &here, &["devices"]);
        w.step(&mut t, &pc, &project, &["stream-test"]);
        w.step(&mut t, &pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        w.step(&mut t, &pc, &project, &["sync"]);
        let m = dead_metro().to_string();
        w.step(&mut t, &pc, &project, &["run", "ios", "--metro-port", &m]);
        w.step(&mut t, &pc, &project, &["doctor"]);
        t
    }) else {
        return;
    };
    let unreachable = "[exit 1]\nerr| ✗ Can't reach the Mac host at 127.0.0.1:<PORT> (ECONNREFUSED). Is it running?\n";
    let gone = "[exit 1]\nerr| ✗ Can't reach the Mac at 127.0.0.1:<PORT>.\n";
    let m = dead_metro();
    assert_has(
        "lost connection",
        &t,
        &[
            "out| 2026-10-20 12:00:03.000 Df FakeApp[4242:1003] [AAAAAAAA-0000-4000-8000-000000000001] fake log line 3\nout| \nout| ✗ Lost the connection to the Mac.\n",
            &format!("$ iosway devices\n{unreachable}"),
            &format!("$ iosway stream-test\n{gone}"),
            &format!("$ iosway logs -d iPhone 17 Pro\n{gone}"),
            &format!("$ iosway sync\n{unreachable}"),
            &format!("$ iosway run ios --metro-port {m}\n{unreachable}"),
            // doctor reports it rather than failing, and has no Mac block.
            "$ iosway doctor\n[exit 1]\nout| This PC\nout| ✓ Paired with 127.0.0.1:<PORT>\nout| ✗ Can't reach the Mac host at 127.0.0.1:<PORT> (ECONNREFUSED). Is it running?\n",
        ],
    );
    assert!(
        t.starts_with("$ iosway logs -d iPhone 17 Pro\n[exit 1]\n"),
        "{t}"
    );
    assert!(!t.contains("The Mac ("), "{t}");
}

#[test]
fn transcript_lost_during_a_build() {
    let metro = dead_metro().to_string();
    let Some(t) = transcript("lost during a build", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let root = w.project("expo-cng", "slow-app");
        w.agent
            .set_fake_state(serde_json::json!({ "delay": { "xcodebuild": 120_000 } }));
        let args = ["run", "ios", "--metro-port", metro.as_str()];
        let run = w.spawn(&pc, &root, &args);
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
        assert!(took < Duration::from_secs(5), "noticed after {took:?}");
        assert_eq!(out.code, 1, "{}", out.all());
        record(&mut t, &args, &out);
        t
    }) else {
        return;
    };
    let lost = "out| \nout| ✗ Lost the connection to the Mac.\nout|   If a build was running, it keeps going on the Mac; run \"iosway run ios\" again to pick it up.\n";
    assert!(t.ends_with(lost), "{t}");
}

/// Another PC takes the Mac over while this one streams logs (4003), then
/// holds it: this PC is told the Mac is in use (an idle Mac would just switch
/// back).
#[test]
fn transcript_paired_elsewhere() {
    let Some(t) = transcript("paired elsewhere", &[], |w| {
        let mut t = String::new();
        let pc = w.pc("pc");
        w.pair(&pc, &[]);
        let project = w.project("expo-cng", "refused-app");
        let logs = w.spawn(&pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
        assert!(
            logs.wait_for("fake log line 3", Duration::from_secs(30)),
            "{}{}",
            logs.stdout(),
            logs.stderr()
        );
        // Another PC takes the Mac over.
        let other = w.pc("other");
        let out = w.pair(&other, &["--force"]);
        assert!(
            out.stdout.contains("The Mac was paired with "),
            "{}",
            out.stdout
        );
        let out = logs.wait(Duration::from_secs(10));
        assert!(
            out.stdout.contains("✗ This Mac was paired with "),
            "{}",
            out.all()
        );
        record(&mut t, &["logs", "-d", "iPhone 17 Pro"], &out);
        // While the other PC is connected, this one is refused before it
        // connects, too.
        let busy = w.spawn(&other, &project, &["logs", "-d", "iPhone 17 Pro"]);
        assert!(
            busy.wait_for("fake log line 3", Duration::from_secs(30)),
            "{}{}",
            busy.stdout(),
            busy.stderr()
        );
        let here = w.outside();
        for (cwd, args) in [
            (&here, &["devices"][..]),
            (&project, &["logs", "-d", "iPhone 17 Pro"]),
            (&project, &["sync"]),
        ] {
            let out = w.step(&mut t, &pc, cwd, args);
            assert!(
                out.stderr.contains("This Mac is in use by "),
                "{args:?}:\n{}",
                out.all()
            );
        }
        let m = dead_metro().to_string();
        w.step(&mut t, &pc, &project, &["run", "ios", "--metro-port", &m]);
        busy.stop();
        t
    }) else {
        return;
    };
    let busy = "[exit 1]\nerr| ✗ This Mac is in use by ";
    let m = dead_metro();
    assert_has(
        "paired elsewhere",
        &t,
        &[
            "$ iosway logs -d iPhone 17 Pro\n[exit 1]\n",
            "fake log line 3\nout| \nout| ✗ This Mac was paired with ",
            &format!("$ iosway devices\n{busy}"),
            &format!("$ iosway logs -d iPhone 17 Pro\n{busy}"),
            &format!("$ iosway sync\n{busy}"),
            " right now. Run \"iosway pair --force\" on this PC to take it over.\n",
            &format!("$ iosway run ios --metro-port {m}\n[exit 1]\n"),
        ],
    );
    assert!(
        t.trim_end()
            .ends_with(" right now. Run \"iosway pair --force\" on this PC to take it over."),
        "{t}"
    );
}

// ---------------------------------------------------------------------------
// M3 (docs/plans/m3-connect.md section 7, tests 1-7; test 3, the migration
// from the shared token, and test 8, a protocol-1 agent, went in 0.8)
// ---------------------------------------------------------------------------

/// A TCP echo server on 127.0.0.1 for the whole test run. Returns its port.
fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            thread::spawn(move || {
                let Ok(mut out) = conn.try_clone() else {
                    return;
                };
                let mut conn = conn;
                let _ = std::io::copy(&mut conn, &mut out);
                let _ = out.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    port
}

/// A UDP port nothing uses right now (bound, then let go).
fn free_udp_port() -> u16 {
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.local_addr().unwrap().port()
}

/// An agent whose tunnel puts PC port `port` on a free port on the "Mac":
/// as a reverse port (the offset), and as the first Metro (the Metro range
/// starts there), so `mac_port(port)` is right for both.
fn tunnel_world(repo: &Path, port: u16) -> World {
    let mac = closed_port();
    let offset = (i32::from(mac) - i32::from(port)).to_string();
    let base = mac.to_string();
    World::with_env(
        repo,
        &[
            ("IOSWAY_TUNNEL_PORT_OFFSET", &offset),
            ("IOSWAY_TUNNEL_METRO_BASE", &base),
        ],
    )
}

/// Sends `data` through `port` on 127.0.0.1 (the "Mac" side of a tunnel) and
/// returns what comes back once the far side closes.
fn echo_through(port: u16, data: &[u8]) -> Vec<u8> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut w = s.try_clone().unwrap();
    let data = data.to_vec();
    let writer = thread::spawn(move || {
        w.write_all(&data).unwrap();
        // Half-close: the echo server still sends the rest back.
        w.shutdown(std::net::Shutdown::Write).unwrap();
    });
    let mut back = Vec::new();
    s.read_to_end(&mut back).unwrap();
    writer.join().unwrap();
    back
}

/// Test 1: `iosway pair --code` finds the Mac through discovery (the fake
/// dns-sd answers on IOSWAY_FAKE_MDNS_PORT, the PC asks there through
/// IOSWAY_MDNS_TARGET) and pairs with the code from `iosway-host pair`.
#[test]
fn m3_code_pairing_through_discovery() {
    let Some(repo) = ready() else { return };
    let mdns = free_udp_port().to_string();
    let w = World::with_env(&repo, &[("IOSWAY_FAKE_MDNS_PORT", &mdns)]);
    let wait = Duration::from_secs(20);
    assert!(
        eventually(wait, || w.agent.log().contains("bonjour: Name Registered")),
        "{}",
        w.agent.log()
    );
    let target = format!("127.0.0.1:{mdns}");
    let here = w.outside();
    let pc = w.pc("pc");
    let code = w.agent.pairing_code();
    let found = &[("IOSWAY_MDNS_TARGET", target.as_str())];
    let out = w.run_env(&pc, &here, &["pair", "--code", &code], found);
    assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(
        lines[0], "Looking for Macs on this network…",
        "{}",
        out.stdout
    );
    assert_eq!(lines[1], "Found Test Mac (127.0.0.1).", "{}", out.stdout);
    assert_eq!(
        lines[2], "Paired with Test Mac at 127.0.0.1 (host 0.14.0).",
        "{}",
        out.stdout
    );
    assert!(lines[3].starts_with("  macOS "), "{}", out.stdout);
    assert!(lines[4].starts_with("  Saved to "), "{}", out.stdout);

    let cfg = current_mac(&pc);
    assert_eq!(cfg["host"], "127.0.0.1");
    assert_eq!(cfg["port"], w.agent.port);
    assert_eq!(cfg["tokenKind"], "pc", "{cfg}");
    assert_eq!(cfg["agentId"], w.agent.agent_id(), "{cfg}");
    assert_eq!(cfg["macName"], "Test Mac");
    let token = cfg["token"].as_str().unwrap();
    // clients.json keeps the token's hash, never the token.
    let client_id = read_json(&pc.join("config.json"))["clientId"].clone();
    let rec = pc_record(&w, client_id.as_str().unwrap());
    assert_eq!(rec["via"], "code", "{rec}");
    assert!(
        rec["tokenHash"]
            .as_str()
            .is_some_and(|h| h.len() >= 40 && h != token),
        "{rec}"
    );
    assert!(!w.agent.clients().to_string().contains(token));
    assert_eq!(w.agent.clients()["active"], client_id);

    // The code works once.
    let other = w.pc("other");
    let out = w.run_env(&other, &here, &["pair", "--code", &code], found);
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.stderr.contains("✗ Pairing isn't open on the Mac (a code lasts 2 minutes). Run iosway-host pair on the Mac."),
        "{}",
        out.all()
    );
    assert!(!other.join("config.json").exists());

    // The pairing works, and doctor finds the Mac on the network.
    let out = w.run(&pc, &here, &["devices"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(out.stdout.contains("iPhone 17 Pro"), "{}", out.stdout);
    assert!(!out.stdout.contains("own token"), "{}", out.stdout);
    let out = w.run_env(&pc, &here, &["doctor"], found);
    assert!(
        out.stdout
            .contains("✓ Bonjour: found Test Mac on this network"),
        "{}",
        out.all()
    );
    let out = w.agent.cli(&["pcs", "--json"]);
    let pcs: Value = serde_json::from_str(out.stdout.trim()).unwrap();
    assert_eq!(pcs["pcs"][0]["ownToken"], true, "{pcs}");
    assert_eq!(pcs["pcs"][0]["active"], true, "{pcs}");

    // Without discovery (IOSWAY_MDNS_TARGET=off), nothing is found.
    let out = w.run(&other, &here, &["pair", "--code", "123456"]);
    assert_eq!(out.code, 1, "{}", out.all());
    assert_eq!(out.stdout, "Looking for Macs on this network…\n");
    assert!(
        out.stderr.starts_with("✗ No Mac found on this network.\n"),
        "{}",
        out.stderr
    );
}

/// Test 2: three wrong codes close the pairing window; the right code is then
/// refused too, and a new window works.
#[test]
fn m3_three_wrong_codes_lock_pairing() {
    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let here = w.outside();
    let pc = w.pc("pc");
    let port = w.agent.port.to_string();
    let code = w.agent.pairing_code();
    let wrong = format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
    let pair = |code: &str| {
        w.run(
            &pc,
            &here,
            &["pair", "127.0.0.1", "--port", &port, "--code", code],
        )
    };
    for want in [
        "✗ That code is wrong. 2 tries left.\n",
        "✗ That code is wrong. 1 try left.\n",
        "✗ Too many wrong codes, so the Mac closed pairing. Run iosway-host pair on the Mac for a new code.\n",
        // The window is closed, so the right code is refused too.
        "✗ Pairing isn't open on the Mac (a code lasts 2 minutes). Run iosway-host pair on the Mac.\n",
    ] {
        let code = if want.contains("isn't open") { &code } else { &wrong };
        let out = pair(code);
        assert_eq!((out.code, out.stdout.as_str()), (1, ""), "{}", out.all());
        assert_eq!(out.stderr, want);
    }
    assert!(!pc.join("config.json").exists());
    // Not a code at all: a usage error, and no try counted.
    let out = pair("12345");
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.stderr.contains("isn't a pairing code"),
        "{}",
        out.stderr
    );
    // A new window, a new code.
    w.pair(&pc, &[]);
    assert_eq!(current_mac(&pc)["tokenKind"], "pc");
}

/// Test 4: `run ios` through the tunnel. The dev client opens
/// `http://localhost:<Mac port>`, the agent's own Metro check goes through the
/// tunnel (no warning), `iosway tunnel` shows the port, `tunnel stop` ends it.
#[test]
fn m3_run_ios_through_the_tunnel() {
    let Some(repo) = ready() else { return };
    let metro = live_metro();
    let w = tunnel_world(&repo, metro);
    let mac = w.agent.mac_port(metro);
    let pc = w.pc("pc");
    w.pair(&pc, &[]);
    let root = w.project("expo-cng", "tunnel-app");
    let m = metro.to_string();
    let tunnel = &[("IOSWAY_NETWORK", "tunnel")];
    let out = w.run_env(&pc, &root, &["run", "ios", "--metro-port", &m], tunnel);
    assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
    let all = out.all();
    assert!(
        all.contains(&format!(
            "  Metro tunnel: localhost:{mac} on the Mac → port {metro} on this PC\n  (runs in the background; iosway tunnel stop ends it)\n"
        )),
        "{all}"
    );
    for warning in [
        "didn't answer through the tunnel",
        "No tunnel from the PC",
        "can't reach Metro",
        "Metro isn't running",
        "didn't come up",
    ] {
        assert!(!all.contains(warning), "{warning}:\n{all}");
    }
    assert!(all.contains("✓ Running on the simulator"), "{all}");
    let calls = fs::read_to_string(w.tmp().join("fake-calls.jsonl")).unwrap();
    let opened = calls
        .lines()
        .filter(|l| l.contains("\"openurl\""))
        .collect::<Vec<_>>();
    assert!(
        opened
            .iter()
            .any(|l| l.contains(&format!("localhost%3A{mac}"))),
        "{opened:?}"
    );
    // The Mac's port reaches Metro on this PC.
    assert_eq!(http_status(mac, "/status"), Some(200));
    let pid = w.helper_pid(&pc).expect("the helper runs");

    // A second run uses the same helper, without the background note.
    let out = w.run_env(
        &pc,
        &root,
        &["run", "ios", "--skip-sync", "--metro-port", &m],
        tunnel,
    );
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(
        out.stdout.contains("  Metro tunnel: localhost:"),
        "{}",
        out.stdout
    );
    assert!(
        !out.stdout.contains("(runs in the background"),
        "{}",
        out.stdout
    );
    assert_eq!(w.helper_pid(&pc), Some(pid));

    let here = w.outside();
    let out = w.run(&pc, &here, &["tunnel"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        out.stdout,
        format!("Tunnel: online to Test Mac (127.0.0.1), pid {pid}\n  {mac} → {metro}  listening (Metro)\n")
    );
    let out = w.run(&pc, &here, &["tunnel", "stop"]);
    assert_eq!(
        (out.code, out.stdout.as_str()),
        (0, "Stopped the tunnel.\n"),
        "{}",
        out.all()
    );
    assert!(!pid_alive(pid));
    let out = w.run(&pc, &here, &["tunnel"]);
    assert_eq!(
        out.stdout,
        "Tunnel: not running (iosway run ios or iosway reverse starts it)\n"
    );
    let out = w.run(&pc, &here, &["tunnel", "stop"]);
    assert_eq!(out.stdout, "The tunnel isn't running.\n");
}

/// Test 5: `reverse` makes a port on this PC (an echo server) reachable on the
/// Mac, byte for byte and with half-close; then `--list` and `--remove`.
#[test]
fn m3_reverse_an_echo_server() {
    let Some(repo) = ready() else { return };
    let echo = echo_server();
    let w = tunnel_world(&repo, echo);
    let mac = w.agent.mac_port(echo);
    let pc = w.pc("pc");
    let here = w.outside();
    w.pair(&pc, &[]);
    let e = echo.to_string();
    let out = w.run(&pc, &here, &["reverse", &e]);
    assert_eq!(out.code, 0, "{}\n{}", out.all(), w.agent.log());
    assert_eq!(
        out.stdout,
        format!("✓ localhost:{mac} on the Mac now reaches localhost:{echo} on this PC.\n  (runs in the background; iosway tunnel stop ends it)\n")
    );
    assert_eq!(echo_through(mac, b"ping\n"), b"ping\n");
    let big = noise(2 * 1024 * 1024);
    assert!(echo_through(mac, &big) == big, "2 MB came back changed");

    let out = w.run(&pc, &here, &["reverse", "--list"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(out.stdout, format!("  {mac} → {echo}  listening\n"));
    let pid = w.helper_pid(&pc).expect("the helper runs");

    let out = w.run(&pc, &here, &["reverse", "--remove", &e]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        out.stdout,
        format!("✓ Removed port {echo}: localhost:{echo} on the Mac no longer reaches this PC.\n")
    );
    // No port left, so the helper ends by itself.
    assert!(eventually(Duration::from_secs(10), || !pid_alive(pid)));
    let out = w.run(&pc, &here, &["reverse", "--list"]);
    assert_eq!(
        out.stdout,
        "No tunnel ports. Add one: iosway reverse <port>\n"
    );
    let out = w.run(&pc, &here, &["reverse", "--remove", &e]);
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.stderr
            .contains(&format!("Port {echo} isn't in the tunnel")),
        "{}",
        out.stderr
    );
}

/// Test 6: unpairing this PC on the Mac ends its `logs` with the unpaired
/// message and stops its tunnel helper; `iosway unpair` then still says the
/// Mac forgot it (a 401 from DELETE /pair means just that).
#[test]
fn m3_unpaired_on_the_mac() {
    let Some(repo) = ready() else { return };
    let echo = echo_server();
    let w = tunnel_world(&repo, echo);
    let pc = w.pc("pc");
    let here = w.outside();
    w.pair(&pc, &[]);
    let out = w.run(&pc, &here, &["reverse", &echo.to_string()]);
    assert_eq!(out.code, 0, "{}", out.all());
    let pid = w.helper_pid(&pc).expect("the helper runs");
    let project = w.project("expo-cng", "unpaired-app");
    let logs = w.spawn(&pc, &project, &["logs", "-d", "iPhone 17 Pro"]);
    assert!(
        logs.wait_for("fake log line 3", Duration::from_secs(30)),
        "{}{}",
        logs.stdout(),
        logs.stderr()
    );

    let id = read_json(&pc.join("config.json"))["clientId"]
        .as_str()
        .unwrap()
        .to_string();
    // "--" first: ids from before 0.7 can start with "-".
    let out = w.agent.cli(&["unpair", "--", &id]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(out.stdout.starts_with("Unpaired "), "{}", out.stdout);

    let out = logs.wait(Duration::from_secs(15));
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.all()
            .contains("✗ This PC was unpaired on the Mac. Pair again: iosway pair"),
        "{}",
        out.all()
    );
    assert!(
        eventually(Duration::from_secs(10), || !pid_alive(pid)),
        "the helper kept running"
    );
    let out = w.run(&pc, &here, &["tunnel"]);
    assert!(
        out.stdout.starts_with("Tunnel: not running (iosway run ios or iosway reverse starts it)\n  It stopped: This PC was unpaired on the Mac."),
        "{}",
        out.stdout
    );
    let out = w.run(&pc, &here, &["devices"]);
    assert_eq!(out.code, 1, "{}", out.all());
    assert_eq!(
        out.stderr,
        "✗ This PC isn't paired with this Mac. Pair again: iosway pair\n"
    );
    // The Mac already forgot this PC: that's what `unpair` wanted.
    let out = w.run(&pc, &here, &["unpair"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        out.stdout,
        "Unpaired from Test Mac. Run iosway pair to pair again.\n"
    );
    let cfg = read_json(&pc.join("config.json"));
    assert_eq!(cfg["clientId"], id.as_str());
    assert_eq!(cfg["macs"], serde_json::json!([]), "{cfg}");
    let out = w.run(&pc, &here, &["devices"]);
    assert_eq!(
        out.stderr,
        "✗ Not paired with a Mac yet. Run: iosway pair\n"
    );
}

/// Test 7: two PCs. The Mac switches to a paired PC when the active one is
/// idle; while the active one holds `logs`, the other is told the Mac is in
/// use; `pair --force` takes it over (and ends the first PC's `logs`).
#[test]
fn m3_two_pcs() {
    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let here = w.outside();
    let (a, b) = (w.pc("a"), w.pc("b"));
    w.pair(&a, &[]);
    let out = w.pair(&b, &[]);
    assert!(
        out.stdout.contains("  The Mac was paired with "),
        "{}",
        out.stdout
    );
    let id = |pc: &Path| read_json(&pc.join("config.json"))["clientId"].clone();
    assert_eq!(w.agent.clients()["active"], id(&b));

    // B is idle: A's command makes A the active PC.
    let out = w.run(&a, &here, &["devices"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(w.agent.clients()["active"], id(&a));

    // A holds a session: B is told the Mac is in use.
    let project = w.project("expo-cng", "two-pcs-app");
    let logs = w.spawn(&a, &project, &["logs", "-d", "iPhone 17 Pro"]);
    assert!(
        logs.wait_for("fake log line 3", Duration::from_secs(30)),
        "{}{}",
        logs.stdout(),
        logs.stderr()
    );
    for args in [&["devices"][..], &["logs", "-d", "iPhone 17 Pro"]] {
        let out = w.run(&b, &project, args);
        assert_eq!(out.code, 1, "{args:?}: {}", out.all());
        assert!(
            out.stderr.starts_with("✗ This Mac is in use by ")
                && out.stderr.ends_with(
                    " right now. Run \"iosway pair --force\" on this PC to take it over.\n"
                ),
            "{args:?}: {}",
            out.stderr
        );
    }
    assert_eq!(w.agent.clients()["active"], id(&a));
    // Pairing with a code says so too (without a terminal to ask on).
    let code = w.agent.pairing_code();
    let port = w.agent.port.to_string();
    let out = w.run(
        &b,
        &here,
        &["pair", "127.0.0.1", "--port", &port, "--code", &code],
    );
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.stderr
            .ends_with(" right now. Run again with --force to take it over.\n"),
        "{}",
        out.stderr
    );

    // pair --force takes it over with B's own token, no code needed.
    let out = w.run(&b, &here, &["pair", "--force"]);
    assert_eq!(out.code, 0, "{}", out.all());
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(
        lines[0], "Paired with Test Mac at 127.0.0.1 (host 0.14.0).",
        "{}",
        out.stdout
    );
    assert!(
        lines[1].starts_with("  The Mac was paired with ")
            && lines[1].ends_with(", which is now disconnected."),
        "{}",
        out.stdout
    );
    assert!(lines[2].starts_with("  macOS "), "{}", out.stdout);
    assert_eq!(lines.len(), 3, "{}", out.stdout);
    let out = logs.wait(Duration::from_secs(15));
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.stdout.contains("✗ This Mac was paired with "),
        "{}",
        out.all()
    );
    assert_eq!(w.agent.clients()["active"], id(&b));
    let out = w.run(&b, &here, &["devices"]);
    assert_eq!(out.code, 0, "{}", out.all());
}

// ---------------------------------------------------------------------------
// M5: iosway mcp
// ---------------------------------------------------------------------------

/// `iosway mcp` as an agent runs it: stdio piped, one JSON-RPC message per
/// line. Metro is a test listener that already answers on the port, so it's
/// the user's ("yours") and nothing starts `expo`. The fake tools don't serve
/// idb_companion's gRPC, so the screen tools fail with an idb_companion error.
#[test]
fn mcp_runs_the_app_and_answers_only_json_rpc() {
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;

    let Some(repo) = ready() else { return };
    let w = World::new(&repo);
    let pc = w.pc("pc");
    w.pair(&pc, &[]);
    let root = w.project("expo-cng", "agent-app");
    let metro = live_metro().to_string();
    let mut cmd = w.command(&pc, &root, &["mcp", "--metro-port", &metro], &[]);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn iosway mcp");
    let mut stdin = child.stdin.take().unwrap();
    let err = Arc::new(Mutex::new(Vec::new()));
    let err_reader = collect(child.stderr.take().unwrap(), err.clone());
    let (tx, rx) = mpsc::channel::<String>();
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
            let _ = tx.send(line);
        }
    });
    let stderr = || String::from_utf8_lossy(&err.lock().unwrap()).into_owned();

    let mut lines = Vec::new();
    let mut ask = |id: i64, method: &str, params: Value| -> Value {
        let msg =
            serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        let line = rx
            .recv_timeout(COMMAND_TIMEOUT)
            .unwrap_or_else(|_| panic!("no answer to {method}\n--- stderr\n{}", stderr()));
        lines.push(line.clone());
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    };
    let tool = |r: &Value| -> (bool, String) {
        let r = &r["result"];
        let text = r["content"][0]["text"].as_str().unwrap_or_default();
        (r["isError"] == true, text.to_string())
    };

    let init = ask(
        1,
        "initialize",
        serde_json::json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "e2e", "version": "0" } }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "iosway");
    let list = ask(2, "tools/list", serde_json::json!({}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 24);

    let (is_err, text) = tool(&ask(
        3,
        "tools/call",
        serde_json::json!({ "name": "app_status", "arguments": {} }),
    ));
    assert!(!is_err, "{text}");
    let status: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(status["mac"]["reachable"], true, "{status}");
    assert_eq!(status["metro"]["running"], true, "{status}");
    assert_eq!(status["metro"]["ours"], false, "{status}");

    let (is_err, text) = tool(&ask(
        4,
        "tools/call",
        serde_json::json!({ "name": "run_app", "arguments": {} }),
    ));
    assert!(!is_err, "{text}\n{}\n{}", stderr(), w.agent.log());
    let run: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(run["ok"], true, "{run}");
    assert_eq!(run["metro"], "yours", "{run}");
    assert!(
        run["steps"].to_string().contains("Launching"),
        "the run's output goes into the result: {run}"
    );

    let (is_err, text) = tool(&ask(
        5,
        "tools/call",
        serde_json::json!({ "name": "describe_ui", "arguments": {} }),
    ));
    assert!(is_err, "{text}");
    assert!(text.contains("idb_companion"), "{text}");

    // stdout held nothing but the answers, each a JSON-RPC message.
    drop(stdin);
    let end = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > end {
            kill_tree(&mut child);
            panic!("iosway mcp didn't exit after stdin closed\n{}", stderr());
        }
        thread::sleep(Duration::from_millis(20));
    };
    let _ = err_reader.join();
    lines.extend(rx.try_iter());
    assert_eq!(lines.len(), 5, "{lines:#?}");
    for l in &lines {
        let v: Value = serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l:?}"));
        assert_eq!(v["jsonrpc"], "2.0", "{l}");
    }
    assert_eq!(status.code(), Some(0), "{}", stderr());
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
        slash_tmp_paths("at <TMP>\\a\\b.png and C:\\x <TMP>/c\n"),
        "at <TMP>/a/b.png and C:\\x <TMP>/c\n"
    );
    assert_eq!(
        mask_machine("macOS 26.0, Xcode 26.0, 17 GB RAM\n✓ Host on macOS (x64)\n"),
        "macOS 26.0, Xcode 26.0, # GB RAM\n✓ Host on macOS (<ARCH>)\n"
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

// ---------------------------------------------------------------------------
// Several Macs (`macs`, `macs use`, `unpair <name>`)
// ---------------------------------------------------------------------------

/// Two Macs, "Studio" then "Mac mini", paired from one PC (in `studio`'s
/// folder), so "Mac mini" is current.
fn two_macs(repo: &Path) -> (World, World, PathBuf) {
    let studio = World::named(repo, &[], "Studio");
    let mini = World::named(repo, &[], "Mac mini");
    let pc = studio.pc("pc");
    let out = studio.pair(&pc, &[]);
    assert!(!out.stdout.contains("Now using"), "{}", out.stdout);
    let out = mini.pair(&pc, &[]);
    assert!(
        out.stdout.ends_with("Now using Mac mini.\n"),
        "{}",
        out.stdout
    );
    (studio, mini, pc)
}

#[test]
fn macs_lists_current_first() {
    let Some(repo) = ready() else { return };
    let (studio, mini, pc) = two_macs(&repo);
    let here = studio.outside();
    let out = studio.run(&studio.pc("none"), &here, &["macs"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(out.stdout, "No Macs paired yet. Run iosway pair.\n");
    let out = studio.run(&pc, &here, &["macs"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        strip_ansi(&out.stdout),
        format!(
            "● Mac mini  {}  127.0.0.1:{}\n○ Studio    {}  127.0.0.1:{}\n",
            format_host_id(&mini.agent.agent_id()),
            mini.agent.port,
            format_host_id(&studio.agent.agent_id()),
            studio.agent.port
        )
    );
}

#[test]
fn macs_use_switches_and_devices_uses_it() {
    let Some(repo) = ready() else { return };
    let (studio, mini, pc) = two_macs(&repo);
    let here = studio.outside();
    let out = studio.run(&pc, &here, &["macs", "use", "studio"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(strip_ansi(&out.stdout), "Now using Studio.\n");
    // With Mac mini gone, `devices` still works: it asks Studio.
    mini.agent.kill();
    let out = studio.run(&pc, &here, &["devices"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert!(out.stdout.contains("iPhone 17 Pro"), "{}", out.stdout);
}

#[test]
fn macs_use_unknown_name_is_exit_1() {
    let Some(repo) = ready() else { return };
    let (studio, _mini, pc) = two_macs(&repo);
    let out = studio.run(&pc, &studio.outside(), &["macs", "use", "Laptop"]);
    assert_eq!(out.code, 1, "{}", out.all());
    assert!(
        out.stderr.starts_with("✗ No paired Mac called Laptop."),
        "{}",
        out.stderr
    );
    assert_eq!(current_mac(&pc)["macName"], "Mac mini");
}

#[test]
fn unpair_by_name_keeps_the_other() {
    let Some(repo) = ready() else { return };
    let (studio, mini, pc) = two_macs(&repo);
    let here = studio.outside();
    let out = studio.run(&pc, &here, &["unpair", "Studio"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        strip_ansi(&out.stdout),
        "Unpaired from Studio. Run iosway pair to pair again.\n"
    );
    let cfg = read_json(&pc.join("config.json"));
    let macs = cfg["macs"].as_array().unwrap();
    assert_eq!(macs.len(), 1, "{cfg}");
    assert_eq!(current_mac(&pc)["macName"], "Mac mini");
    let out = studio.run(&pc, &here, &["devices"]);
    assert_eq!(out.code, 0, "{}", out.all());
    // No name: the current one, as before.
    let out = studio.run(&pc, &here, &["unpair"]);
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        strip_ansi(&out.stdout),
        "Unpaired from Mac mini. Run iosway pair to pair again.\n"
    );
    drop(mini);
}

/// Plain `iosway` starts the server only at a terminal; from a script or a
/// pipe it prints the help, in any folder (no host needed).
#[test]
fn plain_iosway_without_a_terminal_prints_help() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_iosway"));
    clean_env(&mut cmd);
    let out = cmd
        .env("IOSWAY_CLIENT_HOME", home.path())
        .current_dir(home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("iosway "), "{text}");
    assert!(text.contains("iosway pair"), "{text}");
}
