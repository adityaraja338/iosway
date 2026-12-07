# Progress log

Read this first if you are picking up the work in a new session. It says where things stand, how the work is run, and what's next. Update it after every step (newest entry at the top of "Log").

## Where things are

- **Roadmap:** `TODO.md`, milestones M0–M9 in priority order. Work on one milestone at a time.
- **Current milestone:** 0.10: the project is renamed from simcast to iosway (simcast is taken by simcast.dev); the entries below use the old names. Before that, 0.9 renamed it from devbridge to simcast (the old name belongs to an unrelated project). Before that, 0.8 (simple setup, macOS/Linux clients; plan `docs/superpowers/plans/2026-11-27-simple-setup-and-cross-platform.md`): streams merged, Phase 2 in progress. Earlier: M3 is done (2026-10-22; PR #2 to merge). Before that: M3, connect without IPs, tokens or firewall rules (plan: `docs/plans/m3-connect.md`, decisions at the bottom: all defaults). M0–M2 are done and released: v0.6.2 is the latest release, and the M1 and M2 checklists passed on a real Mac on 2026-10-21. The last M0 item (the `macos-simulator` CI job) runs once PR #1 is merged into `main` by the maintainer; agents can't merge it.
- **Branches:**
  - `m3-connect`: cut from `m2-rust-core` at 6c7506d (v0.6.2). **Work happens here.**
  - `m2-rust-core`: M0+M1+M2, the head of PR adityaraja338/devbridge#1 to `main`. Don't commit to it any more.
  - `m1-brew-agent`: v0.5.0 (2d04288). `main`: untouched until PR #1 is merged.
- **Releases by hand:** the repo is private and `TAP_TOKEN` isn't set. After a release, update the tap (adityaraja338/homebrew-devbridge) with the workflow's `devbridge-agent-formula` artifact, after checking its sha256 against the tgz. On the Mac, put the tgz at `brew --cache adityaraja338/devbridge/devbridge-agent` before `brew upgrade`. On the PC, run `install.ps1` with `DEVBRIDGE_ZIP_URL=file://…`.
- **The real Mac:** `aadi@192.168.29.148` (Mac mini, macOS 26.6, Xcode 27). SSH from this PC with `-i ~/.ssh/devbridge_mac_test -o IdentitiesOnly=yes` (a temporary key the maintainer will remove later). `gh` needs `GH_TOKEN=$(gh auth token --user adityaraja338)`.
- **Uncommitted edits by the maintainer:** `README.md`, `desktop/src/chrome.rs` and `desktop/src/viewer.rs` have the maintainer's own edits. Never commit, revert or reformat those hunks.
  - When README needs project changes, stage only those hunks. One way: `git apply --cached` with a patch of just your change.
- **Tests:** `npm test` (runs `scripts/test.mjs`, which finds `test/*.test.js`). These run on Windows and Linux with fake Mac tools (`test/fakes/`, documented at the top of `test/fakes/_lib.js`). Rust: `cargo check --release` in `desktop/`.
  - A full `cargo build` fails while the maintainer's simulator window is open, because Windows locks the exe. Don't close it.

## How the work is run

1. **Plan the milestone.** A Plan agent writes the milestone plan to `docs/plans/<milestone>.md`. Open questions go to the maintainer, and the answers are recorded in the plan.
2. **Waves of workstreams.** Each workstream is a subagent in a git worktree with a self-contained brief: files it owns, files it must not touch, tests, done-when. Workstreams run in parallel only when their files don't overlap.
   - **Gotcha:** agent worktrees start from `main`, not the current branch. Every brief starts with `git reset --hard <latest WIP commit>` and `npm ci`.
3. **Merge.** Take each worktree's work with `git add -A && git diff --cached --binary > patch` in the worktree, then `git apply --index patch` in the main checkout. Run `npm test`, remove the worktree, and make a WIP commit on the milestone branch so the next wave can start from it.
4. **Review.** Run `/code-review` on the milestone diff and fix what holds up.
5. **Maintainer steps.** Push the branch for CI, do the outward-facing steps (repos, tokens, tags), and run the Mac checklist (in the plan).
6. **Close.** Tick TODO.md, update the docs, and set "Next up".

Commit messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Don't push, create repos, tag or publish without the maintainer saying so.

## Next steps

1. (done) PR #1 merged into `main` (c63b258); `main` CI all green, including `macos-simulator`. M0–M2 are signed off.
2. (done) M3 W0 and wave 1 (W1–W4) on `m3-connect`.
3. (done) M3 waves 1–3, the review, v0.7.0, and most of the checklist (see the 2026-10-22 entry).
4. (done) The M3 checklist passed and CI is green on 20b3acc (PR #2); M3 is ticked in TODO.md.
5. (done) PR #2 merged into `main` (3127a36).
6. Release 0.7.1 (the stall log, the formula audit fixes, the idb_companion trust fix; see the entries below), then push its formula to the tap, when the maintainer says so. Then plan M4. (Superseded by 0.8.)
7. 0.8: (done) the same-Mac test. (Superseded by 0.9.)
8. (done) 0.9: rename the GitHub repo to `adityaraja338/simcast`, then tag 0.9.0 (it needs only `NPM_TOKEN`; npm publishes `simcast-host`). The Mac running the 0.8 host moves by hand: uninstall `devbridge-host`, install `simcast-host`, pair again.
9. Release 0.9.1.
10. 0.10: rename the GitHub repo to `adityaraja338/iosway`, then tag 0.10.0 (npm publishes `iosway-host`). The Mac running the 0.9 host moves by hand: uninstall `simcast-host`, install `iosway-host`, pair again.

## Log

2026-12-07: 0.15 — M5 round 2: one iosway app with many sessions (plan 2), one PC per simulator (another PC gets "<sim> is in use by <PC>"), and agents in the app (plan 3: `iosway mcp` acts on the app's sessions, AI badge, banner with Stop while an agent acts, tap dot; 27 tools). Checked on the Windows PC and on this Mac (17e and Air; the selected tab's AI badge and the ✓ → boxes fixed after). Ctrl+V types the text; Stop asks, then shuts the simulator down; Quit shuts down this PC's simulators. A 0.14 PC pairs again after updating. Next: plan 4 (`pull_file`, "Connect an AI agent").

2026-12-07: M5 round 2 plan 3 — agents in the app (plan `docs/superpowers/plans/2026-12-06-m5r2-plan3-agents-in-the-app.md`, spec phase 2). The app serves a local endpoint on `127.0.0.1` (a random port) and writes `app.json` (port, token, pid; 0600 on Unix) in the client folder; `iosway_core::app_link` holds the file, the JSON-lines messages, the server, the agent's client and a `FakeApp` for tests (docs/protocol.md, "PC-local: the app endpoint"; not host protocol, no bump). `iosway mcp` opens the app at the first tool call that needs it (`iosway-agent start`, waits 15 s, else a clear error; no headless path) and acts on one session: one is used, none starts one (not under `--read-only`), several is an error listing them; a session stopped in the app, or an app closed and reopened, keeps erroring until `attach_session` / `start_session`. New tools `list_sessions`, `attach_session`, `start_session` (27 in all). `--device` applies only to a session the server starts. `run_app` hands its Metro to the session first (no popup) and runs through the app's `start_run`, so the lines land in the output panel; another project's session is refused. The app shows an AI badge on the tab and the row, a banner "<client> is using this session" with Stop, and a dot that fades where the agent taps. Stop returns the call in flight at once (the Mac's run finishes on its own), and the next call gets "The user pressed Stop in iosway at HH:MM … Nothing was done …" once. Also on main: the left panel's selected row is readable, and its Stop asks "Stop <sim>?" then shuts the simulator down on the Mac (skipped when another session shows it; pop-out Close the session and Quit don't). Docs: ai-agents, AGENTS.md, protocol, simulator-window, daily-use, where-things-stand. Next: the real-machine check below, then plan 4 (`pull_file`, "Connect an AI agent").

One PC per simulator, and closing ends simulators: the host closes a second PC's `/live` with 4010 (`<sim> is in use by <PC>.`), refuses its `/stream` with 409, and `/devices` marks the simulator `inUseBy` for other PCs; the app shows the 4010 reason (no retry, no fallback), greys `inUseBy` simulators in New session, a pop-out's Close the session shuts its simulator down like Stop, and Quit shuts down every session's simulator, waiting up to 3 s.

Plan 2's real-machine check, run on Windows on 2026-12-07: items 1–5 PASS (start and a second start, two sessions, instant tab switch with no host reconnects, a pop-out and its tab both control, two Expo apps on 8081/8082 each with its own Mac port 18081/18082). Items 6–7 (quit and tunnel helpers; latency, input, clipboard, high-DPI) are still being checked.

Left for the maintainer (plan 3 Task 8 Step 2, not run by an agent): the real-machine check. Use a branch host on 7979 (temp `IOSWAY_HOME`) and a temp `IOSWAY_CLIENT_HOME`, with Claude Code running `iosway mcp` in an Expo project.
- On macOS and on Windows:
  - [x] With the app closed, the first tool call opens it, and the call succeeds within 15 s. (Windows, 2026-12-07, dc76f2f)
  - [x] Opening Claude Code alone does not open the app. (Windows, 2026-12-07, dc76f2f)
  - [x] No sessions: `run_app` starts one on the current Mac, hands its Metro to the session (no popup), and the run's lines appear in the session's output panel. The left panel shows "Metro :8081 → Mac :18081". (Windows, 2026-12-07, dc76f2f)
  - [x] The AI badge shows on the tab and the row while the agent is attached. The banner names the client only while it acts (a call, and 3 s after; the agent sends `busy`), and a dot shows where it taps. Stop hides the banner at once. (Windows, 2026-12-07, dc76f2f)
  - [ ] Stop during `run_app`: the agent's call returns at once, the build finishes in the output panel, the next call gets the Stop text once, and the call after runs normally. (Windows, 2026-12-07: checked during a `wait_for`, not a `run_app`: the call returned in 3.6 s, the Stop text came once, then calls ran normally)
  - [x] Two sessions: a tool call before `attach_session` lists both, and `attach_session` works. (Windows, 2026-12-07, dc76f2f)
  - [x] A second agent (Cursor or a second Claude Code) on the same session: the banner reads "… and 1 other agent …". (Windows, 2026-12-07, dc76f2f)
  - [x] Stop session while attached: the next call errors with the list and doesn't re-attach. (Windows, 2026-12-07, dc76f2f)
  - [x] Quit the app: the agent's next call reopens it and says the old session is gone. (Windows, 2026-12-07, dc76f2f)
  - [ ] The agent's project differs from the session's Metro: `run_app` refuses with the pinned text.
- Windows only:
  - [ ] `app.json` is in `%APPDATA%`'s iosway folder. (Windows, 2026-12-07: checked under a temp IOSWAY_CLIENT_HOME, where it was, loopback-only port and an owner-only ACL)
  - [x] `iosway-agent start` from `iosway mcp` opens no console window. (Windows, 2026-12-07, dc76f2f)
  - [x] The firewall prompt doesn't appear (loopback only). (Windows, 2026-12-07, dc76f2f)
  - [x] High-DPI: the dot lands on the tapped element at 150%. (Windows, 2026-12-07, dc76f2f)
- [ ] macOS / Linux: `ls -l app.json` shows `-rw-------`.
- [ ] No change in video latency, input, clipboard or high-DPI.

Also checked on Windows, 2026-12-07 (dc76f2f), host log and simctl on the Mac: Stop, a pop-out's Close the session and Quit (two sessions) each shut their simulators down within 30 s; the Metro popup shows on screen; Ctrl+V types the text (no Allow Paste). Enter pressed in the simulator as a Metro popup appears doesn't answer it. Not yet checked: a clean run of the other-project refusal (seen correct once, during the popup bug), and anything on macOS. The Mac (16 GB) ran out of memory with two simulators plus a VM and browsers: both froze (processes stuck paging), which is the Mac, not iosway.

2026-12-05: M5 round 2 plan 2 — the iosway app with many sessions (plan `docs/superpowers/plans/2026-12-05-m5r2-plan2-the-app.md`, spec `docs/superpowers/specs/2026-12-05-m5-round2-one-app-many-sessions-design.md`). `iwa start` (also plain `iosway`, `iosway start`, `iosway-agent start`) opens one app per PC and returns; a second start brings it forward, and `iosway view -d <sim>` selects or starts that session on the current Mac. A session is one paired Mac plus one simulator; the main window has a left panel (Mac, simulator, project, Metro state; Stop, Pop out, New session), tabs, and an output panel per session. Background tabs send `/live` `pause` and keep their stream and last frame, so a tab switch is instant (`resume` replays the GOP; protocol 5, `src/agent/live.js`). Pop-outs share the session's stream; closing one asks Back to the app / Close the session / Cancel. Closing the main window always asks "Quit iosway?" and Quit stops every session and removes their Metro ports. The Metro popup connects a new Metro to a session (preselecting the only one without a running Metro) and runs it through `iosway_core::run_ios`, the one run path `iosway run ios`, `iosway mcp` and the app share. One connection per Mac (`desktop/src/gpu/conn.rs`) is shared by its sessions; sessions own the stream (`gpu/session.rs`) and views draw them (`gpu/viewer.rs`). Tunnel files and helpers are per Mac (`tunnel-<agentId>.json`, `iosway tunnel serve --mac <agentId>`), so two Macs each tunnel a Metro; the app starts the helper from the `iosway` exe next to `iosway-agent`. The app no longer follows or changes the current Mac; only pairing and `iosway macs use` do. Deleted: the terminal server and its keys (`cmd/session.rs`, `crossterm`), the server ↔ window link (`--link`, `--action`), the window registry (`windows.json`), `iosway view --new-window/--replace`, the in-window device menu and Macs button, the single `tunnel.json`. Docs updated (daily-use, simulator-window, install-client, protocol, README, architecture, where-things-stand). Known: `cargo clippy -D warnings` flags `Font::IconSmall` in `desktop/src/gpu/render.rs` as unused (font code another session is changing; left alone). Next: the real-machine check below, then plan 3 (agents, MCP, `app.json`).

