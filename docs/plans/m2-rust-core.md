# M2 plan: Rust client core, `devbridge.exe`, and the window on the core

Scope: the "M2. Rust client core and optional CLI" section of TODO.md. The Windows client moves to Rust in three parts:
- `devbridge-core`, a library with no Windows-only code
- `devbridge.exe`, an optional CLI that's a drop-in replacement for the Node CLI (same commands, flags and wording)
- `devbridge-view.exe`, the existing window, moved onto the core

The agent and the protocol don't change (PROTOCOL stays 1). The Node client stays until M4.

## 1. Cargo layout
One virtual workspace at the repo root. `desktop/` stays where it is; nothing in `desktop/src/` moves, because the maintainer has uncommitted `viewer.rs` and `chrome.rs` edits there.
```
Cargo.toml          [workspace] members = ["crates/core", "crates/cli", "desktop"], resolver "2"
                    [workspace.package] version = "0.5.0" (always == package.json), edition 2021, license MIT
                    [workspace.dependencies]; [profile.release] moved from desktop/Cargo.toml
Cargo.lock          git mv desktop/Cargo.lock Cargo.lock
.cargo/config.toml  x86_64-pc-windows-msvc rustflags = ["-C","target-feature=+crt-static"]
crates/core/        package devbridge-core (lib devbridge_core), no Windows-only deps
crates/cli/         package devbridge-cli, [[bin]] name = "devbridge" -> devbridge.exe
desktop/            package devbridge-view (unchanged), version.workspace, + devbridge-core path dep
target/             workspace target dir
```
- Moving `desktop/` to `crates/view` waits for M4. The exes now land in `target/release/`.
- On Linux, use `-p devbridge-core -p devbridge-cli`, since the window crate is Windows-only.
- Dependencies:
  - **core:** tokio, reqwest 0.12 (no default features; json, stream), tokio-tungstenite 0.24, futures-util, serde, serde_json, sha1, flate2, tar, getrandom, gethostname
  - **cli:** core, tokio, lexopt, and windows-sys under `cfg(windows)` (Win32_Foundation, Win32_System_Console, Win32_System_Threading)
  - **dev:** tempfile
  - No clap, so the help text can match exactly. No regex crate (hand-written glob and IMPORTANT matchers).

