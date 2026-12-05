# M5 round 2, plan 3: agents in the app (implementation plan)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `iosway mcp` works through the iosway app. It finds the running app through `app.json`, or starts it with `iosway-agent start` and waits for it. It lists sessions, attaches to one, or starts one. Every tool acts on the attached session's Mac, simulator, project and Metro. `run_app` hands its Metro to the session directly, with no popup, and runs through the app's own run path. The app shows the agent: an AI badge on the tab and in the left panel, a banner ("<client> is using this session") with a **Stop** button, and a dot that fades where the agent taps. Stop cancels the agent's call in flight. The agent's next call then returns, once, "The user pressed Stop in iosway at HH:MM …", and after that it carries on normally.

**Architecture:**
- A new `iosway_core::app_link` holds everything both sides share:
  - `app.json` (port, random token, pid; 0600 on Unix)
  - the JSON-lines messages
  - the app's TCP server on `127.0.0.1:0` (`serve`)
  - the agent's client (`AppLink`)
  - a `FakeApp` for the CLI's tests
- The app (`desktop/`) binds the endpoint at start, on `sh.rt`. Server events reach the window thread as `UiEvent::Agent`. A new `gpu/agents.rs` keeps the agents and their attachments, and the existing `App` methods answer them: `start_on`, `pending`, `start_run`/`on_run_done`, `stop_session`.
- `iosway mcp` still runs every tool against the host itself (spec "Who runs agent tools"). It uses the attached session's Mac (`ensure_ready_for`) and its simulator's UDID, and asks the app only for coordination: list, attach, start, Metro handoff, run, action points. Stop arrives on the same connection.
- `run_app` and the relaunch fallback run through the app's `start_run`, not the agent's own `run_ios` (see "Calls made" 1). This keeps the session's output panel, its `running` flag and its Metro state correct, and Stop leaves the run to finish on its own.

**Tech Stack:** Rust: `crates/core`, `crates/cli`, and `desktop/` (winit + wgpu + egui 0.38), with tokio (already a dependency everywhere, already with `net` and `io-util` in core). No host (Node) changes.

**Spec:** `docs/superpowers/specs/2026-12-05-m5-round2-one-app-many-sessions-design.md`. This plan covers phase 2 "Agents in the app":
- goals 5, 6 and 7
- Approaches pick A
- "How (decided)": "Who runs agent tools"
- the calls "No sessions yet", "Stop during `run_app`" and "Agent's project vs the session's"

Plan 4 covers `pull_file` and the "Connect an AI agent" button.

## Global Constraints

- Tests never touch port 7878, `~/.iosway`, `~/.config/iosway`, `~/Library/LaunchAgents` or `~/.local/bin`. Use temp `ConfigStore::at(tempdir)` / `IOSWAY_CLIENT_HOME`, test hosts on 7979/7980, core's `support::MockAgent`, the CLI's `mcp::tools::tests::mock_agent`, and `app_link::fake::FakeApp`, all on ephemeral ports.
- No test starts the real app:
  - Unit tests always run a `FakeApp`, or call `find_or_start` with a fake `start` closure.
  - The mcp e2e sets `IOSWAY_AGENT_EXE` to the harmless exe that `start_and_view_open_the_app_off_windows` already uses, so a broken link can never launch `target/debug/iosway-agent`.
  - No screen capture.
- No new crates and no new Cargo features. `serde` derives are added to `run_ios::{Style, RunLine}` (core already depends on serde).
- No back-compat. `iosway mcp` without a reachable app is an error with instructions. There is no second, app-less code path (see "Calls made" 3). The tool count goes from 24 to 27.
- Font seam (another session is changing desktop fonts):
  - No task edits `desktop/src/gpu/render.rs` (`Fonts::new`, `Fonts::attrs`, `Font`, `Font::px`).
  - No task adds or changes egui font setup.
  - `viewer.rs` keeps `let ctx = egui::Context::default();` and `ui::theme(&ctx, theme.dark);` verbatim in `View::new`, which stays the only place an app window's egui context is made.
  - `chrome.rs` gains only a dot drawn with `sc.round` / `sc.stroke` (no `Font` use, no size change).
  - The new egui text (badge, banner) uses `RichText` / `FontId::proportional` sizes as `app_ui.rs` already does.
- Leave the untracked `signpath-application.md` alone.
- Commit after each task. Messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No push, no tag.
- Before each commit:
  - Core and CLI tasks: `cargo build && cargo test -p iosway-core -p iosway-cli`.
  - Desktop tasks: `cargo test && cargo check` in `desktop/`.

## Review Focus

1. **Only this user, only this machine.**
   - The endpoint binds `127.0.0.1` only. `app.json` is mode 0600 on Unix, even when it overwrites an older file.
   - A connection whose first line isn't a `hello` with the right token, sent within 5 s, is closed with nothing written to it.
   - Pinned by `endpoint_binds_loopback_only`, `app_file_is_private_and_round_trips` and `wrong_token_is_closed_without_a_reply` (Task 1).
2. **Stop.**
   - The call in flight returns at once, with the cancel text.
   - The next call returns the spec's "Nothing was done" text exactly once. The call after that runs normally.
   - Stop pressed while the agent is idle errors the next call once.
   - The app's run is not cancelled.
   - Pinned by `stop_cancels_the_call_and_the_next_call_errors_once` and `stop_while_idle_errors_the_next_call_once` (Task 4).
3. **Which session a call uses.**
   - Exactly one session and none attached: attach it.
   - Several: an error that lists them.
   - None: start one (never under `--read-only`).
   - A session stopped by the person, or an app that was closed and reopened, keeps erroring until `attach_session` / `start_session`. It is never silently replaced.
   - Pinned by `session_rules` (Task 2) and `a_stopped_session_is_never_silently_replaced` (Task 3).
4. **`run_app` through the app.**
   - The Metro is handed to the session before Metro starts, so the popup never asks about it.
   - Another project's session is refused.
   - The run's lines and result come back from the app's run.
   - Pinned by `run_app_hands_the_metro_then_runs_through_the_app` and `run_app_refuses_another_projects_session` (Task 3), and by `a_session_metro_is_never_asked_about` (Task 5).
5. **Finding or starting the app.**
   - A dead pid or a refused port counts as no app.
   - With no app, `iosway mcp` starts it once and waits up to 15 s, then gives a clear error.
   - It never prints to stdout.
   - Pinned by `a_stale_app_file_counts_as_no_app` (Task 1), `waits_for_the_app_then_gives_up` and `a_late_app_is_found_within_the_wait` (Task 2).

## Order and parallelism