Left for the maintainer (plan 2 Task 10 Step 2, not run by an agent): the real-machine check. Use a branch host on 7979 (temp `IOSWAY_HOME`) and a temp `IOSWAY_CLIENT_HOME`, on Windows and on macOS:
- [x] `iwa start` returns at once, and a second `iwa start` brings the window forward. (Windows, 2026-12-07)
- [x] Two sessions on two simulators of one Mac, then one on a second Mac if available. (Windows, 2026-12-07)
- [x] Tab switch is instant, with no "viewer joined" in the host log. (Windows, 2026-12-07)
- [x] A pop-out plus its tab both control the simulator. (Windows, 2026-12-07)
- [x] Two Expo apps on 8081 and 8082 each connect through the popup and get their own Mac ports. (Windows, 2026-12-07: 18081 and 18082)
- [ ] Closing the main window asks, then quits, and the tunnel helpers exit once their ports are gone. (Windows, 2026-12-07: the helper and the app exited, nothing left running; whether it asked first wasn't confirmed)
- [ ] No change in video latency, input, clipboard or high-DPI. (Windows, 2026-12-07: video latency fine; input, clipboard and high-DPI not compared yet)

2026-12-05: M5 round 2 plan 1 — the host serves many sessions (protocol 5; plan `docs/superpowers/plans/2026-12-05-m5r2-plan1-host-many-sessions.md`). Several PCs use one Mac at once: no active PC, so `iosway pair --force`, the window's Take over, the `in-use` error and the 4003 close are gone on both sides (`/info` has `connectedPcs`, the status file's `connected` is a list). Syncs and runs take turns per project and native builds go one at a time Mac-wide; a run that waits shows "Waiting for the build of <project> from <PC>" and nothing answers 409 busy (`src/agent/locks.js`). The idle shutdown counts runs per simulator. Each Metro gets its own Mac port from 18081 up, skipping ports another program holds. The host ID is 9 digits from the Mac's hardware UUID (never stored; `iwh status` and `iosway macs` show it as `740 078 558`), and the host won't start without one. The client's dead protocol 3/4 checks in `iosway mcp` are gone. A 0.14 PC pairs again after updating. Not yet checked on a real Mac with two clients (plan Task 5 Step 2). Next: plan 2, the multi-session app.

