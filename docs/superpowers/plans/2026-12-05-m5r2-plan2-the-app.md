# M5 round 2, plan 2: the iosway app with many sessions — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `iwa start` (also `iosway start`, plain `iosway`, `iosway-agent start`) opens one iosway app per PC. The app holds several sessions. A session is one paired Mac plus one simulator, and sessions can be on the same Mac or on different Macs. The main window has a left panel, tabs, New/Stop session, a per-session output panel, pop-outs, the Metro popup, and video that is paused in background tabs. The terminal server, the server ↔ window link and the M4 window registry are deleted.

**Architecture:** `iosway-agent` becomes the app. It keeps one connection per Mac (`gpu/conn.rs`) that every session on that Mac shares. Each `Session` (`gpu/session.rs`) owns its simulator's `/live` stream, decoder and last frame. A `View` (today's `Viewer`, cut down) draws a session in a window: in the main window's central area, or full-window in a pop-out. The `iosway run ios` pipeline moves to `iosway_core::run_ios`, and the CLI, `iosway mcp` and the app all call it. Tunnel files and helpers become per Mac, so sessions on two Macs can each have a Metro.

**Tech Stack:** Rust (`crates/core`, `crates/cli`, `desktop/` with winit + wgpu + egui 0.38), Node ≥ 20 for one host message (`src/agent/live.js`, `node:test`).

**Spec:** `docs/superpowers/specs/2026-12-05-m5-round2-one-app-many-sessions-design.md` (phase 1 "The app": goals 1–4 and the Delete bullet, plus the call "Plain `iosway` (and `iwa`) with no command does what `iwa start` does"). Agents, MCP and `app.json` are plan 3. `pull_file` and the connect button are plan 4.

## Global Constraints

- Tests never touch port 7878, `~/.iosway`, `~/.config/iosway`, `~/Library/LaunchAgents` or `~/.local/bin`. Use temp `ConfigStore::at(tempdir)` / `IOSWAY_CLIENT_HOME`, `startTestAgent()` homes, test hosts on 7979/7980, and the core's `support::MockAgent` on ephemeral ports.
- No back-compat. Delete outright: `cmd/session.rs` and its keys, `core/link.rs`, `--link`, `--action`, `windows.json` / `windows_state.rs`, `iosway view --new-window/--replace`, the single `tunnel.json`, and the in-window device menu and "this window or a new one" question.
- No new crates. `desktop/Cargo.toml`'s existing `windows` dependency gains the `Win32_System_Threading` feature. `crates/cli` drops `crossterm`, which only `session.rs` uses.
- Protocol stays 5. `/live` `pause` / `resume` are added to protocol 5, which hasn't been released yet (plan 1 bumped it), so every protocol-5 host has them.
- Font seam (another session is changing desktop fonts):
  - No task edits `desktop/src/gpu/render.rs` (`Fonts::new`, `Fonts::attrs`, `Font`, `Font::px`).
  - No task adds or changes egui font setup. Today there is none: the `default_fonts` feature, and a context made only at `viewer.rs:116-117`.
  - Task 6 keeps those two lines (`egui::Context::default()`, `ui::theme(&ctx, dark)`) verbatim in `View::new`, which stays the only place an app window's egui context is made.
  - `chrome.rs` changes only geometry parameters, never `Font` uses or sizes.
- Leave the untracked `signpath-application.md` alone.
- Commit after each task. Messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No push, no tag.
- Before each commit:
  - Host task: `npm test`.
  - Crate tasks: `cargo test -p iosway-core -p iosway-cli`, plus `cargo build` first when e2e tests change.
  - Desktop tasks: `cargo test` and `cargo check` in `desktop/`.

## Review Focus

1. **One session, two places.** A frame shown in the main window's tab must also reach that session's pop-out, and the reverse. Today the slot is `take()`n by one window. Pinned by `latest_frame_reaches_two_views` (Task 6).
2. **Tab switch without reconnecting.** A hidden session sends `pause` and keeps its `LiveHandle` and `gen`. Showing it again sends `resume` and draws the kept last frame at once. Pinned by `visibility_messages_only_on_change` and `showing_a_kept_frame_needs_no_new_stream` (Task 6), and by the host's `resume replays the GOP` (Task 1).
3. **Per-Mac isolation.** Events from Mac A's connection (devices, offline, refused, an old epoch) never change Mac B's sessions. A token or address change elsewhere reconnects only that Mac. Pinned by `events_for_another_mac_or_an_old_epoch_are_dropped` and `refresh_reconnects_only_a_changed_mac` (Task 5).
4. **Metro on two Macs at once.** Adding a Metro port for Mac B must not clear Mac A's tunnel ports (today's `reset_for` does). Stopping a session removes only its own port. Pinned by `ports_are_kept_per_mac` (Task 2) and `a_port_another_session_uses_stays` (Task 9).
5. **Pop-out close semantics.** "Back to the app" closes only the window and the session keeps streaming in its tab. "Close the session" stops it. "Cancel" does nothing. Closing the main window, once confirmed, ends every session and pop-out. Pinned by `popout_close_answers` (Task 7) and `after_popout_close_keeps_or_stops` (Task 8).

## Order and parallelism

- Wave A (parallel): **Task 1** (host, `src/agent/` only) and **Task 2** (per-Mac tunnel files).
- Then sequential: **Task 3** (core run path, needs Task 2), then **Task 4** (delete the server/link, add `start`/`view`; shares `cmd/mod.rs` and `e2e.rs` with Tasks 2–3).
- Wave B (after Task 4):
  - **Task 5**, then **Task 6**, sequential (both rewrite `gpu/mod.rs` and `viewer.rs`).
  - **Task 7** in parallel with Task 6. Task 7 creates `gpu/app_ui.rs`; its only shared line is `mod app_ui;` in `gpu/mod.rs`, added when merging.
- Then **Task 8** (needs 6 and 7), **Task 9** (needs 3 and 8), **Task 10** (docs, real-machine check).

---

### Task 1: `/live` pause and resume (host)

**Files:**
- Modify: `src/agent/live.js`. Add `export` to `class LiveSession`, for the test. In `handleInput`, add `case 'pause'` and `case 'resume'`. In `onFrame`, skip paused viewers.
- Modify: `docs/protocol.md`, section "Live-view WebSocket (`/live`)", the client → host message table.
- Test: create `test/live-pause.test.js`.

**Interfaces:**
- Produces: the `/live` client messages `{ "t": "pause" }` and `{ "t": "resume" }`, both protocol 5 and additive.
  - `pause` sets `viewer.paused = true`. The viewer stays in `session.viewers`, so the session never goes idle and its simulator is not shut down. Text messages (`info`, `status`, `warn`, `error`) still reach it.
  - `resume` sets `paused = false` and calls `session.replayTo(viewer)`: the GOP from the last keyframe now, then live frames. With no valid GOP it sets `needsKey`.
- Consumes: the existing `onFrame(au, key)`, `replayTo(viewer)` and `viewers` in `LiveSession`.