- **Task 1** (core `app_link`) comes first. Everything else uses it.
- **Wave A** (after Task 1), two chains in parallel; they share no files:
  - CLI chain, sequential (all in `crates/cli/src/mcp/`): **Task 2**, then **Task 3**, then **Task 4**.
  - Desktop chain:
    - **Task 5** (`gpu/agents.rs`, `gpu/mod.rs`, `gpu/session.rs`, `core/ui.rs`) and **Task 6** (`gpu/app_ui.rs`, `gpu/chrome.rs`) run in parallel.
    - Then **Task 7** (wiring; `viewer.rs` and `gpu/mod.rs`; needs 5 and 6).
- **Task 8** (docs, real-machine checklist) comes last, after both chains.

---

### Task 1: `iosway_core::app_link`: `app.json`, messages, server, client, fake app

**Files:**
- Create `crates/core/src/app_link.rs` and add `pub mod app_link;` in `crates/core/src/lib.rs`.
- Modify `crates/core/src/config.rs`. Extract the 0600 write from `ConfigStore::write` into `pub(crate) fn write_private(path: &Path, text: &str) -> Result<()>`. It creates the folder, opens with `.mode(0o600)`, and also calls `set_permissions(0o600)` on Unix, so an older file with a looser mode is tightened. `write` calls it.
- Modify `crates/core/src/run_ios.rs`:
  - `#[derive(Serialize, Deserialize)]` on `Style` (`#[serde(rename_all = "lowercase")]`) and `RunLine`.
  - Add `run_reply` (below).
- Test: in-file `#[cfg(test)]` in `app_link.rs` (tokio tests, temp `ConfigStore::at`).

**Interfaces (Produces, `iosway_core::app_link`):**

```rust
pub const APP_FILE: &str = "app.json";
/// The server waits this long for the hello; the client this long for the welcome.
pub const HELLO_WAIT: Duration = Duration::from_secs(5);
pub const APP_CLOSED: &str = "iosway was closed.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFile { pub port: u16, pub token: String, pub pid: u32 }
pub fn app_file(store: &ConfigStore) -> PathBuf;                       // <store.dir()>/app.json
pub fn write_app_file(store: &ConfigStore, f: &AppFile) -> Result<()>; // config::write_private
pub fn read_app_file(store: &ConfigStore) -> Option<AppFile>;          // None: missing or unreadable
pub fn remove_app_file(store: &ConfigStore, pid: u32);                 // only when the file's pid is `pid`
// The token is config::new_client_id() (16 random bytes, base64url); no new helper.

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: u64, pub mac: String /* config::key */, pub mac_name: String,
    pub udid: String, pub simulator: String,
    pub project: Option<PathBuf>, pub metro_port: Option<u16>, pub mac_port: Option<u16>,
    pub agents: Vec<String>, // client names attached
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ToApp {
    Hello { token: String, client: String },
    List,
    Attach { session: u64 },
    Start { mac: Option<String> /* name or key; None: the current Mac */, device: Option<String> },
    Metro { session: u64, port: u16, root: PathBuf },
    Run { session: u64, rebuild: bool, relaunch: bool },
    Action { session: u64, kind: String, x: Option<f64>, y: Option<f64> }, // points; no reply
}
/// A line from the agent: a request carries an id, Hello and Action don't.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope { #[serde(default, skip_serializing_if = "Option::is_none")] pub id: Option<u64>, #[serde(flatten)] pub msg: ToApp }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ToAgent { Welcome, Reply(Reply), Stop { session: u64, at: String /* "14:02" */ } }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub sessions: Option<Vec<SessionInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub session: Option<SessionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub run: Option<RunReply>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunReply { pub ok: bool, pub lost: bool, pub error: Option<String>, pub tail: Vec<String>,
    pub mac_port: Option<u16>, pub lines: Vec<RunLine> }
/// Ok(Some(o)) → ok/error/tail from o.done, mac_port; Ok(None) → lost; Err(e) → ok false, error e.to_string(), tail e.tail(). `lines` empty.
pub fn run_reply(r: &Result<Option<RunOutcome>>) -> RunReply;
/// "1: iPhone 17 on Mac mini (my-app, Metro :8081, used by claude-code)" per line; "(no sessions)" when empty.
pub fn describe(sessions: &[SessionInfo]) -> String;

// The app's side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)] pub struct AgentId(pub u64);
pub type AgentTx = tokio::sync::mpsc::UnboundedSender<ToAgent>;
#[derive(Debug)]
pub enum ServerEvent {
    Joined { agent: AgentId, client: String, tx: AgentTx },
    Message { agent: AgentId, id: Option<u64>, msg: ToApp }, // never Hello
    Left { agent: AgentId },
}
pub async fn bind() -> std::io::Result<tokio::net::TcpListener>; // 127.0.0.1:0, nothing else
/// Accepts agents until the listener fails. A connection must send a Hello with `token` within
/// HELLO_WAIT, else it's closed with nothing written. A bad line after the hello also closes it.
/// Joined is sent after the Welcome is written; Left when the connection ends (only after a Joined).
pub async fn serve(listener: tokio::net::TcpListener, token: String, on: impl Fn(ServerEvent) + Send + Sync + 'static);

// The agent's side.
pub struct AppLink { /* writer task's tx, pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>, next id, stop watch, closed flag */ }
impl AppLink {
    /// None when no app answers: no app.json, its pid not alive, the port refusing,
    /// or no Welcome within HELLO_WAIT (a wrong token is closed by the app).
    pub async fn connect(store: &ConfigStore, client: &str, pid_alive: impl Fn(u32) -> bool) -> Option<AppLink>;
    pub async fn request(&self, msg: ToApp) -> Result<Reply>; // Err(Error::Other(APP_CLOSED)) once closed
    pub fn send(&self, msg: ToApp);                          // fire and forget (Action)
    /// (count, at) of Stops received so far; starts at (0, "").
    pub fn stops(&self) -> tokio::sync::watch::Receiver<(u64, String)>;
    pub fn is_closed(&self) -> bool;
}

// Tests of the CLI (unit and e2e) talk to this instead of the real app.
#[doc(hidden)]
pub mod fake {
    pub type RunFn = Arc<dyn Fn(SessionInfo, bool /*rebuild*/, bool /*relaunch*/)
        -> Pin<Box<dyn Future<Output = RunReply> + Send>> + Send + Sync>;
    pub struct FakeApp { pub port: u16, /* state, its thread + runtime */ }
    impl FakeApp {
        /// Serves on its own thread and runtime, and writes app.json (this process's pid) in `store`.
        /// List/Attach/Start/Metro/Run are answered as the app does (Metro sets only when the session has none;
        /// Start adds id max+1 on `mac` or the first session's Mac, simulator = device or "iPhone 17").
        /// Run: `run` or a default ok reply with one line "▸ Launching".
        pub fn start(store: &ConfigStore, sessions: Vec<SessionInfo>, run: Option<RunFn>) -> FakeApp;
        pub fn seen(&self) -> Vec<ToApp>;            // every message after the hellos, in order
        pub fn sessions(&self) -> Vec<SessionInfo>;
        pub fn press_stop(&self, session: u64, at: &str); // as the banner's Stop: to agents attached to it
        pub fn remove_session(&self, id: u64);       // as Stop session
    }
}
```