## 2. Core API (`crates/core/src`)
Async on tokio. Walking and hashing run in spawn_blocking with 16 at a time (Node's `mapLimit` 16). Every result and event type derives `Serialize`, ready for `--json` in M5. Messages are the Node strings word for word.
- **`version.rs`**:
  - `VERSION` (`CARGO_PKG_VERSION`), `PROTOCOL: u32 = 1`, `DEFAULT_PORT` 7878, `DEFAULT_METRO_PORT` 8081
  - `agent_protocol(&Health)` (a missing protocol counts as 0), `protocol_problem`, `mac_too_old`, `pc_too_old` (as in `http.js`)
- **`error.rs`**: `enum Error` with these exact Display strings:
  - `NotPaired`: "Not paired with a Mac yet. Run: devbridge pair <mac-ip> <token>"
  - `Unreachable{host,port,code}`: "Can't reach the Mac agent at h:p (ECONNREFUSED). Is it running?" (the code comes from `io::ErrorKind`)
  - `Timeout`: "Timed out talking to the Mac at h:p"
  - `Agent{status,message,tail,code}`, `Protocol`, `Refused`
  - `NoProject`: "No package.json found here or in any parent folder. Run this inside your Expo project."
  - `RunLost`: "The connection to the Mac closed before the run finished."
  - `Usage`, `Io`, `Json`, `Other`
- **`config.rs`**:
  - `ConfigStore{dir}` with `from_env()` (`DEVBRIDGE_CLIENT_HOME`, else `%APPDATA%\devbridge`) and `at(dir)`. Methods: `file`, `cache_dir`, `windows_file`, `load -> Option<Config>`, `require`, `save`.
  - `Config{host, port, token, client_id, client_name (not saved), extra: Map (flattened, so unknown keys survive)}` with `base_url`, `ws_url`, `headers`.
  - `new_client_id()`, `client_name()` (gethostname).
- **`types.rs`**: `Device{udid,name,state,runtime,rank}`, `Health`, `Info` (+extra), `PairResponse`, `Probe`, `SimRequest`, `SimResponse`, `Screen`, `ManifestResponse`, `UploadResponse`.
- **`client.rs`**:
  - `Client::new(Config)`, `.with_json_timeout` (CLI 120 s, window 15 s), `request`, `json<T>` (status ≥ 400 becomes `Error::Agent`)
  - typed calls: health, pair, info, devices, probe, sim, screenshot, screen, stream (MJPEG), logs (byte stream), run → RunStream, sync_manifest, sync_upload, record, pasteboard get/set, input
  - `http_builder` keeps the window's settings: 3 s connect, 3 s idle pool, nodelay
- **`devices.rs`**: `match_device` matches UDID, then exact name, then substring, all case-insensitive.
- **`ws.rs`**, moved from `desktop/src/net.rs`:
  - `connect_ws`, returning `ConnectError{Unreachable, Refused, Other}`
  - `pump` (heartbeat), returning `End{Closed, Lost, Stopped}`
  - `check_hello`, `HEARTBEAT`, `HEARTBEAT_TIMEOUT`, `encode`/`decode`
- **`session.rs`**:
  - `Session::open(&Config, Reconnect::{Never, Immediately})` and `Session::hold` (like `holdSession`)
  - `state`, `watch()`, `lost()`, `close`; Drop closes
  - `SessionState{Connecting, Online{version,protocol}, Offline(Lost|Unreachable(detail)), Refused(String)}`
  - Each consumer formats its own wording.
- **`mjpeg.rs`**: `PartParser` (the window's content-length parser) and `jpeg_size`.
- **`run.rs`**:
  - `RunRequest` serialises with Node's keys (`metroUrl`, `showUI`; `None` is skipped).
  - `RunEvent{Step,Info,Warn,Log{line,stream},Done(RunDone{ok,ms,log_file,error,tail}),Unknown(Value)}` and `RunStream::next()`.
  - The stream ending without a `done` event gives `Error::RunLost`.
  - `is_important(line)`, and a `Recent(40)` ring.
- **`sync/`**:
  - `project.rs`: `find_project_root`, `project_id`, `detect_cng`
  - `ignore.rs`: `Ignore`, `Glob`, `js_trim`
  - `walk.rs`: `list_files`
  - `hash.rs`: `HashCache` (shared with Node, at `cache/<id>.json`), `mtime_ms`, `manifest`
  - `upload.rs`: `tar_gz_body`, streamed through a bounded channel
  - `mod.rs`: `sync_project(&Client,&ConfigStore,root,SyncOptions{cng},on_event) -> SyncResult{id,total,uploaded,deleted}`
- **`metro.rs`**:
  - `local_address_to(&Config)`: TCP connect with a 5 s timeout; unmaps IPv4-mapped addresses
  - `metro_running(port)`: a plain client without devbridge headers, 2 s timeout, body contains "running"
- **`pairing.rs`**: `pair(&ConfigStore, PairRequest{host,port,token,force})` does health, the protocol check, `POST /pair` (a 404 means `mac_too_old`), `/info`, then saves, keeping the clientId. M3 adds `pair_with_code` here.
- **`doctor.rs`**: `doctor(&ConfigStore, DoctorOptions{metro_port,cwd}) -> DoctorReport{lines: [DoctorLine{level,text,details}]}`, with the same checks, order and wording as `doctorCmd`.
- **`windows_state.rs`**: reads `windows.json` (`pid`, `windows[{udid,name,lastActive}]`).
- **`time.rs`**: `screenshot_name()`, giving `screenshot-YYYY-MM-DDTHH-MM-SS-mmmZ.png` in UTC.

### The window on the core (W5)
- **What changes:** only `desktop/Cargo.toml`, `config.rs` and `net.rs`. `app.rs` and `main.rs` change only if the compiler insists. viewer, chrome, video, layout, keys and ui are not touched.
- **`config.rs`** becomes a shim:
  - re-exports `Config`
  - `load() -> Result<Config,String>`
  - `windows_file()`
- **`net.rs`** keeps every name and signature used today, as adapters over the core:
  - **Kept names:** Device, MacState, LiveEvent, LiveHandle, TaskHandle, http_client, get_devices, post_json, get_screenshot, record, get_pasteboard, set_pasteboard, OLD_AGENT, encode, session_task, spawn_live, spawn_fallback, spawn_input_poster, PROTOCOL.
  - **`post_json`** still returns the agent's plain error text, because `viewer.rs` checks `starts_with("Unknown action")`.
  - **`session_task`** keeps today's messages and its suppression of repeated offline messages.
- **Client name:** this becomes the hostname, as in Node; the window used COMPUTERNAME before. It's a display change only.

## 3. Parity: rules and proof
1. **Project root:** `current_dir` without canonicalising, then walk parents while `join("package.json").exists()`.
2. **`project_id`:**
   - The basename's UTF-16 units: keep `[A-Za-z0-9._-]`, map anything else to `-`, take the first 60 units, and use `app` if empty.
   - Then `sha1(path.to_string_lossy().to_lowercase())`, first 8 hex characters.
3. **`detect_cng`:** no `ios` means true. Otherwise split `.gitignore` on `\r?\n`, trim, and look for a line equal to `ios`, `/ios`, `ios/` or `/ios/`.
4. **Ignore rules:**
   - `IGNORE_ANYWHERE` matches by name at any depth. `IGNORE_AT_ROOT` (plus `ios` when cng) matches only when the rel path has no `/`. Both are case-sensitive.
   - `.devbridgeignore`: lossy UTF-8, split on `\n`, `js_trim` (JS whitespace plus the BOM).
   - Skip empty lines and `#` lines. Strip one leading and one trailing `/`.
   - A rule is anchored if it starts with `/` or contains `/`. It matches the rel path, or the name when not anchored.
5. **Glob:** a backtracking matcher over UTF-16 units, anchored at both ends.
   - `**` matches any run, `*` any run without `/`, `?` one non-`/` unit.
   - Everything else is literal.
6. **Walk:**
   - Only is_dir/is_file from `file_type()`; symlinks are skipped.
   - On Windows, match libuv: skip reparse points if Node does. The golden test with an `mklink /J` junction decides.
7. **Hash:** SHA-1 of the file bytes. `mtime_ms = secs*1000 + nanos/1e6`. The cache file is shared with Node.
8. **Upload:**
   - A gzip tar of `need`, with `/`-separated names, files only, mode 0o644, the file's own mtime, no uid/gid.
   - Long and non-ASCII names use GNU/PAX headers.
   - Streamed with `content-type: application/gzip`.
9. **Requests:** headers as in `agentHeaders`. The `/run` body uses Node's keys. `metroUrl = http://<metro-host or local_address_to>:<port>`.
10. **IMPORTANT filter:** `/\berror\b|\*\* BUILD|\[!\]|fatal|❌/i`, hand-written, with a table test.
11. **Colours:** only on a TTY with `NO_COLOR` unset. Enable VT processing on Windows.

### Tests that prove it
- **Golden** (`crates/core/tests/golden.rs`, W2):
  - `scripts/client-golden.mjs <root>` imports `src/client/sync.js` (W2 exports `listFiles` and `makeIgnore`) and prints `{version, protocol, projectId, root, cng, files{rel:sha1}, mtimeMs}`. It also matches globs read from stdin.
  - The Rust test builds a fixture tree at run time and asserts the results equal Node's. The tree has:
    - `node_modules`, `.git` and `Pods` at the root and nested; `android`, `dist` and `ios` at the root and nested; `Thumbs.db` and `.DS_Store`
    - a `.devbridgeignore` with a BOM, CRLF line endings and tricky patterns
    - Unicode and emoji names, a path over 100 characters, an empty file, a 3 MB file
    - a junction or symlink
    - project folders named `my app`, `Café`, `😀proj`, a 70-character name, and `a.b_c-d`
  - The test skips without node, unless `DEVBRIDGE_E2E=1` (set in CI).
- **End to end** (`crates/cli/tests/e2e.rs`, W6):
  - **Harness:** `TestAgent` spawns `node bin/devbridge-agent.js serve --port 0` with fakes and temp homes. It reads the port and token, polls `/health`, and on Drop kills the process tree. Helpers run the Rust and the Node CLI against the same client home.
  - **Config compatibility:** pair with either CLI, use it with the other.
  - **Manifest parity:** Node sync then Rust sync gives 0 uploaded. The Mac's mirror matches the fixture byte for byte.
  - **Normalised transcripts, Node vs Rust:** devices, sim actions, sync, run ios (success, and with `DEVBRIDGE_FAKE_FAIL=xcodebuild`), doctor, and pair with a bad token.
  - **Loss and refusal:** "Lost the connection" within 5 s; "This Mac was paired with …".
  - **sim screenshot, logs, stream-test:** W6 extends the `xcrun` fake with `io screenshot` and `spawn log stream`.
- **Protocol tests** (core `tests/protocol.rs`, W1, against a mock agent): health protocol 2 or 0, a hello with protocol 2, a 4003 close, a 401 with `x-devbridge-error`, a 404.
- **`test/version.test.js`** also checks:
  - the Cargo workspace version equals package.json
  - the `PROTOCOL` constants match
  - npm pack ships no `crates/`, `target/` or `Cargo.*`

## 4. CLI (`crates/cli`)
- **Parsing** uses lexopt and mirrors `parseArgs` strict mode: `--opt v`, `--opt=v`, `-d v`. An unknown option gives "✗ Unknown option '--x'" and exit 1.
- **Exit codes:** as in Node. Errors print `✗ msg` plus the tail on stderr; `DEVBRIDGE_DEBUG` adds the error chain.
- **Help:** prints the Node `HELP` text word for word, without the browser lines.
- **Commands:**
  - **agent, install-agent, uninstall-agent, token:** print the "runs on the Mac … brew install …" message and exit 1. No darwin forwarding.
  - **pair, doctor, devices, sync:** same output as Node. doctor exits 0, as in Node (Q3).
  - **run ios:**
    1. Print the Metro warning if Metro isn't running.
    2. `Session::hold`.
    3. Sync, then `client.run` inside `select!` with `session.lost()`.
    4. On loss: red "\n✗ msg", the dim hint, exit 1.
    5. On failure: the tail or the last 25 lines, then "Full log on the Mac: …", exit 1.
  - **run android:** `npx.cmd expo run:android` plus the remaining args passed through as they are (more permissive than Node), stdio inherited, the child's exit code.
  - **sim:** sends `project` when inside a project. `push` reads JSON. `screenshot` saves to `screenshot_name()`.
  - **logs:** holds the session and streams to stdout.
  - **stream-test:** `/screen`, then `/stream` through `PartParser` for N seconds, then `/screen` again.
  - **view:**
    - Finds the window exe from `DEVBRIDGE_VIEW_EXE`, else next to `current_exe`.
    - Reads `windows.json`; `pid_alive` uses OpenProcess and GetExitCodeProcess.
    - Uses `match_device` and the 1/2 prompt.
    - Spawns the window detached with `--device --quality --action`.
    - Off Windows it says the window is Windows-only.
  - **view --browser / --no-open:** not ported in M2. The message points to the native window (Q1).
- **Layout:** `main.rs`, `args.rs`, `out.rs`, `help.rs`, `platform.rs` (enable_vt, pid_alive, spawn_detached, npx; stubbed off Windows), and `cmd/{mac,pair,doctor,devices,sync,run,sim,logs,stream_test,view}.rs`.

## 5. Distribution
- **ci.yml:**
  - **`rust-windows`** replaces `desktop`:
    - `npm ci`
    - fmt and clippy on core and cli
    - `cargo test` on core and cli with `DEVBRIDGE_E2E=1`
    - `cargo build --release -p devbridge-cli -p devbridge-view`
    - upload the `devbridge-windows-x64` artifact (both exes, LICENSE, `packaging/windows/README.txt`, `install.ps1`)
  - **`rust-linux`**: `cargo test` on core and cli with `DEVBRIDGE_E2E=1`.
- **release.yml:**
  - A new `windows` job checks the tag against the Cargo version, builds, and makes `devbridge-windows-x64.zip` plus its `.sha256`.
  - The release job gets `needs: windows` and attaches the zip, the `.sha256` and `install.ps1`.
  - No signing in M2. Document SmartScreen's "More info, Run anyway" or `Unblock-File`.
- **`packaging/windows/install.ps1`:**
  - Run as `irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex`.
  - Downloads the zip, checks the sha256, and expands it to `%LOCALAPPDATA%\Programs\devbridge`.
  - Prepends that folder to the user PATH and prints "Open a new terminal, then: devbridge doctor".
  - Running it again upgrades.
- **The Node CLI's `nativeViewer`** looks, in order: `DEVBRIDGE_VIEW_EXE`, `%LOCALAPPDATA%\Programs\devbridge\devbridge-view.exe`, `target/release`, `target/debug`, then the legacy `desktop/target/*`. The Node CLI does not forward to `devbridge.exe`.

## 6. Rollout
- Both commands are called `devbridge`. The installer's PATH entry comes first, so `devbridge.exe` wins in new terminals; check with `Get-Command devbridge`.
- Recommend `npm uninstall -g devbridge` after switching.
- The config, client id, hash cache and project ids are shared, so there's no re-pairing and no full re-sync.
- **Deprecation:** the Node CLI on Windows prints "! The Node CLI is deprecated and will be removed in 0.7 (M4). Install devbridge.exe: <README link>", only on `--help` and `doctor`.

## 7. Docs (W7)
- **README:** stage only these hunks; the maintainer's own README edits stay unstaged.
  - "Install devbridge on Windows": install.ps1, the zip, PATH, SmartScreen, switching, uninstalling
  - the window build line becomes `cargo build --release -p devbridge-view`
  - "What's next"
- **CONTRIBUTING:**
  - the `crates/` folders and workspace commands
  - the golden and e2e tests need `npm ci`; `DEVBRIDGE_E2E=1`
  - never `cargo fmt` the desktop crate wholesale
  - the release builds the zip
- **`docs/protocol.md`:**
  - the clients are now the Rust core and the Node client
  - the `PROTOCOL` copy has moved
  - the client name is the hostname for both clients
  - the project id is computed on UTF-16 units
- TODO, PROGRESS, and the decisions in this plan.

### Maintainer checklist (Windows PC and Mac)
1. Get the `devbridge-windows-x64` CI artifact (`gh workflow run ci.yml --ref m2-rust-core`), or run `install.ps1` after tagging. `Get-Command devbridge` shows the exe, and `devbridge --version` is right.
2. Without re-pairing, `devbridge doctor` gives the same ✓ lines as the Node CLI.
3. In a project last synced by Node, `devbridge sync` gives 0 uploaded and 0 removed, and no new project folder appears on the Mac.
4. `run ios` builds and launches, the second run reuses the cache, and Fast Refresh works. Cutting the Mac's Wi-Fi gives "Lost the connection" within about 3 s.
5. Broken native code shows the tail plus "Full log on the Mac", exit 1.
6. `devbridge view` opens the window with video and touch. `view --device iPad` while it's open asks 1 or 2. A network cut goes offline, then recovers.
7. `sim dark`, `sim screenshot`, `sim url`, `logs` (Ctrl+C) and `stream-test` work. In the window's fallback mode (AXe is gone since 0.6), taps, swipes and typing work through idb_companion.
8. `pair --force` from another client stops a running `logs` and the window with "This Mac was paired with …".
9. `run android` starts Expo for Android.
10. After `npm uninstall -g devbridge`, steps 2–7 still work.

## 8. Waves
Every brief starts with these rules:
- `git reset --hard <latest WIP on m2-rust-core>`, then `npm ci`.
- Never touch `desktop/src/viewer.rs` or `chrome.rs`, and never `cargo fmt` the desktop crate.
- Run `cargo test -p devbridge-core -p devbridge-cli` and `cargo check -p devbridge-view`.

The waves:
- **Wave 0, W0 skeleton:**
  - Owns: the workspace `Cargo.toml`, `Cargo.lock` (git mv), `.cargo/config.toml`, `desktop/Cargo.toml`, and skeletons of `crates/core` and `crates/cli`. Every public type from section 2, with real `Config`/`Error`/`version` and `todo!()` elsewhere; CLI dispatch with stubs.
  - Done when: `cargo check --workspace` and `npm test` pass, and the release build of both exes goes to `target/release`.
- **Wave 1, in parallel:**
  - **W1 core connection:** config, error, version, types, client, devices, ws, session, mjpeg, run, metro, time; plus `tests/protocol.rs` and `tests/session.rs` with a mock agent.
  - **W2 core sync and golden:** `sync/**`, `tests/golden.rs`, `scripts/client-golden.mjs`, and the export-only change to `src/client/sync.js`.
  - **W3 CI, release and installer:** ci.yml, release.yml, `packaging/windows/*`, `test/version.test.js`.
- **Wave 2, in parallel:**
  - **W4 workflows and CLI:** `pairing.rs`, `doctor.rs`, and `crates/cli/src/**` except `cmd/view.rs`.
  - **W5 window on the core and `devbridge view`:** the `desktop/Cargo.toml` dependency lines, `desktop/src/config.rs` and `net.rs`, `windows_state.rs`, `cmd/view.rs`, and `src/cli.js` (`nativeViewer` and the deprecation notice).
- **Wave 3, in parallel:**
  - **W6 e2e and fixes:** `crates/cli/tests/**` and `test/fakes/xcrun.js`; may fix core and cli.
  - **W7 docs.**
- **Wave 4:** `/code-review`. The maintainer runs CI on the branch, tags the release and runs the checklist.

## 9. Risks and cuts
- **Risks:**
  - **Parity drift:** UTF-16 handling, the BOM, reparse points, Unicode case. The golden test runs in CI on Windows and Linux.
  - **node-tar rejecting Rust tar headers:** e2e syncs a long Unicode path to catch this.
  - **Memory on upload:** the bounded channel.
  - **SmartScreen warnings:** the exes aren't signed until M4.
  - **The `net.rs` facade:** it must keep every committed signature so the maintainer's `viewer.rs` still compiles.
  - **e2e flakiness on Windows:** generous timeouts, and retries on cleanup.
- **Cut or deferred:**
  - browser viewer in Rust (Q1)
  - `--json` (M5)
  - discovery, code pairing and the tunnel (M3)
  - installer, signing and auto-update (M4)
  - an ARM64 zip
  - macOS and Linux CLI binaries
  - moving `desktop/` to `crates/view` (M4)
  - removing the Node client (M4)

## Open questions (defaults in brackets)
1. Browser viewer: port it in M2 or keep it Node-only? [Node-only]
2. Release version 0.6.0, and remove the Node `devbridge agent` forwarding in it? [yes, and yes]
3. `doctor` exit code: keep 0 like Node? [keep 0; change with `--json` in M5]
4. ARM64 zip? [no]
5. `install.ps1` one-liner? [yes]
6. Share the hash cache with Node? [yes]
7. Reparse points: match Node, even though OneDrive placeholder files may not sync? [match Node; file an issue]

## Decisions (maintainer)
- **Q1 browser viewer: drop it now.**
  - `devbridge.exe` has no `--browser` / `--no-open`.
  - In M2 also remove the browser fallback from the Node CLI: `src/client/view.js`, `src/client/viewer.html`, and the `--browser` / `--no-open` flags and the fallback in `src/cli.js` `viewCmd` (a missing exe becomes an error with install hints).
  - Update README and HELP. W5 owns this.
- **Q2: version 0.6.0 for M2.** Remove the Node CLI's darwin forwarding of `devbridge agent|install-agent|uninstall-agent|token`; on every platform they print the "runs on the Mac … brew install …" message and exit 1. W5 owns the `src/cli.js` change; W3 bumps package.json, `common.js` VERSION and the Cargo workspace version to 0.6.0.
- **Q7 reparse points / OneDrive: pending.** The maintainer asked for an explanation first.
  - Recommended: match Node, and warn when the project is inside OneDrive (`%OneDrive%`, `%OneDriveConsumer%`, `%OneDriveCommercial%`).
  - Not urgent: the maintainer's PC has no OneDrive folder redirection.
  - Needed before W2 finishes.
- **Q3–Q6: defaults.** doctor exits 0; no ARM64 zip; install.ps1 one-liner yes; share the hash cache with Node.