- [ ] **Step 1: Write the failing tests** (fake viewers: `{ ws: { readyState: 1, bufferedAmount: 0, send: (m) => sent.push(m) }, needsKey: false }`):

```js
test('a paused viewer gets no frames; the other still does', () => {
  const s = new LiveSession('UDID-1', 'iPhone 17'); const a = viewer(), b = viewer();
  s.viewers.add(a); s.viewers.add(b);
  s.handleInput(a, { t: 'pause' });
  s.onFrame(Buffer.from([0xaa]), true); s.onFrame(Buffer.from([0xbb]), false);
  assert.equal(a.sent.length, 0); assert.equal(b.sent.length, 2);
  assert.equal(s.viewers.size, 2); // still watching: no idle shutdown
});
test('resume replays the GOP from the last keyframe at once, then live frames', () => {
  // pause a; key + delta; resume → a.sent = [0x01 aa, 0x00 bb]; one more delta → 3 sent
});
test('resume before any keyframe waits for the next keyframe', () => { /* needsKey: a delta is skipped, the key is sent */ });
test('pause and resume are known messages (no "Unknown message")', () => { /* handleInput doesn't throw */ });
```

- [ ] **Step 2: Run** `node --test test/live-pause.test.js`. Expected: FAIL. `LiveSession` isn't exported, and `pause` throws `Unknown message pause`.
- [ ] **Step 3: Implement.**
  - `onFrame` checks `if (v.paused) continue;` before the `needsKey` check.
  - In docs, add the two rows ("pause: the host stops sending video to this viewer; the connection, its input and text messages stay. resume: the host sends the current GOP, then live frames.") and note "protocol 5".
- [ ] **Step 4: Run** `npm test`. Expected: all pass.
- [ ] **Step 5: Commit** `host: /live pause and resume, so the app keeps background sessions open`.

### Task 2: Tunnel files and helpers per Mac

Today `tunnel.json` holds one Mac's ports, and `add_port` for another Mac clears them (`reset_for`). Sessions on two Macs each need a Metro, so each Mac gets its own file, lock, state and helper process (`iosway tunnel serve --mac <agentId>`). The helper plumbing that both binaries need moves into core, behind a small trait, because spawning and pid checks are per binary (the core has no Windows crates).

**Files:**
- Modify: `crates/core/src/tunnel_files.rs`:
  - Paths and every function take `agent_id`.
  - `TunnelFile` drops `agent_id`.
  - Delete `reset_for`.
  - Add `helper_macs`, `HelperProcess`, `Helper`, `helper_pid`, `ensure_helper`, `PortWait` and `wait_for_port`, moved from `crates/cli/src/cmd/tunnel.rs`.
- Modify: `crates/core/src/pairing.rs`. `pair_with_code` no longer resets anything. `unpair` marks that Mac's file `stop`, current or not.
- Modify: `crates/cli/src/cmd/tunnel.rs`:
  - `serve` takes `--mac <agentId>` and loads that Mac's config by agent id.
  - `reason_to_stop` becomes per Mac.
  - Status prints one block per Mac, headed by the Mac's name.
  - `stop` stops every Mac's helper.
  - Add `struct CliHelpers` implementing `HelperProcess` with `platform::{pid_alive, spawn_detached}`.
