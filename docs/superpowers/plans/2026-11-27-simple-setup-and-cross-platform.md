# Simple setup, interactive client, clients everywhere — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. **Read only your stream's section plus Global Constraints, Review Focus and the File Ownership table.**

**Goal:** Ship devbridge 0.8: host renamed `devbridge-host` and installable with npm in one step, an interactive `devbridge` session, host checks visible from the client, a native simulator window on Windows/macOS/Linux, a pairing trail, and real docs.

**Architecture:** Phase 0 (rename + Node-client removal) lands on `main` first. Then four streams (A host packaging, B interactive client, C window everywhere, D pairing/errors/docs) run in parallel, each in its own git worktree and branch cut from Phase 0, each owning disjoint files. Phase 2 merges them, adds release artifacts, and tests end to end on one Mac acting as host and client.

**Tech Stack:** Node ≥20 (host, `node:test`), Rust workspace (`crates/core`, `crates/cli`, `desktop`), crossterm (interactive session), winit + wgpu (window), VideoToolbox / Media Foundation / libavcodec-or-openh264 (decode), GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-11-27-simple-setup-and-cross-platform-design.md`

## Global Constraints

- Version `0.8.0` in `package.json` and the Cargo workspace (set in Phase 0, nobody else changes it).
- Host command `devbridge-host`, short form `dbh`; client command `devbridge`, short form `db`. npm package name `devbridge-host`.
- Internal names do NOT change: `~/.devbridge`, `%APPDATA%\devbridge`, launchd label `com.devbridge.agent`, `~/Library/Logs/devbridge-agent.log`, env vars `DEVBRIDGE_*`.
- A 0.7 client must still work against a 0.8 host and vice versa (no `PROTOCOL` bump; new capabilities are additive and advertised in `/health` as `features: [..]`).
- Node ≥20 on the host. Xcode is a prerequisite the user installs; `setup` only says how.
- No Expo-specific code outside `src/agent/recipes/expo.js` and the client's `run android` path.
- Message voice: plain sentences as in today's README; every error that has a known fix prints the fix on the next dim line.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus

1. **Existing Homebrew install upgraded to 0.8** — `brew services` agent still running under `homebrew.mxcl.devbridge-agent`: `setup` must move it to `com.devbridge.agent` without two agents fighting for port 7878 (Task A2 test).
2. **Interactive session when the host drops mid-build** — keys must keep working, the session says the host is gone and reconnects; it must not exit or leave the terminal in raw mode (Task B3 test).
3. **Terminal left in raw mode** after panic, Ctrl+C, or `a` (Android child) exiting non-zero — always restored (Task B2 test of the guard).
4. **0.7 client against 0.8 host / 0.8 client against 0.7 host** — no `features` in `/health` → client skips host checks with a one-line "update the host" note (Task B4 test).
5. **Window on a machine without hardware H.264** (Linux VM, no libavcodec) — falls back to openh264 download, and if that fails, to JPEG fallback mode with the reason shown (Task C3 test).

---

## File Ownership (parallel phase)

| Stream | Owns (only this stream edits) |
|---|---|
| A host packaging | `src/agent/setup.js`, `src/agent/service.js`, `src/agent/paths.js`, `src/agent/checks.js`, `src/agent/runtime.js`, `src/agent/cli.js`, `install.sh`, `install-host.sh` (new), `packaging/homebrew/**`, `scripts/render-formula.mjs`, `test/setup.test.js`, `test/service.test.js`, `test/agent-cli.test.js`, `test/fakes/**` (new fakes only: add, don't change existing) |
| B interactive client | `crates/cli/src/cmd/session.rs` (new), `crates/cli/src/main.rs`, `crates/cli/src/help.rs`, `crates/cli/src/cmd/doctor.rs`, `crates/cli/src/cmd/mod.rs`, `crates/cli/Cargo.toml`, `crates/core/src/metro.rs`, `crates/core/src/doctor.rs`, `crates/core/src/version.rs`, `crates/core/src/types.rs`, `src/agent/server.js` (the `/doctor` route and `features` in `/health` only), `test/doctor-route.test.js` (new) |
| C window everywhere | `desktop/**`, `crates/cli/src/cmd/view.rs`, `crates/cli/src/platform.rs` |
| D pairing, errors, docs | `crates/cli/src/cmd/pair.rs`, `crates/core/src/error.rs`, `crates/core/src/discovery.rs` (messages only), `docs/guide/**` (new), `README.md` |
| Phase 2 (this session) | `.github/workflows/**`, `install-client.sh` (new), `packaging/windows/**`, `Cargo.toml` (workspace), `crates/cli/tests/e2e.rs`, `TODO.md`, `PROGRESS.md` |

A stream that needs a change in a file it doesn't own writes it down under "Handoffs" at the end of its branch's `PROGRESS.md` entry instead of editing it. `Cargo.lock` conflicts are resolved in Phase 2 by re-running `cargo build`.

---

## Phase 0 — Rename and remove the Node client (sequential, this session, on branch `v08-rename`)

### Task 0.1: Rename the host to `devbridge-host`

**Files:**
- Modify: `package.json` (name `devbridge-host`, version `0.8.0`, bins `devbridge-host`, `dbh`, `devbridge-agent`; drop bin `devbridge`), `Cargo.toml` (version `0.8.0`)
- Create: `bin/devbridge-host.js` (current `bin/devbridge-agent.js` contents); `bin/devbridge-agent.js` becomes a shim
- Modify: every file listed by `grep -rl devbridge-agent . --exclude-dir={node_modules,target,.git}` except the internal names in Global Constraints and except `docs/plans/*`, `PROGRESS.md` history and `devbridge-product-brief.md` (history stays as written)
- Rename: `packaging/homebrew/devbridge-agent.rb.tmpl` → `devbridge-host.rb.tmpl`
- Modify: `src/agent/server.js:405` `name: 'devbridge-host'`
- Test: `test/cli-split.test.js`, `test/agent-cli.test.js`

- [ ] **Step 1: Write the failing tests** in `test/cli-split.test.js`:
  - `devbridge-agent shim forwards with a notice`: spawn `bin/devbridge-agent.js status --json`; stderr's first line is `devbridge-agent is now devbridge-host. This name goes away in 0.9.`; stdout parses as the same JSON `bin/devbridge-host.js status --json` prints.
  - `package bins`: `pkg.bin` deep-equals `{ 'devbridge-host': 'bin/devbridge-host.js', dbh: 'bin/devbridge-host.js', 'devbridge-agent': 'bin/devbridge-agent.js' }`.
- [ ] **Step 2:** `npm test` → those two FAIL.
- [ ] **Step 3:** Do the rename. Mechanical; user-facing strings in Node and Rust say `devbridge-host`. `/health` `name` becomes `devbridge-host`; check that nothing in `crates/core` matches on the old name (grep `"devbridge-agent"` in `crates/`; any equality check must accept both).
- [ ] **Step 4:** `npm test && cargo test --workspace --exclude devbridge-view` → PASS (the window crate only builds on Windows until stream C).
- [ ] **Step 5:** Commit `rename: devbridge-agent is now devbridge-host (0.8.0)`.

### Task 0.2 (moved to Phase 2, Task 2.0): Remove the Node client and the 0.6 shared token

Phase 0 only takes the Node client out of the npm package (`files` lists `src/agent/`, `src/common.js` and the host bins; no `devbridge` bin), which is what avoids the clash with the Rust `devbridge`. Deleting `src/client/`, `src/cli.js`, `bin/devbridge.js` and the shared token waits for Phase 2, because `crates/cli/tests/e2e.rs` (owned by Phase 2) compares every transcript against the Node client and must be rewritten in the same change. The steps below are Task 2.0's.

**Files:**
- Delete: `src/client/`, `bin/devbridge.js`, `src/cli.js` (move anything the host still imports from it into `src/common.js` first), `test/node-client-m3.test.js`, `test/migration.test.js` if it only covers the client
- Modify: `src/agent/cli.js` (drop `token` command), `src/agent/server.js` (stop accepting the shared token; keep per-PC tokens), `src/agent/pairing.js`, `scripts/client-golden.mjs` → delete; `crates/core/tests/golden.rs` compares against JSON files recorded once into `crates/core/tests/golden/*.json` (record them with the Node client BEFORE deleting it)
- Modify: `crates/cli/tests/e2e.rs`: drop the Node side of transcript comparisons; keep the Rust assertions
- Modify: `crates/cli/src/cmd/mac.rs`: `token` now says `The shared token was removed in 0.8. Pair with a code: devbridge-host pair on the Mac, then devbridge pair here.`
- Test: `test/auth.test.js`

- [ ] **Step 1: Record golden outputs:** run the existing golden harness once with output to `crates/core/tests/golden/*.json`; commit them.
- [ ] **Step 2: Write the failing test** in `test/auth.test.js`: `shared token is refused in 0.8` — an agent with a legacy `token` in `agent.json` answers `GET /info` with that token → 401, body error contains `Pair with a code`.
- [ ] **Step 3:** `npm test` → FAIL.
- [ ] **Step 4:** Delete and modify as listed.
- [ ] **Step 5:** `npm test && cargo test --workspace --exclude devbridge-view` → PASS; `grep -rn "src/client\|bin/devbridge.js" --exclude-dir={node_modules,target,.git} .` → only history docs.
- [ ] **Step 6:** Commit `0.8: remove the Node client and the shared token` (in Phase 2, before Task 2.1).

---

## Stream A — Host without Homebrew (session "host-npm", worktree)

### Task A1: Install idb_companion and CocoaPods without Homebrew

**Files:** Modify `src/agent/setup.js`, `src/agent/checks.js`, `src/agent/paths.js`; add fakes `test/fakes/curl.js`, `test/fakes/gem.js`; Test `test/setup.test.js`

**Interfaces:**
- Produces: `paths.HOST_BIN = ~/.devbridge/bin` (on the agent's PATH via `agentEnv()`), `paths.GEM_BIN` (user gem bin of the system Ruby, found with `ruby -e 'print Gem.user_dir'` + `/bin`).

- [ ] **Step 1: Failing tests** in `test/setup.test.js` (fake tools, no brew on PATH):
  - `idb_companion from GitHub when brew is missing`: setup `--yes --only idb-companion` downloads `https://github.com/facebook/idb/releases/download/v1.7.8/idb-companion.macos-arm64.tar.gz`, verifies it against the `.sha256` asset, unpacks into `HOST_BIN`; check `idb-companion` then passes.
  - `checksum mismatch refuses`: fake `.sha256` differs → check stays failed, message contains `checksum`, nothing left in `HOST_BIN`.
  - `Intel Mac without brew`: `uname -m` = `x86_64`, no brew → fix is manual, text `Install Homebrew, then run devbridge-host setup again` .
  - `cocoapods with gem --user-install`: no brew → runs `gem install --user-install cocoapods`, no `sudo` call recorded, `GEM_BIN` added to agent PATH.
- [ ] **Step 2:** `npm test` → FAIL.
- [ ] **Step 3:** Implement in `setup.js`/`checks.js`: brew path first when `brew` exists (today's behaviour), else the above. Download with `curl -fsSL` (via `exec.js`, so fakes work).
- [ ] **Step 4:** `npm test` → PASS. **Step 5:** Commit.

### Task A2: One LaunchAgent for every install, and migration from `brew services`

**Files:** Modify `src/agent/service.js`, `src/agent/setup.js`, `src/agent/checks.js`, `packaging/homebrew/devbridge-host.rb.tmpl` (remove `service do … end`, add caveat `Run: devbridge-host setup`), `scripts/render-formula.mjs`; Test `test/service.test.js`, `test/setup.test.js`

- [ ] **Step 1: Failing tests:**
  - `setup installs the LaunchAgent when nothing runs it`: setup `--yes` writes `~/Library/LaunchAgents/com.devbridge.agent.plist` whose `ProgramArguments` is `[process.execPath, <abs path of bin/devbridge-host.js>, 'serve']` and bootstraps it (fake `launchctl` records `bootstrap gui/<uid>`).
  - `setup moves a brew services agent`: fake `launchctl print gui/<uid>/homebrew.mxcl.devbridge-agent` loaded → setup runs `brew services stop devbridge-agent` before bootstrapping `com.devbridge.agent`; recorded order is stop, then bootstrap.
  - `install no longer refuses under brew` (the old refusal is gone; `install` and `setup` share one code path).
- [ ] **Step 2–4:** fail → implement → pass. Keep `checks.js`'s legacy-label check but flip it: the brew label is now the legacy one.
- [ ] **Step 5:** Commit.

### Task A3: Restart itself after an upgrade

**Files:** Modify `src/agent/runtime.js`, `src/agent/cli.js` (`serve`); Test `test/agent-cli.test.js`

**Interfaces:** Produces `runtime.installedVersion(): string` (reads `package.json` next to the running bin from disk each call) and `runtime.watchForUpgrade({ isBusy: () => boolean, exit: (code) => void, intervalMs = 60000 })`.

- [ ] **Step 1: Failing test** `restarts when idle after upgrade`: start serve with `DEVBRIDGE_UPGRADE_CHECK_MS=50` against a temp copy of the package; rewrite its `package.json` version to `0.8.1`; while a fake run is busy the process stays; after it ends the process exits with code 0 and logs `upgraded to 0.8.1, restarting`. (launchd `KeepAlive` brings it back; the test only checks the exit.)
- [ ] **Step 2–4:** fail → implement (`isBusy` = a sync or build in progress, or a live stream) → pass. Make sure the LaunchAgent plist from A2 has `KeepAlive` → `SuccessfulExit` false is NOT used; use plain `KeepAlive true`.
- [ ] **Step 5:** Commit.

### Task A4: One-line host installer

**Files:** Create `install-host.sh` (from `install.sh`), make `install.sh` a copy kept in sync by a test; Test `test/setup.test.js`

- [ ] **Step 1: Failing test** `install.sh equals install-host.sh` (byte equality), and `install-host.sh --dry-run` with no `node` on PATH prints, in order: `Installing Node.js`, `npm i -g devbridge-host`, `devbridge-host setup`, `devbridge-host pair`.
- [ ] **Step 2–4:** fail → implement: Node via Homebrew when present, else the official `.pkg` from nodejs.org LTS (`installer -pkg`, the one admin prompt); then `npm i -g devbridge-host`, `devbridge-host setup`, `devbridge-host pair`. `--dry-run` prints steps only.
- [ ] **Step 5:** Commit; add a `PROGRESS.md` entry for stream A with any Handoffs.

---

## Stream B — Interactive `devbridge` (session "interactive-client", worktree)

### Task B1: Host checks over HTTP

**Files:** Modify `src/agent/server.js` (route + `features`), `crates/core/src/types.rs`, `crates/core/src/version.rs`, `crates/core/src/client.rs` is NOT owned → add the call in `crates/core/src/doctor.rs` using `Client::request`; Test `test/doctor-route.test.js`, unit tests in `version.rs`

**Interfaces:**
- Produces (host): `GET /doctor` (authenticated) → `{ checks: [{ id, title, status: 'ok'|'warn'|'fail'|'skip', detail, fix, manual }] }` from `checks.runChecks({ scope: 'doctor' })` mapped with `publicResult`. `/health` gains `features: ['doctor']`.
- Produces (core): `types::Health.features: Vec<String>` (`#[serde(default)]`), `Features.host_doctor: bool` (true iff `features` contains `"doctor"`), `doctor::host_checks(client: &Client) -> Result<Vec<DoctorLine>>` mapping ok→`Level::Ok`, warn→`Warn`, fail→`Bad`, skip dropped; `fix` → `details` as `"  {fix}"`.

- [ ] **Step 1: Failing tests:** `GET /doctor without token → 401`; `GET /doctor with token → checks array, every status in the four values`; `health advertises doctor`. Rust: `features_from_health` — `Health { features: vec!["doctor"] }` → `host_doctor` true; missing field → false.
- [ ] **Step 2–4:** fail → implement → `npm test && cargo test -p devbridge-core` pass.
- [ ] **Step 5:** Commit.

### Task B2: Session skeleton with a raw-mode guard

**Files:** Create `crates/cli/src/cmd/session.rs`; Modify `crates/cli/Cargo.toml` (add `crossterm`), `crates/cli/src/cmd/mod.rs`, `crates/cli/src/main.rs` (no-argument case: `session::run()` when stdin and stdout are terminals AND `find_project_root(cwd)` succeeds; else the help as today), `crates/cli/src/help.rs` (list keys)

**Interfaces:**
- Produces: `pub enum Key { RunIos, RunAndroid, Reload, View, Doctor, Logs, Clear, Help, Quit }`, `pub fn key_for(c: char) -> Option<Key>` (`i a r v d l c ? q`, case-insensitive), `struct RawGuard` (enables raw mode on new, disables on Drop and in a panic hook), `fn suspended<T>(f: impl FnOnce() -> T) -> T` (leaves raw mode for the child, re-enters after).

- [ ] **Step 1: Failing tests** (unit, in `session.rs`): `key_for('I') == Some(Key::RunIos)`, `key_for('x') == None`; `raw_guard_restores_on_panic` uses an injectable `trait Term { fn enable(&mut self); fn disable(&mut self); }` fake and `catch_unwind` → disable called once.
- [ ] **Step 2–4:** fail → implement. Bottom hint line, redrawn after each log line: ` i iOS · a Android · r reload · v window · d checks · l logs · ? keys · q quit`. Log lines print above it with `\r\n` in raw mode.
- [ ] **Step 5:** Commit.

### Task B3: Wire the keys

**Files:** Modify `crates/cli/src/cmd/session.rs`, `crates/core/src/metro.rs`

**Interfaces:**
- Consumes: `cmd::run::run(vec!["ios".into()])`, `cmd::run::run(vec!["android".into()])` (inside `suspended`), `cmd::view::run(vec![])`, `cmd::logs::run(vec![])` (cancellable task), `doctor::doctor` + `doctor::host_checks` (B1), `Session::hold` for the heartbeat.
- Produces: `metro::reload(port: u16) -> Result<()>` — connects to `ws://127.0.0.1:{port}/message` and sends `{"version":2,"method":"reload"}`; error text `Metro isn't running on port {port}. Start it in your project's terminal.`

- [ ] **Step 1: Failing tests:** `metro::reload` against a test WebSocket server receives exactly that JSON; with nothing listening → the error text above. Session: `lost_host_keeps_session` — drive the session loop with a fake key stream `[i, (host drops), d, q]` and a fake runner; expect output contains `The Mac stopped answering` then the checks output, and exit code 0.
- [ ] **Step 2–4:** fail → implement. While `i` runs, other keys except `q` print `Busy: iOS run in progress`. `q`/Ctrl+C during a run asks nothing: it stops waiting (the host keeps building, as today).
- [ ] **Step 5:** Commit.

### Task B4: `devbridge doctor` shows both machines

**Files:** Modify `crates/cli/src/cmd/doctor.rs`

- [ ] **Step 1: Failing tests** (`crates/cli` unit with a mock host): with `features: ["doctor"]` the output has a `This PC` block then a `The Mac (<name>)` block; without it, the Mac block is one dim line `The Mac runs devbridge-host {v}, which can't report its checks. Update it: npm i -g devbridge-host@latest`.
- [ ] **Step 2–4:** fail → implement → pass. **Step 5:** Commit; PROGRESS.md entry with Handoffs.

---

## Stream C — Native window on Windows, macOS, Linux (session "window-everywhere", worktree)

Biggest stream; keep each task shippable. Today's `desktop/` is Win32 + D3D11 + Media Foundation (≈4.3k lines). `layout.rs`, `config.rs`, `net.rs` are already mostly OS-free; `keys.rs` maps Windows scancodes.

### Task C1: Split OS-free logic from Win32

**Files:** Create `desktop/src/core/` (move `layout.rs`, `config.rs`, `net.rs`, and the OS-free parts of `viewer.rs`/`app.rs`: device list, gesture state machine, toolbar actions, recording state); keep Win32 code in `desktop/src/win/`.

**Interfaces:** Produces `trait Platform { fn request_redraw(&self); fn set_clipboard(&self, s: &str); fn clipboard(&self) -> Option<String>; fn downloads_dir(&self) -> PathBuf; }`, `enum InputEvent { PointerDown{x,y}, PointerMove{x,y}, PointerUp{x,y}, Wheel{dy}, Key{hid: u32, down: bool, mods: Mods}, Text(String) }`, `struct ViewerState` with `fn handle(&mut self, ev: InputEvent) -> Vec<HostCall>`.

- [ ] **Step 1:** Move existing `layout.rs` tests unchanged; add `gesture_tests`: down/move/up within 200 ms and <8 px → one tap `HostCall`; hold ≥500 ms → long press; drag → live touch stream calls.
- [ ] **Step 2–4:** fail → implement → `cargo test -p devbridge-view` passes on macOS and Linux (`--no-default-features` if needed) and the Windows build is unchanged (`cargo build -p devbridge-view --target x86_64-pc-windows-msvc` in CI).
- [ ] **Step 5:** Commit.

### Task C2: winit + wgpu window with the macOS decoder

**Files:** Create `desktop/src/gpu/` (winit window, wgpu surface, frame texture upload, device frame and toolbar drawn with the same `Theme` colours and geometry as `chrome.rs`; text via `glyphon`), `desktop/src/decode/mod.rs` (`trait Decoder { fn decode(&mut self, au: &[u8], keyframe: bool) -> Result<Option<Frame>>; }`, `struct Frame { width, height, data: FrameData }`), `desktop/src/decode/videotoolbox.rs`; `desktop/src/keys.rs` gains `hid_from_winit(KeyCode) -> Option<u32>`.

- [ ] **Step 1: Failing tests:** `hid_from_winit(KeyCode::KeyA) == Some(4)`, arrows and Enter match the existing scancode table; `videotoolbox_decodes_sample` decodes `desktop/tests/data/sample.h264` (one keyframe + 4 deltas, 390×844, recorded once from a real stream) to 5 frames of that size (macOS only, `#[cfg(target_os = "macos")]`).
- [ ] **Step 2–4:** fail → implement → pass. Manual check on this Mac: `cargo run -p devbridge-view` against the local host shows the simulator, taps land, typing works, Ctrl/⌘ shortcuts map to Command, record and screenshot save to Downloads. On macOS, ⌘ is the modifier the user presses (Ctrl on Windows/Linux).
- [ ] **Step 5:** Commit.

### Task C3: Linux decoder and fallbacks

**Files:** Create `desktop/src/decode/ffmpeg.rs` (dlopen `libavcodec` with `libloading`, no link-time dependency), `desktop/src/decode/openh264.rs` (dlopen Cisco's `libopenh264-2.x.y-linux64.N.so`, downloaded on first use from `http://ciscobinary.openh264.org/` into `~/.local/share/devbridge/`, with its published SHA-256 checked); Test in `decode/mod.rs`

**Interfaces:** Produces `decode::pick() -> Box<dyn Decoder>` order: Windows MF, macOS VideoToolbox, Linux ffmpeg → openh264 → `Err(reason)`; the window uses JPEG fallback mode and shows `reason` when `Err`.

- [ ] **Step 1: Failing tests:** `pick_falls_back_to_jpeg` with an injected loader that finds neither library and a download that fails → `Err` whose text names both (`libavcodec not found; openh264 download failed: …`); `openh264_checksum_mismatch_rejected`.
- [ ] **Step 2–4:** fail → implement → `cargo test -p devbridge-view` on Linux (CI) passes.
- [ ] **Step 5:** Commit.

### Task C4: Windows on the new renderer, and the CLI launches the window everywhere

**Files:** `desktop/src/win/` (Windows uses winit+wgpu with the Media Foundation decoder behind `Decoder`; remove D2D/D3D drawing only once screenshots match), `crates/cli/src/cmd/view.rs` (exe name `devbridge-view` + `.exe` on Windows; drop the Windows-only refusal), `crates/cli/src/platform.rs` (spawn detached on Unix with `setsid`)

- [ ] **Step 1: Failing tests:** `view_exe_name()` is `devbridge-view.exe` on Windows and `devbridge-view` elsewhere; on Linux/macOS `devbridge view` with `DEVBRIDGE_VIEW_EXE=/bin/true` exits 0 (the old "Windows-only" text is gone).
- [ ] **Step 2–4:** fail → implement → pass; Windows CI builds both exes.
- [ ] **Step 5:** Commit; PROGRESS.md entry, including what was only checked on this Mac (Linux and Windows visuals need a person on those machines).

---

## Stream D — Pairing trail, self-explaining errors, docs (session "pairing-docs", worktree)

### Task D1: Pairing trail

**Files:** Modify `crates/cli/src/cmd/pair.rs:170-176`

- [ ] **Step 1: Failing test** (update `crates/cli/tests/e2e.rs` expectation is Phase 2's file → write the test as a unit test in `pair.rs` over a `fn no_host_found_lines() -> Vec<String>`): lines are exactly
  `✗ No Mac found on this network.` /
  `  On the Mac, install devbridge-host with one line:` /
  `    curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash` /
  `  Already installed? Check it runs (devbridge-host status) and that both machines are on the same network.` /
  `  Or pair by address: devbridge pair <mac-ip>`
- [ ] **Step 2–4:** fail → implement → pass. **Step 5:** Commit; note in Handoffs that `e2e.rs:2564` still matches the first line (it does, no change needed).

### Task D2: Errors print their fix

**Files:** Modify `crates/core/src/error.rs` (and `discovery.rs` messages only)

- [ ] **Step 1:** List every README Troubleshooting entry (lines 344–395 on `main`) in a table in the PR description: error text → where it's raised → fix line. Entries raised in files D doesn't own go in Handoffs, not edited.
- [ ] **Step 2: Failing tests** in `error.rs` for each entry D owns: `Error::Display` (or its `tail`) contains the fix line verbatim from that table.
- [ ] **Step 3–4:** implement → `cargo test -p devbridge-core` passes. **Step 5:** Commit.

### Task D3: Docs

**Files:** Create `docs/guide/{install-host,install-client,pairing,daily-use,simulator-window,backend-ports,sync,troubleshooting,security,architecture}.md`; Modify `README.md` to: one paragraph on what it is, the diagram, a 4-step quick start (install host, install client, pair, `devbridge` then `i`), a links list to `docs/guide/*`, credits, license.

- [ ] **Step 1:** Write each page from today's README content, updated for 0.8 names, npm host install, the interactive keys (from Task B2's key list) and the window on all three OSes. Troubleshooting keeps only entries that have no in-product fix after D2.
- [ ] **Step 2: Verify:** `npx markdown-link-check README.md docs/guide/*.md` → no dead relative links; `grep -n "devbridge-agent\|brew services" README.md docs/guide/*.md` → only in the "Upgrading from 0.7" section of `install-host.md`.
- [ ] **Step 3:** Commit; PROGRESS.md entry with Handoffs.

---

## Phase 2 — Integrate, release, test as host and client (this session)

### Task 2.1: Merge streams

- [ ] Merge `refs/heads/` branches of A, B, C, D into `main` in that order; resolve `Cargo.lock` by `cargo build`; apply every Handoff listed in the streams' PROGRESS.md entries.
- [ ] `npm test && cargo test --workspace` → PASS on this Mac; push the branch and wait for CI (Linux, Windows, macOS jobs) → green.

### Task 2.2: Release artifacts

**Files:** `.github/workflows/release.yml`, `.github/workflows/ci.yml`, `install-client.sh` (new), `packaging/windows/install.ps1`, `packaging/windows/README.txt`

- [ ] Release builds: `devbridge-windows-x64.zip` (devbridge.exe, db.exe copy, devbridge-view.exe), `devbridge-macos-arm64.tar.gz`, `devbridge-macos-x64.tar.gz`, `devbridge-linux-x64.tar.gz` (devbridge, `db` symlink, devbridge-view), each with `.sha256`; `npm publish` of `devbridge-host` with provenance (needs an `NPM_TOKEN` secret — ask the user); `install-host.sh`, `install.sh`, `install-client.sh`, `install.ps1` attached.
- [ ] `install-client.sh`: detects OS/arch, downloads and checks the tarball, installs into `~/.local/bin`, warns if that isn't on PATH and prints the line to add. Test: `sh install-client.sh --dry-run` on macOS and in a Linux CI job prints the right asset name.
- [ ] Commit.

### Task 2.3: End-to-end on one Mac as host and client

Needs: Rust toolchain on this Mac (user OK to install rustup), stopping the 0.7 `brew services` agent (user OK).

- [ ] Host: `npm pack` → `npm i -g ./devbridge-host-0.8.0.tgz` → `devbridge-host setup --yes` → migrates the brew service, LaunchAgent running. Start the host with `DEVBRIDGE_TUNNEL_PORT_OFFSET=10000` in its LaunchAgent env so its Metro listener (`18081`) doesn't collide with Metro on `8081` on the same machine.
- [ ] Client: `cargo build --release`, `devbridge pair` with the code from `devbridge-host pair`.
- [ ] In `test/fixtures/expo-cng` (npm install; `npx expo start --dev-client` in one terminal): `devbridge` → `i` builds and launches; edit `App.js` → Fast Refresh; `r` reloads; `v` opens the window, tap and type work; `d` shows both machines; stop the host (`launchctl kickstart -k`) mid-session → session says so and recovers; `q` leaves the terminal sane (`stty -a` shows `icanon echo`).
- [ ] Bump the agent package on disk to a fake newer version → host restarts itself when idle.
- [ ] Record the results in PROGRESS.md (what passed, what was only checked on macOS), restore the user's original agent setup if asked, commit.