Wire examples, pinned by `wire_shapes` (one JSON object per line, `\n`-terminated):

```text
→ {"t":"hello","token":"…","client":"claude-code"}            ← {"t":"welcome"}
→ {"id":1,"t":"list"}                                         ← {"t":"reply","id":1,"sessions":[{"id":1,"mac":"…","macName":"Mac mini","udid":"UDID-1","simulator":"iPhone 17","project":"/p/app","metroPort":8081,"macPort":18081,"agents":["claude-code"]}]}
→ {"id":2,"t":"attach","session":3}                           ← {"t":"reply","id":2,"session":{…}}   gone: {"t":"reply","id":2,"sessions":[…]}
→ {"id":3,"t":"start","mac":null,"device":"iPad Air"}         ← {"t":"reply","id":3,"session":{…}}   or {"t":"reply","id":3,"error":"No simulator matches \"iPad Air\"."}
→ {"id":4,"t":"metro","session":3,"port":8081,"root":"/p/app"} ← {"t":"reply","id":4,"session":{…}}
→ {"id":5,"t":"run","session":3,"rebuild":false,"relaunch":false}
                                                              ← {"t":"reply","id":5,"run":{"ok":true,"lost":false,"error":null,"tail":[],"macPort":18081,"lines":[{"style":"cyan","text":"▸ Syncing"}]}}
→ {"t":"action","session":3,"kind":"tap","x":120.5,"y":300.0}  (no reply)
← {"t":"stop","session":3,"at":"14:02"}
```

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn app_file_is_private_and_round_trips() {
    let (_d, store) = temp_store();
    #[cfg(unix)] { std::fs::write(app_file(&store), "{}").unwrap(); set_mode(app_file(&store), 0o644); }
    let f = AppFile { port: 50123, token: "t0k".into(), pid: 42 };
    write_app_file(&store, &f).unwrap();
    assert_eq!(read_app_file(&store), Some(f));
    #[cfg(unix)] assert_eq!(mode(app_file(&store)) & 0o777, 0o600); // tightened, not kept at 0644
}
#[test] fn remove_app_file_leaves_another_apps_file() { /* write pid 42; remove(.., 7) → still there; remove(.., 42) → gone */ }
#[test] fn wire_shapes() { /* serde_json::to_string of each line above == the text; from_str back == the value */ }
#[tokio::test] async fn endpoint_binds_loopback_only() { assert_eq!(bind().await.unwrap().local_addr().unwrap().ip(), Ipv4Addr::LOCALHOST); }
#[tokio::test] async fn wrong_token_is_closed_without_a_reply() {
    // serve(bind, "right") with `on` pushing into a Vec; raw TcpStream writes {"t":"hello","token":"wrong","client":"x"}\n
    // → read_to_end gives 0 bytes; `on` saw nothing. Same for a first line that isn't a hello, and for silence (HELLO_WAIT, paused clock).
}
#[tokio::test] async fn requests_get_their_replies_and_stops_arrive() {
    // serve with `on` answering Message{id: Some(n), msg: List} via the Joined tx with Reply{id: n, sessions: Some(vec![info(1)])};
    // write_app_file; AppLink::connect(store, "claude-code", |_| true) → Some; Joined.client == "claude-code"
    // two requests at once (join!) each get their own reply; tx.send(Stop{session:1, at:"14:02"}) → stops().borrow() == (1, "14:02")
    // dropping the server's side → request(..) Err with APP_CLOSED, is_closed()
}
#[tokio::test] async fn a_stale_app_file_counts_as_no_app() {
    // no file → None; file with pid_alive = |_| false → None; live pid but a closed port (closed_port()) → None
}
#[test] fn run_reply_from_each_outcome() { /* Ok(Some(done ok, mac_port 18081)) → ok, macPort; Ok(None) → lost; Err(Other("boom")) → !ok, error "boom" */ }
#[test] fn describe_lists_each_session() { /* two infos → two lines in the pinned shape; [] → "(no sessions)" */ }
#[tokio::test] async fn fake_app_answers_as_the_app_does() { /* Start adds id 2; Metro sets once and keeps the first root; press_stop reaches only the attached agent */ }
```

- [ ] **Step 2: Run** `cargo test -p iosway-core app_link`. Expected: FAIL to compile (no module).
- [ ] **Step 3: Implement.**
  - The server and the client are each one `tokio::io::BufReader::lines()` loop plus one writer task fed by an unbounded channel.
  - The token is compared with `==`; add `// ponytail: plain compare; the endpoint is loopback-only and the file is 0600`.
  - `AppLink`'s reader routes `Reply` by id to its oneshot, bumps the stop watch on `Stop`, and on EOF sets `closed` and drops every pending sender.
  - `FakeApp` uses `serve` itself, so the fake and the app share the framing.
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`. Expected: all pass.
- [ ] **Step 5: Commit** `core: app_link, the app's local endpoint and app.json that agents find it by`.

### Task 2: `iosway mcp` finds or starts the app and picks a session

**Files:**
- Create `crates/cli/src/mcp/app.rs` (`mod app;` in `mcp/mod.rs`).
- Modify `crates/cli/src/cmd/mod.rs`. Add `ready_for` next to `ready_with`.
- Test: in-file tests in `mcp/app.rs`.

**Interfaces:**
- Consumes: `app_link::{AppLink, SessionInfo, describe, fake::FakeApp}`; `cmd::view::agent_exe`; `platform::{pid_alive, spawn_detached}`; `pairing::ensure_ready_for`.
- Produces:

```rust
// crates/cli/src/cmd/mod.rs
pub(crate) async fn ready_for(store: &ConfigStore, mac: &str /* key */, sink: &mut Sink<'_>) -> Result<Config>;
// crates/cli/src/mcp/app.rs
pub const APP_WAIT: Duration = Duration::from_secs(15);
const APP_POLL: Duration = Duration::from_millis(100);
/// `iosway-agent start`, detached, no output (stdout is the MCP channel).
pub fn start_app() -> Result<()>; // spawn_detached(&agent_exe()?, &["start"], None)
/// The running app; else `start()` once and AppLink::connect every APP_POLL for up to `wait`.
pub async fn find_or_start(store: &ConfigStore, client: &str, wait: Duration, start: impl FnOnce() -> Result<()>) -> Result<AppLink>;
#[derive(Clone, Debug, PartialEq)]
pub enum Attached { None, To(SessionInfo), Gone(String /* the error to repeat */) }
#[derive(Debug, PartialEq)]
pub enum Pick { Use(u64), Start, Error(String) }
/// Attached::None only: one session → Use; none → Start (or Error under read-only); several → Error listing them.
pub fn pick(sessions: &[SessionInfo], can_start: bool) -> Pick;
pub fn gone_text(was: &SessionInfo, why: &str, now: &[SessionInfo]) -> String;
pub fn same_project(a: &Path, b: &Path) -> bool; // canonicalize both (else as given); case-insensitive on Windows
```