- Modify: `crates/cli/src/cmd/reverse.rs` and `crates/cli/src/cmd/run.rs` (call sites, with the current Mac's agent id), `crates/cli/src/cmd/unpair.rs` (`stop_helper(store, agent_id)`).
- Test: in-file tests in `tunnel_files.rs` and `cmd/tunnel.rs`; `crates/core/tests/protocol.rs` (lines ~1315 and ~1668–1703 use the old API); `crates/cli/tests/e2e.rs` (`helper_pid` / `stop_helpers` read `tunnel-*.lock`).

**Interfaces (Produces, `iosway_core::tunnel_files`):**

```rust
pub fn tunnel_file(store: &ConfigStore, agent_id: &str) -> PathBuf; // <dir>/tunnel-<agentId>.json
pub fn state_file(store: &ConfigStore, agent_id: &str) -> PathBuf;  // tunnel-<agentId>-state.json
pub fn lock_file(store: &ConfigStore, agent_id: &str) -> PathBuf;   // tunnel-<agentId>.lock
pub fn log_file(store: &ConfigStore, agent_id: &str) -> PathBuf;    // tunnel-<agentId>.log
pub struct TunnelFile { pub ports: Vec<PortSpec>, pub stop: bool }
pub fn load(store: &ConfigStore, agent_id: &str) -> TunnelFile;
pub fn save(store: &ConfigStore, agent_id: &str, file: &TunnelFile) -> Result<()>;
pub fn add_port(store: &ConfigStore, agent_id: &str, spec: PortSpec) -> Result<TunnelFile>;
pub fn remove_port(store: &ConfigStore, agent_id: &str, port: u16) -> Result<TunnelFile>;
pub fn helper_macs(store: &ConfigStore) -> Vec<String>; // agent ids with a tunnel file, sorted
pub fn lock(store: &ConfigStore, agent_id: &str, pid_alive: impl Fn(u32) -> bool) -> Result<Option<Lock>>;
pub trait HelperProcess: Sync {
    fn alive(&self, pid: u32) -> bool;
    /// Starts `iosway tunnel serve --mac <agent_id>` detached, in `store.dir()`.
    fn spawn(&self, store: &ConfigStore, agent_id: &str) -> std::io::Result<u32>;
}
pub struct Helper { pub pid: u32, pub started: bool }
pub fn helper_pid(store: &ConfigStore, agent_id: &str, p: &dyn HelperProcess) -> Option<u32>;
pub fn ensure_helper(store: &ConfigStore, agent_id: &str, p: &dyn HelperProcess) -> Result<Helper>;
pub enum PortWait { Listening(PortStatus), Failed(PortStatus), TimedOut(String) }
pub const PORT_WAIT: Duration; // 5 s, as today
pub async fn wait_for_port(store: &ConfigStore, cfg: &Config, helper: Helper, port: u16, p: &dyn HelperProcess) -> PortWait;
```

CLI side: `fn reason_to_stop(paired: Option<&Config>, file: &TunnelFile) -> Option<&'static str>`. It returns, in order: `"stopped (iosway tunnel stop)"`, `"this Mac isn't paired any more"`, `"no tunnel ports left"`.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn ports_are_kept_per_mac() {
    let store = temp_store();
    add_port(&store, "111111111", metro(8081)).unwrap();
    add_port(&store, "222222222", metro(8081)).unwrap();
    assert_eq!(load(&store, "111111111").ports, vec![metro(8081)]);
    remove_port(&store, "222222222", 8081).unwrap();
    assert_eq!(load(&store, "111111111").ports, vec![metro(8081)]); // untouched
    assert!(load(&store, "222222222").ports.is_empty());
}
#[test] fn file_names_carry_the_agent_id() { assert!(tunnel_file(&s, "111111111").ends_with("tunnel-111111111.json")); /* state, lock, log */ }
#[test] fn locks_are_per_mac() { /* lock("1") and lock("2") both Some at once; a second lock("1") with pid_alive=|_| true is None */ }
#[test] fn helper_macs_lists_each_file() { /* two add_port → ["111111111", "222222222"] */ }
// cmd/tunnel.rs
#[test] fn when_the_helper_stops() { /* stop flag; None paired → "this Mac isn't paired any more"; no ports; else None. The current Mac changing elsewhere is no reason. */ }
```

  - In e2e: the existing tunnel tests (`tunnel_world` …) keep passing with `helper_pid` reading `tunnel-<id>.lock`.
  - In `protocol.rs`: pairing leaves another Mac's tunnel file alone, and unpair marks that Mac's file `stop` even when it isn't current.
- [ ] **Step 2: Run** `cargo test -p iosway-core tunnel_files` and `cargo test -p iosway-cli tunnel`. Expected: FAIL to compile (the new signatures).
- [ ] **Step 3: Implement.**
  - Move `helper_pid`, `ensure_helper`, `wait_for_port` and `why_not_up` from `cmd/tunnel.rs` into core, replacing `platform::pid_alive` with `p.alive` and `spawn_detached` with `p.spawn`.
  - `serve(store, agent_id)` passes `Tunnel::start` a `load_cfg` closure that finds the Mac by `agent_id` in `store.macs()` (`Error::NotPaired` if gone).
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`. Expected: all pass.
- [ ] **Step 5: Commit** `client: a tunnel helper per Mac, so two Macs can each tunnel a Metro`.

### Task 3: One run path in `iosway_core::run_ios`

**Files:**
- Create: `crates/core/src/run_ios.rs`. Add `pub mod run_ios;` in `crates/core/src/lib.rs`.
- Move from `crates/cli/src/cmd/run.rs` into it: `IosOptions`, `RunLine`, `Style` (the enum only), `Sink`, `run_ios_with` (as `run_ios`), `wants_direct`, `tunnel_url`, `not_up`, `busy_port`, `direct_url`, `build`, `event_line`, `result_lines`, `LOST_HINT`, with their unit tests.
- Move from `crates/cli/src/cmd/sync.rs`: `do_sync`, `uploading`, `synced`, with their test `wording`.
- Move from `crates/cli/src/cmd/mod.rs`: `until_lost`, `lost_lines`, `is_connection_error`, `LOSS_GRACE`, `without_tail`. The CLI's `while_connected` and `ready_with` stay and call core.
- Modify: `crates/core/src/pairing.rs`. Add `ensure_ready_for`; `ensure_ready` delegates to it.
- Modify: `crates/cli/src/cmd/run.rs`, which keeps arg parsing, `android`, `print` and a free `fn paint(style: Style, text: String) -> String` (today's `Style::paint`, since colours are the CLI's `out`). Also modify `crates/cli/src/cmd/sync.rs`, `crates/cli/src/cmd/mod.rs` and `crates/cli/src/mcp/tools.rs` (imports; `run_ios(.., None, .., &CliHelpers, ..)`; read `outcome.done` / `outcome.recent`).
- Test: the moved unit tests, and `crates/core/tests/protocol.rs` (with `support::MockAgent`).

**Interfaces (Produces):**

```rust
// iosway_core::run_ios
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IosOptions { pub device: Option<String>, pub rebuild: bool, pub clean: bool, pub metro_port: u16,
    pub metro_host: Option<String>, pub verbose: bool, pub skip_sync: bool, pub show_mac: bool, pub direct: bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Style { Plain, Cyan, Dim, Yellow, Green, Red, Ok }
#[derive(Clone, Debug, PartialEq, Eq)] pub struct RunLine { pub style: Style, pub text: String }
impl RunLine { pub fn new(style: Style, text: impl Into<String>) -> Self }
pub type Sink<'a> = dyn FnMut(RunLine) + Send + 'a;
pub struct RunOutcome { pub done: RunDone, pub recent: Recent, /** The Metro's Mac port when tunneled. */ pub mac_port: Option<u16> }
/// `mac`: a Mac key (`config::key`), or None for the current Mac (the CLI).
pub async fn run_ios(store: &ConfigStore, mac: Option<&str>, root: &Path, opts: IosOptions,
    helpers: &dyn HelperProcess, sink: &mut Sink<'_>) -> Result<Option<RunOutcome>>;
pub async fn do_sync(client: &Client, store: &ConfigStore, root: &Path, sink: &mut Sink<'_>) -> Result<(SyncResult, bool)>;
pub async fn until_lost<T, F: Future<Output = Result<T>>>(session: &Session, work: F) -> Result<std::result::Result<T, SessionState>>;
pub fn lost_lines(state: SessionState, cfg: &Config, hint: Option<&str>) -> Vec<RunLine>;
pub fn without_tail(e: Error) -> Error;
// iosway_core::pairing
pub async fn ensure_ready_for(store: &ConfigStore, cfg: Config, on_note: impl FnMut(Note)) -> Result<Config>;
```

Output text is unchanged, word for word. The future returned by `run_ios` must be `Send`, because the app spawns it on its runtime.

- [ ] **Step 1: Write the failing tests** (`protocol.rs`):

```rust
#[tokio::test] async fn run_ios_uses_the_named_mac_not_the_current_one() {
    // ConfigStore::at(temp): Mac A current (127.0.0.1:1, nothing there), Mac B = a MockAgent with /health, /session, /run (done ok).
    let r = run_ios(&store, Some(&key(&b)), &project, IosOptions { direct: true, metro_host: Some("127.0.0.1".into()),
        skip_sync: true, metro_port: 8081, ..Default::default() }, &NoHelpers, &mut |l| lines.push(l)).await.unwrap().unwrap();
    assert!(r.done.ok); assert_eq!(mock_b.hits("/run"), 1); assert_eq!(r.mac_port, None);
    assert_eq!(store.current_key(), Some(key(&a))); // the current Mac is untouched
}
#[tokio::test] async fn ensure_ready_for_saves_to_that_mac_only() { /* a moved Mac B is updated; A's entry and `current` unchanged */ }
```

  - Plus every moved unit test (`events`, `success_and_failure_tails`, `the_network_mode`, `a_busy_metro_port`, `wording`) passing in core.
  - Grow `support::MockAgent` with any route it lacks for this (say which in the commit).
- [ ] **Step 2: Run** `cargo test -p iosway-core run_ios`. Expected: FAIL (no module).
- [ ] **Step 3: Implement** by moving code, then compile the CLI against it. In `run_ios`, `mac: Some(k)` does `ensure_ready_for(store, store.find_mac(k)?, note)`; `None` does `ensure_ready`. `tunnel_url` uses the Mac's `agent_id` with `tunnel_files::{add_port, ensure_helper, wait_for_port}` and the passed `helpers`.
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`. Expected: all pass, and the e2e run transcripts are unchanged.
- [ ] **Step 5: Commit** `core: one run path (run_ios) for iosway run ios, iosway mcp and the app`.

### Task 4: Delete the terminal server and the link; `start`, plain `iosway`, `iosway view`

**Files:**
- Delete:
  - `crates/cli/src/cmd/session.rs`, `crates/core/src/link.rs`, `crates/core/src/windows_state.rs`
  - `desktop/src/gpu/link.rs`
  - `ConfigStore::windows_file` (`crates/core/src/config.rs`; its test use at ~852) and `desktop/src/core/config.rs::windows_file`
- Modify, CLI side:
  - `crates/cli/src/main.rs`: `"start"` dispatches to `cmd::view::start`. No command in a terminal also calls `start` (the current `wants_session` rule; outside a terminal it prints help as today).
  - `crates/cli/src/cmd/mod.rs`: drop `pub mod session`.
  - `crates/cli/src/cmd/view.rs`: delete `plan`, `ask_where`, `question`, `parse_answer`, `open_windows`, `Action`, `--new-window` and `--replace`. Keep `agent_exe`, `candidates` and `find_exe`.
  - `crates/cli/src/help.rs`: new intro and `start`/`view` lines; drop `the_session_keys`.
  - `crates/cli/Cargo.toml`: drop `crossterm`.
- Modify, desktop side:
  - `desktop/src/main.rs`: on `start`, call `gpu::start(req)`.
  - `desktop/src/core/mod.rs`: `Request` becomes `{ device, quality, start }`; drop `action` and `link`.
  - `desktop/src/core/ui.rs`: drop `Link`, `LinkClosed`, `Log`.
  - `desktop/src/gpu/mod.rs`: drop `link` and `linked`, `run_line`, `run_win`, `on_link`, `write_state`, `single_instance`, `Out::Close`, and the close question. The socket hash uses `ConfigStore::from_env().dir()`.
  - `desktop/src/gpu/viewer.rs`: drop `closing`, `ask_close` and the run line.
  - `desktop/src/gpu/ui.rs`: drop `close_question`, `CloseAnswer` and `run_line`. `expo_prompt` loses `linked` (always the "Run it with iosway run ios in …" OK form until Task 9). `fn dialog` becomes `pub fn dialog`.
  - `desktop/src/gpu/platform.rs`: add `spawn_detached`.
- Test: `crates/cli/tests/e2e.rs` (the basics `view` lines stay; rename `view_starts_the_window_off_windows` to `start_and_view_open_the_app_off_windows`), `crates/cli/src/help.rs` tests, `desktop/src/core/mod.rs` tests, `desktop/src/gpu/mod.rs` tests (delete `linked_launch_skips_forwarding`).

**Interfaces:**
- Produces (CLI):
  - `pub async fn start(args: Vec<String>) -> Result<i32>` in `cmd/view.rs`. No options and no pairing needed. It spawns `agent_exe()` detached with no arguments (Windows: `spawn_detached`; Unix: `spawn_watched` with `view.log`, as today) and prints `✓ Opened iosway.`
  - `iosway view [-d <name|udid>] [--quality <q>]` still needs a pairing (`ready`, so the e2e "not paired" line stays). It then does the same as `start` with `--device`/`--quality` passed on.
  - Running app: the new process hands its `Request` to the app over the existing socket/pipe and exits 0. That brings the main window forward, and with `--device` opens or selects that simulator's session on the current Mac (Task 8).
- Produces (desktop):
  - `Request { pub device: Option<String>, pub quality: Option<String>, pub start: bool }`. `from_args` reads `start` as the first word; `to_json`/`from_json` carry device and quality.
  - `pub fn gpu::start(req: Request)`:
    - If `forward_to_running(&sock, &req)`, it returns.
    - On Unix it re-spawns `current_exe()` with `req`'s args, minus `start`, detached: null stdio, `setsid` in `pre_exec` via `extern "C" { fn setsid() -> i32; }` as in `crates/cli/src/platform.rs::detach_child`, no libc crate. It returns at once.
    - On Windows the exe is already detached (`windows_subsystem = "windows"`), so it runs `gpu::main(req)` in place.
  - `pub fn platform::spawn_detached(exe: &Path, args: &[&str], cwd: Option<&Path>) -> io::Result<u32>` in `desktop/src/gpu/platform.rs` (Unix as above; Windows `creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)`; null stdio).
  - `pub fn ui::dialog(...)` (now public, for Task 7).
- After this task, closing the last window just exits, as a non-linked M4 window did. Main window behaviour comes in Task 8.

- [ ] **Step 1: Write the failing tests.**

```rust
// desktop/src/core/mod.rs
#[test] fn request_reads_start() {
    let r = Request::from_args(["start", "-d", "iPad", "--quality", "sharp"].map(String::from));
    assert_eq!(r, Request { device: Some("iPad".into()), quality: Some("sharp".into()), start: true });
    assert_eq!(Request::from_json(&r.to_json()), Request { start: false, ..r });
}
// crates/cli/src/help.rs
#[test] fn help_says_start_and_has_no_keys() { let h = help(); assert!(h.contains("iosway start")); assert!(!h.contains("i iOS · a Android")); assert!(!h.contains("--new-window")); }
// crates/cli/tests/e2e.rs (unix, IOSWAY_AGENT_EXE=/bin/true or /usr/bin/true)
// `iosway start` unpaired → [exit 0], stdout "✓ Opened iosway."; paired `iosway view -d x` → [exit 0], "✓ Opened iosway."
```

- [ ] **Step 2: Run** `cargo test -p iosway-cli help` and `cargo test` in `desktop/`. Expected: FAIL.
- [ ] **Step 3: Implement** the deletions and `start`. Then check with `grep -rn "link::\|windows_state\|windows_file\|--link\|--action\|session::" crates desktop/src`: no hits.
- [ ] **Step 4: Run** `cargo build && cargo test -p iosway-core -p iosway-cli`, and `cargo test && cargo check` in `desktop/`. Expected: pass.
- [ ] **Step 5: Commit** `iosway start opens the app; the terminal server, its keys and the window link are gone`.

### Task 5: One connection per Mac, shared by the sessions on it

`Shared` today holds one current Mac (`cfg`, `session`, `epoch`, `client`, `input_tx`, `mac`, `lost_msg`, `devices`, `devices_loaded`). That becomes a map of connections. The app no longer follows or changes config.json's current Mac: `check_current` / `switch_mac` go. Pairing still saves the new Mac as current, unchanged.

**Files:**
- Create: `desktop/src/gpu/conn.rs`.
- Modify:
  - `desktop/src/core/mod.rs`: add `SessionId`.
  - `desktop/src/core/net.rs`: `session_task(rt, cfg, mac: String, epoch, ui)` tags its events with the Mac key.
  - `desktop/src/core/ui.rs`: `Mac { mac: String, epoch: u64, state }` and `Devices { mac: String, epoch: u64, result }`.
  - `desktop/src/gpu/mod.rs`: `Shared.conns: Conns` replaces the single-Mac fields. A home screen's `Open(key)` opens that Mac for that window only (no `use_mac`). Every `CONFIG_CHECK`, `conns.refresh(&store.macs())` replaces `check_current`. `load_devices(key)`.
  - `desktop/src/gpu/viewer.rs`: `Viewer.mac: Option<String>`. Calls use `sh.conns.get(mac)` for `cfg`, `client` and `input_tx`.
- Test: in-file tests in `conn.rs`.

**Interfaces (Produces):**

```rust
// desktop/src/core/mod.rs — the seam plan 3's list_sessions will expose
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)] pub struct SessionId(pub u64);
// desktop/src/gpu/conn.rs
pub struct MacConn { pub key: String, pub cfg: Config, pub epoch: u64, pub client: reqwest::Client,
    pub input_tx: UnboundedSender<Value>, pub state: Mac, pub lost_msg: String,
    pub devices: Vec<Device>, pub devices_loaded: bool, session: TaskHandle }
