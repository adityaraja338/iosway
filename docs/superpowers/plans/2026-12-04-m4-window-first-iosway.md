# M4: window-first `iosway` — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.
>
> **This project:** each task is briefed to the `claude -p` CLI on its own; the maintainer's session reviews it before the next one. Checkpoint A is run by a person on the Windows PC.

**Goal:** Plain `iosway` opens one window (Macs list → pair → simulator, Expo noticed) and keeps a small server in the terminal; Windows joins the shared winit + wgpu window first.

**Architecture:** Phase 1 moves Windows onto `desktop/src/gpu/` (Media Foundation behind `Decoder`, Win32 clipboard, named-pipe single instance, WARP fallback) and deletes `desktop/src/win/` after a check on the Windows PC. Phase 2 adds egui (egui-winit + egui-wgpu) to that window for the menu, the question and the new screens; the phone frame and video stay custom-drawn. Phases 3–5 add several Macs to the client config, the home screen with pairing, and the server ↔ window link over the child's stdin/stdout.

**Tech Stack:** Rust 1.100; winit 0.30, wgpu 30, glyphon 0.12; egui / egui-winit / egui-wgpu **0.38** (they require wgpu ^30 and winit ^0.30.13 — the versions already in use); `windows` 0.58 (Media Foundation, clipboard, named pipes, message box).

**Spec:** `docs/superpowers/specs/2026-12-04-m4-window-first-iosway-design.md`

## Global Constraints