Pinned texts:
- no app:

  ```text
  iosway didn't open within 15 s, and iosway mcp works through it. Open it with `iwa start` (it needs a desktop session) and try again.
  ```

  followed by `\n  <why>` when `start()` failed.
- several:

  ```text
  iosway has 2 sessions. Pick one with attach_session {id}:
  <describe>
  ```

- read-only with none:

  ```text
  iosway has no sessions, and --read-only can't start one. Start one in the iosway app (New session).
  ```

- gone (`why` is "was stopped in iosway" or "is gone: iosway was closed"):

  ```text
  The session you were using (<simulator> on <mac_name>) <why>. Sessions now:
  <describe>
  Call attach_session {id} or start_session.
  ```

- [ ] **Step 1: Write the failing tests.**

```rust
#[tokio::test] async fn find_or_start_uses_a_running_app_without_starting_one() {
    let (_d, store) = temp_store(); let _app = FakeApp::start(&store, vec![info(1)], None);
    find_or_start(&store, "t", APP_WAIT, || panic!("started")).await.unwrap();
}
#[tokio::test] async fn waits_for_the_app_then_gives_up() {
    let started = Cell::new(0);
    let e = find_or_start(&store, "t", Duration::from_millis(300), || { started.set(started.get() + 1); Ok(()) }).await.unwrap_err();
    assert_eq!(started.get(), 1); assert!(e.to_string().contains("iwa start"), "{e}");
    // start() failing: its error is in the text, and no waiting (returns well under 300 ms)
}
#[tokio::test] async fn a_late_app_is_found_within_the_wait() { /* start() spawns a thread that FakeApp::start's after 200 ms → Ok within 1 s */ }
#[test] fn session_rules() {
    assert_eq!(pick(&[info(4)], true), Pick::Use(4));
    assert_eq!(pick(&[], true), Pick::Start);
    assert!(matches!(pick(&[], false), Pick::Error(t) if t.contains("--read-only")));
    assert!(matches!(pick(&[info(1), info(2)], true), Pick::Error(t) if t.contains("attach_session") && t.contains("1: ") && t.contains("2: ")));
}
#[test] fn gone_text_names_the_session_and_lists_the_rest() { /* pinned shape */ }
#[test] fn same_project_compares_canonical_paths() { /* tempdir vs tempdir/./ → true; two dirs → false; on Windows upper/lower → true */ }
```

- [ ] **Step 2: Run** `cargo test -p iosway-cli mcp::app`. Expected: FAIL (no module).
- [ ] **Step 3: Implement.**
  - `find_or_start` tries `connect` first, then calls `start()` once. A `start()` error returns at once.
  - It never writes to stdout. Notes go to stderr only (`"Opening iosway…"`).
  - `pid_alive` is `platform::pid_alive`.
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`. Expected: pass.
- [ ] **Step 5: Commit** `mcp: find or start the iosway app and pick a session`.

### Task 3: Tools act on the attached session; `list_sessions`, `attach_session`, `start_session`; `run_app` through the app

**Files:**
- Modify `crates/cli/src/mcp/tools.rs`:
  - New fields on `Tools`.
  - `client` per session.
  - The three new tools.
  - Device rules.
  - `run_app` / `relaunch` through the app.
  - Action points.
  - `READ_ONLY` gains `list_sessions` and `attach_session`.
  - `read_native` uses `ready_for`.
- Modify `crates/cli/src/mcp/mod.rs`. `initialize` stores `params.clientInfo.name` in `tools.client_name`, and the tool-list assertions change.
- Modify `crates/cli/src/mcp/metro.rs`. `OwnedMetro` remembers its port; `ensure_metro(root, port)` treats an owned Metro on another port as not this one.
- Test:
  - in-file tests in `tools.rs`. `paired()` now also starts a `FakeApp` with one session on that Mac and returns `(Home, Tools)`, where `struct Home { dir: TempDir, pub app: FakeApp }` and `fn path()`.
  - `mod.rs` tests (24 → 27 names, read-only 7 → 9).
  - `crates/cli/tests/e2e.rs` `mcp_runs_the_app_and_answers_only_json_rpc`.

**Interfaces:**
- Consumes: Task 2 (`find_or_start`, `start_app`, `APP_WAIT`, `Attached`, `pick`, `gone_text`, `same_project`, `ready_for`); `app_link::{ToApp, Reply, RunReply, SessionInfo, describe}`.
- Produces:

```rust
pub(super) struct Tools { /* existing, minus `device` as the target */
    pub(super) client_name: String,        // from initialize; "An AI agent" until then
    link: Option<AppLink>, attached: Attached,
    device: Option<String>,                // --device: only for a session this server starts
    /* … */ }
impl Tools {
    /// The session for this call: (re)connects the link (a new app turns To(s) into Gone),
    /// re-sends Attach for To(s) (fresh metro/ports; no session in the reply → Gone),
    /// else pick(): Use → Attach, Start → Start{mac: None, device: self.device}, Error → Err.
    async fn session(&mut self) -> Result<SessionInfo>;
    async fn client_for(&self, s: &SessionInfo) -> Result<Client>; // ready_for(store, &s.mac) + with_caller("mcp")
}
```

New tools (descriptions pinned in `all_tools()`, placed first, before `app_status`):

```text
list_sessions   — "The iosway app's sessions (one Mac and one simulator each): id, Mac, simulator, project, Metro port, attached agents, and which one this server uses."  {}
attach_session  — "Use session id for every later call (from list_sessions)."  { id: number } required ["id"]
start_session   — "Start a new session in the iosway app (a new tab) and use it: on mac (name, default the current Mac) with device (simulator name or UDID, default a free one)."  { mac?: string, device?: string }
```

Rules:
- `app_status` and `list_devices` never start a session. `app_status` adds `"session": <info|null>` and `"sessions": <count>`. Without a session, `list_devices` uses the current Mac (`ready_with`).
- `run_app {device}` or `boot_device {device}` naming a simulator other than the session's is an error: `This session uses <simulator>. To work on <device>, call start_session {"device": "<device>"}.` Matching is by UDID, else by name, case-insensitive.
- `run_app`, in order:
  1. `s = session()`
  2. `root`
  3. `Metro { session, port: s.metro_port.unwrap_or(self.metro_port), root }`. The app sets it only when the session has none.
  4. If the reply's `project` isn't `same_project(root)`, refuse with: `This session runs <project> (Metro :<port>), not <root>. Use start_session for a new session, or attach_session to one with this project; iosway never replaces another project's Metro.`
  5. `ensure_metro(root, reply port)`
  6. `Run { session, rebuild, relaunch: false }`
  7. The result JSON is unchanged (`ok`, `steps(&run.lines)`, `errors` = error + tail, `metro`, `screen`) plus `"session": id`.
  8. An `error` reply (busy, no project) is a tool error. `lost: true` is a tool error with the lines.