pub struct Conns { /* HashMap<String, MacConn>, next_epoch */ }
impl Conns {
    pub fn open(&mut self, rt: &tokio::runtime::Handle, cfg: Config, ui: &UiSink) -> &mut MacConn; // reuses an open one
    pub fn get(&self, key: &str) -> Option<&MacConn>;
    pub fn get_mut(&mut self, key: &str) -> Option<&mut MacConn>;
    /// The live connection this event is for: None for an unknown Mac or an older epoch.
    pub fn current(&mut self, key: &str, epoch: u64) -> Option<&mut MacConn>;
    /// Reconnects (new epoch, client, input poster, /session) each open Mac whose saved host, port or token changed;
    /// marks one no longer saved Refused("This Mac isn't paired with this PC any more."). Returns the keys that changed.
    pub fn refresh(&mut self, rt: &tokio::runtime::Handle, saved: &[Config], ui: &UiSink) -> Vec<String>;
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool); // drop Macs no session or dialog uses
}
```

- [ ] **Step 1: Write the failing tests** (current-thread runtime; configs at `127.0.0.1:1`, nothing listening):

```rust
#[test] fn open_reuses_and_retain_drops() { /* open(a) twice → same epoch, one entry; open(b); retain(|k| k == key(&b)) → get(a) None */ }
#[test] fn events_for_another_mac_or_an_old_epoch_are_dropped() {
    let ea = conns.open(rt, a, &ui).epoch; conns.open(rt, b, &ui);
    assert!(conns.current(&key(&a), ea).is_some());
    assert!(conns.current(&key(&a), ea + 100).is_none());
    assert!(conns.current("no-such-mac", ea).is_none());
}
#[test] fn refresh_reconnects_only_a_changed_mac() {
    // b's token changes in `saved` → refresh returns [key(b)], b's epoch moves, a's doesn't.
    // a missing from `saved` → a.state == Mac::Refused.
}
```

- [ ] **Step 2: Run** `cargo test conn` in `desktop/`. Expected: FAIL (no module).
- [ ] **Step 3: Implement** `conn.rs`, then move `Shared`'s single-Mac fields and `on_mac` / `on_event`'s `Mac` and `Devices` arms onto it. Each window still shows one simulator here; sessions come in Task 6.
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`. Expected: pass.
- [ ] **Step 5: Commit** `agent: one connection per Mac, so windows can use different Macs`.