2026-12-05: 0.14 — M4, window-first iosway (plain `iosway` from any folder opens the window and keeps a small server in the terminal; home screen with Paired / On this network / Paired before and pairing with the code; several paired Macs with `iosway macs`, `macs use`, `unpair <name>`; Expo's Metro on 8081–8085 noticed with a Run question; closing asks Close / Stop; Windows now uses the same winit + wgpu window with egui, the Win32/Direct2D window is gone; the host shuts down a simulator it booted once no window has watched it for 30 s). Checkpoints A and B passed on the Windows PC. A PC paired with 0.13.0 or earlier pairs again once. Next: the follow-ups in TODO.md M4, then M5 round 2.

2026-12-04: 0.13 — M5 round 1: 12 more agent tools (list/boot devices, open_url, appearance, location, push, permissions, long press, recording, crash reports, erase), `iosway mcp --read-only`, and every agent action in the host log (protocol 4). Checked on a real simulator. Next: round 2 (the window shows the agent at work), then M4 (plain `iosway` opens the window and a terminal server; pairing and Expo detection in the window).

### 2026-12-04: 0.12 — `iosway-agent`, "host" wording, mcp fixes from Windows

Releases the window rename (`iosway-view` → `iosway-agent`, `IOSWAY_AGENT_EXE`), the Mac side called the host in every message, the three `iosway mcp` fixes below, and `iosway doctor` exiting 1 when a check fails. Checked on a real Windows PC against a host from this code: run_app → tap → wait_for → Fast Refresh all pass on a first dev-client launch, steps are clean, and Metro is stopped on exit.

2026-12-04: mcp fixes from the Windows check: run_app waits for the JS bundle, the dev-client menu and onboarding sheet no longer cover the app at launch, quieter steps.

### 2026-12-04: the simulator window is now `iosway-agent`; the Mac side is called the host everywhere

The window binary and crate `iosway-view` (`desktop/`) are now `iosway-agent` (`iosway-agent.exe`), in the client's launcher, installers, packaging, CI and docs; `iosway view` keeps its name, as do the test-only `IOSWAY_VIEW_*` variables. `iosway-agent --version` prints the version without opening a window.
Everything a person reads from `iosway-host` and the Rust client says "host" for the Mac side (status, doctor, clean, pair, errors, close reasons); wire names (`agentId`, `agent.json`, `MIN_AGENT_PROTOCOL`, check id `agent-version`), `src/agent/` and the LaunchAgent stay.

### 2026-12-04: 0.11 — AI agents check their own changes (`iosway mcp`)

`iosway mcp` is a stdio MCP server in the client (`crates/cli/src/mcp/`; spec `docs/superpowers/specs/2026-12-04-m5-agent-mcp-design.md`, plan `docs/superpowers/plans/2026-12-04-m5-agent-mcp.md`). Twelve tools: `app_status`, `run_app` (starts Metro when none runs and stops only that one), `reload_app`, `screenshot`, `describe_ui`, `tap`, `type_text`, `scroll`, `swipe`, `press_button`, `wait_for`, `logs`. Failures are tool errors that list what's on screen, and the server keeps serving.

- **Host:** protocol 3 adds `/ui/describe`, `/ui/action`, `/ui/idle` through idb_companion (required for the screen tools), and `/screenshot?width=`. Under the test fakes, the live view's idb_companion now starts through `spawnTool`, so tests never run the real one.
- **Docs:** `docs/guide/ai-agents.md` (setup for Claude Code, Cursor, VS Code; the loop; limits) and `AGENTS.md`. An e2e test drives `iosway mcp` over stdio and checks stdout holds only JSON-RPC. Next: Task 8, the real Mac and Windows PC run.

### 2026-12-04: 0.10.1 — `iwh`, a short name for the host

`iwh` runs the same as `iosway-host` (a second npm bin for `bin/iosway-host.js`; documented in `docs/guide/install-host.md`). The LaunchAgent runs the script itself, so it isn't affected. v0.10.0 released fine, with `iosway-host` on npm.

### 2026-11-28: 0.10 — renamed to iosway

"simcast" is taken by an unrelated iOS Simulator streaming product (simcast.dev), so everything is renamed again, and the version is 0.10.0. Nobody else uses the tool, so there is no migration and no aliases: the old names simply stop existing.

- **Commands:** `simcast` (`simcast.exe`) → `iosway` (`iosway.exe`); `simcast-view` → `iosway-view`; `simcast-host` (npm package and bin, `bin/simcast-host.js`) → `iosway-host` (`bin/iosway-host.js`). Crates `simcast-core`/`simcast-cli`/`simcast-view` → `iosway-core`/`iosway-cli`/`iosway-view` (`iosway_core` in Rust).
- **Places:** `~/.simcast` → `~/.iosway`; `~/.config/simcast`, the XDG data folder and the Windows `%APPDATA%`/`%LOCALAPPDATA%` folders → `iosway`; the Windows install dir `…\Programs\simcast` → `…\Programs\iosway`; LaunchAgent `com.simcast.host` → `com.iosway.host`; log `~/Library/Logs/simcast-host.log` → `~/Library/Logs/iosway-host.log`.
- **Wire:** Bonjour `_simcast._tcp` → `_iosway._tcp`; headers `x-simcast-*` → `x-iosway-*`; env vars `SIMCAST_*` → `IOSWAY_*`; `.simcastignore` → `.ioswayignore`.
- **Release:** GitHub `adityaraja338/simcast` → `adityaraja338/iosway` (URLs only; the repo is renamed after this); assets `iosway-<target>.tar.gz`, `iosway-windows-x64.zip`, `iosway-host-<v>.tgz`. The install scripts keep their file names.
- **Rest:** window titles, user agents, temp dir prefixes, test fixtures (`IoswayCng`, `IoswaySynced`, `iosway-cng`), docs, CI workflows, packaging and templates; `simcast-product-brief.md` → `iosway-product-brief.md`. History (this log's older entries, `docs/plans/`, `docs/superpowers/`, ticked TODO items) keeps the old names.

### 2026-11-28: 0.9.4 — tidy-ups from the Windows check

- On Windows, piped output uses ASCII marks (`+`, `x`, `->`, `...`), so Windows PowerShell 5.1 no longer shows "✓" as "Γ£ô" (`out::marks`; `SIMCAST_UNICODE_MARKS` keeps Unicode for the e2e tests).
- "In use" refusals say "another simcast install on <name>" when the holder has the requester's own name (WSL and Windows on one PC); doctor drops macOS's misleading free-RAM figure.

### 2026-11-28: 0.9.3 — Windows fixes from the 0.9.2 retest

- install.ps1 stops the background tunnel before upgrading (it has no window, so the upgrade failed with "still running").
- The tunnel and window helpers leave the caller's Windows job (`CREATE_BREAKAWAY_FROM_JOB`, falling back when refused), so `simcast run ios` returns under WSL, `Start-Process -Wait` and CI.
- Retest on the Windows PC (0.9.2): every 0.9.1/0.9.2 fix passed; the old devbridge install was removed.

### 2026-11-28: 0.9.2 — the connection survives a stalled Mac

- **Heartbeat timeout 3 s → 20 s** on both sides (`HEARTBEAT_TIMEOUT_MS`, `ws::HEARTBEAT_TIMEOUT`): the 8 GB macOS runner froze the host 5–11 s while booting the simulator, so `run ios` died with "Lost the connection to the Mac". `SIMCAST_HEARTBEAT_TIMEOUT_MS` shortens it for tests.
- **Late timer:** when the host's heartbeat timer fires more than 2× late, the host was the one frozen; it restarts the PC's window instead of calling it dead ("stopped answering") before reading its queued pongs. `test/heartbeat.test.js`.

### 2026-11-28: 0.9.1 — fixes from the Windows test

- **Fingerprint:** `expo.js` computes `@expo/fingerprint` in a child `node` each run, so a new native module (expo-dev-client) changes the hash; the in-process module cache and autolinking memo kept the old one.
- **No expo-dev-client:** `launch()` writes `RCT_jsLocation` (`sim.setJsLocation`) with the dev server's host:port before launching, instead of "No script URL provided".
- **Metro hint:** doctor and `run ios` say `npx expo start --dev-client` only when package.json lists expo-dev-client (`metro::expo_start_command`).
- **`simcast logs`:** the host drops simctl's getpwuid_r line and the "Filtering the log data" header; the client says JS `console.log` is in Metro.
- **Metro stops:** the `simcast` session checks Metro every 3 s and says once when it stops and once when it's back.
- **Wake-on-LAN:** `wakeInfo` reads `networksetup -getmacaddress <if>` (ifconfig run from Node is masked too) when Node gives a masked or locally administered MAC (macOS 27's `02:00:00:00:00:00`); the client's doctor warns about a saved one.
- **Xcode line:** names the Xcode `xcode-select -p` points at, not the newest Spotlight finds.
- **CocoaPods:** `run ios` hides the `[!] … script phases` warnings and the "close any current Xcode sessions" hint (still in the run log and `--verbose`).

### 2026-11-28: 0.9 — renamed to simcast

"devbridge" is taken by an unrelated project, so everything is renamed, and the version is 0.9.0. Nobody else uses the tool, so there is no migration and no aliases: the old names simply stop existing.

- **Commands:** `devbridge` (`devbridge.exe`) → `simcast` (`simcast.exe`); `devbridge-view` → `simcast-view`; `devbridge-host` (npm package and bin, `bin/devbridge-host.js`) → `simcast-host` (`bin/simcast-host.js`). Crates `devbridge-core`/`devbridge-cli` → `simcast-core`/`simcast-cli` (`simcast_core` in Rust).
- **No short names:** `db`, `db.exe` and `dbh` are gone (the npm bin, the symlinks in `install-client.sh` and `package-client.sh`, `db.exe` in the Windows zip, and the docs).
- **Places:** `~/.devbridge` → `~/.simcast`; `~/.config/devbridge`, the XDG data folder and the Windows `%APPDATA%`/`%LOCALAPPDATA%` folders → `simcast`; LaunchAgent `com.devbridge.agent` → `com.simcast.host`; log `~/Library/Logs/devbridge-agent.log` → `~/Library/Logs/simcast-host.log`.
- **Wire:** Bonjour `_devbridge._tcp` → `_simcast._tcp`; headers `x-devbridge-*` → `x-simcast-*`; env vars `DEVBRIDGE_*` → `SIMCAST_*`; `.devbridgeignore` → `.simcastignore`.
- **Release:** GitHub `adityaraja338/devbridge` → `adityaraja338/simcast` (URLs only; the repo is renamed after this); assets `simcast-<target>.tar.gz`, `simcast-windows-x64.zip`, `simcast-host-<v>.tgz`.
- **Rest:** window titles, user agents, temp dir prefixes, test fixtures (`SimcastCng`, `SimcastSynced`, `simcast-cng`) and docs; `devbridge-product-brief.md` → `simcast-product-brief.md`. History (this log's older entries, `docs/plans/`, `docs/superpowers/`, ticked TODO items) keeps the old names.

### 2026-11-27: 0.8 — no older versions to support

The maintainer confirmed there are no users of 0.5–0.7, so 0.8 drops everything kept for them.

- **1066ff1:** the Homebrew formula (template, `render-formula.mjs`, the release's tap steps), `install.sh`, the `devbridge-agent` bin and the brew-services migration in setup and install. CI's `macos-agent` tests the npm-installed packed tgz.
- **c2c0528:** shared-token pairing (`devbridge pair <ip> <token>`, agent.json `token` and its removal at start), protocol 1 (both minimums are 2), `client.json` and its migration, and the host's `metroUrl` fallback (run sends `devServerUrl`).
- **5921a2c:** an unknown command was the help with exit 0; now it's an error.
- **Docs:** README, CONTRIBUTING, SECURITY, the guide, `docs/protocol.md` (version markers, protocol-1 notes and the deprecation timeline gone; Versioning says what's true now), the product brief, the bug-report template and the Windows README.txt describe 0.8 only.
- **User-visible:** the host installs only with npm (`install-host.sh`); `devbridge pair <ip> <token>` is a usage error; a 0.6 host gets "update the Mac" and a 0.6 client "update this PC" (protocol 1); a 0.7 host or client also speaks protocol 2, so it passes that check; `devbridge <unknown>` exits 1.

### 2026-11-27: 0.8 — the two day-one fixes from the same-Mac test

- **"Open in <app>?":** not timing. iOS asks once per simulator the first time a scheme is opened (it asked with the app already in front), and remembers it across reinstalls in `com.apple.launchservices.schemeapproval` (`com.apple.CoreSimulator.CoreSimulatorBridge--><scheme>` → bundle id). The Expo recipe now writes that with `simctl spawn <udid> defaults write` before launching (`sim.approveScheme`). Checked on a simulator that never had the app: it opened straight into the app.
- **"No Mac found" on a Mac client** adds: allow your terminal in System Settings › Privacy & Security › Local Network, then pair again.

### 2026-11-27: 0.8 Task 2.3 — this Mac as host and client

The 0.7 `brew services` agent was stopped (maintainer's OK; brew's install is untouched). 0.8.0 from `npm pack` went into a separate prefix (`~/.devbridge-host-test`), `DEVBRIDGE_TUNNEL_PORT_OFFSET=10000 devbridge-host setup --yes` installed the LaunchAgent; the release `devbridge` paired over Bonjour with a code.

- **Worked:** pair (Bonjour + code), `devices`, `doctor` (both blocks), `run ios` on the expo-cng fixture with real deps (first build 152 s, then 3 s with the cached build, tunnel `localhost:18081` → Metro 8081), the interactive keys i, r, v, d, ?, q, the window (`v`) streaming H.264 and staying after `q`, `sim screenshot`.
- **Host loss:** killing the host, launchd restarted it in 1 s; the window rejoined and its stream and tunnel came back by themselves.
- **Upgrade:** a faked package.json version waited while the window was open (busy) and restarted 20 s after it closed. A real `npm i -g` of a 0.8.1 build restarted the host into 0.8.1 in 52 s; reinstalling 0.8.0 brought it back in 35 s.
- **Fixed:** (1) old-Mac update hints said `npm i -g devbridge-host@latest`, which fails with EEXIST on every brew-installed 0.6/0.7 Mac (brew owns `devbridge-agent`); they now give the `install-host.sh` one-liner, which upgrades through brew when brew installed it. (2) `watchForUpgrade` compared package.json with `VERSION`, so a mismatch restarted the agent every minute; it now compares with the version installed at start.
- **Found, in TODO.md:** (the first-launch alert and the Local Network hint are fixed in the entry above) doctor's "This PC"/Wake-on-LAN wording on a Mac client; setup gating installed runtimes behind Xcode's first-launch step.
- **Not covered:** Xcode's first-launch components are missing on this Mac (`sudo xcodebuild -runFirstLaunch`, needs the maintainer's password); builds worked anyway.

### 2026-11-27: 0.8 Phase 2 — streams merged, Node client and shared token removed

- **Merged** A (7dc1ed2), B (c5d3bf3), C (0aae065), D (3fe429c) into `main`. Stream entries below.
- **Node client gone:** `src/cli.js`, `bin/devbridge.js` and their tests deleted. `src/client/*` moved to `test/client/` (the agent tests' HTTP driver and the golden reference for `scripts/client-golden.mjs`).
- **0.6 shared token gone:** the agent deletes it from `agent.json` at start (and says so); a request without a protocol header and without a valid token gets "This Mac pairs with a code now. Install devbridge 0.8 ...". `devbridge-host token` explains and exits 1. The Rust client still pairs `<ip> <token>` with 0.6/0.7 Macs.
- **Host handoffs:** `isBusy` counts fallback viewers; `install` keeps the plist's env (`DEVBRIDGE_TUNNEL_PORT_OFFSET`, `DEVBRIDGE_EXTRA_PATH`) unless the shell sets it; the "already running" message says how to fix; "Windows PC" wording is "computer".
- **Client hints:** brew upgrade lines are `npm i -g devbridge-host@latest && devbridge-host install`; help and `mac.rs` name `install-host.sh`.
- **e2e:** `crates/cli/tests/e2e.rs` is Rust-only and pairs with a code from the admin API.
- **CI/release:** shellcheck covers the install scripts; `macos-agent` tests `devbridge-host install` (launchd); new `rust-macos` job; `macos-simulator` drives the Rust client; release builds macos-arm64, macos-x64 and linux-x64 tarballs (+ `.sha256`) for `install-client.sh`, and publishes to npm when the `NPM_TOKEN` secret is set.
- **Fixed:** `crates/core/tests/protocol.rs` used a fixed `ISSUED_AT` that aged past 30 days, so the client rotated twice (now `SystemTime::now()`).
- **Left:** the tap needs `formula_renames` (devbridge-agent → devbridge-host). Set `NPM_TOKEN` before tagging 0.8.0.

### 2026-11-27: 0.8 Stream A — host without Homebrew (branch `claude/charming-burnell-1fbee3`)

Plan: `docs/superpowers/plans/2026-11-27-simple-setup-and-cross-platform.md`, tasks A1–A4. 

- **A1 (d99c14a):** without brew, setup downloads idb_companion from the facebook/idb v1.7.8 release (`idb-companion.macos-arm64.tar.gz`, checked against its `.sha256` asset, unpacked into `~/.devbridge/bin`, `paths.HOST_BIN`). Intel Macs without brew get a manual step. CocoaPods without brew: `gem install --user-install cocoapods`; setup asks `ruby -e 'print Gem.user_dir'` and puts `<dir>/bin` on the agent's PATH. Both folders reach `agentEnv()` through `agent.json` `extraPath` (no exec.js change). A fix step may now be `{ text, run }` (in-process work) beside argv arrays. New fakes: `curl`, `gem`, `ruby`, `uname`; the existing `idb_companion` fake counts as installed when `$DEVBRIDGE_HOME/bin/idb_companion` is on PATH (needed for "check then passes").
- **A2 (ca2e98b):** one LaunchAgent (`com.devbridge.agent`) for npm and brew installs. `install` no longer refuses under brew: it stops a `brew services` agent (`brew services stop <formula>`, else `launchctl bootout` + plist removed), then bootstraps its own. `legacy-agent` is flipped (brew's labels are legacy, title "Old brew service"); `service`'s fix is always `devbridge-host install`. The plist names Homebrew's `opt` paths instead of `Cellar/<version>` paths (`stablePath`), so upgrades keep it valid. Formula: no `service do` block, caveat `Run: devbridge-host setup`. CLI messages say `devbridge-host setup` instead of `brew services start`; `status` on a brew-run agent says to run setup once. `retireLegacyJob` is a no-op now.
- **A3 (b2e8997):** `runtime.installedVersion()` reads `package.json` beside `process.argv[1]` (the opt link under brew); `runtime.watchForUpgrade()` exits 0 with `upgraded to X, restarting` when idle (no `busy` sync/build, no live-screen viewer). `serve` runs it every 60 s (`DEVBRIDGE_UPGRADE_CHECK_MS` in tests). The plist has plain `KeepAlive true`.
- **A4:** `install-host.sh`: Node via brew if present, else the official nodejs.org `.pkg` of the newest Node 24 (checked against `SHASUMS256.txt`, `sudo installer`, the one admin prompt); then `npm i -g devbridge-host` (with sudo only when the global folder isn't writable, as after the .pkg); `devbridge-host setup`; `devbridge-host pair`. `--dry-run` prints the steps; `DEVBRIDGE_NO_BREW=1` ignores Homebrew. `install.sh` is a byte-identical copy (a test enforces it).
- **Review fixes (final whole-branch review):** setup's `extraPath` write goes through `loadAgentConfig`, so a fresh Mac's agent.json gets a port (before, an agent set up without brew could never listen); `install` boots out a brew job that `brew services stop` left loaded; only the LaunchAgent (`XPC_SERVICE_NAME=com.devbridge.agent`) restarts itself after an upgrade; `install-host.sh` runs `brew upgrade` instead of `npm i -g` when the formula (devbridge-host or devbridge-agent) is installed.
- **Tests:** npm 256 (255 pass, 1 skipped). `stalls.test.js`'s CPU-time assertion failed once under full-suite load and passes alone; not touched here.

**Only checked with fakes (check on a real Mac in Phase 2):**
- The real idb_companion tarball: its layout (flat: `idb_companion` with `.bundle` folders beside it) and its `.sha256` format were checked by downloading them; running the unpacked binary was not (blocked here). Check `~/.devbridge/bin/idb_companion --version` and the live view after setup on a Mac without brew.
- `gem install --user-install cocoapods` on the system Ruby (2.6 on current macOS): not run. CocoaPods' dependencies may need a newer Ruby; if it fails, the fallback is Homebrew.
- launchd's behaviour with `KeepAlive true`: restart after the upgrade exit, and a stepped-aside `serve` being restarted every ~10 s while another agent holds the port.
- Moving a real `brew services` agent (the 0.7 one on this Mac was not touched).
- `install-host.sh` beyond `--dry-run`: the .pkg path, `sudo npm i -g`, setup and pair.

- System Ruby 2.6 and CocoaPods: the reviewer expects `gem install --user-install cocoapods` to fail on activesupport needing Ruby ≥ 2.7. If so, pin `activesupport -v '~> 6.1'` and `concurrent-ruby -v 1.3.4` first, or show the Homebrew manual step for Ruby < 2.7.

**Deferred minors (from the review):** a throwing `{ run }` step crashes setup instead of failing the fix; doctor's `Fix:` line for the idb download looks like a shell command; the sha256 could be pinned as a constant; `uname -m` says x86_64 for an x64 Node under Rosetta (use `sysctl -n hw.optional.arm64`); install-host.sh: a SHASUMS file with no `.pkg` line exits silently under pipefail, `$tmp` isn't removed on die, `sudo npm` without a tty fails with sudo's raw message; the upgrade exit skips server.js's SIGTERM cleanup; the formula caveat should say to run `devbridge-host uninstall` before uninstalling (the KeepAlive plist would otherwise retry a deleted path forever).

**Handoffs (files Stream A doesn't own):**
- `src/agent/screen.js`: export a count of JPEG-fallback viewers (sum of `hub.clients.size`) so `isBusy` in `cli.js` serve can block the self-restart during a fallback stream too (today only `/live` viewers count).
- Stream B (`GET /doctor`): `fix.commands` items can now be `{ text }` objects, not only argv arrays.
- The tap: install-host.sh upgrades an installed `devbridge-agent` formula; the tap needs the rename to `devbridge-host` (formula_renames or an alias) for that to reach 0.8.
- `src/agent/server.js`: drop the `retireLegacyJob` import and call (line ~560); it is a no-op now.
- `.github/workflows/ci.yml`: the brew job runs `brew services start/stop devbridge-host` and checks the service plist, but the formula has no service now. Use `devbridge-host install` / `uninstall` (or `setup --yes --only legacy-agent,service`). The "install.sh against the local tap" step now installs from npm, not the tap: point it at the packed tgz or drop it. Run shellcheck on `install-host.sh` too.
- `.github/workflows/release.yml`: upload `install-host.sh` beside `install.sh`.
- `src/agent/exec.js` (unowned): `agentEnv()` could add `~/.devbridge/bin` itself instead of relying on `extraPath`; not needed today.
- README / docs (Stream D): host install is `curl -fsSL …/install-host.sh | bash` or `npm i -g devbridge-host && devbridge-host setup`; Homebrew users upgrading from 0.7 run `devbridge-host setup` once.

### 2026-11-27: 0.8 Stream B — interactive `devbridge` (branch `claude/practical-euclid-b95dd9`)
- **B1** (aa3a826): the host answers `GET /doctor` (authenticated, after admission like `/info`) with `{ checks: runChecks({ scope: 'doctor' }).map(publicResult) }`; `/health` gains `features: ['doctor']`. Core: `Health.features`, `Features.host_doctor`, `doctor::host_checks` / `host_lines` (ok/warn/fail → Ok/Warn/Bad, `skipped` dropped; detail line = the check's `manual`, else `Fix: <commands>` as `devbridge-host doctor` prints it). Test: `test/doctor-route.test.js`.
- **B2** (2dbe27c): `crates/cli/src/cmd/session.rs`. `devbridge` alone, when stdin and stdout are terminals and the cwd is in a project, opens the session; otherwise the help as before. Raw mode is for input only: on Unix `OPOST|ONLCR` are turned back on after crossterm's raw mode, so the commands it calls print with plain `println!`. `RawGuard` restores on drop, unwind and (panic hook) other threads' panics; `raw.suspend()` hands the terminal to a child and the key reader thread stops reading while it's suspended. The help lists the keys. New deps in `crates/cli/Cargo.toml`: `crossterm 0.29`, `libc 0.2` (unix).
- **B3** (6b2e98c): keys wired. `i` = `run ios` in the background (other keys say "Busy: iOS run in progress", `q`/Ctrl+C stop waiting, the Mac keeps building); `a` = `run android` and `v` = `view`, both suspended; `d` = `doctor`; `l` = `logs` on/off alongside everything; `r` = `metro::reload` (`{"version":2,"method":"reload"}` on `ws://127.0.0.1:8081/message`); `c` clear; `?` keys. The control connection is `Session::open(Reconnect::Immediately)`: "! The Mac stopped answering. Reconnecting…" then "✓ Connected to the Mac again."
- **B4** (03a66fb): `devbridge doctor` prints `This PC` (the existing checks) then, when the Mac answers, a blank line, `The Mac (<name>)` and the host's checks; a host without `features: ["doctor"]` gets one dim line: `The Mac runs devbridge-host {v}, which can't report its checks. Update it: npm i -g devbridge-host@latest`.
- **Rulings** (plan vs. what was built): host statuses are `skipped`, not `skip`; the fix is `{commands, sudo, slow}` + `manual`, shown as above; crossterm is a crate dependency, not a workspace one (the workspace Cargo.toml is Phase 2's); `suspended` is an RAII guard (`run android` is async); no sticky bottom row — the hint line prints at start, after each action and on `?`/`c`, because the commands print with `println!` and a scroll region would break child TUIs; the session reconnects (`Session::open`) instead of `Session::hold`, as the spec asks; `v` runs suspended too, since `view` can prompt.
- **Tests:** `npm test` 246 pass, 0 fail. `cargo test --workspace --exclude devbridge-view --no-fail-fast`: everything passes except the 3 known macOS e2e failures, `ensure_ready_swaps_a_shared_token_once` (crates/core/tests/protocol.rs — fails on `main` 7fae1a0 too, not this stream's), and 3 e2e twins that compare with the Node CLI and now differ on purpose (`transcript_basics`: the help's session lines; `transcript_doctor`, `transcript_lost_connection`: doctor's `This PC` header and Mac block) — see Handoffs. clippy `-D warnings` clean for core+cli on macOS, `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu`; `cargo fmt` clean.
- **Checked by hand** (pty script against a throwaway agent on `--port 0`, never the 7878 one): raw input with cooked output, `?`, `d`, killing the agent → "stopped answering" → restarting it → "Connected to the Mac again", `r` without Metro, Ctrl+C → exit 0 and the terminal back in canonical mode.
- **Not checked by hand:** `r` against a real Metro and app (unit test against a WebSocket server only); `i`/`a`/`v`/`l` from the session on a real project; Windows and Linux terminals (only compiled and linted for those targets); a panic inside the session (the guard is unit-tested with a fake terminal).
- **Review** (fresh reviewer on the whole branch): two Important findings fixed with tests that failed first — `d` and `r` blocked `q`/Ctrl+C while the Mac was slow (now they run in the background slot like `i`; `q_quits_while_checks_hang`), and the SIGINT swallower could leave a session with a lost raw mode impossible to quit (now a SIGINT quits unless a child has the terminal; `ctrl_c_is_swallowed_only_while_a_child_has_the_terminal`). Deferred minors: the reader's `idle` flag can go stale in a nanosecond window (next child may lose a first key); `l` logs freeze while `a`/`v` run; the session's own connection keeps the startup address (doesn't follow a moved Mac) and stops for good after Refused; SIGTERM leaves raw mode on; `GET /doctor` runs ~15 checks with no timeout or in-flight guard; the `agent-version` check is always ok from inside the agent; `cmd/doctor.rs` uses `.replace("null", …)` for a missing version; host fix text shows Mac paths to the paired PC.
- **Handoffs:**
  - **Phase 2 / `crates/cli/tests/e2e.rs`:** apply `stream-b-e2e.patch` from the side-session notes folder (`.../side-session-notes/local_9b89144f-…/stream-b-e2e.patch`; tested: makes the 3 twins above pass). It strips Rust doctor's `This PC` header and `The Mac` block in `World::run_env` (`take_mac_block`) and maps the help's new session lines in `M3_HELP`. When the Node client goes (Task 2.0), assert on the Mac block instead of stripping it.
  - **`docs/protocol.md`** (not owned): document `GET /doctor` and `features` in `/health`.
  - **Stream D / docs:** the session keys and `devbridge doctor`'s two blocks for the guide and README.
  - **`crates/core/tests/protocol.rs` `ensure_ready_swaps_a_shared_token_once`** fails on `main` already (`own-2` vs `own-1`); someone owning core tests should look.
  - **`run ios` inside the session** opens its own `Session::hold` next to the session's; the agent allows several sessions per PC, so fine, but a "lost connection" during `i` prints both run's red line and the session's yellow one.

### 2026-11-27: Stream C (C1–C4): devbridge-view on macOS and Linux (branch claude/nervous-bohr-285c1f)

- Commits: 13ddae4 (C1, OS-free core), a14bc03 + 585167e (C2, Decoder trait, VideoToolbox, winit + wgpu window), bfc9305 (C3, Linux decoders), 612472a (C4, the CLI opens the window on every OS).
- What it does now:
  - macOS and Linux: `devbridge-view` is a winit + wgpu window (`desktop/src/gpu/`). It keeps the gestures, keyboard, clipboard, record, screenshot, rotate, hardware buttons, quality presets, fallback JPEG mode and several windows on one connection.
  - Decoders behind `decode::Decoder`:
    - macOS uses VideoToolbox.
    - Linux tries libavcodec.so.58–62 first, then Cisco openh264 2.7.0. openh264 is downloaded into `~/.local/share/devbridge/` and its pinned SHA-256 is checked. Both are loaded with dlopen.
    - If neither works, the window uses JPEG fallback mode and shows why, e.g. "libavcodec not found; openh264 download failed: …".
    - Fallback-mode JPEGs are decoded in Rust with zune-jpeg on macOS and Linux, so they need no system library.
  - `devbridge view` (Rust CLI) starts the window on every OS (`devbridge-view` on macOS/Linux, `.exe` on Windows). On Unix it detaches with `setsid`.
  - Windows still uses the Win32/D3D11/D2D window, which is unchanged.
- Verified on this Mac (debug build, against a temporary host on port 7979):
  - Method: this shell has no screen-recording or Accessibility permission, so I drove the window with a debug-only `DEVBRIDGE_VIEW_SCRIPT` hook and checked it two ways:
    - frames dumped with `DEVBRIDGE_VIEW_SNAPSHOT`
    - simulator screenshots
  - The hook calls the window's own pointer and key handlers.
  - Results:
    - Tap opened Settings, and drag scrolled it.
    - Typing worked, including Shift. ⌘A arrived as Command (select-all), and the Home button worked.
    - Screenshot and recording were both saved to ~/Downloads.
    - Tooltips, the device menu and the "this window or a new one" question all appeared.
    - Live video decoded in about 1.4 ms per frame.
    - Single instance works: a second launch forwards its request and exits.
    - `devbridge view` opens the window and forwards on a re-run.
  - Tests:
    - `cargo test -p devbridge-view`: 24 passed.
    - CLI unit tests: 44 passed.
    - `cargo check` (including `--tests`) for x86_64-pc-windows-msvc and x86_64-unknown-linux-gnu is clean.
- Not verified, needs a person:
  - **macOS:**
    - A real click and keypress through the OS (winit's part).
    - Two windows with two booted simulators.
  - **Linux** (only built, never run):
    - The window itself on X11 and Wayland.
    - libavcodec decode: `ffmpeg_decodes_sample` skips when libavcodec is missing.
    - openh264 download and decode: run `cargo test -p devbridge-view -- --ignored`.
    - The JPEG fallback mode on a real Linux desktop.
    - Clipboard via wl-copy, xclip or xsel.
    - Detaching with `setsid`.
  - **Windows:**
    - Unchanged, so nothing new to verify. The Windows build still passes `cargo check`.
- Pre-existing e2e failures, unrelated to this work (they fail the same way with `crates/cli/src` reverted):
  - `node_and_rust_syncs_share_the_cache_and_the_mirror`
  - `transcript_run_ios_and_logs`
  - `transcript_run_ios_failing_build`
- Final review (Opus subagent) fixes:
  - A failed decoder pick is remembered for the process, and picking holds a lock. A stalled openh264 download (60 s timeout) is no longer retried per keyframe or per window, and windows no longer race on one temp file.
  - The `DEVBRIDGE_VIEW_SNAPSHOT` frame dump is debug-only (release neither reads it nor asks for a copyable surface).
  - Off Windows, `devbridge view` watches the window for 1.5 s. If it exits with an error (no display, no GPU, bad config), the CLI prints its last stderr line and points to `view.log` in the config folder, instead of saying "Opened".
  - Deferred minors: the fallback reason drops out of the status line after the first frame; the ffmpeg load error is hidden; no size cap on the openh264 download; the Linux socket is in a shared /tmp (should be `$XDG_RUNTIME_DIR`); the socket accept has no read timeout; full-range YUV is drawn as video range.
- zune-jpeg 0.4 added to desktop/ (macOS and Linux) for fallback JPEGs. The orchestrating session asked for it and the user approved it. It replaces ImageIO on macOS and the libturbojpeg loader on Linux, so Review Focus item 5 works with no system library.
- Rulings (full list in the Stream C report):
  - No sha2, no bzip2 and no bytemuck. SHA-256 is hand-written and the system's bunzip2 unpacks the download.
  - The menu and the question are drawn inside the window.
  - ⌘W closes a window on macOS.
  - There is no live aspect lock while resizing.
- Handoffs:
  - **Windows:** move Windows onto `gpu/`: Media Foundation behind `Decoder`, the Windows clipboard and single instance. Then delete `win/` and D2D once the screenshots match. This needs a person on Windows.
  - **Node:** `src/cli.js` `view` still refuses to run off Windows. `crates/cli/tests/e2e.rs` `transcript_basics` skips the unpaired `view` line off Windows until Node catches up; remove that gate after.
  - **CI and packaging:**
    - CI should build devbridge-view and run `cargo test -p devbridge-view` on macOS and Linux. The Linux job should install libavcodec and run the `--ignored` test.
    - Package devbridge-view next to the CLI in the macOS and Linux installs (brew, install.sh).
  - **Shared files:**
    - Cargo.lock: this branch adds libloading for devbridge-view. Stream B adds crossterm and libc, so expect a lock-file merge.
    - `crates/cli/tests/e2e.rs`: this branch adds `view_starts_the_window_off_windows` and the `transcript_basics` gate. Stream B's `stream-b-e2e.patch` also edits `transcript_basics`.

### 2026-11-27: 0.8 Stream D — pairing trail, self-explaining errors, docs (branch `claude/hopeful-mayer-c06fe1`)
- D1 (3f634a6): `devbridge pair` with no Mac found prints the one-line host install (`install-host.sh`) and the `devbridge pair <mac-ip>` fallback (`pair::no_host_found_lines`, unit test). `e2e.rs:2564` still matches the first line.
- D2 (480002a): `Error::tail()` now returns `Vec<String>` and carries a fix line for the errors raised in `error.rs`: `Unreachable`, `Timeout`, `NoProject`, `RunLost` (constants `*_FIX`, test `errors_print_their_fix`). Agent errors keep the agent's tail unchanged. `discovery.rs` has no user-facing messages, so it isn't touched.
- D3 (ac012d9): `docs/guide/` (install-host, install-client, pairing, daily-use, simulator-window, backend-ports, sync, troubleshooting, security, architecture) and a short README: what it is, the diagram, a 4-step quick start, links, credits, license. 31 relative links and anchors resolve (checked with a local script; `npx markdown-link-check` wasn't run because downloading it was blocked here). `devbridge-agent`/`brew services` appear only in install-host.md's "Upgrading from 0.7" section.
- Tests: `npm test` 243 pass, 1 skipped. `cargo test --workspace --exclude devbridge-view`: all pass except
  - the three known e2e failures (`node_and_rust_syncs_share_the_cache_and_the_mirror`, `transcript_run_ios_failing_build`, `transcript_run_ios_and_logs`);
  - three more e2e transcript tests that compare Node and Rust output line by line (`transcript_basics`, `transcript_lost_connection`, `transcript_pair`): the Rust side now prints D2's fix line under `Can't reach the Mac agent…` and `No package.json found…`, and the Node client doesn't. See Handoffs;
  - `protocol.rs::ensure_ready_swaps_a_shared_token_once`, which fails the same way on `main` (7fae1a0), so not from this stream. It's the 0.6 shared-token path that Task 2.0 removes.

TROUBLESHOOTING TABLE (README lines 344–395 on `main` → where raised → what happens now)

| Entry | Raised in | Now |
|---|---|---|
| "No Mac found on this network." | `crates/cli/src/cmd/pair.rs` | D1: prints install line and `pair <mac-ip>` |
| "Can't reach the Mac agent … Is it running?" (window stays on Connecting) | `crates/core/src/error.rs` | D2: `UNREACHABLE_FIX` |
| Timed out talking to the Mac | `error.rs` | D2: `TIMEOUT_FIX` |
| No package.json found | `error.rs` | D2: `NO_PROJECT_FIX` |
| Connection closed before the run finished | `error.rs` | D2: `RUN_LOST_FIX` |
| "Pairing isn't open on the Mac…" | `pair.rs` (`CLOSED`) | already says the fix |
| "Metro on the PC didn't answer through the tunnel…" / "No tunnel from the PC…" | `src/agent/recipes/expo.js` | already say the fix (wording: Handoff 4) |
| "Port 8081 is in use on the Mac…" | `src/agent/tunnel.js` | Handoff 3 |
| "Another devbridge agent is already running." | `src/agent/cli.js`, `server.js` | Handoff 2 |
| "The Mac can't reach Metro" / EHOSTUNREACH (direct mode) | `crates/core/src/metro.rs` | prints the Local Network fix already (wording: Handoff 1) |
| Waiting for the screen, touches, no picture, launcher, assets, CocoaPods, disk, service in the wrong session | not errors | kept in `docs/guide/troubleshooting.md` |

Handoffs (files Stream D doesn't own)
1. **Homebrew update hints → npm.** These still say `brew upgrade devbridge-host && brew services restart devbridge-host`; in 0.8 they should say `npm i -g devbridge-host@latest` (the host restarts itself, Task A3): `crates/core/src/version.rs:61-64,150,159` (B), `crates/core/src/client.rs:43` `OLD_AGENT`, `crates/core/src/ws.rs:28-30` `OLDER_AGENT`, `crates/core/src/pairing.rs:171` (and drop its 0.6 token half with Task 2.0), `crates/core/src/metro.rs:99,108` (B: `then run: devbridge-host install` restarts the host). Tests asserting those strings change with them.
2. **`src/agent/cli.js:165` / `server.js:559` (A/B):** "Another devbridge agent is already running…" should print its fix on the next line, e.g. `  Use the running one, or stop it first: devbridge-host uninstall. If another program uses the port, give the host another with --port.` and say "devbridge-host" instead of "devbridge agent".
3. **`src/agent/tunnel.js:251,261` (Phase 2):** "Port {p} is in use on the Mac." → add `Stop what listens on it there (often a Metro started on the Mac), or run with --direct.`
4. **`src/agent/recipes/expo.js:85,88`:** fine as is; optionally "the PC" → "your computer" since clients can be Macs or Linux now.
5. **`crates/cli/tests/e2e.rs` (Phase 2):** the Node/Rust transcripts (`transcript_basics`, `transcript_lost_connection`, `transcript_pair`) now differ by D2's fix lines. Task 2.0 drops the Node half; the Rust transcripts then expect the extra `err|   …` line under `Can't reach the Mac agent…` and `No package.json found…`.
6. **`crates/cli/src/out.rs` (unowned):** `print_error` prints `tail()` plain. The Global Constraints want the fix line dim. Suggest dimming tail lines that come from the core fixes (e.g. `Error::fix()` split from the agent tail), or all tail lines.
7. **`crates/cli/src/help.rs:13` (B):** first lines still say "from Windows", "install the agent with: brew install …" and "On Windows (inside your Expo project)". Suggest: `On the Mac, install the host with: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash` and "On this computer (inside your project)".
8. **`src/agent/service.js:17` (A):** add `DEVBRIDGE_TUNNEL_PORT_OFFSET` to `CARRIED_ENV`, so `DEVBRIDGE_TUNNEL_PORT_OFFSET=10000 devbridge-host install` puts it in the LaunchAgent (docs/guide/backend-ports.md "One Mac as host and client" says it does; Task 2.3 needs the same).
9. **`SECURITY.md`, `CONTRIBUTING.md`, `docs/protocol.md` (Phase 2):** still mention the 0.6 shared token, `devbridge-host token`, `%APPDATA%` only, "PC", the Node client and "native Windows window". `docs/guide/security.md` links to SECURITY.md.
10. **`packaging/windows/README.txt`, `install.ps1` (Phase 2):** `docs/guide/install-client.md` says the zip has `db.exe`; `README.txt:6` still says `brew install`.
11. **More brew / "Windows PC" strings (from the final review):** `crates/cli/src/cmd/reverse.rs:21` `OLD_AGENT` (brew upgrade); `crates/core/src/doctor.rs:62,159` "brew install cocoapods" (B; setup installs CocoaPods now); `src/agent/recipes/expo.js:93` (`brew services restart`); `src/agent/cli.js:17,24,29,47,69,353,359,386,565,623` (A: brew services, "Windows PC"); `src/agent/checks.js:162,394,409,429` (A); `src/agent/service.js:105,145` (A).
12. **`src/agent/service.js:110` (A):** `install`/`setup` rewrite the plist with only the `CARRIED_ENV` vars set in the current shell, so re-running `setup` after an upgrade drops an earlier `DEVBRIDGE_EXTRA_PATH`/`DEVBRIDGE_TUNNEL_PORT_OFFSET`. Keep the existing plist's env unless overridden (troubleshooting.md and backend-ports.md rely on it sticking).
13. When Handoffs 2 and 3 land, the "Another devbridge agent…" and "Port 8081 is in use…" entries can leave `docs/guide/troubleshooting.md`.

Final review (fresh reviewer): deferred minors — `TIMEOUT_FIX` wording also fires on slow live requests (suggest "If the Mac is asleep, devbridge wake wakes it (Ethernet only)…"); `NoProject` Display still says "Expo project" (changing it changes e2e transcripts); sync.md says 3 builds kept while `clean` trims to 1 (both true); old README "What's next" dropped (pinch is in simulator-window.md).

Doc statements that depend on other streams (check at merge)
- A: `install-host.sh` URL and steps (Node via Homebrew or the nodejs.org pkg with one admin prompt, then `npm i -g`, setup, pair); setup installs idb_companion into `~/.devbridge/bin` with checksum, arm64 only, Intel asks for Homebrew; CocoaPods via `gem --user-install`; setup installs the LaunchAgent; `install` still exists and restarts the host; setup moves a `brew services` agent; self-restart when idle after `npm i -g devbridge-host@latest` and after `brew upgrade`; `dbh setup`; `devbridge-agent` shim (already true on main); `devbridge-host token` removed and `pcs` no longer shows shared tokens (Task 2.0); the `--json` list without `token`.
- B: keys `i a r v d l c ? q` and the hint line (the plan's B2 hint line has no `c`; daily-use.md lists `c` from the spec), `Busy: iOS run in progress`, `q` during a run stops waiting, the session reconnects; `devbridge` with no args outside a project/TTY prints help; `devbridge doctor` shows this computer then the Mac, and the one-line note for older hosts; `r` uses Metro's `/message` reload.
- C: the window on all three OSes; ⌘ as the modifier on macOS for every shortcut in the table (including ⌘⇧H, ⌘S); Linux decode order libavcodec → openh264 download into `~/.local/share/devbridge/` with checksum → fallback with reason; `devbridge view` launching on macOS/Linux; `DEVBRIDGE_VIEW_EXE`; building with `cargo build --release -p devbridge-view` (Linux may need system dev packages — add them to simulator-window.md if so).
- Phase 2: `install-client.sh` to `~/.local/bin` with sha256 and PATH warning; tarball names `devbridge-{macos-arm64,macos-x64,linux-x64}.tar.gz`; `db` / `db.exe` in every client package; the Node client gone (install-client.md "Coming from the Node CLI").


### 2026-10-22: main CI after the M3 merge; setup trusts the idb-companion formula
- **macos-simulator failed on main** (it runs only on main or by dispatch, so M3 never ran it): its Pair step pairs the Node CLI with the shared token from `agent.json`, and since 0.7 a fresh agent has none. The job now writes a token into `agent.json` before starting the agent, as an upgraded Mac has.
- **Found in the same log:** current Homebrew (`brew trust`, added 2026-05-30) refuses formulae from an untrusted tap, so `brew install facebook/fb/idb-companion` fails, and so would setup's idb_companion fix on a new Mac. Setup now runs `brew tap facebook/fb`, `brew trust --formula facebook/fb/idb-companion` (when `brew trust --help` works; only that formula), then the install. The fake brew refuses untrusted tap formulae (state `brewTrust: false` is an older Homebrew); a setup test covers both. The install hints in doctor (Node and Rust, identical) and the agent's live-view error now say `devbridge-agent setup --only idb-companion`. CI's simulator job installs idb_companion through setup.
- **Checked:** branch `ci-simulator-pairing`, CI dispatched twice: all jobs green; macos-simulator paired, built, launched and reused the build; setup's log on the runner shows tap, "Trusted formula: facebook/fb/idb-companion", idb-companion 1.7.6 installed, "All set". npm 242 (241 pass, 1 skipped).

### 2026-10-22: M3 checklist on the real Mac (most steps); the ECONNREFUSED fix
- **How the work ran:** Claude orchestrated `agy` (Antigravity CLI) agents in a worktree and reviewed their diffs. Opus 4.6 and Sonnet 4.6 share one agy quota (it ran out mid-task); Gemini 3.8 Flash High finished it. `agy` needs the allow rule in `.claude/settings.local.json`, and `--mode auto` isn't available on this account.
- **Smart App Control is On (enforcing) on this PC:** it blocks every freshly built Rust exe and proc-macro DLL (Code Integrity event 3077), so `cargo test` and even `cargo check` after a dependency rebuild fail here. The Rust tests now run in Docker: `docker run --rm -v <checkout>:/src -v devbridge-target:/target -e CARGO_TARGET_DIR=/target -w /src rust:1-bookworm cargo test -p devbridge-core --tests --locked`. Windows-only code is checked by CI's `rust-windows`. Turning SAC off can't be undone without reinstalling Windows: the maintainer's call. The released devbridge.exe runs (signing stays an M4 item).
- **Fixed (c52e34b):** a Mac whose old address now refuses (the open question below) is found again: `ensure_ready` runs discovery on ECONNREFUSED too; no Wake-on-LAN for it. Two tests; the discovery tests in `protocol.rs` share a lock (`DEVBRIDGE_MDNS_TARGET` is process-wide). Linux: core protocol 40 (3 runs in a row), lib 98, discovery 9 (1 ignored), golden 3, session 11, tunnel 11; clippy clean. `cargo fmt --check` with rustfmt 1.99 flags committed `desktop/src/app.rs` (not touched; check CI's rustfmt).
- **Checklist (plan section 10), passed:**
  - 1: 0.6.2 `run ios` (bundle served) and the window against the 0.7.0 agent
  - 2: v0.7.0 on the PC (zip sha256 checked; install.ps1 closed the window itself); "This PC now has its own token" once, then `pcs` shows "own token"; the Node CLI, devbridge.exe and the window work
  - 3 (Private): `devbridge pair` found the Mac and paired with the code; no firewall prompt (the popup seen was Smart App Control blocking agy's test exes)
  - 5/6 in part: `run ios` opens `localhost:8081`, the bundle comes through the tunnel, the manifest's `launchAsset` is `127.0.0.1:8081`
  - 7 at the network level: `reverse 3000`, then `localhost:3000` on the Mac reaches the PC
  - 8 in part: the helper outlives its terminal, `tunnel` lists it, `tunnel stop` ends it (the Mac's 8081 then times out: the listener grace)
  - 10: three wrong codes close pairing on both sides; SIGINT on `devbridge-agent pair` gives "Pairing cancelled." and the code stops working
  - 11: `logs` ends with "This PC was unpaired on the Mac"
  - 14: after `token --revoke`, the Node `pair <ip> <token>` gets the code-pairing message
- **Later the same day, also passed** (driven from this PC and over SSH; the simulator and the window checked with screenshots):
  - 3 on Public: discovery and the code; no firewall dialog, no rule created
  - 6 on Public with node.exe's allow rules off (the only rules that let Metro in; there's no 8081 port rule): the app loads; Fast Refresh (a text edit showed up); from the Mac, Metro answers through the tunnel and times out on the LAN address
  - 7: `reverse 3000`, then `localhost:3000` on the Mac reaches the PC (a test server; the app's own fetch wasn't tried)
  - 8: a 5 s Ethernet cut (adapter disabled), and the same helper recovered by itself; after `tunnel stop` the app shows "Failed to load app from http://localhost:8081"
  - 9: `--direct` (Private, rules back) uses `192.168.29.100`, not the WSL adapter; the app loads
  - 11: the window shows "This PC was unpaired on the Mac"
  - 12, approximated with a second `DEVBRIDGE_CLIENT_HOME` on this PC: the Mac switches to PC2 while PC1 is idle; "in use" while PC1 has the window open; `pair --force` takes over and PC1's window shows "This Mac was paired with …" and "Not allowed by the Mac". Both PCs had the same name.
  - 13: `pmset sleepnow`, then `devbridge wake`: awake in 7.7 s; the Mac's log says `DarkWake … Enet.MagicPacket`. Any other traffic to the Mac also wakes it ("Wake for network access"), so `ensure_ready`'s automatic WoL is hard to observe.
  - 4–5: with node's Local Network access off and the Mac rebooted (by the maintainer), Bonjour still registers (`dns-sd -B` sees it), `devbridge pair` finds the Mac and pairs, and `run ios` in tunnel mode loads the app
- **Open finding (step 5, first try):** the first `run ios` about 4 minutes after the reboot (load average 10, Spotlight indexing) failed with "Lost the connection to the Mac". The agent log has nothing between 07:11:47 and 07:12:40, then "stopped answering" and the tunnel drop in the same millisecond: the agent's event loop was blocked for about 50 s, or the whole Mac stalled. The build went on ("The Mac is busy (build)"), and a retry worked. 
  - Follow-up the same day: the run log shows that run went through every step and ended at 07:13:47 (2 minutes, most likely the first simulator boot after the reboot). The sync took 0.2 s, and every tool is spawned async. `@expo/fingerprint` runs in-process but blocks the loop for at most 43 ms (2.3 s warm, measured on the Mac). So the cause is still open: a Mac-wide stall right after boot is as likely as a blocked agent.
  - So the next one explains itself: run-log step lines now carry a timestamp, and the agent logs `stall: the agent was blocked for N s (run step "…")` when its event loop is late by 2 s or more (`src/agent/stalls.js`, `test/stalls.test.js`). Not deployed to the Mac yet (needs a release).
  - CI after that: two macos-agent runs failed in timing tests (tunnel.test.js bad ports, a real race, now fixed; then agent-cli `pair` "The agent stopped answering" and awake.test.js ECONNRESET), and the watchdog logged `blocked for 13.0 s (run step "Launching")` in the test agent, which runs inside the test process. GitHub warned of macOS runner capacity limits. The next run (a39357a) was green with no stall. The stall line now also says how much CPU the agent used during the gap (near the gap: our code blocked the loop; near zero: the Mac or runner stalled), so the next occurrence, on CI or the real Mac, says which.
- **Formula:** `brew audit --strict` was clean except 3 style findings (dependency order, `Formula["node"].opt_bin`); fixed in the template, audited clean on the Mac with Homebrew 7.0.10 in a throwaway tap (removed after), and the service command still resolves to brew's node.
- **Checklist status:** every step passed (12 only with a stand-in second PC).
- **CI:** c52e34b failed rust-windows: `ensure_ready_sends_no_wake_when_refused` got `[Waking]`, because a refused loopback connect takes about 2 s on Windows, past the 1.5 s `/health` timeout. 20b3acc skips that test on Windows (`is_asleep_error`'s unit test covers refusals); CI then green. `macos-agent` passes but brew reports "3 problems in 1 formula" (an audit warning; not looked at yet).
- **Small finding:** `devbridge logs` prints a stray `getpwuid_r did not find a match for uid 501` line from the Mac's log tool.
- **State left:** the shared token is revoked (step 14); this PC is paired with its own token; the test Expo app is `C:\Users\adi\skillrev\ezer-mobile`.

### 2026-10-21: v0.7.0 released; the Mac upgraded to 0.7.0
- **Release:** v0.7.0 published from 3049cbc (CI green). The tap repo still has 0.6.2: push the release run's `devbridge-agent-formula` artifact (sha256 `a61810ef…1dba`, checked against the tgz) when the maintainer says so.
- **The Mac:** upgraded with brew, using the 0.7.0 formula copied into the local tap checkout and then reverted (`git checkout`), and the tgz placed in brew's cache. Don't set `HOMEBREW_NO_INSTALL_FROM_API`: it taps homebrew/core and then fails on `pkgconf`.
- **Checklist step 1, partly done:** the agent is 0.7.0, Bonjour is registered, and `pcs` shows the PC as "shared token". The PC is still on 0.6.2: `doctor` (protocol 1 negotiated) and `devices` work. Still to check: 0.6.2 `run ios` and the window.

### 2026-10-21: 0.7.0 release: CI fixes (install.sh hang, rust-linux)
- **CI on f673fcf:** cancelled. `macos-agent` hung in "install.sh against the local tap", and `rust-linux` failed `ensure_ready_finds_a_mac_that_moved`.
- **The hang:** install.sh probed the agent with `devbridge-agent pair >/dev/null`. In 0.7 that opens a 2-minute pairing window and waits for it, so it took 20 tries × 2 min. Now it probes with `status --json`. It runs `pair </dev/tty` only when a terminal is there, with a "Ctrl+C stops waiting" line. Without a terminal it skips pairing and prints a hint. `pair` already exited at expiry without a TTY; it now says so ("Waiting for the PC until the code expires.") and on a TTY says Ctrl+C stops it. The test now uses an open stdin pipe that never ends (the `curl | bash` case), replacing the old stdin-ignored test.
- **rust-linux:** the review fix (no discovery on ECONNREFUSED) broke the test's "Mac moved" setup: on Linux a closed localhost port refuses at once. On Windows it passed only because a refused localhost connect takes about 2 s, longer than the 1.5 s `/health` timeout. The test now uses `support::silent_port()`, a port that accepts and never answers, like a vanished Mac.
- **CI on 7293cce:** macos-agent, rust-linux and rust-windows green; two flaky npm tests in `auth.test.js`, both test races (most likely the "unidentified npm failure" noted in the review entry):
  - ECONNRESET (Windows; 7 in 40 local runs of `auth.test.js`): the agent destroys a replaced or unpaired PC's sockets 300 ms later, and Node's keep-alive pool reused one for a later request. `test/helpers/agent.js` turns keep-alive off for the test process; 0 in 40 after.
  - A stray `scutil --get ComputerName` in "POST /run with the wrong token" (Linux): the agent's start-up name lookup, and then dns-sd, ran after the test reset the fake-call log. `startTestAgent` now waits for `macName()` and for Bonjour to leave "starting", then clears the log.
- **Open question for the maintainer:** a Mac whose old DHCP address now belongs to another device that refuses connections won't be rediscovered: the error says "Is it running?" and nothing runs discovery. Run `devbridge pair` again, or revisit the ECONNREFUSED rule.

### 2026-10-21: M3 code review (6c7506d..f095801), fixes merged
- **Fixed:**
  1. **Shared-token rotation:** `POST /token/rotate` through the shared token could replace any PC's own token (the shared token doesn't say which PC is calling), locking that PC out and taking its identity. It's now **409 `has-own-token`** for a PC that already has one. A PC re-paired by the Node CLI keeps working on the shared token; a code gives it a new own token. Test in `auth.test.js`; the e2e migration test is updated to match.
  2. **Rotation race:** two devbridge commands at once (a second terminal, the tunnel helper) could both rotate, and the one that saved last could keep a token the Mac only accepted for the grace period, or not at all. `ensure_ready` now rotates under `<config dir>/rotate.lock`, reloads inside it, and uses another process's fresh token instead of rotating again. Test `two_commands_at_once_rotate_only_once`.
  3. **ECONNREFUSED:** `ensure_ready` no longer runs discovery (2 s) when the saved address refuses (the agent is stopped, the Mac is there).
  4. **`clients.js` `save()`:** retries a failed write, as `runtime.flushStatus` does.
- **Not fixed, documented in SECURITY.md:** discovery follows any answer that carries the Mac's (public) id, so a device on the LAN could pose as a moved Mac and receive the PC's token. This needs the Mac to prove its identity (M9: TLS or PAKE).
- **Open:** one unidentified npm test failure in about 12 full runs during this work; couldn't reproduce it in 10 more runs. Watch CI.
- **Results:** npm 239 (238 pass, 1 skipped); cargo cli 43, e2e 22 (3 runs in a row), core 99, protocol 38, and the rest as before; clippy (Windows and Linux) and fmt clean.
- **Next:** release 0.7.0 by hand, then the checklist in plan section 10 on the real Mac (over SSH where possible) and this PC.

### 2026-10-21: M3 wave 3 merged (W7 e2e, W8 docs)
- **W8 (docs):**
  - `docs/protocol.md` is final for 0.7, checked against the code; README covers pairing by code, the tunnel, `reverse`, `tunnel`, `wake`, Direct mode and the new troubleshooting entries; CONTRIBUTING has the test seams; SECURITY and the Windows README are updated
  - it documented 17 places where the code differs from the plan; they're in its report, for the review
- **W7 (e2e):**
  - 22 e2e tests, none ignored: the 3 old ones rewritten for M3, plus the 8 new ones (code pairing through discovery, three wrong codes, migration, a run through the tunnel, `reverse`, unpair on the Mac, two PCs, a protocol-1 agent)
  - intended Node/Rust differences are named (`M3_HELP`, `node_as_m3`, `M3_DOCTOR`), and teardown stops the tunnel helpers
  - core fixes: `unpair` after the Mac already forgot this PC; "Not paired with a Mac yet. Run: devbridge pair"; `Note::Moved` shows host:port
- **`admit()` decision (W7):** shared-token PCs switch like any paired PC (the plan's rule); `other-client` 403 now only means a missing or bad client id. Docs updated to match.
- **Fixed here:** a client id could start with "-" (1 in 64), which `devbridge-agent unpair <id>` read as an option; this was flaky in e2e. New ids never start with "-" (Node `newClientId`, Rust `new_client_id`), with tests, and the e2e passes the id after `--`.
- **Results:** npm 237 (236 pass, 1 skipped); cargo cli 43, e2e 22 (3 runs in a row), core 99, discovery 9 (1 ignored), golden 3, protocol 37, session 11, tunnel 11; clippy (Windows and Linux) and fmt clean; the window builds.
- **Next:** the M3 code review, then release 0.7.0 and the checklist (plan section 10), over SSH where possible.

### 2026-10-21: M3 W5 merged (the CLI and core doctor)
- **What landed:** every command in plan section 5:
  - `pair` (discovery, code, `--code`, `--force`), `unpair`
  - `run ios` in tunnel mode by default (`--direct`, `DEVBRIDGE_NETWORK`), `reverse`, `tunnel` (status, `stop`, the hidden `serve` helper), `wake`
  - `ensure_ready` notes, new help, Unix `spawn_detached`/`pid_alive`/`kill`
  - `doctor` compares the protocol with the supported range
- **Smoke-tested** against the real agent with fakes, every command (log in the scratchpad `w5smoke/run3.log`). The interactive prompts weren't exercised (no terminal).
- **Fixed while finishing:**
  - the detached tunnel helper inherited the caller's stdout pipe (`devbridge run ios | …` hung); handle inheritance is now cleared
  - `run ios` checks `/health` early (fixed `transcript_lost_connection`)
  - the port-busy message names the Mac port; several Macs found without a terminal gives a clear error
- **Flaky npm tests fixed (this session):**
  - `runtime.flushStatus` gave up when Windows refused the rename (another process reading the status file), so a Bonjour status update could be lost and `serving()` timed out. It now retries every 50 ms.
  - `agent-cli.test.js` waited for the code line but not the instruction line after it.
  - `npm test` passed 3 runs in a row; `agent-cli.test.js` 10 in a row.
- **Results:** npm 237 (236 pass, 1 skipped); cargo cli 43, core 99, discovery 9 (1 ignored), golden 3, protocol 37, session 11, tunnel 11; clippy (Windows and Linux) and fmt clean; the window builds.
- **e2e:** 7 pass, 5 fail, 3 ignored. The 5 failures are intended changes in what the Rust CLI prints or need harness changes; all of them are W7's:
  - `basics`: new help lines and the `pair` wording without a terminal
  - `doctor`: new lines; the harness needs `DEVBRIDGE_MDNS_TARGET`
  - `run_ios_and_logs`, `run_ios_failing_build` and `lost_during_a_build`: tunnel mode collides with the harness's port on the same machine; set `DEVBRIDGE_TUNNEL_PORT_OFFSET` (or `DEVBRIDGE_NETWORK=direct` for the twins)
- **For W7:**
  - teardown must stop the detached tunnel helpers (`tunnel stop`, or kill the pid in `tunnel-state.json`)
  - core changes: `pairing::unpair` should treat a 401 from `DELETE /pair` as "the Mac already forgot this PC"; the `NotPaired` text and `doctor`'s not-paired line should become "Run: devbridge pair"; `Note::Moved` should say host:port
- **For the review:** `clients.js` `save()` has the same give-up-on-failed-rename pattern (only a risk on Windows, and the in-memory db is rewritten in full on the next save).

### 2026-10-21: M3 wave 2 running (base 3247b8e)
- W6 merged: the window sends one Wake-on-LAN packet when the Mac becomes unreachable (`desktop/src/net.rs`); Node client fixes for 0.7 agents (`src/cli.js`, `src/client/http.js` and `session.js`); `test/node-client-m3.test.js`.
- W5 (the CLI and core `doctor.rs`) was cut off by a quota limit after writing all 18 files. Its build, CLI unit tests (40), clippy (Windows and Linux) and fmt pass. A new agent is finishing it in the same worktree, `.claude/worktrees/agent-a55977851ce0f9270`: review against plan section 5, a smoke test against the real agent with fakes, the report.
- 6 e2e twins fail with W5 (basics, doctor, run_ios_and_logs, run_ios_failing_build, lost_connection, lost_during_a_build) because the Rust output changes on purpose (new help and doctor lines, tunnel mode). Updating those comparisons is W7's job; W5's report says which, if any, are real bugs.

### 2026-10-21: M3 wave 1 merged (W1–W4)
- The first wave 1 agents stopped partway (session cut-off); new agents finished each in the same worktree.
- **W1, agent pairing and clients:**
  - `clients.json` with a token per PC, stored as a hash. `client.json` is still written as a copy, so a downgrade to 0.6 works.
  - code pairing in `pairing.js`; `/admin/*` (loopback only)
  - the new auth order in `server.js`
  - agent CLI `pair` (`--json` for e2e), `pcs`, `unpair`, `token --revoke`, `status`
  - `HttpError` in `clients.js`
  - `clients.isConnected` asks `tunnel.portsFor(id).connected`
- **W2, agent tunnel and Bonjour:**
  - `tunnel.js`; `bonjour.js` (`dns-sd -R`, backoff, off with `DEVBRIDGE_BONJOUR=0`)
  - `macinfo.computerName`/`wakeInfo`; the doctor `bonjour` check; Expo `metroWarning()`
  - fakes `dns-sd` (with a UDP responder on `DEVBRIDGE_FAKE_MDNS_PORT`) and `scutil`
  - test seams `DEVBRIDGE_TUNNEL_PENDING_MS` and `DEVBRIDGE_TUNNEL_GRACE_MS`
- **W3, core discovery, netif, wake:** discovery without binding UDP 5353 (it worked on this PC's network, set to Private; not tried on Public); `netif` ranks addresses and puts Hyper-V/WSL/VPN adapters last; new seam `DEVBRIDGE_WAKE_TARGET` (`ip:port` or `off`), not in the plan, for W8 to document.
- **W4, core pairing, tunnel client, session:** `pair` swaps to an own token on protocol-2 agents; `pair_with_code`, `unpair`, `ensure_ready`; `tunnel_files`, `tunnel`; `metro::direct_host` probes all addresses at once; 4001 → `SessionState::Refused`.
- **Integration fixes (this session):**
  - The two `ensure_ready` tests that waited for W3 now run; the wake test sends its packet to a local socket through `DEVBRIDGE_WAKE_TARGET`.
  - `runIos` passes `ctx.tunnel`, documented in `recipes/index.js`.
  - `agent-cli.test.js` `serving()` waits for the Bonjour status, so it no longer races the status-file snapshot.
  - The workspace asks for tokio 1.48 (`set_zero_linger`).
- **Results:**
  - npm 229 (228 pass, 1 skipped)
  - cargo: cli 31; e2e 12 pass and 3 ignored; core 99; discovery 9 (1 ignored, a manual test of the real network); golden 3; protocol 37; session 11; tunnel 11
  - clippy and fmt are clean; `cargo check -p devbridge-view` passes
- **Left for W7 (wave 3):**
  - 3 e2e twins are `#[ignore]`d because Rust `pair` now swaps to an own token, as plan section 5 says: `transcript_pair`, `config_pairs_with_either_cli_and_works_with_the_other` (becomes test 3, migration) and `transcript_paired_elsewhere`. In that last one, the first PC's Rust `logs` kept streaming after the takeover until the 90 s timeout. Check that a takeover (4003) really ends an own-token PC's `logs`.
  - The "Not paired" wording: W4 picked "Not paired with a Mac yet. Run: devbridge pair"; change `error.rs` together with the e2e masks.
  - `admit()` doesn't auto-switch PCs on the shared token (`client.via === 'shared'`); this keeps 0.6 behaviour so e2e passes. Drop it once the twins are rewritten. `docs/protocol.md` still describes the plan's rule (W8).
- **Other notes:**
  - The 401 text is now "This PC isn't paired with this Mac. Pair again: devbridge pair".
  - Unpairing a PC on the shared token doesn't lock it out (it pairs again automatically if no other PC is active); `token --revoke` is the real lock-out.
  - On Windows a refused loopback connect takes about 2 s, so the PC's `refused` can take about 4 s (still under the agent's 5 s wait).
- **For W5 (CLI):** new core API: `TunnelState::name()`/`detail()`, `PcMessage::to_text()`, `tunnel_files::too_many_ports()`, `metro::unreachable_metro(url, why, port)` for `doctor`, `netif::candidates_for`. `Tunnel::start` needs a tokio runtime. `ensure_ready` isn't called by the CLI or the window yet.

### 2026-10-21: M3 W0 merged (contracts and skeleton)
- **What landed:**
  - version 0.7.0; PROTOCOL 2 with negotiation (`negotiateProtocol` in `src/common.js`); `/health` and the session hello report `p`, `protocolMin` and `protocolMax`; `DEVBRIDGE_FAKE_PROTOCOL=1` test seam
  - `Config` gains `agentId`, `macName`, `tokenKind`, `tokenIssuedAt` and `wake`, plus a 4th header `x-devbridge-protocol`
  - new types, `Error::Agent.details`, close-code constants
  - skeletons: core `discovery`, `netif`, `wake`, `tunnel` and `tunnel_files`; agent `tunnel.js`, `bonjour.js`, `pairing.js` and `admin.js` (safe no-ops); CLI `unpair`, `reverse`, `tunnel` and `wake` stubs
  - `server.js` hooks
  - the protocol.md draft contract
- **Results:** npm 166 (165 pass, 1 skipped); cargo cli 31, e2e 15, core 68, golden 3, protocol 23, session 11; clippy (Windows and Linux) and fmt clean; the window builds.
- **Deviations from the plan:**
  - `unpair` returns `Unpaired{mac_name, mac_forgot}`
  - `serve_one(&Config, …)` returns `Err(msg)`
  - small additions to `clients.js`: `addSession` takes a `protocol` option; `admit`, `isConnected(id)` and `track(socket, id)` stubs
- **Open points for wave 1:**
  - `NotPaired` wording: W4 and W7 change it together
  - 4001 in `session.rs` (W4); `check_hello`: a non-hello first message vs a hello with no protocol (W4)
  - `doctor` compares the protocol with `PROTOCOL`, not the range (W5)
  - how `clients.isConnected` learns about `/tunnel` (W1 decides, e.g. `tunnel.portsFor(id).connected`)
  - the error shape of `admit()` (W1 may export a shared `HttpError`)
  - `/info.tunnel` is the calling PC's `{connected, ports}`

### 2026-10-21: M1 and M2 checklists passed on a real Mac (0.6.1)
- **Setup:** Mac mini, macOS 26.6.2, Xcode 27, iOS 27 simulators. PC on Windows 11. Test app: a fresh Expo 58 app with `expo-dev-client`.
- **How:**
  - The Mac steps ran over SSH (a temporary key, `~/.ssh/devbridge_mac_test`, limited to this PC; remove it from the Mac's `authorized_keys` and turn off Remote Login when done).
  - The repo is private, so `install.ps1` ran from the downloaded zip (`DEVBRIDGE_ZIP_URL=file://`), and brew installed from its cache (the tgz placed at `brew --cache`).
- **M1:** all items passed. Item 9 (old `devbridge agent` forwarding) no longer applies since 0.6.
  - The second `setup` run is clean, and only `sh.brew.devbridge-agent` is loaded.
  - `status` and `doctor` look right.
  - keep-awake: the pc and build holds are taken, and caffeinate is released 2 min after the windows close.
  - The agent is back after a reboot and login.
  - `clean` freed 102.5 MB of old builds.
  - A second `serve` steps aside, and `install` refuses.
- **M2:** all items passed except `run android` (no Android SDK).
  - Install via the zip; `doctor` is the same in both CLIs.
  - Node→Rust sync uploads 0.
  - `run ios`: 161 s the first time, 1 s cached, and Fast Refresh works.
  - Broken build: tail, "Full log", exit 1.
  - Window: video, tap, swipe, typing, the 1/2 prompt both ways, and recovery after an Ethernet cut. `logs` reported the loss within about 2 s.
  - `sim`, `logs` and `stream-test` work.
  - `pair --force` from another client stops `logs` and the windows.
  - After `npm uninstall -g devbridge` everything still works.
  - Fallback input (POST /input through idb_companion) works.
- **Bugs found and fixed in 0.6.1:**
  - newer Homebrew's service label `sh.brew.devbridge-agent`
  - iOS 27 asking "Open in <app>?" for the dev-client URL (launch first)
  - EHOSTUNREACH is macOS Local Network privacy, not Windows Firewall: the agent (node under launchd) needs Local Network on (System Settings › Privacy & Security › Local Network)
  - the port in the Metro warning
- **Follow-ups (0.6.2 or later):**
  - Launching before `openurl` leaves a brief red "React Native Runtime is shutting down" toast; a short wait between the two may avoid it.
  - "Saved to" mixes slashes when `DEVBRIDGE_CLIENT_HOME` uses `/`.
  - The README's Windows requirements still list Node 20 for devbridge itself.
  - `TAP_TOKEN`, and making the repo public, so the documented one-liners and brew work for others.
- **Left:** merge PR #1 so the `macos-simulator` job runs from `main` (the last M0 item), then M3.

### 2026-10-20: v0.5.0 and v0.6.0 released
- **v0.5.0** is at `2d04288` on `m1-brew-agent`, which got the Linux test fixes and the awake race fix from M2 (`2e57065`, `2d04288`) so the release's `npm test` passes. The tag was moved once: the first v0.5.0 run failed before publishing. Assets: the tgz and `install.sh`. The tap is skipped (no `TAP_TOKEN`).
- **v0.6.0** is at `2da99e1` on `m2-rust-core` and is the latest release. Assets: the tgz, `devbridge-windows-x64.zip` with its `.sha256`, `install.ps1` and `install.sh`.
- **Left for the maintainer:** the tap repo and `TAP_TOKEN` (then rerun the release jobs, or copy the formula artifact by hand), and the M1 and M2 checklists.

### 2026-10-20: CI green on PR #1 (5219d0d); AXe dropped
- **Pushed `m2-rust-core`, draft PR adityaraja338/devbridge#1 to `main`.** `main` has no workflows, so only a PR runs `ci.yml`. The active `gh` account (`adityarajaryan-skillrev`) can't see the repo; use `GH_TOKEN=$(gh auth token --user adityaraja338)`. The app's PR monitor can't read the checks for the same reason.
- **Fixed for Linux CI:**
  - an unused test import off Windows
  - the clean test now allows ext4 folder sizes
  - the awake test waits for the status file
  - `sim screenshot` resolves `..` like Node (`std::path::absolute` keeps it on Unix)
- **The rust-linux hang:** the e2e harness's group kill left the agent's fake tools running, and they held its pipes open. It now uses `pkill -g` plus `kill -s KILL -- -<pgid>`, and the reader threads wait at most 5 s.
- **CI changes:**
  - time limits on the Rust jobs
  - the e2e suite on Linux runs one test at a time under `timeout`, with a log file per test (artifact `e2e-linux-logs`)
  - it warns about processes left running
  - new fake `open` for `sim show`
- **AXe dropped (maintainer's call):**
  - the fallback `/stream` is simctl screenshots only
  - `POST /input` goes through idb_companion HID; text is limited to the US keyboard map, and a bad event is a 400
  - the `axe` fields are gone from `/info` and `/screen`
  - `doctor` and `stream-test` wording updated in both CLIs; docs updated
  - not tried on a real Mac yet (add to the M2 checklist: fallback touch and typing with idb_companion)
- **Commit grouping:** `d91a4b7` (CI) also carries the AXe README hunks and the deletion of `test/fakes/axe.js`. It's already pushed, so it was left as it is.

### 2026-10-20: M2 code review (c19b7ab..51dd316), fixes merged
- **Fixed:**
  1. **Sync uploads:** both clients upload only paths from their own manifest. An agent's `need` could name `../x` or an absolute path (`Path::join` replaces the root), which would upload files from outside the project. New tests: core `protocol.rs` `sync_uploads_only_files_from_the_manifest`, and `test/sync.test.js` against a rogue server.
  2. **Window `session_task`:** the watch channel could merge a quick Lost and reconnect into a single Online. Online after Online now shows the loss first.
  3. **Old tokens starting with "-":** `pairCommand` (now in `src/agent/state.js`, used by `devbridge-agent pair` and `serve`) puts them after `--`, so no PC loses its pairing.
  4. **install.ps1:** an install folder already on PATH but not first is moved to the front, so it comes before `%APPDATA%\npm`.
  5. **Small fixes:** a misplaced comment in `http.js`; `windows_state::most_recent` shared with `cmd/view.rs`.
- **Skipped:** `while_connected` waits LOSS_GRACE on local Io/Other errors too. Telling them apart would need core error tagging (transport errors are Io/Other as well), and the cost is a 1.5 s delay on rare local errors.

### 2026-10-20: M2 wave 3 merged (W7 5a61368, W6 next commit)
- **W6** wrote `crates/cli/tests/e2e.rs`: 15 tests, Node vs Rust transcripts against a real agent. The fakes now do `simctl io screenshot` and `simctl spawn log stream`, and a `delay` state key makes a fake wait first.
- **W6 fixes in the CLI:**
  - `logs` lost race (`LOSS_GRACE`)
  - loss mid-build gave the wrong message (`while_connected`)
  - Node-style ENOENT for `sim screenshot`
- **Fixed in Node after W6's report:**
  - the agent token could start with "-", which broke `devbridge pair` (`newToken` in `src/agent/state.js`)
  - `localAddressTo` gave a raw ECONNREFUSED
  - `run ios` printed "✗ aborted" when the agent died, instead of "Lost the connection" (a 1.5 s grace, as in Rust)
  - e2e now requires Node to match on both.
- **Results:**
  - npm: 148 tests, 146 pass, 2 skipped
  - cargo: cli 30, e2e 15, core 62, golden 3, protocol 21, session 10
  - e2e passed 3 runs in a row; clippy and fmt are clean
- **Not covered by e2e** (left to the maintainer checklist): the `view` prompt and window start, `run android`, the success path of `sim show`.

### 2026-10-20: M2 wave 3 running (base a0105dc)
- Wave 2 worktrees removed.
- W6: `crates/cli/tests/e2e.rs`, the `simctl io`/`spawn` fakes, and fixes in core/cli.
- W7: docs (README project hunks only, CONTRIBUTING, protocol.md, product brief, packaging README.txt).
- When merging W7's README, the maintainer's README edits are unstaged. Put only W7's hunks into the index and the working tree; never stage the maintainer's hunks.
- After wave 3: `/code-review` on the M2 diff (c19b7ab..HEAD), then tick TODO.md and set "Next up".

### 2026-10-20: M2 wave 2 merged
- The first wave 2 agents stopped partway; new agents finished both in the same worktrees. After merging, the cross-wave lint allows and `not_yet` were removed.
- **W4:**
  - pairing and doctor in core; every CLI command but view
  - smoke-tested against a real agent with fakes; same output as Node
  - kept on purpose:
    - `run android` passes every argument through
    - `logs` exits 0 when the stream ends (Node hangs)
    - a non-numeric `--port`/`--metro-port`/`--seconds` is a usage error
    - clearer `sim push` file errors
- **W5:**
  - the window on the core, with a fix: a 2xx non-JSON answer is OK again in `post_json` and the input poster
  - `devbridge view`
  - `src/cli.js`: browser viewer and darwin forwarding removed, `viewerCandidates` order, deprecation notice
  - `src/client/view.js` and `viewer.html` deleted
- **Results:**
  - npm: 147 tests, 145 pass, 2 skipped
  - cargo: cli 29, core 62, golden 3, protocol 21, session 10
  - clippy and fmt are clean, and `cargo check -p devbridge-view` passes with the maintainer's edited `viewer.rs`
- **Not changed in core:** with forward slashes in `DEVBRIDGE_CLIENT_HOME`, "Saved to …" isn't normalised the way Node's is. `sim` outside a project omits `project`, where Node sends null.
- **For W7 (docs):**
  - README lines 80–87 (Windows install), 153–157 and 162 (old Mac commands in 0.6), 218–224 (window build line, browser fallback)
  - browser-viewer mentions in CONTRIBUTING.md:13, docs/protocol.md:286 and the product brief
  - TODO.md:114
- **For W6 (e2e):**
  - `sim screenshot` and `logs` output are untested; the fakes need `simctl io` and `spawn`
  - the 1/2 prompt and the detached window start are untested with a real exe
- **Next:** wave 3 (W6 e2e and fixes, W7 docs).

### 2026-10-20: M2 wave 2 running (base d5f21e0)
- W4: `pairing.rs`, `doctor.rs`, every CLI command except `view`, and the OneDrive warning on sync.
- W5: the window on the core (only `desktop/src/net.rs`, `config.rs` and `Cargo.toml`); `windows_state.rs`; `cmd/view.rs`. Node CLI: browser viewer removed, darwin forwarding removed, `nativeViewer` candidates, deprecation notice.
- After merging W5, run `cargo check -p devbridge-view` from PowerShell in the main checkout. It has the maintainer`s edited `viewer.rs`, which must still compile against the new `net.rs`.

### 2026-10-20: M2 wave 1 merged
- W1 merged: client, ws, session, run stream, metro, time, mjpeg. Core tests: lib 56, golden 3, protocol 21, session 10. cli 4. Clippy is clean.
- **Gotcha:** run `cargo check -p devbridge-view` from PowerShell. In Git Bash, embed-resource cannot find rc.exe.
- Session API notes for wave 2 are in W1`s report, summarised here:
  - Online is set after the hello.
  - `hold` errors: offline gives `Other("Can`t reach the Mac at h:p.")`; refused gives `Refused`.
  - `lost()` only fires after the session was online.
  - `http_builder` uses `no_proxy`.

### (earlier) M2 wave 1 started (base ff7f173)
- W1: core connection (client, ws, session, run stream, metro, time) and mock-agent tests.
- W2: core sync plus golden parity tests against Node (`scripts/client-golden.mjs`). **Merged (staged)**: core 38 unit tests and 3 golden tests pass.
  - **OneDrive evidence:** Node 24 treats every reparse point as a link (junctions, app execution aliases, and so OneDrive placeholders) and skips it. Rust`s `file_type()` would treat those as files.
  - The Rust walk matches Node in one function, `walk.rs` `is_reparse_point` (`cfg(windows)`). `sync::onedrive_root` is ready for a CLI warning. The maintainer still has to confirm Q7.
  - serde_json `float_roundtrip` is on, so Node mtimeMs values round-trip exactly.
- W3: CI (`rust-windows` replaces `desktop`; new `rust-linux`), the release Windows zip, `packaging/windows/install.ps1`, version 0.6.0. **Merged (uncommitted, staged)**: npm 143 tests, 141 pass, 2 skipped. install.ps1 was tested locally via file:// with the user PATH backed up and restored. It writes the user PATH through the registry so REG_EXPAND_SZ is kept.
- If this session ends: check `git worktree list` for the agents worktrees. A finished one has its changes uncommitted in its worktree; merge them as the "How the work is run" section says.

### 2026-10-20: M2 started
- Branch `m2-rust-core` from c19b7ab. Plan written: `docs/plans/m2-rust-core.md` (decisions at the bottom: drop the browser viewer; 0.6.0 and remove the Mac forwarding; OneDrive/reparse-point question pending with the maintainer, needed before W2 finishes).
- Next: W0 workspace skeleton (one agent), then wave 1 (W1 core connection, W2 sync + golden, W3 CI/release/installer).

### 2026-10-20: M2 W0 merged (workspace skeleton)
- Workspace: root `Cargo.toml` (members `crates/core`, `crates/cli`, `desktop`), `Cargo.lock` moved to the root, static CRT, exes in `target/release/`.
- `devbridge-core`: every module and signature, with real `version`/`error`/`config`; everything else is `todo!()`. `devbridge-cli`: dispatch, lexopt args (Node parseArgs messages), colours, help (Node HELP minus the browser lines), `platform.rs` done, Mac commands done, other commands stubbed.
- Deviations from the plan, all in its W0 report: `agent_protocol` returns i64; `doctor` takes an `on_line` callback; `SessionState::node_message`; `platform.rs` and `args.rs` are complete.
- Fixed a race in `test/awake.test.js` `waitAsleep` (it returned during the caffeinate grace period).
- Results: Node 140 tests (138 pass, 2 skipped); cargo core 12 and cli 4 pass; `cargo check -p devbridge-view` passes with the maintainer edits.
- **Not compiled yet:** the Linux build (`cfg(not(windows))` stubs); W3 adds a CI job for it.

### 2026-10-20: M1 code review (998683b..90a62f4), all 9 fixes merged
- Result: 140 tests, 138 pass, 2 skipped. Committed as "M1 review fixes (WIP)". New test-only seams: `cleanCmd(args, hooks)` and `DEVBRIDGE_AWAKE_RESPAWN_MS`. Items 4 (setup settle) and 7 (hourly rotation) have no test because they are timing-based.
- In the maintainer's own `viewer.rs` edit, not fixed: Ctrl+V typing ASCII as HID keystrokes (autocorrect rewrites it). Already noted in M0.
- Being fixed:
  1. **clean vs. a starting build:** clean's busy check races a starting build or sync (the busy write is debounced 200 ms, and it's checked only once before planning). Flush on claim, and re-check before applying.
  2. **status file wiped:** `serve` runs `clearStatus()` before it owns the port, so a losing second serve wipes the running agent's status file.
  3. **legacy restart loop:** a leftover legacy `com.devbridge.agent` plist (`KeepAlive true`) loops every 10 s next to the brew agent. serve and EADDRINUSE should retire the legacy job.
  4. **setup settle:** the settle loop counts only its sleeps (15 s can become 60–90 s). Use a deadline.
  5. **caffeinate:** if caffeinate dies while holds are active, it isn't restarted.
  6. **`logs -f`:** the follow offset comes from decoded text, not file bytes, and the whole log is read for the tail.
  7. **log rotation:** it only happens at serve start. Also check hourly under launchd.
  8. **agent.json reads:** `agentEnv()` reads agent.json on every spawn. Cache it by mtime.
  9. **duplicated helpers:**
     - `agentPort` exists in both cli.js and checks.js, with different validation (NaN for a bad `DEVBRIDGE_PORT`); share it.
     - server.js hard-codes 7878 in the pair hint.
     - `/health` probes are written three times.

### 2026-10-20: M1 wave 3 merged, review fixes in progress
- **Merged:** W9 (CI: Node 24 in the matrix, shellcheck, `changes` path filter, `macos-agent` job installing the formula from a local tap) and W10 (README Mac setup, CONTRIBUTING, protocol.md, TODO, brief). W10's README hunks are staged alone; the maintainer's README edits stay unstaged.
- **Fixed after W9:**
  - `install.sh` SC2034 (unused loop variable)
  - the formula now uses `write_env_script`, so `devbridge-agent` runs on brew's node, not an older nvm or volta node first on PATH
- **Fixed after W10's findings:**
  - Migrating from the old LaunchAgent through setup could end with "All set" and no agent running. Now:
    - `legacy-agent` fires when the agent is installed via brew, not only once the brew plist exists
    - the `service` fix restarts a loaded-but-silent agent (`brew services restart`, or `install` for the legacy label)
    - setup re-runs every later check after a fix and applies the fix of a check that an earlier fix broke
  - `checks.js` `agentPort()` uses the running agent's port, then `DEVBRIDGE_PORT`, then agent.json, the same order as cli.js.
- **Also fixed:**
  - `clean --help` now shows clean's own usage
  - `--help` lists `setup --download`
  - a second `serve` says "already running by brew services / in a terminal"
  - the brief no longer says there's no test suite
  - new test: brew service loaded but silent, so the fix is `brew services restart`
- **Results:** 129 tests, 127 pass, 2 skipped on purpose. Committed as "M1 wave 3 (WIP)".
- **Not covered by tests:** the end-to-end migration path in `setup --yes` (legacy fix, then the service re-check and restart). It needs an `rm` fake, so verify it with the Mac checklist.

### 2026-10-20: M1 wave 2 merged (150fd69)
- W4: `devbridge-agent` CLI (`serve`, `token`, `pair`, `status`, `logs`, `install`/`uninstall` in `service.js`; `launchd.js` deleted).
- W5: `checks.js` (18 checks, fixes as data) and `setup.js` (`setup`/`doctor`).
- W6: `clean.js`.
- W7: `awake.js` (caffeinate while a PC is connected or a build/sync runs, 2 min grace); `claim()` returns `release()`; EADDRINUSE handling.
- W8 (aea780c): the Windows CLI forwards `devbridge agent|install-agent|uninstall-agent|token` on the Mac with a deprecation notice; brew hints.
- 128 tests, 126 pass, 2 skipped on purpose.

### 2026-10-20: M1 wave 1 merged (c2fbdaf)
- W1: `exec.js` (`spawnTool`, `runInteractive`, `which`, `agentEnv` with `extraPath`), `paths.js`, `runtime.js` (status file), `macinfo.js`.
- W2: fake Mac tools for the M1 commands, with shared fake state.
- W3: package 0.5.0 with two bins, the formula template, `render-formula.mjs`, `install.sh`, `release.yml`, `scripts/test.mjs`.

### 2026-10-20: M1 planned
- Decisions:
  - idb_companion is installed by `setup`, not the formula
  - the tap is updated by direct commit with `TAP_TOKEN`
  - no npm publishing
  - commit M0 on its own, keeping the maintainer's edits out
- The Mac agent stays Node for now; revisit in M6. The Windows client moves to Rust in M2.

### 2026-10-20: M0 done in code (998683b)
- Fake-tool test harness and CI.
- `docs/protocol.md` and PROTOCOL = 1.
- Expo moved into `src/agent/recipes/`.
- LICENSE, SECURITY, CODE_OF_CONDUCT, CONTRIBUTING, issue and PR templates.
- Code review done. Still open: the CI run and the Mac checklist.
- Maintainer to-dos on GitHub: turn on private vulnerability reporting, create the `framework` label.
- Review findings in the maintainer's own uncommitted window edits were reported, not fixed:
  - `viewer.rs:1658`: Ctrl+V during a live reconnect drops the paste
  - `viewer.rs:1657`: plain-text paste is typed key by key, so iOS autocorrect rewrites it
  - `viewer.rs:322`: `keep_aspect` near the toolbar-stacking threshold
  - `chrome.rs:112`: duplicated measure code
