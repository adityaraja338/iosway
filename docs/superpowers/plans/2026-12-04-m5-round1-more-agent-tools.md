# M5 round 1: more agent tools — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 12 more `iosway mcp` tools, a `--read-only` mode, and every agent action in the host log.

**Architecture:** Most tools wrap host routes that `iosway sim` and the window already use (`POST /sim`, `POST /record`, `GET /devices`). The host gains a `longpress` UI action, a `grant` sim action, `GET /crashes`, and logging of calls marked `X-Iosway-Caller: mcp`. Protocol 4.

**Tech Stack:** Node (host, `node:test`), Rust (`iosway-core`, `iosway-cli`), hand-rolled MCP JSON-RPC.

**Spec:** `docs/superpowers/specs/2026-12-04-m5-round1-more-agent-tools-design.md`

## Global Constraints

- No new setup on the Mac, no new listener on either side, no new storage (the host log is the action record).
- Never return video bytes or raw crash files to the agent: `record_stop` returns a path; crash summaries are capped.
- stdout of `iosway mcp` is only JSON-RPC; tool failures are `isError` results with a reason that says what to do next.
- Tests never touch the real host (port 7878, `~/.iosway`, `~/.config/iosway`, `~/Library/LaunchAgents`, `~/Library/Logs/iosway-host.log`), never boot simulators; host tests use `test/fakes/`.
- `PROTOCOL = 4` (host `src/common.js`, Rust `crates/core/src/version.rs`); `MIN_AGENT_PROTOCOL`/`MIN_CLIENT_PROTOCOL` stay 2.
- Version stays 0.12.0 (bumped at release).

## Review Focus

1. `send_push`, `grant_permission`, `crashes` before the app was ever run (no bundle id known) → `isError` "Run the app first (iosway run ios, or run_app …)", not a 500.
2. `record_stop` with no recording, `record_start` twice → clear `isError`, the server keeps going.
3. `--read-only`: the changing tools are absent from `tools/list` **and** refused when called by name.
4. `long_press` on a missing or ambiguous label → the same lists of what's on screen as `tap`.
5. `set_location` out of range (lat ∉ [-90, 90], lon ∉ [-180, 180]) or half given → `isError` before any host call.

---

### Task 1: Host — long press, grant, crashes, caller log, protocol 4

**Files:**
- Modify: `src/agent/ui.js` (`act`), `src/agent/server.js` (`simAction`, routes, logging), `src/agent/sim.js`, `src/common.js`, `src/agent/paths.js` (crash dir)
- Modify: `test/fakes/xcrun.js` (`simctl privacy`)
- Test: `test/ui.test.js`, `test/sim-actions.test.js` (new), `test/fixtures/crashes/*.ips` (new, small)
- Docs: `docs/protocol.md`

**Interfaces:**
- Produces (HTTP):
  - `POST /ui/action {action:"longpress", label|id|text|x,y, index?, seconds?}` → same shape as tap (`{ok, element}`); `seconds` default 1, clamped 0.3–5.
  - `POST /sim {action:"grant", value:<service>, device?, project?, bundleId?}` → `{ok, device}`; services: `all, calendar, contacts, location, location-always, photos, photos-add, media-library, microphone, motion, reminders, siri, camera`. No bundle id → 409 `{code:"no-app"}` "Run the app first".
  - `GET /crashes?device=&project=&bundleId=&since=<ISO>` → `{crashes:[{file, time, exception, reason, frames:[string]}]}`, newest first, max 5, `frames` = the crashed thread's top 10 symbols. Reads `*.ips` in `CRASH_DIR` (default `~/Library/Logs/DiagnosticReports`, override `IOSWAY_CRASH_DIR` for tests), keeping reports whose header `bundleID` is the app's. No bundle id → 409 `no-app`.
  - Requests with header `x-iosway-caller: mcp` to `POST /sim`, `POST /record`, `POST /ui/action`, `POST /input`, `POST /run` log one line: `[ISO] <route> <action> '<target>' on <device> (agent)` — never typed text or push payload contents.
  - `PROTOCOL = 4`.