### Task 6: Sessions own the stream; views draw them; background sessions pause

`Viewer` splits into `Session` (per simulator: stream, decode thread, last frame, status, actions on the Mac) and `View` (per window: surface, egui, input gestures, hover, layout). The in-window device menu, the "this window or a new one" question and the Macs button are deleted, because a session's simulator is fixed. In the interim, a window with no session shows the home screen. Opening a Mac there starts a session on that Mac's default free simulator.

**Files:**
- Create: `desktop/src/gpu/session.rs`. It takes from `viewer.rs`:
  - the stream fields: `video_tx`, `slot`, `stats`, `gen`, `live`, `live_opened`, `live_fatal`, `live_retry`, `fallback`, `quality`, `landscape`, `sim_dark`, `recording`, `pasteboard_seen`, `status`, `dot`, `mode_label`, `fps_label`, `placeholder`, `banner`, `toast`, `offline`
  - the frame, points, mode and picture state
  - the methods `start_live`, `start_fallback`, `on_live`, `on_video`, `on_mac_online`, `on_mac_lost`, `screenshot`, `paste`, `pull_pasteboard`, `on_pasteboard`, `rotate`, `toggle_appearance`, `toggle_recording`, `finish_recording`
- Modify:
  - `desktop/src/gpu/viewer.rs`: becomes `View`. It keeps the egui context creation lines verbatim, plus input, `fit_window` (pop-outs only), painting and the script steps (drop `menu`, `pick`, `answer`, `macs`).
  - `desktop/src/gpu/video.rs`: `Latest` instead of `Slot`, and a watcher list instead of one window.
  - `desktop/src/gpu/chrome.rs`: geometry from an area rect; drop `Hit::Macs` and `Hit::Picker`. The device name stays drawn as a label.
  - `desktop/src/gpu/ui.rs`: delete `device_menu`, `ask`, `Answer`, `twin_tags` and their tests; keep `MenuItem`.
  - `desktop/src/gpu/mod.rs`: `App.sessions: Sessions`; delete `Out::Choose`, `Out::Answer`, `Choice`, `choose_device`, `apply_choice`, `refresh_lists` and `taken_except`.
  - `desktop/src/core/ui.rs`: `Video { session: SessionId, ev }`, `Toast { session: Option<SessionId>, .. }`, `Pasteboard { session, .. }`, `RecordingEnded { session }`.
- Test: in-file tests in `video.rs`, `session.rs` and `chrome.rs`.

**Interfaces (Produces):**

```rust
// gpu/video.rs
pub struct Latest { pub gen: u64, pub seq: u64, pub frame: Option<Arc<Frame>> }
pub type Shared = Arc<Mutex<Latest>>; // replaces Slot; kept, never taken
pub type Watchers = Arc<Mutex<Vec<Arc<Window>>>>; // windows the decode thread redraws
pub fn spawn(session: SessionId, latest: Shared, watchers: Watchers, stats: Arc<Stats>, ui: UiSink) -> Sender<VideoCmd>;
/// What a view should upload: Some when `seen` (its last (session, seq)) differs and the gen matches.
pub fn fresh(latest: &Latest, session: SessionId, seen: Option<(SessionId, u64)>) -> Option<(u64, Arc<Frame>)>;
// gpu/session.rs
pub struct Metro { pub port: u16, pub root: PathBuf, pub mac_port: Option<u16> }
pub struct Session { pub id: SessionId, pub mac: String, pub udid: String, pub name: String, pub runtime: String,
    pub metro: Option<Metro>, pub output: VecDeque<RunLine> /* ≤ OUTPUT_LINES = 2000 */, pub running: bool, /* stream … */ }
impl Session {
    pub fn start(sh: &Shared, id: SessionId, mac: String, device: &Device, quality: String) -> Session; // connects /live
    pub fn set_visible(&mut self, sh: &Shared, on: bool); // live: pause/resume on the same LiveHandle; fallback: drop/restart its task
    pub fn watch(&self, w: Arc<Window>); pub fn unwatch(&self, w: &Window);
    pub fn stop(&mut self, sh: &Shared); // finish_recording, drop streams, VideoCmd::Quit
    pub fn push_output(&mut self, line: RunLine);
}
pub fn visibility_msg(was: bool, now: bool) -> Option<serde_json::Value>; // {"t":"pause"} / {"t":"resume"} / None
pub fn default_device<'a>(free: &[&'a Device]) -> Option<&'a Device>; // booted, else first "iPhone…", else first (today's on_devices order)
pub fn free_devices<'a>(devices: &'a [Device], sessions: &Sessions, mac: &str) -> Vec<&'a Device>;
pub struct Sessions { /* Vec<Session> in tab order, next id */ }
impl Sessions { pub fn add(&mut self, s: Session); pub fn next_id(&mut self) -> SessionId; pub fn get(&self, id: SessionId) -> Option<&Session>;
    pub fn get_mut(&mut self, id: SessionId) -> Option<&mut Session>; pub fn remove(&mut self, id: SessionId) -> Option<Session>;
    pub fn iter(&self) -> impl Iterator<Item = &Session>; pub fn by_gen(&mut self, gen: u64) -> Option<&mut Session>;
    pub fn on_mac<'a>(&'a self, mac: &'a str) -> impl Iterator<Item = &'a Session>; }
// gpu/viewer.rs
pub enum Shows { Home(HomeState), Session(SessionId) }
pub struct View { pub window: Arc<Window>, pub shows: Shows, seen: Option<(SessionId, u64)>, /* surface, egui, input, … */ }
// gpu/chrome.rs (geometry only)
pub fn toolbar(area: RectF, s: f32) -> [RectF; 5]; pub fn video_area(area: RectF, s: f32) -> RectF;
pub fn bars(sc: &mut Scene, f: &mut Fonts, t: &Theme, s: f32, area: RectF, b: &Bars);
```