- `relaunch()` sends `Run { relaunch: true }`. The app maps that to `skip_sync`.
- After a successful `tap`, `long_press` or `swipe`, send `Action { kind, x, y }`:
  - the args' `x`/`y` when given
  - else the returned element's frame centre
  - for a swipe, its start point
  - `type_text`, `scroll` and `press_button` send their kind with no point.

- [ ] **Step 1: Write the failing tests** (FakeApp plus `mock_agent`):

```rust
#[tokio::test] async fn the_first_call_attaches_the_only_session() {
    let (home, mut tools) = paired(mock_agent(four));
    tools.call("describe_ui", &json!({})).await;
    assert_eq!(home.app.seen()[..2], [ToApp::List, ToApp::Attach { session: 1 }]);
}
#[tokio::test] async fn several_sessions_need_attach_session() { /* 2 sessions → tap isError, text lists both; attach_session {id:2} → ok; tap → mock saw device "UDID-2" */ }
#[tokio::test] async fn no_sessions_starts_one_on_the_current_mac() { /* FakeApp with []; Tools device Some("iPad Air") → seen has Start{mac: None, device: Some("iPad Air")} */ }
#[tokio::test] async fn read_only_never_starts_a_session() { /* read_only, [] → describe_ui isError "--read-only"; no Start seen */ }
#[tokio::test] async fn a_stopped_session_is_never_silently_replaced() {
    // attached to 1, app also has 2; app.remove_session(1) → next call isError "was stopped in iosway" and lists 2;
    // the call after that errors the same (no Attach{2}); attach_session{2} → normal
}
#[tokio::test] async fn tools_use_the_sessions_mac_and_simulator() {
    // two Macs paired, current = A (closed port); the session is on B (mock) → describe_ui reaches B with device "UDID-1"
}
#[tokio::test] async fn run_app_hands_the_metro_then_runs_through_the_app() {
    // live_metro-style listener on a free port as --metro-port; session without Metro
    // seen: [.., Metro{session:1, port, root}, Run{session:1, rebuild:false, relaunch:false}] in that order;
    // result ok, steps contain "Launching" (the fake's line), metro "yours"
}
#[tokio::test] async fn run_app_refuses_another_projects_session() { /* session.project = /other → isError text pinned; no Run seen */ }
#[tokio::test] async fn taps_tell_the_app_where() { /* tap {x:10,y:20} → Action{kind:"tap", x:Some(10.), y:Some(20.)}; tap {label} → the element's frame centre */ }
#[tokio::test] async fn a_device_other_than_the_sessions_points_to_start_session() { /* boot_device {device:"iPad"} → isError "call start_session" */ }
```

  - Update `a_session_answers_every_request_in_json_lines` (27 names, the three new ones first) and `read_only_lists_the_looking_tools_and_refuses_the_rest` (9 names).
  - e2e: `FakeApp::start(&ConfigStore::at(&pc), vec![info on key(paired cfg)], Some(run))`, where `run` calls `iosway_core::run_ios::run_ios(&store, Some(&mac), &root, IosOptions { device: Some(udid), metro_port, direct: true, metro_host: Some("127.0.0.1".into()), ..Default::default() }, &NoHelpers, sink)` and returns `run_reply` plus the lines.
  - The e2e command gets `IOSWAY_AGENT_EXE` (the harmless exe), and `tools/list` has 27 tools.