- [ ] **Step 1: Write the failing tests**
  - `ui.test.js`: `longpress on a label presses its centre` — fake companion receives `touchAt DOWN`, a delay of 1000 ms, `touchAt UP` at the element centre; `longpress seconds 9 clamps to 5`; `longpress on a missing label is 404 not-found with the visible list`.
  - `sim-actions.test.js`: `grant runs simctl privacy grant <service> <bundle>` (fake xcrun call recorded with args `['simctl','privacy',UDID,'grant','camera','com.iosway.test.cng']`); `grant with an unknown service is 400`; `grant before any run is 409 no-app`.
  - `sim-actions.test.js`: `crashes returns the app's reports newest first` (fixtures: two `.ips` for `com.iosway.test.cng`, one for another bundle) → 2 items, `exception` e.g. `"EXC_CRASH (SIGABRT)"`, `frames.length <= 10`; `since filters older reports`; `crashes before any run is 409 no-app`.
  - `sim-actions.test.js`: `a call marked x-iosway-caller: mcp is logged` — `POST /sim {action:"dark"}` with the header logs a line matching `/sim dark .* on iPhone .* \(agent\)/`; without the header, no such line.
- [ ] **Step 2: Run them, see them fail:** `node --test test/ui.test.js test/sim-actions.test.js`
- [ ] **Step 3: Implement** in the files above: `act` accepts `longpress` (resolve target like tap, send `{kind:'longpress', nx, ny, ms}`); `sim.grant(udid, service, bundleId)`; `crashes.js`-free — keep it in `sim.js` as `listCrashes(bundleId, {since, max:5})` (parse the `.ips` two-part JSON: first line header, rest body; frames from the `faultingThread`'s `frames` with `symbol` or `imageOffset`); logging in the route switch; `PROTOCOL = 4`; `docs/protocol.md` sections for the three additions and the header.
- [ ] **Step 4: Run** `npm test` → all pass.
- [ ] **Step 5: Commit** `host: long press, grant, crash reports, agent action log (protocol 4)`.

### Task 2: Core client — protocol 4, caller header, crashes, long press

**Files:**
- Modify: `crates/core/src/client.rs`, `crates/core/src/types.rs`, `crates/core/src/version.rs`
- Test: `crates/core/tests/protocol.rs`

**Interfaces:**
- Consumes: Task 1's HTTP shapes.
- Produces:
  - `Client::with_caller(self, caller: &'static str) -> Client` — every request carries `X-Iosway-Caller: <caller>`.
  - `Client::crashes(&self, q: &CrashQuery) -> Result<Vec<CrashReport>>`; `CrashQuery { device: Option<String>, project: Option<String>, bundle_id: Option<String>, since: Option<String> }`; `CrashReport { file: String, time: String, exception: Option<String>, reason: Option<String>, frames: Vec<String> }`.
  - `UiAction` gains `seconds: Option<f64>` (serialized only when set); `"longpress"` is a valid `action`.
  - `version::PROTOCOL = 4`; `version::agent_tools_2_supported(health: &Health) -> bool` (agent protocol ≥ 4); `pub const AGENT_TOOLS_2_HOST_TOO_OLD: &str = "The Mac's iosway-host is too old for this tool. Update it on the Mac: npm i -g iosway-host@latest"`.
  - A 409 `no-app` maps to `Error::Other("Run the app first (iosway run ios, or run_app from an AI agent), so iosway knows which app this is.")`.
- [ ] **Step 1: Failing tests** (mock agent pattern in `protocol.rs`): `with_caller sends the header`; `crashes parses the list`; `crashes 409 no-app gives the run-first message`; `ui_action longpress sends seconds`; `agent_tools_2_supported is false for protocol 3`; update any test asserting `PROTOCOL == 3`.
- [ ] **Step 2: Run** `cargo test -p iosway-core` → those fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p iosway-core`, `cargo clippy -p iosway-core --all-targets -- -D warnings` → pass. Update Rust e2e strings that say "Protocol 3" (`crates/cli/tests/e2e.rs`) to 4.
- [ ] **Step 5: Commit** `core: protocol 4, caller header, crash reports, long press`.

### Task 3: MCP — the 12 new tools and `--read-only`

**Files:**
- Modify: `crates/cli/src/mcp/tools.rs`, `crates/cli/src/mcp/mod.rs` (option parsing, `tools/list`), `crates/cli/src/help.rs`
- Test: unit tests in `tools.rs` / `mod.rs` (mock agent)

**Interfaces:**
- Consumes: Task 2's API; existing `Client::devices`, `Client::sim(&SimRequest)`, `Client::record(device, start) -> Option<Vec<u8>>`, `Client::ui_action`.
- Produces tools (names exact; arguments):
  - `list_devices {}`, `boot_device {device}` (sets the server's device for later calls), `open_url {url}`, `set_appearance {mode: "dark"|"light"}`, `set_location {lat, lon} | {clear: true}`, `send_push {payload: object}`, `long_press {label|id|text|x,y, index?, seconds?}`, `record_start {}`, `record_stop {path?}` (writes the MP4 to `path`, default `<temp>/iosway-recording-<unix secs>.mp4`; returns `{path, bytes}`), `crashes {since?}`, `grant_permission {service}` (enum = Task 1's list), `erase_device {}` (description: "Wipes the simulator: every app and its data. Run run_app again afterwards.").
  - The client is built with `.with_caller("mcp")`.
  - `iosway mcp --read-only`: `tools/list` returns only `app_status, list_devices, screenshot, describe_ui, wait_for, logs, crashes`; any other tool call → `isError` "iosway mcp runs read-only (--read-only): <tool> changes the app or the simulator."
  - `long_press`, `crashes`, `grant_permission` check `agent_tools_2_supported` first (`AGENT_TOOLS_2_HOST_TOO_OLD`).
- [ ] **Step 1: Failing tests:** `tools/list names exactly the 24 tools` (12 old + 12 new, in a fixed order); `read-only lists the 7 and refuses tap`; `set_location rejects lat 91 and a lone lat` (no host request made); `record_stop without a recording is isError and ping still answers`; `send_push before run_app is isError with the run-first text`; `long_press ambiguous lists both matches`; `record_stop writes the bytes to the given path and returns it`.
- [ ] **Step 2: Run** `cargo test -p iosway-cli mcp` → fail.
- [ ] **Step 3: Implement.** Tool descriptions: one line each, for the check-your-change loop (as the existing 12).
- [ ] **Step 4: Run** `cargo test -p iosway-core -p iosway-cli -p iosway-agent`, fmt, clippy (`--all-targets -D warnings`), `cargo check --target x86_64-pc-windows-msvc -p iosway-cli`, `cargo clippy --target x86_64-pc-windows-msvc -p iosway-cli -- -D warnings`.
- [ ] **Step 5: Commit** `mcp: 12 more tools and --read-only`.

### Task 4: Docs and TODO

**Files:** `docs/guide/ai-agents.md` (tools table + `--read-only` + "where actions are logged"), `AGENTS.md` (one line: crashes and logs when something's off; long_press), `docs/guide/where-things-stand.md` (AI agent row), `TODO.md` (tick the round 1 items; volume buttons and `pull_file` stay open with "idb has no volume HID" note), `PROGRESS.md` (Log entry "2026-12-04: M5 round 1 — 12 more agent tools, --read-only, agent actions in the host log").
- [ ] **Step 1:** Write them. **Step 2:** `npm test` (docs links test, if any) passes. **Step 3: Commit** `docs: M5 round 1`.