Before each `feed`, a `View` copies the session's `frame`, `points`, `mode`, `has_picture` and `online` into its `ViewerState`. Showing another session cancels the view's gesture (`input.cancel()`) and clears `seen`.

The decode thread wraps each frame in `Arc`, bumps `seq`, and calls `request_redraw` on every watcher, directly from the thread, so latency matches today's.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn latest_frame_reaches_two_views() {
    let l = Latest { gen: 3, seq: 1, frame: Some(Arc::new(frame(4, 4))) };
    assert!(fresh(&l, S1, None).is_some());          // the main window
    assert!(fresh(&l, S1, None).is_some());          // and the pop-out: not taken
    assert!(fresh(&l, S1, Some((S1, 1))).is_none()); // already shown
    assert!(fresh(&l, S1, Some((S2, 1))).is_some()); // a view that switched tabs uploads at once
}
#[test] fn visibility_messages_only_on_change() {
    assert_eq!(visibility_msg(true, false), Some(json!({"t": "pause"})));
    assert_eq!(visibility_msg(false, true), Some(json!({"t": "resume"})));
    assert_eq!(visibility_msg(true, true), None); assert_eq!(visibility_msg(false, false), None);
}
#[test] fn showing_a_kept_frame_needs_no_new_stream() { /* the Latest above with seen=None after a hide/show: fresh → Some(seq 1) with the same gen */ }
#[test] fn default_device_prefers_booted_then_iphone() { /* [iPad shutdown, iPhone shutdown, iPad booted] → iPad booted; no booted → iPhone */ }
#[test] fn free_devices_skip_this_macs_sessions_only() { /* udid X used on Mac A is free on Mac B */ }
#[test] fn toolbar_and_video_area_sit_inside_the_area() { /* area (240, 40, 900, 700): every button rect inside; video_area.left == 240, top >= 40 + TOOLBAR*s */ }
```

- [ ] **Step 2: Run** `cargo test` in `desktop/`. Expected: FAIL (new items missing).
- [ ] **Step 3: Implement the split.**
  - `App` routes `Live { gen }` to `sessions.by_gen`, `Video` / `Toast` / `Pasteboard` / `RecordingEnded` by `SessionId`, and window events to the `View`.
  - After every change of what's shown, `App::sync_visibility()` calls `set_visible` with `on` = the session is shown by some view.
  - On the Mac's `Offline` / `Refused` / `Online` (Task 5), call each session in `sessions.on_mac(key)`.
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`, and a debug run of `IOSWAY_VIEW_SCRIPT` against a test host on 7979. Expected: pass; video and input work in a window.
- [ ] **Step 5: Commit** `agent: sessions own the stream and keep their last frame; windows draw them`.

### Task 7: The main window's egui pieces (pure, headless-tested)

Runs in parallel with Task 6 (starts after Task 5, which adds `SessionId`).

**Files:**
- Create: `desktop/src/gpu/app_ui.rs`, using `ui::dialog`, `ui::MenuItem`, `ui::theme` colours and `iosway_core::run_ios::{RunLine, Style}`.
- Test: in-file tests, following home.rs's pattern (`frame(ctx, events, ui)` with `RawInput { screen_rect, events }`, two passes before asserting, `texts()` / `at()` helpers). Use a 1100 × 800 screen.

**Interfaces (Produces):**

```rust
pub enum MetroState { None, Running { port: u16, mac_port: Option<u16> }, Stopped { port: u16 } }
pub struct SessionRow { pub id: SessionId, pub tab: String, pub mac: String, pub sim: String,
    pub project: Option<String>, pub metro: MetroState, pub running: bool }
pub enum MainAction { Select(SessionId), New, Stop(SessionId), PopOut(SessionId) }
/// Left panel (rows: Mac, simulator, project, Metro state; Stop and Pop out on the selected row; New session),
/// tabs across the top (below `top_inset` points, chrome::TITLEBAR on macOS), output panel at the bottom for
/// `output`. Returns what was clicked and the central rect (points) left for the session's picture.
pub fn main_ui(ctx: &Context, rows: &[SessionRow], selected: Option<SessionId>, output: &[RunLine], top_inset: f32)
    -> (Option<MainAction>, egui::Rect);
/// Tab labels: the simulator's name, plus " · <Mac>" when two sessions share that name.
pub fn tab_labels(rows: &[(String /*sim*/, String /*mac*/)]) -> Vec<String>;
pub enum SimPick { Start(String /*udid*/), Back, Cancel }
pub fn pick_simulator(ctx: &Context, mac: &str, items: &[MenuItem], default: Option<&str>) -> Option<SimPick>;
pub enum MetroAnswer { Connect(SessionId), New, NotNow }
/// "Metro started for <project> on :<port>." "Connect it to:" [each session's tab] [New session]; Escape/outside: NotNow.
pub fn metro_popup(ctx: &Context, project: &str, port: u16, rows: &[SessionRow], pre: Option<SessionId>) -> Option<MetroAnswer>;
/// The only session without a Metro, if exactly one.
pub fn preselect(rows: &[SessionRow]) -> Option<SessionId>;
pub enum PopOutClose { BackToApp, CloseSession, Cancel }
pub fn popout_close(ctx: &Context, sim: &str) -> Option<PopOutClose>; // [Back to the app] [Close the session] [Cancel]
pub fn quit_question(ctx: &Context, sessions: usize) -> Option<bool>; // "Quit iosway?" "<n> sessions end." [Quit] [Cancel]
pub fn style_color(style: Style, t: &Theme) -> Color32; // Red→danger, Yellow→warn, Green/Ok→ok, Cyan→accent, Dim→muted, Plain→text
```

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn rows_show_mac_simulator_project_and_metro() { /* "Mac mini", "iPhone 17", "my-app", "Metro :8081 → Mac :18081", "No Metro", "Metro stopped" */ }
#[test] fn clicking_a_row_or_tab_selects_it() { /* click at(texts, "iPad Air") → Some(Select(S2)) */ }
#[test] fn stop_and_pop_out_act_on_the_selected_session() { /* Stop → Stop(S1); Pop out → PopOut(S1); New session → New */ }
#[test] fn central_rect_leaves_room_for_the_panels() { /* rect.left > 0, rect.top > top_inset, rect.bottom < 800 */ }
#[test] fn output_panel_shows_the_lines() { /* "▸ Building" and "✗ Build failed" both drawn */ }
#[test] fn tab_labels_add_the_mac_only_for_twins() { assert_eq!(tab_labels(&[("iPhone 17".into(),"A".into()),("iPhone 17".into(),"B".into()),("iPad".into(),"A".into())]),
    ["iPhone 17 · A", "iPhone 17 · B", "iPad"]); }