- No new network listener on the PC: single instance is a Unix socket (macOS/Linux) or a named pipe (Windows); the server ↔ window link is the child's stdin/stdout, one JSON object per line.
- Never stop or restart a Metro the user started. The window only reads `GET http://127.0.0.1:<port>/status` for ports 8081–8085.
- `iosway mcp` and every existing command keep their behaviour; `iosway view` still opens a window on its own (no server, no Run prompt).
- No back-compat: an old single-Mac `config.json` is not migrated (its `clientId` is kept; the PC pairs again once).
- Tests never touch the real host or real config: port 7878, `~/.iosway`, `~/.config/iosway`, `%APPDATA%\iosway`, `~/Library/LaunchAgents`, `~/.local/bin`. Use `IOSWAY_CLIENT_HOME` temp dirs, the mock agent in `crates/core/tests/`, `IOSWAY_MDNS_TARGET`, and local listeners on port 0.
- Never capture the user's screen: window checks use the debug-only `IOSWAY_VIEW_SNAPSHOT` and `IOSWAY_VIEW_SCRIPT` hooks.
- Plain words in every message (as the existing CLI texts). Exact texts this plan pins are quoted; others are the builder's within that rule.
- Every task ends green on: `cargo fmt --check -p iosway-core -p iosway-cli` (as CI; the desktop crate keeps its long-line style), `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check --target x86_64-pc-windows-msvc -p iosway-agent -p iosway-cli --tests`, `cargo clippy --target x86_64-pc-windows-msvc -p iosway-agent -p iosway-cli -- -D warnings` (until Task 3, lints inside `desktop/src/win/` are known and ignored), `npm test`.
- Version stays 0.13.0 (bumped at release). Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`; never push or tag.

## Review Focus

1. **The window opened with no config / an old flat config / an unreadable `config.json`** → the home screen (with the parse error as a line on it), never an error box and exit. Test in Task 8.
2. **The current Mac changes while windows are open** (picked in the window, or `iosway macs use` in a terminal) → all windows reconnect to the new Mac; no stream keeps talking to the old one. Test in Task 8 (window) and Task 5 (`load()` reads the file each call).
3. **Two Macs with the same `macName`**, or a Mac whose address changed → `macs use <name>` refuses an ambiguous name and lists `name (host)` for each; a Bonjour result with a paired `agentId` shows once, under Paired, with its new address saved. Tests in Tasks 5–7.
4. **A Metro that isn't Expo/RN** (port 8081 taken by something else, no `X-React-Native-Project-Root` header) or a Metro that restarts → no prompt for the first; the second asks again after "Not now". Test in Task 10.
5. **The window process dies or its pipe closes mid-run** → the server prints "Window closed. Press v for a new one, q to quit.", stays usable, and a run it started finishes in the terminal. Test in Task 12.

---

## Phase 1: Windows on the shared window

### Task 1: Media Foundation decoder behind `Decoder`

**Files:**
- Create: `desktop/src/decode/mediafoundation.rs`
- Modify: `desktop/src/decode/mod.rs` (`#[cfg(windows)] pub mod mediafoundation;`, `pick_new` returns it on Windows)
- Read for reference (don't change): `desktop/src/win/video.rs` lines 60–200 (the existing MF decoder: `aperture`, `set_output_type`, `decode`, `drain`)

**Interfaces:**
- Produces: `pub struct MediaFoundation; impl MediaFoundation { pub fn new() -> Result<Self, String> }`, `impl Decoder for MediaFoundation` returning `FrameData::Nv12` with CPU planes (stride from the sample's 2D buffer; size cropped to the minimum display aperture).
- Software MFT only (no D3D manager): frames go to wgpu like the other decoders. `CoInitializeEx(COINIT_MULTITHREADED)` on first use on the decoder's thread.

- [ ] **Step 1: Write the failing test** in `mediafoundation.rs`, `#[cfg(test)]`, same shape as the VideoToolbox test (`videotoolbox.rs:254`): `decodes_the_sample` reads `tests/data/sample.h264`, feeds each access unit (`super::nal_units` grouping as in `mod.rs:170`), asserts at least one `Frame` with `width`/`height` equal to the VideoToolbox test's values and `FrameData::Nv12` whose `y.data.len() >= y.stride * height`.
- [ ] **Step 2: Run** `cargo check --target x86_64-pc-windows-msvc -p iosway-agent --tests` → fails (no module). The test itself runs on Windows only (Checkpoint A); on the Mac the target check is the gate.
- [ ] **Step 3: Implement** by moving the decode half of `win/video.rs` (not the D3D11/Direct2D renderer) into `MediaFoundation`.
- [ ] **Step 4: Run** the Global Constraints checks → pass.
- [ ] **Step 5: Commit** `agent: Media Foundation decoder behind Decoder`.

### Task 2: The winit + wgpu window on Windows

**Files:**
- Modify: `desktop/src/main.rs` (Windows uses `gpu::main`; `mod win` stays compiled but unused until Task 3), `desktop/Cargo.toml` (glyphon, wgpu, zune-jpeg for all targets), `desktop/src/gpu/mod.rs` (single instance), `desktop/src/gpu/platform.rs` (Windows clipboard, dark mode, downloads, timestamp), `desktop/src/gpu/render.rs` (adapter fallback), `desktop/src/gpu/chrome.rs` (font family per OS), `desktop/src/gpu/viewer.rs` (any `cfg` that assumes not-Windows)
- Read for reference: `desktop/src/win/mod.rs` (mutex, error box), `desktop/src/win/app.rs` (clipboard, dark mode)

**Interfaces:**
- Produces in `gpu::platform` (Windows bodies; signatures already used by the viewer): `set_clipboard(&str) -> bool`, `clipboard() -> Option<String>` (Win32 `OpenClipboard`/`CF_UNICODETEXT`), `desktop_dark() -> bool` (HKCU `...\Themes\Personalize\AppsUseLightTheme == 0`), `downloads_dir()`, `timestamp()`, `error_box(msg: &str)` (`MessageBoxW` on Windows; `eprintln!` elsewhere).
- Single instance on Windows: named pipe `\\.\pipe\iosway-agent-<same 16-hex hash socket_path() uses>`; `forward_to_running` writes the request JSON and returns true if a server answered; `listen` serves one message per connection into `UiEvent::Request` (as the Unix socket). Unix code unchanged.
- Adapter: `request_adapter` with the surface; on `None`, retry with `force_fallback_adapter: true` (WARP); on `None` again, `error_box("iosway couldn't start its window: no graphics adapter, not even the software one (WARP). Update the graphics driver.")` and exit 1.
- Startup errors (config) use `error_box` on Windows (the exe has `windows_subsystem = "windows"`, so stderr is invisible).

- [ ] **Step 1: Write the failing tests** (pure, run on the Mac):
  - `gpu/mod.rs`: `pipe_name_matches_socket_hash` — `pipe_name()` ends with the same 16 hex digits as `socket_path()`'s file stem, and starts with `\\.\pipe\iosway-agent-`. (`pipe_name` is plain string logic, compiled on every OS.)
  - `gpu/render.rs`: `adapter_order` — a pure helper `fn adapter_attempts() -> [bool; 2]` returns `[false, true]` (normal, then fallback).
- [ ] **Step 2: Run** `cargo test -p iosway-agent pipe_name adapter_order` → fail.
- [ ] **Step 3: Implement** the files above.
- [ ] **Step 4: Run** the Global Constraints checks → pass; `cargo build --release -p iosway-agent` on the Mac still works and `IOSWAY_VIEW_SCRIPT` debug runs unchanged.
- [ ] **Step 5: Commit** `agent: Windows uses the winit + wgpu window`.

### Checkpoint A: the Windows PC (a person, through the Windows session)

Build `iosway-agent.exe` from this commit on the Windows PC and compare with 0.13.0 on the same Mac and simulator:
- `cargo test -p iosway-agent` (runs `decodes_the_sample`).
- `iosway view`: live video, ≥ 30 fps while scrolling, input latency no worse; copy/paste both ways; two windows (`iosway view -d <other>` → new window question); 150 % display scaling sharp; dark mode follows Windows; `iosway view` again forwards to the running copy.
- `IOSWAY_VIEW_SNAPSHOT` on a debug build for a picture (no screen capture).

Pass → Task 3. Fail → fix in Task 2 before anything is deleted. Tasks 4–6 may run while this check waits; Tasks 7+ start after it passes.

### Task 3: Delete the Win32 window

**Files:**
- Delete: `desktop/src/win/`
- Modify: `desktop/src/main.rs`, `desktop/Cargo.toml` (drop the Direct2D, DirectWrite, Direct3D11, Dxgi, Imaging, Gdi, Controls, Dwm features no remaining code uses), `desktop/src/core/mod.rs` and other `cfg_attr(windows, allow(dead_code))` / `cfg_attr(not(windows), …)` notes that referred to the Win32 window (delete code only it used: `core::video`, parts of `core::layout` — whatever `cargo clippy` reports dead), `desktop/src/core/ui.rs` comment on `Request`, `TODO.md` (tick the "[view] Move Windows onto the winit + wgpu renderer" line).

- [ ] **Step 1:** Delete and trim.
- [ ] **Step 2: Run** the Global Constraints checks → pass (dead code warnings are errors, so leftovers show up).
- [ ] **Step 3: Commit** `agent: remove the Win32 window (Windows uses winit + wgpu)`.

## Phase 2: egui in the window

### Task 4: egui for the device menu and the question

**Files:**
- Modify: `desktop/Cargo.toml` (`egui = "0.38"`, `egui-winit = "0.38"`, `egui-wgpu = "0.38"`, default features off where they pull in a second wgpu backend set), `desktop/src/gpu/render.rs` (an egui pass after the scene, same surface and encoder), `desktop/src/gpu/viewer.rs` (menu and question as egui; window events go to egui first), `desktop/src/gpu/chrome.rs` (delete `menu`, `menu_geometry`, `MenuItem`, `Ask`, `ask_geometry`, `ask_body`, `ask`)
- Create: `desktop/src/gpu/ui.rs` (theme + the two egui pieces)

**Interfaces:**
- Produces in `gpu/ui.rs`:
  - `pub fn theme(ctx: &egui::Context, dark: bool)` — today's colours (`chrome::Theme`) on egui's `Visuals`.
  - `pub fn device_menu(ctx, items: &[MenuItem], current: Option<&str>) -> Option<String>` (udid picked; `MenuItem { udid, name, state }` moves here).
  - `pub fn ask(ctx, current: &str, new: &str) -> Option<Answer>`; `pub enum Answer { ThisWindow, NewWindow, Cancel }`.
- `Viewer` owns an `egui_winit::State`; `Gpu` owns one `egui_wgpu::Renderer`. `on_window_event` gives events to egui first and drops those egui consumed (`EventResponse::consumed`), so taps on the menu never reach the simulator.
- `IOSWAY_VIEW_SCRIPT` keeps its step names; steps that clicked the old menu/question call the same viewer methods the egui answers call.

- [ ] **Step 1: Write the failing tests** (egui runs headless with `Context::run` and synthetic `RawInput`):
  - `ui.rs`: `device_menu_returns_the_clicked_udid` — two items, a pointer press/release at the second row's rect (from the first frame's output) → `Some("UDID-2")`.
  - `ui.rs`: `ask_cancel_on_escape` — `Key::Escape` pressed → `Some(Answer::Cancel)`.
- [ ] **Step 2: Run** `cargo test -p iosway-agent ui::` → fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the Global Constraints checks; a debug run with `IOSWAY_VIEW_SCRIPT="menu; wait 300; pick 1"` and `IOSWAY_VIEW_SNAPSHOT=…bmp` against the test host shows the egui menu and switches device.
- [ ] **Step 5: Commit** `agent: egui for the device menu and the question`.

## Phase 3: several Macs

### Task 5: Core — a list of paired Macs

**Files:**
- Modify: `crates/core/src/config.rs`, `crates/core/src/pairing.rs`, `crates/core/src/lib.rs` (exports)
- Test: unit tests in `config.rs`, `pairing.rs`; `crates/core/tests/protocol.rs` (pairing against the mock agent)

**Interfaces:**
- File shape (`config.json`): `{"clientId": "...", "current": "<key>", "macs": [ {host, port, token, agentId?, macName?, tokenKind?, tokenIssuedAt?, wake?, ...unknown keys kept} ]}`. An entry's key is its `agentId`, else `"<host>:<port>"`. A flat old file reads as no Macs (its `clientId` kept).
- `Config` stays the per-Mac type every command uses (its fields unchanged; `client_id` filled from the file's top level on load).
- Produces on `ConfigStore` (each call reads the file; no caching):
  - `load(&self) -> Option<Config>` — the current Mac (unchanged signature; None when no Macs or no current).
  - `save(&self, cfg: &Config) -> Result<PathBuf>` — upserts the entry with `cfg`'s key (an `agentId` match replaces an entry that had another address) and makes it current. `require()` and token rotation keep working through it.
  - `macs(&self) -> Vec<Config>` (file order), `current_key(&self) -> Option<String>`.
  - `use_mac(&self, name_or_key: &str) -> Result<Config>` — matches key, then `macName` (case-insensitive), then host; none → `Error::Other("No paired Mac called <x>. Paired: <names>.")`; several by name → `Error::Other("Several Macs are called <x>: <name (host)>, …. Use the address instead.")`.
  - `remove_mac(&self, key: &str) -> Result<()>`; removing the current one makes the first remaining one current (or none).
  - `pub fn key(cfg: &Config) -> String`.
- `pairing::pair_with_code` saves through `save` (adds and makes current). `pairing::unpair(store, name: Option<&str>)` resolves like `use_mac` (default current), sends `DELETE /pair` to that Mac, then `remove_mac`.
- `pub fn pair_error_text(err: &Error, force: bool) -> Option<PairProblem>` in `pairing.rs`, moved from `cmd/pair.rs` so the window and CLI word errors the same: `pub enum PairProblem { WrongCode { attempts_left: u64, text: String }, Locked(String), Closed(String), InUse { by: String } }` using the existing `LOCKED`, `CLOSED`, `wrong_code()` texts and the "another iosway install on …" rule.

- [ ] **Step 1: Write the failing tests:**
  - `config.rs`: `two_macs_round_trip` (save A, save B → `macs()` = [A, B], `load()` = B, `client_id` same on both); `save_with_known_agent_id_replaces_the_old_address`; `use_mac_by_name_host_and_key`; `use_mac_ambiguous_name_lists_both` (message contains both hosts); `remove_current_makes_first_current`; `old_flat_file_reads_as_no_macs_but_keeps_client_id`; `unknown_keys_in_an_entry_survive_save`; `load_reads_the_file_each_time` (another `ConfigStore` on the same dir changes current → the first store's `load()` sees it).
  - `pairing.rs`: `pair_error_text_maps_each_code` (wrong-code with attemptsLeft 2, pairing-locked, pairing-closed, in-use with by = `client_name()` → "another iosway install on …").
  - `protocol.rs`: `pairing_a_second_mac_keeps_the_first`; `unpair_by_name_removes_only_that_mac`.
- [ ] **Step 2: Run** `cargo test -p iosway-core` → those fail.
- [ ] **Step 3: Implement.** Replace the old config tests that assert the flat shape.
- [ ] **Step 4: Run** the Global Constraints checks → pass. Rust e2e tests that write a flat `config.json` fixture (`crates/cli/tests/e2e.rs`, helpers) write the new shape.
- [ ] **Step 5: Commit** `core: several paired Macs, one current`.

### Task 6: CLI — `iosway macs`, `macs use`, `unpair [<name>]`

**Files:**
- Create: `crates/cli/src/cmd/macs.rs`
- Modify: `crates/cli/src/main.rs` (dispatch `"macs"`), `crates/cli/src/cmd/pair.rs` (use `pair_error_text`; after pairing print "Now using <Mac>." when other Macs are paired), `crates/cli/src/cmd/unpair.rs` (optional name), `crates/cli/src/help.rs`
- Test: `crates/cli/tests/e2e.rs`

**Interfaces:**
- `iosway macs`: one line per Mac, current first marked `●`, others `○`: `● Aditya's Mac mini  192.168.1.20:7878` ; none → "No Macs paired yet. Run iosway pair." exit 0.
- `iosway macs use <name>` → "Now using <Mac>." exit 0; errors from `use_mac`, exit 1.
- `iosway unpair [<name>]` → the existing messages, for that Mac.

- [ ] **Step 1: Failing e2e tests:** `macs_lists_current_first`, `macs_use_switches_and_devices_uses_it` (two mock agents; `iosway devices` hits the second after `macs use`), `macs_use_unknown_name_is_exit_1`, `unpair_by_name_keeps_the_other`.
- [ ] **Step 2: Run** `cargo test -p iosway-cli --test e2e macs unpair` → fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the Global Constraints checks → pass.
- [ ] **Step 5: Commit** `cli: iosway macs, macs use, unpair <name>`.

## Phase 4: home screen and pairing (after Checkpoint A)

### Task 7: Core — the Macs list for the home screen

**Files:**
- Create: `crates/core/src/macs.rs`
- Modify: `crates/core/src/lib.rs`

**Interfaces:**
- `pub struct MacList { pub paired: Vec<MacRow>, pub nearby: Vec<FoundMac>, pub before: Vec<MacRow> }`; `pub struct MacRow { pub cfg: Config, pub current: bool }`.
- `pub fn group(saved: Vec<Config>, current: Option<&str>, online: &HashSet<String>, found: Vec<FoundMac>) -> MacList` (pure): a saved Mac is `paired` if its key is in `online`, else `before`; a found Mac whose `agent_id` matches a saved entry is dropped from `nearby` (and counts as online — see `list`); sorted by name.
- `pub async fn list(store: &ConfigStore) -> MacList`: in parallel, `Client::probe_health` on each saved address (1.5 s) and `discovery::browse(DEFAULT_TIMEOUT)`; a saved Mac that didn't answer but was found by `agentId` gets its new host/port saved (through `ConfigStore::save` **without** changing current — add `save_entry(&self, cfg) -> Result<()>` for that) and counts as online.

- [ ] **Step 1: Failing tests:** `group_splits_online_and_offline`, `group_lists_a_found_paired_mac_once`, `group_sorts_by_name`; `list_moves_a_mac_found_at_a_new_address` (mock agent + `IOSWAY_MDNS_TARGET` fake answer, as the discovery tests do) → entry's host updated, current unchanged.
- [ ] **Step 2: Run** `cargo test -p iosway-core macs` → fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the Global Constraints checks → pass.
- [ ] **Step 5: Commit** `core: the Macs list (paired, on this network, paired before)`.

### Task 8: The home screen and pairing in the window

**Files:**
- Create: `desktop/src/gpu/home.rs` (the home window: egui only)
- Modify: `desktop/src/gpu/mod.rs` (start without a pairing; `Shared.cfg: Option<Config>`; switching Mac), `desktop/src/core/config.rs` (`load()` → `Result<Option<Config>, String>`), `desktop/src/core/net.rs` (`session_task` stoppable: returns a `TaskHandle`), `desktop/src/core/ui.rs` (new events), `desktop/src/gpu/viewer.rs` ("Macs" toolbar button), `desktop/src/gpu/chrome.rs` (the button's hit area, `Hit::Macs`)

**Interfaces:**
- Startup: no current Mac, or the current Mac not answering and not found → one home window. A current Mac that answers → today's simulator window (spec goal 6).
- Home rows and actions (spec sketch): Paired `● <name> online [Open ›]`; On this network `○ <name> not paired [Pair ›]`; Paired before `◌ <name> offline [Wake ›]` (only with `wake` saved) `[Forget]`. A [Refresh] button; auto-refresh every 5 s while the home window is open (runs `macs::list` on the runtime; result as `UiEvent::Macs(MacList)`).
- Pair: a 6-digit box (digits only, auto-submits at 6), errors from `pair_error_text` shown under it; `InUse { by }` shows "The Mac is in use by <by> right now." with [Take over] (re-sends the same code with `force: true`) and [Cancel].
- Open / paired: `store.use_mac(key)`, then `Shared` swaps `cfg`, the HTTP client, the input poster and the session task (old ones stopped), `devices` cleared; the home window becomes the simulator view; every other open window reconnects. Emits `UiEvent::Log(format!("Now using {name}"))` (Task 11 sends it to the server; without the server it's dropped).
- "Macs" button on the toolbar → that window becomes the home window (the connection stays until another Mac is opened).
- Wake: `wake::send`, then "Waking <name>…" and the next refreshes; Forget: `store.remove_mac(key)` (no Mac call — it's offline).
- Errors reading `config.json` show as a line on the home screen.

- [ ] **Step 1: Failing tests** (egui headless as in Task 4):
  - `home.rs`: `rows_show_the_three_groups` (a `MacList` with one of each → texts "Paired", "On this network", "Paired before", and the action labels "Open", "Pair", "Wake", "Forget" are laid out); `wake_hidden_without_wake_info`; `code_box_takes_digits_only_and_submits_at_six` (typing `12a3456` → submit `"123456"`); `in_use_offers_take_over` (an `InUse` problem → a "Take over" button whose click returns `HomeAction::Pair { force: true, .. }`).
  - `core/config.rs` (desktop): `load_with_no_file_is_ok_none`, `load_with_bad_json_is_err_with_the_path`.
- [ ] **Step 2: Run** `cargo test -p iosway-agent home config` → fail.
- [ ] **Step 3: Implement.** `home.rs` exposes `pub fn home(ctx, state: &mut HomeState, list: &MacList) -> Option<HomeAction>`; `pub enum HomeAction { Open(String), Pair { host: String, port: u16, code: String, force: bool }, Wake(String), Forget(String), Refresh }`.
- [ ] **Step 4: Run** the Global Constraints checks. Against the test host (temp `IOSWAY_CLIENT_HOME`, port 7979, `iwh pair` code from the test host): debug run with `IOSWAY_VIEW_SNAPSHOT` shows the home screen, pairing with the code opens the simulator view, "Macs" returns home.
- [ ] **Step 5: Commit** `agent: home screen with the Macs list and pairing`.

## Phase 5: the server, Expo prompt, close question

### Task 9: Core — the link messages and finding Metro

**Files:**
- Create: `crates/core/src/link.rs`
- Modify: `crates/core/src/metro.rs`, `crates/core/src/lib.rs`

**Interfaces:**
- `link.rs` (serde, one JSON object per line):
  - `pub enum ToServer { Log(String), Run { project: PathBuf, device: String, metro_port: u16 }, Stop }` ↔ `{"log": "..."}`, `{"run": {"project", "device", "metroPort"}}`, `{"stop": true}`.
  - `pub enum ToWindow { RunLine(String), RunDone { ok: bool, error: Option<String> }, NewWindow }` ↔ `{"run": {"line": "..."}}`, `{"run": {"done": true, "ok": bool, "error"?: "..."}}`, `{"newWindow": true}` (the last one is this plan's addition to the spec's protocol: see Task 11's `v`).
  - `pub fn encode<T: Serialize>(m: &T) -> String` (no newline inside, `\n` at the end); `pub fn decode_to_server(line: &str) -> Option<ToServer>`, `decode_to_window(line: &str) -> Option<ToWindow>` (unknown or bad lines → None).
- `metro.rs`: `pub const METRO_PORTS: RangeInclusive<u16> = 8081..=8085;` `pub struct FoundMetro { pub port: u16, pub root: PathBuf }`; `pub async fn find_metros() -> Vec<FoundMetro>` — `GET /status` with a 500 ms timeout per port, in parallel; kept only when the body is `packager-status:running` **and** the header `X-React-Native-Project-Root` is present. `async fn metro_at(port) -> Option<FoundMetro>` is the per-port part, tested directly.

- [ ] **Step 1: Failing tests:** `link` round trips for each message with the exact JSON above; `decode_ignores_garbage_and_unknown_keys`; `metro_at_reads_the_project_root` (a `TcpListener` on port 0 answering the status body and header); `metro_at_without_the_header_is_none`; `metro_at_closed_port_is_none`.
- [ ] **Step 2: Run** `cargo test -p iosway-core link metro` → fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the Global Constraints checks → pass.
- [ ] **Step 5: Commit** `core: server-window link messages, find Metro on 8081-8085`.

### Task 10: The window — Expo prompt, link, close question

**Files:**
- Create: `desktop/src/gpu/link.rs` (stdin reader thread → `UiEvent::Link(ToWindow)`; `send(ToServer)` writes a line to stdout)
- Single instance and `--link`: a linked process never forwards to a running copy and never listens for `iosway view` requests (an `iosway view` copy may run beside it); otherwise the server's child would hand off and exit at once. `ToWindow::NewWindow` opens a fresh window in the linked process.
- Modify: `desktop/src/core/mod.rs` (`Request.link: bool` from `--link`), `desktop/src/gpu/mod.rs` (Metro poll task every 3 s; close handling), `desktop/src/gpu/viewer.rs` (the prompt and progress line, egui), `desktop/src/gpu/ui.rs` (`expo_prompt`, `close_question`)

**Interfaces:**
- Metro watch (runs while a Mac is current): on a `FoundMetro` whose `(port, root)` wasn't seen in the last poll, the window in front asks: "Expo is running for <root folder name>. Run it on <device name>?" [Run] [Not now]. "Not now" is remembered per `(port, root)` until that Metro is gone for one poll.
- With `--link`: Run → `ToServer::Run { project: root, device: udid, metro_port: port }`; `RunLine` shows as one progress line under the toolbar (last line only); `RunDone { ok: false, error }` shows the error as a toast (err); `ok: true` clears the line. Without `--link`: no Run button; the prompt reads "Expo is running for <name>. Run it with iosway run ios in <root>." [OK].
- `UiEvent::Log` → `ToServer::Log` when linked.
- Close with `--link`: the last window's close asks [Close the window] [Stop iosway] [Cancel] (egui). Close → exit the process; Stop → send `ToServer::Stop`, then exit. Not the last window, or not linked → closes as today.
- stdin closed (server gone) → the window keeps running, linked features turn off.

- [ ] **Step 1: Failing tests:** `ui.rs`: `expo_prompt_run_and_not_now` (headless clicks → `Some(true)` / `Some(false)`); `close_question_answers` (three buttons → `Close`/`Stop`/`Cancel`); `gpu/mod.rs` (pure): `metro_seen_rules` — a helper `fn should_ask(prev: &HashSet<(u16, PathBuf)>, dismissed: &HashSet<(u16, PathBuf)>, now: &[FoundMetro]) -> Vec<FoundMetro>` asks once for a new Metro, not again while dismissed, again after it disappeared for a poll; `core/mod.rs`: `request_reads_link`; `gpu/mod.rs`: `linked_launch_skips_forwarding` (a pure `fn single_instance(req: &Request) -> bool` is false with `link`).
- [ ] **Step 2: Run** `cargo test -p iosway-agent` → fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the Global Constraints checks. Debug run with a fake Metro (`python3 -m http.server` won't send the header; use a tiny Node one-liner answering `/status` with the header on 8082) and the test host: the prompt appears with `IOSWAY_VIEW_SNAPSHOT`; piping `{"run":{"line":"Building…"}}` into stdin shows the progress line.
- [ ] **Step 5: Commit** `agent: Expo prompt, link to the server, close question`.

### Task 11: The server — plain `iosway`

**Files:**
- Modify: `crates/cli/src/main.rs` (`wants_session` = both stdin and stdout are terminals; no project needed), `crates/cli/src/cmd/session.rs` (the server), `crates/cli/src/cmd/view.rs` (expose `pub(crate) fn agent_exe() -> Result<PathBuf>` from the existing candidate logic), `crates/cli/src/help.rs`

**Interfaces:**
- `session::run()` no longer requires a pairing or a project. It prints `iosway <VERSION> · <project or "no project"> · <Mac or "no Mac yet">`, spawns the window (`agent_exe()` with `--link --action new`, stdin/stdout piped, stderr inherited), and loops over keys, the window's lines and its exit.
- Window lines: `Log(text)` → printed (dim, as other session lines); `Run{..}` → `run_ios_with(&project, IosOptions { device: Some(device), metro_port, ..default }, sink)` in the background with each sink line printed **and** sent as `RunLine`, then `RunDone`; a second Run while one is going → `RunDone { ok: false, error: "A run is already going; wait for it to finish." }`; `Stop` → quit (exit 0).
- Window exit (any reason, including stdout EOF) → "Window closed. Press v for a new one, q to quit." A run it started keeps going in the terminal.
- Keys: `v` sends `ToWindow::NewWindow` when the linked window process is alive, else spawns a new one; `i` `r` `l` `d` need a current Mac (`ConfigStore::from_env().load()` at the key press; none → "Pick a Mac in the window first."); `i`/`r`/`l` use the project in the current folder, else the root of the last Metro a window ran or `find_metros()` sees now, else "Start Expo in your project first."; `a`, `c`, `?`, `q` as today. The old persistent control connection and Metro-up/down lines are removed (the window shows the connection).
- Not a terminal → help, as today.

- [ ] **Step 1: Failing tests** (`session_loop` is already driven by fake `Actions`/`Term` in session.rs tests; extend those):
  - `v_with_a_live_window_sends_new_window_not_a_spawn`; `server_prints_window_logs`; `window_exit_prints_the_reopen_line`; `run_from_window_streams_lines_back_and_done` (fake run sink of two lines → the window side receives two `RunLine` then `RunDone{ok:true}`); `second_run_while_busy_is_refused`; `i_without_a_mac_says_pick_a_mac`; `i_without_project_or_metro_says_start_expo`; `stop_from_window_quits_0`.
  - `e2e.rs`: `plain_iosway_without_a_terminal_prints_help` (unchanged behaviour, kept as a guard).
- [ ] **Step 2: Run** `cargo test -p iosway-cli session` → fail.
- [ ] **Step 3: Implement.** The window process goes behind a small trait in session.rs (`spawn_window() -> (lines Receiver, Sender<ToWindow>, exit future)`) so tests use a fake.
- [ ] **Step 4: Run** the Global Constraints checks. Manually against the test host: `iosway` in an empty folder opens the home window; closing with "Close the window" leaves the server with the reopen line; `v` opens a new window; "Stop iosway" ends both.
- [ ] **Step 5: Commit** `cli: plain iosway starts the server and opens the window`.

### Task 12: Docs, and the end-to-end check

**Files:** `README.md` (the two-machine quick start: host install, client install, then `iosway`), `docs/guide/where-things-stand.md` (rows "Find the Mac", "Pair", "Notice Expo" → done; gaps list), the getting-started guide under `docs/guide/` that describes `iosway pair` first (window first, commands second), `docs/guide/` page for `iosway macs`, `TODO.md` (M4 items), `PROGRESS.md` (log line "2026-12-xx: M4 — window-first iosway").

- [ ] **Step 1: Failing test** for Review Focus 5 if Task 11 didn't already cover it: `window_killed_mid_run_keeps_the_run_and_prints_reopen` (fake window exits while the fake run is still sending lines → lines still printed, reopen line printed once, `v` works after).
- [ ] **Step 2:** Write the docs.
- [ ] **Step 3: Run** the Global Constraints checks → pass.
- [ ] **Step 4: Commit** `docs: M4 window-first iosway`.
- [ ] **Step 5: Checkpoint B (Windows PC and this Mac):** release builds of the branch; on Windows, `iosway` from `C:\Users\adi` (no project) → home → pair this Mac (fresh code, temp config) → simulator → `npx expo start` in the test app → prompt → Run → app on the simulator; close → reopen with `v`; Stop.