- [ ] **Step 2: Run** `cargo test -p iosway-cli mcp`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - Replace every `self.device` use as the target with `s.udid` from `session()`.
  - The native log reader is restarted when the attached UDID changes (today's `use_device` logic).
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`. Expected: pass, including the e2e.
- [ ] **Step 5: Commit** `mcp: tools act on the app's attached session; list, attach and start sessions; run_app through the app`.

### Task 4: Stop

**Files:**
- Modify `crates/cli/src/mcp/mod.rs`. In `handle`, the `tools/call` arm.
- Modify `crates/cli/src/mcp/tools.rs`. Add `stop_seen: u64`, `stops()`, and the once-check at the top of `call`.
- Test: `mcp/mod.rs` tests.

**Interfaces:**

```rust
// tools.rs
impl Tools {
    /// The link's Stop watch, if connected.
    pub(super) fn stops(&self) -> Option<watch::Receiver<(u64, String)>>;
}
pub(super) fn stopped_text(at: &str) -> String;   // the spec's text, verbatim
pub(super) fn cancelled_text(at: &str) -> String;
// mod.rs, tools/call:
// let stops = tools.stops();
// select! { r = tools.call(name, args) => r, at = next_stop(stops) => Some(result(cancelled_text(&at), true)) }
async fn next_stop(rx: Option<watch::Receiver<(u64, String)>>) -> String; // pending forever when None
```

Behaviour:
- At the top of `call`: if the watch's count is above `stop_seen`, set `stop_seen` to the count and return `stopped_text(at)` (isError). Nothing else runs.
- The `select!` branch does **not** update `stop_seen`, so the next call returns the "Nothing was done" text once.
- Dropping the `call` future drops the `Run` request's oneshot. The app's run keeps going, and its late reply is ignored.

Pinned texts:
- `stopped_text`: `The user pressed Stop in iosway at {at} and may be using the simulator. Nothing was done. Check with them or look at the screen (describe_ui) before you continue.`
- `cancelled_text`: `The user pressed Stop in iosway at {at}, so this call was stopped. A sync or build already running on the Mac finishes on its own.`

- [ ] **Step 1: Write the failing tests.**

```rust
#[tokio::test] async fn stop_cancels_the_call_and_the_next_call_errors_once() {
    // mock_agent whose POST /ui/idle sleeps 5 s; paired + attached (a first describe_ui)
    // spawn: after 200 ms home.app.press_stop(1, "14:02")
    // wait_for → answered in < 1 s: isError, text == cancelled_text("14:02")
    // next call (describe_ui) → isError, text == stopped_text("14:02"); the mock saw no new /ui/describe
    // the call after → normal
}
#[tokio::test] async fn stop_while_idle_errors_the_next_call_once() { /* press_stop, then describe_ui → stopped_text once; then normal */ }
#[tokio::test] async fn a_stop_for_another_session_is_not_ours() { /* attached to 1; press_stop(2, ..) → next call normal */ }
```

- [ ] **Step 2: Run** `cargo test -p iosway-cli stop`. Expected: FAIL.
- [ ] **Step 3: Implement** as above.
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`. Expected: pass.
- [ ] **Step 5: Commit** `mcp: Stop in iosway cancels the call in flight and warns the next call once`.

### Task 5: The app's endpoint, agents and their sessions (desktop state)

**Files:**
- Create `desktop/src/gpu/agents.rs` (`mod agents;` in `gpu/mod.rs`).
- Modify `desktop/src/gpu/mod.rs`:
  - In `main()`: `bind` on `sh.rt`, `write_app_file`, spawn `serve` whose `on` sends `UiEvent::Agent`. After the loop: `remove_app_file(&store, std::process::id())`, next to the socket removal. A bind or write failure prints to stderr and the app runs without agents.
  - `App.agents: Agents`.
  - `on_agent`.
  - `pending` becomes `Vec<Pending>`.
  - `start_run(id, rebuild, relaunch, for_agent)`.
  - `on_run_done` replies to the agent.
  - `stop_session` calls `agents.forget_session(id)`.
  - `on_metros` uses `to_ask`.
  - `run_options` gains `rebuild` and `relaunch`.
- Modify `desktop/src/gpu/session.rs`. Add `pub agent_run: Option<AgentRun>` and `pub tap: Option<(f64, f64, Instant)>`. `push_output` also appends to `agent_run.lines`, capped at `OUTPUT_LINES`.
- Modify `desktop/src/core/ui.rs`. Add `Agent(app_link::ServerEvent)`. `RunDone { session, run: app_link::RunReply }` replaces `result`.
- Test: in-file tests in `agents.rs` and `gpu/mod.rs`.

**Interfaces:**
- Consumes: `app_link::{bind, serve, write_app_file, remove_app_file, AppFile, AgentId, AgentTx, ServerEvent, ToApp, ToAgent, Reply, RunReply, SessionInfo, run_reply}`; `config::new_client_id`; `platform::timestamp`; the existing `start_on`, `run_pending`, `current_mac`, `conns.open`, `start_run`.
- Produces:

```rust
// gpu/agents.rs
pub struct Agent { pub client: String, pub tx: AgentTx, pub session: Option<SessionId> }
#[derive(Default)] pub struct Agents(BTreeMap<AgentId, Agent>);
impl Agents {
    pub fn join(&mut self, id: AgentId, client: String, tx: AgentTx);
    pub fn leave(&mut self, id: AgentId) -> Option<SessionId>;       // the session it was on (redraw)
    pub fn attach(&mut self, id: AgentId, s: SessionId);
    pub fn names_on(&self, s: SessionId) -> Vec<String>;              // join order
    pub fn forget_session(&mut self, s: SessionId);                   // its agents: session = None
    pub fn stop(&self, s: SessionId, at: &str) -> usize;              // ToAgent::Stop to agents on s
    pub fn reply(&self, id: AgentId, r: Reply);
}
pub fn clock(timestamp: &str) -> String; // platform::timestamp() "2026-12-06 at 14.02.33" → "14:02"
pub fn session_info(s: &Session, mac_name: &str, agents: Vec<String>) -> SessionInfo;
pub fn attach_reply(id: u64, infos: Vec<SessionInfo>, session: u64) -> Reply; // found → session; else sessions (gone)
/// The agent's Metro becomes the session's only when it has none (true when set).
pub fn metro_for_agent(s: &mut Session, port: u16, root: PathBuf) -> bool;
pub const BUSY: &str = "A run is already going on this session (started in iosway). Wait for it to finish, then call run_app again.";
pub const NO_PROJECT: &str = "This session has no project yet; call run_app first.";
pub struct AgentRun { pub agent: AgentId, pub id: u64, pub lines: Vec<RunLine> }
// gpu/mod.rs
pub struct Pending { pub mac: String, pub req: Request, pub agent: Option<(AgentId, u64)> }
pub fn run_options(s: &Session, rebuild: bool, relaunch: bool) -> (String, IosOptions); // relaunch → skip_sync
/// should_ask, minus Metros a session already has (an agent's handoff included).
fn to_ask(prev: &HashSet<MetroKey>, dismissed: &HashSet<MetroKey>, now: &[FoundMetro], connected: &HashSet<MetroKey>) -> Vec<FoundMetro>;
```

`on_agent` behaviour:

| Event | What the app does |
|---|---|
| `Joined` | `join` |
| `Left` | `leave`, and redraw that session |
| `List` | reply `sessions` (`session_info` for every session, with `mac_name` from `conns`, else the key) |
| `Attach` | `attach_reply`. When found, also `agents.attach` and redraw |
| `Start{mac, device}` | `mac` None: `current_mac()`. `Some(q)`: `ConfigStore::from_env().find_mac(q)` then `conns.open`. Push a `Pending { agent: Some(..) }`. In `run_pending`, an agent pending replies instead of toasting: `Target::Select(id)` attaches and replies with that session; `Start` uses `start_on` (the new tab is selected), then attach and reply; an error replies with `error` |
| `Metro` | `metro_for_agent`, then reply `session` |
| `Run` | `running` → `BUSY`; no Metro → `NO_PROJECT`; else `start_run(id, rebuild, relaunch, Some((agent, id)))` |
| `Action` | when x and y are given, `s.tap = Some((x, y, now))`, and redraw if shown |

On `RunDone { run }`:
- `mac_port` is set from `run`.
- If `!run.ok`, toast `run.error` (or "Lost the connection to the Mac." when `lost`).
- If `agent_run.take()` is `Some(r)`: `agents.reply(r.agent, Reply { id: r.id, run: Some(RunReply { lines: r.lines, ..run }), .. })`.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn agents_attach_name_and_leave() { /* join A "claude-code", B "cursor"; attach both to S1 → names_on(S1) == ["claude-code","cursor"]; leave(A) == Some(S1) */ }
#[test] fn stop_reaches_only_that_sessions_agents() {
    // A on S1, B on S2, C unattached (unbounded channels); stop(S1, "14:02") == 1;
    // A's rx gets Stop{session:1, at:"14:02"}; B and C get nothing
}
#[test] fn a_stopped_session_detaches_its_agents() { /* forget_session(S1) → names_on(S1) empty; A still joined (reply still reaches it) */ }
#[test] fn attach_reply_lists_sessions_when_gone() { /* session 3 in infos → Reply.session; 9 → session None, sessions == infos */ }
#[test] fn agent_metro_is_set_only_when_the_session_has_none() { /* None → set, true; Some(/a) then (/b) → false, root stays /a */ }
#[test] fn a_session_metro_is_never_asked_about() { /* to_ask with the Metro in `connected` → [] even when new and not dismissed */ }
#[test] fn run_options_use_the_sessions_simulator_and_metro_port() { /* as plan 2, plus (.., true, true) → rebuild, skip_sync */ }
#[test] fn clock_reads_the_timestamp() { assert_eq!(clock("2026-12-06 at 14.02.33"), "14:02"); assert_eq!(clock("junk"), "junk"); }
#[test] fn session_info_carries_metro_and_agents() { /* Metro{8081, /p/app, Some(18081)} + ["claude-code"] → those fields, simulator = name, udid */ }
#[test] fn endpoint_accepts_the_token_in_app_json() {
    // temp IOSWAY_CLIENT_HOME-free: start_endpoint(&ConfigStore::at(tmp), rt.handle(), ui) with a channel UiSink;
    // AppLink::connect(store, "x", |_| true) on rt → Some; the channel gets UiEvent::Agent(Joined{client:"x", ..})
}
```

  This needs `fn start_endpoint(store: &ConfigStore, rt: &tokio::runtime::Handle, ui: UiSink) -> std::io::Result<AppFile>` in `gpu/mod.rs`. `main()` calls it.
- [ ] **Step 2: Run** `cargo test` in `desktop/`. Expected: FAIL.
- [ ] **Step 3: Implement.** The Metro popup's `connect_metro` and its run call `start_run(id, false, false, None)`.
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`. Expected: pass.
- [ ] **Step 5: Commit** `agent: the app's endpoint for iosway mcp, with sessions, Metro handoff and runs for agents`.

### Task 6: Badge, banner and tap dot pieces (pure, headless-tested)

Runs in parallel with Task 5.

**Files:**
- Modify `desktop/src/gpu/app_ui.rs`:
  - `SessionRow.agents: Vec<String>`.
  - The badge in rows and tabs.
  - `banner_text` and `agent_banner`.
- Modify `desktop/src/gpu/chrome.rs`. `Picture.agent_tap`, `tap_alpha`, `tap_px`, and drawing the dot (shapes only).
- Test: in-file tests (app_ui with home.rs's `frame` / `texts` / `at` helpers at 1100 × 800; chrome pure functions).

**Interfaces (Produces):**

```rust
// app_ui.rs
pub struct SessionRow { /* … */ pub agents: Vec<String> }
/// None for no agents; "claude-code is using this session"; "claude-code and 1 other agent are using this session";
/// "claude-code and 2 other agents are using this session" (the first to attach, then a count).
pub fn banner_text(agents: &[String]) -> Option<String>;
/// The banner at the top centre of `area` (points), 12 pt down (56 pt when `below_mac_banner`): text and a Stop button.
/// True when Stop was clicked. An egui Area: it takes the pointer only over itself.
pub fn agent_banner(ctx: &Context, area: Rect, text: &str, below_mac_banner: bool) -> bool;
// The badge: "AI" in the accent colour, after the simulator's name on the row's first line and after the tab's label.
// chrome.rs
pub const TAP_DOT: Duration = Duration::from_millis(1500);
/// Alpha 0.8 at 0, linearly to 0 at TAP_DOT; None from then on.
pub fn tap_alpha(age: Duration) -> Option<f32>;
/// A point on the simulator (points, of a `points` sized screen) in video-area pixels on `screen`.
pub fn tap_px(screen: RectF, points: (f64, f64), at: (f64, f64)) -> (f32, f32);
pub struct Picture<'a> { /* … */ pub agent_tap: Option<(f32, f32, f32)> } // x, y (video area), alpha
// Drawn after the touch dot: radius 14 × s, accent fill at alpha, 1.5 × s white stroke at alpha.
```

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn banner_text_names_one_or_counts() {
    assert_eq!(banner_text(&[]), None);
    assert_eq!(banner_text(&["claude-code".into()]).unwrap(), "claude-code is using this session");
    assert_eq!(banner_text(&["a".into(), "a".into()]).unwrap(), "a and 1 other agent are using this session");
    assert_eq!(banner_text(&["a".into(), "b".into(), "c".into()]).unwrap(), "a and 2 other agents are using this session");
}
#[test] fn rows_and_tabs_show_the_ai_badge() { /* a row with agents: "AI" drawn twice (row + tab); a row without: no "AI" */ }
#[test] fn agent_banner_stop_is_clicked() { /* text drawn inside area's top half; click at(texts, "Stop") → true; no click → false */ }
#[test] fn tap_dot_fades_over_1_5_s() { assert_eq!(tap_alpha(Duration::ZERO), Some(0.8)); assert!(tap_alpha(750ms).unwrap() < 0.5); assert_eq!(tap_alpha(TAP_DOT), None); }
#[test] fn tap_px_maps_points_onto_the_screen_rect() { assert_eq!(tap_px(RectF::new(100., 50., 393., 852.), (393., 852.), (196.5, 426.)), (296.5, 476.)); }
```

- [ ] **Step 2: Run** `cargo test app_ui chrome` in `desktop/`. Expected: FAIL.
- [ ] **Step 3: Implement.** No font changes. The badge and banner use existing `RichText` sizes and theme colours.
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`. Expected: pass.
- [ ] **Step 5: Commit** `agent: the AI badge, the agent banner with Stop, and the tap dot`.

### Task 7: Wire the badge, banner, Stop and dot into the windows

**Files:**
- Modify `desktop/src/gpu/mod.rs`:
  - `main_parts` fills `SessionRow.agents` from `agents.names_on`.
  - `Out::StopAgents(SessionId)` runs `agents.stop(id, &agents::clock(&platform::timestamp()))`, then toasts on the session: "Stopped <banner name>. It may carry on after its next call."
  - An `app_step` script step: `agentstop` (the selected tab).
- Modify `desktop/src/gpu/viewer.rs`:
  - `MainUi.agents: Option<String>` (the shown session's `banner_text`).
  - The main window calls `app_ui::agent_banner` over the central rect. A pop-out calls it over its video area in points, with `banner_text` from its session's names, which the View gets through a new `agents: Option<String>` argument to `paint`.
  - `egui_shown()` is also true when a pop-out has a banner.
  - `paint` passes `agent_tap` from `Session::tap_dot(now)` mapped with `chrome::tap_px(self.input.layout.screen, points, at)`, and calls `self.redraw()` while the dot is alive.
- Modify `desktop/src/gpu/session.rs`. Add `pub fn tap_dot(&self, now: Instant) -> Option<((f64, f64), f32)>`: `tap_alpha` of the age, and None without `points`.
- Test: in-file tests in `session.rs`.

**Interfaces:**
- Consumes: Task 5 (`Agents`, `clock`, `Session.tap`) and Task 6 (`banner_text`, `agent_banner`, `tap_alpha`, `tap_px`, `Picture.agent_tap`).
- Produces: `Out::StopAgents(SessionId)`; `Session::tap_dot`; the script step `agentstop`.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn a_tap_dot_lives_1_5_s_and_needs_the_screen_size() {
    // s.points = Some((393., 852.)); s.tap = Some((10., 20., t0)) → tap_dot(t0) == Some(((10., 20.), 0.8)); tap_dot(t0 + TAP_DOT) == None
    // s.points = None → None
}
```

- [ ] **Step 2: Run** `cargo test` in `desktop/`. Expected: FAIL.
- [ ] **Step 3: Implement.** Taps outside the banner still reach the simulator, in the main window and in pop-outs: egui takes the pointer only over the banner's Area, so check `wants_pointer_input` handling in `View::on_event` and don't route through `popup()`.
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`, and `cargo build` at the root. Then by hand, with a test host on 7979 and a temp `IOSWAY_CLIENT_HOME` for both the app and `iosway mcp`:
  - Start the debug app and one session.
  - Pipe `initialize` (clientInfo `"claude-code"`), `tools/call tap {x:100,y:200}` and a long `wait_for` into `iosway mcp`.
  - The tab and the row show **AI**, and the banner reads "claude-code is using this session".
  - A dot fades at the tap within about 1.5 s.
  - Pressing **Stop** (or the `agentstop` script step) makes `wait_for` answer at once with the cancel text, and the next call answers with the Stop text.
  - Closing `iosway mcp`'s stdin removes the badge.
  - Stop session while it is attached: the agent's next call lists the sessions.
  - Quit: `app.json` is gone.
- [ ] **Step 5: Commit** `agent: agents show in the app (AI badge, banner with Stop, tap dot)`.

### Task 8: Docs and the real-machine check

**Files (modify):**
- `docs/guide/ai-agents.md`:
  - the app comes first: `iosway mcp` opens it if needed
  - sessions, `list_sessions`, `attach_session` and `start_session`, and the one / none / several rules
  - the badge, banner and Stop, and what the agent sees after Stop
  - `--device` now applies only to a session the server starts
  - "Agent's project vs the session's"
  - troubleshooting "iosway didn't open within 15 s"
  - the Tools table, now 27 tools
- `AGENTS.md`: step 1 becomes "`app_status` (or `list_sessions`), then `run_app`"; if a call says the user pressed Stop, check with them or `describe_ui`.
- `docs/protocol.md`: a new section, "PC-local: the app endpoint (`app.json`)": file fields and mode, loopback only, hello/token, the message table from Task 1, and stale-file rules. Note that it is not host protocol: no version bump.
- `docs/guide/simulator-window.md`: the AI badge, the banner and Stop.
- `TODO.md`:
  - tick line 183, "Agent activity in the simulator window", pointing to plan 3
  - add `[x] [mcp] M5 round 2 plan 3, agents in the app (phase 2)` with a one-line summary
- `PROGRESS.md`: a log entry at the top with the checklist below.

- [ ] **Step 1:** Run `grep -rn "24 tools\|--device\|iosway mcp" docs README.md AGENTS.md`. Update each hit that describes the old behaviour; leave the old specs and plans as they are.
- [ ] **Step 2: Real-machine checklist** (for the maintainer; in PROGRESS.md). Use a branch host on 7979 (temp `IOSWAY_HOME`) and a temp `IOSWAY_CLIENT_HOME`, with Claude Code running `iosway mcp` in an Expo project.
  - On macOS and on Windows:
    - With the app closed, the first tool call opens it, and the call succeeds within 15 s.
    - Opening Claude Code alone does not open the app.
    - No sessions: `run_app` starts one on the current Mac, hands its Metro to the session (no popup), and the run's lines appear in the session's output panel. The left panel shows "Metro :8081 → Mac :18081".
    - The AI badge shows on the tab and the row. The banner names the client, and a dot shows where it taps.
    - Stop during `run_app`: the agent's call returns at once, the build finishes in the output panel, the next call gets the Stop text once, and the call after runs normally.
    - Two sessions: a tool call before `attach_session` lists both, and `attach_session` works.
    - A second agent (Cursor or a second Claude Code) on the same session: the banner reads "… and 1 other agent …".
    - Stop session while attached: the next call errors with the list and doesn't re-attach.
    - Quit the app: the agent's next call reopens it and says the old session is gone.
    - The agent's project differs from the session's Metro: `run_app` refuses with the pinned text.
  - Windows only:
    - `app.json` is in `%APPDATA%`'s iosway folder.
    - `iosway-agent start` from `iosway mcp` opens no console window.
    - The firewall prompt doesn't appear (loopback only).
    - High-DPI: the dot lands on the tapped element at 150%.
  - macOS / Linux: `ls -l app.json` shows `-rw-------`.
  - No change in video latency, input, clipboard or high-DPI.
- [ ] **Step 3: Commit** `docs: agents in the iosway app`.

## Calls made (the maintainer can overrule)

1. **`run_app` runs through the app (`start_run`), not the agent's own `run_ios`.**
   - The session's output panel, its `running` flag (no second run from the Metro popup) and the Metro's Mac port stay correct with code the app already has.
   - Stop just drops the agent's wait, so the run finishes on its own and lands in the panel, as the spec's "Stop during `run_app`" says.
   - The cost is one `Run` request and `RunReply` (with the run's lines) on the wire, plus `serde` on `RunLine`.
   - The relaunch fallback uses the same request with `relaunch: true`.
2. **The Metro handoff is a separate `metro` request, sent before Metro starts.** The session holds that Metro when the 3 s poll sees it, so the popup never asks. The app sets it only when the session has none, and the agent checks the project from the reply.
3. **No app, no tools.** When the app can't open (no display, an SSH-only box), `iosway mcp` returns the pinned "didn't open within 15 s" error. There is no headless fallback, per the no-back-compat policy. Existing headless tests keep working through `FakeApp`, so nothing forces a second path.
4. **The app is opened lazily**, at the first `tools/call` that needs it, not at `initialize`, so starting Claude Code doesn't pop the window. `tools/list` works without the app.
5. **Session info is re-read every call** (the agent re-sends `attach`, one loopback round trip), instead of the app pushing updates.
6. **"Gone" sticks** until `attach_session` or `start_session`, both when the person stops the session and when the app was closed and reopened (session ids restart).
7. **Stop gives two texts:** the cancel text on the call in flight, then the spec's "Nothing was done" once on the next call. Stop while idle gives only the second.
8. **Several agents on one session:** the banner names the first to attach, plus "and N other agent(s)". The client name is MCP's `clientInfo.name` as sent (e.g. `claude-code`); before `initialize` it is "An AI agent".
9. **The tap dot** lasts 1.5 s, fading linearly from alpha 0.8. It is drawn for `tap`, `long_press` (at the element's frame centre when no point is given) and the start of a `swipe`. `type_text`, `scroll` and `press_button` send their kind with no dot.
10. **`run_app {device}` / `boot_device`** naming a simulator other than the session's is an error pointing to `start_session`. A session's simulator never changes.
11. **`app_status` and `list_devices` never start a session.** Without one, `list_devices` uses the current Mac.
12. **An agent's `start_session` selects the new tab**, as New session does.
13. **`FakeApp` is compiled into core** (`#[doc(hidden)] pub mod fake`, a few KB), so the CLI's unit tests and e2e share it without a Cargo feature.
14. **An `app.json` that doesn't answer counts as stale:** a dead pid, a refused port, or no welcome. The token is compared plainly (loopback only, 0600 file).

## Open questions

None.