#[test] fn preselect_only_the_single_session_without_metro() { /* [none, running] → S1; [none, none] → None; [] → None */ }
#[test] fn metro_popup_enter_connects_the_preselected_escape_is_not_now() { /* Key::Enter → Connect(S1); Key::Escape → NotNow; click "New session" → New */ }
#[test] fn popout_close_answers() { /* each of the three buttons → its variant; Escape → Cancel */ }
#[test] fn quit_question_answers() { /* Quit → Some(true); Cancel and Escape → Some(false) */ }
#[test] fn pick_simulator_starts_the_clicked_one() { /* click "iPad Air" → Start("UDID-2"); Enter → Start(default) */ }
```

- [ ] **Step 2: Run** `cargo test app_ui` in `desktop/`. Expected: FAIL (no module).
- [ ] **Step 3: Implement.** Use egui side/top/bottom panels (whatever 0.38 names them) and `ui::dialog` for the questions. No font changes.
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`. Expected: pass.
- [ ] **Step 5: Commit** `agent: the main window's panels, tabs, output and questions`.

### Task 8: The main window, New/Stop session, pop-outs, closing

**Files:**
- Modify: `desktop/src/gpu/mod.rs`:
  - `App { main: Option<View>, popouts: Vec<View>, sessions, selected, new_session: Option<NewSession>, quitting, pending: Vec<Request>, … }`
  - `on_request` and the close handling.
  - `Out::Main(MainAction)`, `Out::NewSession(NewStep)`, `Out::PopOutClose { win, answer }`, `Out::Quit(bool)`.
- Modify: `desktop/src/gpu/viewer.rs`:
  - `View.kind: Kind::{Main, PopOut(SessionId)}`.
  - `paint` for `Main` runs `app_ui::main_ui` first, then draws the selected session's chrome in the returned central rect (points × scale), then renders with egui on top. With no session, the central area shows `home::home`, and Open(key) moves on to `pick_simulator`.
  - A pop-out paints as today (area = whole window, `fit_window`).
  - Script steps `new`, `tab N`, `stop`, `popout`, `closepop back|close|cancel`.
- Test: in-file tests in `gpu/mod.rs`.

**Interfaces:**
- Consumes: `Conns` (Task 5); `Sessions`, `Session::start`, `Session::stop`, `default_device`, `free_devices` (Task 6); `app_ui::*` (Task 7); `home::{home, HomeState, HomeAction}`; `iosway_core::devices::match_device`.
- Produces:

```rust
pub struct NewSession { pub home: HomeState, pub mac: Option<String>, pub metro: Option<FoundMetro> /* Task 9 */ }
impl App {
    /// The seam plan 3's start_session reuses: a session on `mac` (Mac key) with `device` (a query, or the default free one).
    pub fn start_session(&mut self, el: &ActiveEventLoop, mac: String, device: Option<String>) -> Result<SessionId, String>;
    pub fn stop_session(&mut self, id: SessionId); // stops it, closes its pop-out, picks the next tab, conns.retain(used)
}
pub fn visible(selected: Option<SessionId>, popouts: &[SessionId]) -> HashSet<SessionId>;
pub fn after_popout_close(a: PopOutClose) -> (bool /*close window*/, bool /*stop session*/);
pub enum Target { Select(SessionId), Start }
pub fn request_target(sessions: &Sessions, mac: &str, udid: &str) -> Target;
```

Behaviour:
- The main window opens at start: 1100 × 760 points, no taller than 90% of the screen, not refitted to the phone.
- New session: the Mac list and pairing (`home`), then `pick_simulator` with that Mac's free simulators (it waits for `devices_loaded`), then `start_session`, and the new tab is selected.
- Pop out (already popped out: bring that window to the front).
- Closing a pop-out asks `popout_close`.
- Closing the main window asks `quit_question`, always. On Quit:
  - every session `stop` (recordings are saved within today's 15 s),
  - pop-outs close,
  - each session's Metro port is removed (Task 9),
  - `el.exit()`.
- A forwarded `Request` brings the main window to the front. With `device`, it uses the current Mac (`config::load()`) and calls `request_target`, which selects an existing tab or `start_session`s. It waits in `pending` until that Mac's devices load, as today.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn visible_is_the_selected_tab_and_the_popouts() { assert_eq!(visible(Some(S1), &[S3]), HashSet::from([S1, S3])); assert!(visible(None, &[]).is_empty()); }
#[test] fn after_popout_close_keeps_or_stops() {
    assert_eq!(after_popout_close(PopOutClose::BackToApp), (true, false));
    assert_eq!(after_popout_close(PopOutClose::CloseSession), (true, true));
    assert_eq!(after_popout_close(PopOutClose::Cancel), (false, false));
}
#[test] fn request_target_selects_an_open_simulator_on_that_mac_only() { /* udid X on Mac A → Select(S1) for A, Start for B */ }
```

- [ ] **Step 2: Run** `cargo test` in `desktop/`. Expected: FAIL.
- [ ] **Step 3: Implement** the wiring. After every select, pop-out, stop or close, call `sync_visibility()` (Task 6).
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/`. Then by hand against a test host on 7979 (temp `IOSWAY_CLIENT_HOME`):
  - two sessions; switching tabs shows the last frame at once (host log: no new "viewer joined");
  - pop out and close with "Back to the app": the tab still streams;
  - closing the main window asks, and Quit ends everything.
- [ ] **Step 5: Commit** `agent: the main window with sessions, tabs, pop-outs and the close question`.

### Task 9: Metro popup and runs through the shared run path

**Files:**
- Modify: `desktop/src/gpu/mod.rs`:
  - `on_metros`: poll always; a new, not-dismissed Metro queues a popup in the main window, one at a time.
  - `on_metro_answer`, `start_run`, and each session's `MetroState` from the last poll.
  - On session stop and on quit, `tunnel_files::remove_port` unless another session on that Mac uses the port.
  - `UiEvent::RunLine` / `RunDone` handling.
- Modify: `desktop/src/gpu/viewer.rs` (show `app_ui::metro_popup` in the main window; delete the old `expo` prompt), `desktop/src/gpu/ui.rs` (delete `expo_prompt`), `desktop/src/core/ui.rs` (`RunLine { session, line }`, `RunDone { session, result }`).
- Modify: `desktop/src/gpu/platform.rs` (`pid_alive`, `cli_exe`, `AppHelpers`) and `desktop/Cargo.toml` (`windows` feature `Win32_System_Threading`, for `OpenProcess` / `GetExitCodeProcess` and the creation flags).
- Test: in-file tests in `gpu/mod.rs` and `gpu/platform.rs`.

**Interfaces:**
- Consumes: `iosway_core::run_ios::{run_ios, IosOptions, RunLine, RunOutcome}` and `tunnel_files::{HelperProcess, remove_port}` (Tasks 2 and 3); `should_ask` / `metro_key` (kept); `app_ui::{metro_popup, preselect, MetroAnswer}`.
- Produces:

```rust
// gpu/platform.rs
pub fn pid_alive(pid: u32) -> bool;                  // Windows: OpenProcess + GetExitCodeProcess; Unix: `kill -0` (as the CLI)
pub fn cli_exe() -> Result<PathBuf, String>;         // iosway(.exe) next to current_exe(); the error names the path looked at
pub struct AppHelpers;                               // impl HelperProcess: alive = pid_alive; spawn = spawn_detached(cli_exe, ["tunnel","serve","--mac",id], store.dir())
// gpu/mod.rs
pub fn run_options(s: &Session) -> (String /*mac key*/, IosOptions); // device = udid, metro_port = metro.port, the rest default (tunnel)
pub fn metro_state(m: Option<&Metro>, last_poll: &HashSet<MetroKey>) -> MetroState;
pub fn port_still_used(sessions: &Sessions, mac: &str, port: u16, except: SessionId) -> bool;
// core/ui.rs
RunLine { session: SessionId, line: iosway_core::run_ios::RunLine },
RunDone { session: SessionId, result: Result<Option<u16> /*mac port*/, String> },
```

Behaviour:
- `Connect(id)`: sets `session.metro = Some(Metro { port, root, mac_port: None })`, then `start_run(id)`. It spawns `run_ios(&store, Some(&mac), &root, opts, &AppHelpers, sink)` on `sh.rt`. The sink sends `UiEvent::RunLine`; `Ok(Some(o))` gives `RunDone(Ok(o.mac_port))`, `Ok(None)` gives "Lost the connection to the Mac.", and `Err(e)` gives the error, with its tail lines pushed to the output first (as `run_for_window` did).
- `New`: opens New session with `metro` set, then connects it after Start.
- `NotNow`: dismissed until that Metro restarts (`should_ask` as today).
- A run already going on that session: Connect only sets the Metro and says "A run is already going" in its output.
- Spec non-goal: the app never starts or stops a Metro.
- No "Run again" button and no native log streaming in the panel. Add either when asked.

- [ ] **Step 1: Write the failing tests.**

```rust
#[test] fn run_options_use_the_sessions_simulator_and_metro_port() {
    let (mac, o) = run_options(&session_with(MAC_B, "UDID-2", Metro { port: 8082, root: "/p/app".into(), mac_port: None }));
    assert_eq!(mac, MAC_B); assert_eq!(o, IosOptions { device: Some("UDID-2".into()), metro_port: 8082, ..Default::default() });
}
#[test] fn metro_state_follows_the_last_poll() { /* in poll → Running{8081, mac_port}; not in poll → Stopped{8081}; None → None */ }
#[test] fn a_port_another_session_uses_stays() { /* S1 and S2 on Mac A both :8081 → true except S1; S3 on Mac B :8081 doesn't count for A */ }
#[test] fn this_process_is_alive() { assert!(platform::pid_alive(std::process::id())); assert!(!platform::pid_alive(0)); }
#[test] fn cli_exe_is_next_to_the_app() { /* the error mentions current_exe's dir joined with iosway(.exe) when missing */ }
```

- [ ] **Step 2: Run** `cargo test` in `desktop/`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test && cargo check` in `desktop/` and `cargo build` at the root (so `iosway` sits next to `iosway-agent`). Then by hand with a test host on 7979 and an Expo app on Metro 8081:
  - the popup preselects the only session without a Metro;
  - Connect shows sync/build/launch lines in that session's output panel and "Metro :8081 → Mac :18081" in the left panel;
  - Stop session removes the port from `tunnel-<id>.json`.
- [ ] **Step 5: Commit** `agent: the Metro popup connects a session and runs it through the shared run path`.

### Task 10: Docs and the real-machine check

**Files:**
- Modify:
  - `docs/guide/daily-use.md` and `docs/guide/simulator-window.md` (the app, sessions, tabs, pop-out, the Metro popup, `iwa start`; no server keys, no `--new-window`/`--replace`)
  - `docs/guide/install-client.md` (`iosway` / `iwa` opens the app)
  - `docs/protocol.md` (Task 1's rows; tunnel files are per Mac in the "Tunnel" PC-side notes)
  - `AGENTS.md` (where it mentions the terminal server)
  - `TODO.md` (tick M5 round 2 phase 1 items)
  - `PROGRESS.md` (log entry at the top)
- [ ] **Step 1:** Run `grep -rn "terminal server\|press v\|Stop iosway\|new-window\|--replace\|windows.json\|tunnel.json\|--link" docs README.md AGENTS.md TODO.md` and update each hit that describes the old behaviour (leave the old specs and plans as they are).
- [ ] **Step 2: Real-machine check (maintainer present, not in CI).** Use a branch host on 7979 (temp `IOSWAY_HOME`) and a temp `IOSWAY_CLIENT_HOME`, on Windows and on macOS:
  - `iwa start` returns at once and a second `iwa start` brings the window forward;
  - two sessions on two simulators of one Mac, then one on a second Mac if available;
  - tab switch is instant, with no "viewer joined" in the host log;
  - a pop-out plus its tab both control the simulator;
  - two Expo apps on 8081 and 8082 each connect through the popup and get their own Mac ports;
  - closing the main window asks, then quits, and the tunnel helpers exit once their ports are gone;
  - no change in video latency, input, clipboard or high-DPI.
- [ ] **Step 3: Commit** `docs: the iosway app with many sessions`.

## Calls made when the plan was written (the maintainer can overrule)

1. **The app runs the CLI's tunnel helper.** For a session's Metro the app starts `iosway tunnel serve --mac <id>` from the `iosway` exe next to `iosway-agent` (the installers' layout; a dev build needs both built). One helper per Mac serves the app, `iosway run ios`, `reverse` and `mcp`, so they never replace each other's tunnel.
2. **The current Mac.** The app no longer follows or changes config.json's current Mac; only pairing sets it, and `iosway view --device` uses it. Sessions on several Macs make "current" meaningless inside the app.
3. **Closing the main window always asks**, even with no sessions, as the maintainer described it ("closing the GUI asks for confirmation").
