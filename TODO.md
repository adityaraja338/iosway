# To do

Milestones in priority order. We work on one at a time; the next starts when the current one is signed off on a real Mac. Tags in brackets say what area an item belongs to.

**Next up:** 0.9.1, the fixes below from the first Windows test. Then the next milestone (M5 or M4, needs a plan). M0–M3 and 0.8–0.9 are released.

## Next: from the 0.9.2 Windows retest (2026-11-28)

- [x] [installer] install.ps1 stops the background tunnel before upgrading (it has no window to close, so the upgrade failed with "still running").
- [x] [client] The tunnel/window helpers leave the caller's Windows job (CREATE_BREAKAWAY_FROM_JOB), so `simcast run ios` returns when run from WSL, `Start-Process -Wait` or a CI step. Needs a check on Windows after the next release.
- [ ] [client] Once, right after an upgrade, `iosway.exe --version` failed with "Unknown command '<install dir>\iosway.exe'" (inside the Claude app's MSIX container, where AppData is redirected). Not reproduced; main.rs skips argv[0] without comparing paths, so the cause is unknown.
- [ ] [release] Sign iosway.exe and iosway-agent.exe (Authenticode, RSA). Windows 11 Smart App Control blocks the unsigned 0.9.3 build outright ("An Application Control policy has blocked this file"; CodeIntegrity events 3033/3077) and has no per-app allow list. SignPath Foundation turned down the application on 2026-12-04 (not enough public visibility yet; reapply later). Until then: unsigned, PowerShell install only. Other options: an OV certificate (e.g. Certum's open-source certificate for individuals), Azure Artifact Signing (individuals only in the US/Canada).
- [x] [installer] install.ps1 explains a Smart App Control block instead of a raw PowerShell error.
- [x] [client] Verified on Windows (0.9.3, outside the MSIX container): `simcast reverse 9999 | Tee-Object` from WSL returns; the tunnel keeps running.
- [x] [client] Windows PowerShell 5.1 shows piped output's "✓" as "Γ£ô" (it decodes native output as the OEM code page). Use ASCII marks when stdout isn't a console, or set the console output code page.
- [x] [host] "This Mac is in use by Aadi-PC" names this PC when two installs on one PC share a hostname; tell clients apart by client id.
- [x] [host] doctor gives "✓ 17 GB RAM, 0.1 GB free right now"; macOS's free memory is misleading, so check memory pressure instead, or drop the free figure.

## 0.9.1: fixes from the Windows test (2026-11-28)

Found running 0.9.0 on a Windows 11 PC (PowerShell installer, Bonjour discovery, pairing, a fresh `create-expo-app`, `run ios`, `view`, Fast Refresh: all passed).

- [x] [host] Stale fingerprint: the long-running agent reuses `@expo/fingerprint` and expo-modules-autolinking's in-process memo, so adding a native module (expo-dev-client) kept the old hash and reused the old build. Compute the fingerprint in a child `node` process each run.
- [x] [host] Without expo-dev-client, `run ios` launches with no Metro URL and the app shows "No script URL provided". Point a plain debug build at the tunnel (e.g. `RCT_jsLocation` in the app's defaults) or fail with a clear "install expo-dev-client: npx expo install expo-dev-client" error.
- [x] [client] doctor's Metro hint says `npx expo start --dev-client` even when the project has no expo-dev-client (Metro then warns about the URI scheme).
- [x] [client] `simcast logs`: drop the "getpwuid_r did not find a match for uid 501" line; it shows nothing from a JS-only app, so say JS console output is in Metro.
- [x] [client] Nothing says when Metro on the PC stops while the app runs; the app just stays on the old screen.
- [x] [host] doctor shows "✓ Wake-on-LAN: 02:00:00:00:00:00", a placeholder address that can't wake the Mac. Warn instead, and find the real hardware address.
- [x] [host] doctor reports Xcode at /Applications/Xcode.app while the selected Xcode is elsewhere (/Volumes/…), both ✓. (Same root as the M4 setup item.)
- [x] [host] Maybe: hide CocoaPods' "[!] … script phases" and "close any Xcode sessions" lines from `run ios` output.

---

# P0: Foundations

## M0. Safety net and seams

Goal: changes can be tested without a Mac, the two sides know which protocol they speak, and frameworks plug in through recipes.
Done when: `npm test` passes on Windows and Linux CI, the macOS CI job runs an Expo app on a simulator, and the Mac checklist passes (first run builds, second reuses the cache, `iosway view` works, old CLI gets the update message, pairing works).

### Tests and CI
- [x] [tests] Fake `xcrun`, `xcodebuild`, `pod`, `npx`, `plutil` and `idb_companion` as Node scripts that record calls and produce outputs; a hook in `src/agent/exec.js` (`DEVBRIDGE_FAKE_TOOLS`) so they run on Windows too.
- [x] [tests] Integration tests with `node:test`: start the agent with a temporary `DEVBRIDGE_HOME`, pair, sync sample projects in `test/fixtures/` (Expo prebuild mode, Expo with committed `ios/`), run, and check the steps, build cache reuse, the dev-client URL and auth refusals.
- [x] [tests] `npm test`, and `.github/workflows/ci.yml`: tests on Linux, `cargo build` on Windows, and a macOS job that runs a small Expo app on a real simulator. All green on `main` after PR #1 (2026-10-21).

### Protocol
- [x] [protocol] Write down what both sides must agree on in `docs/protocol.md`: routes, NDJSON run events, WebSocket messages, auth headers, sync manifest and upload, file hashing, project id. Public, since recipes and clients depend on it.
- [x] [protocol] Protocol version in `/health` and the WebSocket `hello`, checked by the CLI and the Rust window, with a clear "update the Mac" / "update this PC" message. Replaces the `No route POST /pair` sniffing in `cli.js`.
- [x] [protocol] Keep the old protocol working for one version in both directions.

### Recipes, step 1 (Expo only, no behaviour change)

The generic part is already most of iosway: sync, remote build, install and launch, the simulator window, logs and tunnels. What differs per framework is how to detect it, which files force a native build, how to build, where the `.app` ends up, and how the app reaches its dev server. Recipes hold that, so a contributor adds a framework with one file.

- [x] [recipes] `src/agent/recipes/index.js`: the recipe contract (documented in the file) and the registry, `pickRecipe(src, id)`. A recipe is `{ id, name, detect(src), deps?(ctx), fingerprint(ctx), build(ctx), launch(ctx, app) }`, plus optional `session` for an interactive dev loop later.
- [x] [recipes] `src/agent/recipes/kit.js`: shared building blocks moved out of `build.js`: JS deps from the lockfile, hashing files and folders, `pod install`, finding the workspace, `xcodebuild` for the simulator, reading `Info.plist`, checking Metro.
- [x] [recipes] `src/agent/recipes/expo.js`: today's Expo logic (prebuild, `@expo/fingerprint`, dev-client launch) as the first recipe.
- [x] [recipes] `build.js` keeps only the build cache (same cache keys, so existing caches still hit); `runIos` in `server.js` asks the recipe for each step.
- [x] [recipes] Unknown project: a clear error naming the supported frameworks and pointing to CONTRIBUTING.md.

### Open source basics
- [x] [oss] LICENSE (MIT, as package.json says), CODE_OF_CONDUCT.md, SECURITY.md (the agent builds and runs code it receives, so say how to report issues privately).
- [x] [oss] CONTRIBUTING.md skeleton: setup, tests, PR rules. "Add a framework" comes in M6.
- [x] [oss] Issue templates (bug report, "Support for <framework>") and a PR template.

---

# P1: A stranger can install and connect in 5 minutes

## M1. Mac agent as a brew CLI

Goal: `brew install`, `brew services start`, and the Mac is ready.
Done when: a clean Mac goes from nothing to a running agent with `brew` (or the one-line script) and `iosway-host setup`, and survives a reboot.

- [x] [packaging] Move the Mac half of `src/cli.js` into `bin/devbridge-agent.js` and `src/agent/cli.js` (`serve`, `token`, `pair`, `setup`, `doctor`, `status`, `clean`, plus `install`, `uninstall`, `logs` and `--json`). On the Mac, `devbridge agent`, `install-agent`, `uninstall-agent` and `token` forward to it with a notice until 0.6.
- [x] [packaging] Ship the agent as `devbridge-agent`: one package with two bins and one version (0.5.0). The formula installs the `npm pack` tgz from the GitHub release instead of an npm package.
- [x] [brew] `devbridge-agent` formula (template in `packaging/homebrew/`, filled by `scripts/render-formula.mjs`): `depends_on "node"` and `"cocoapods"`; npm install into `libexec`. idb_companion isn't a dependency, so a broken third-party tap can't break `brew install`; `setup` installs it.
- [x] [brew] Tap repo `adityaraja338/homebrew-devbridge` (created 2026-10-21; 0.6.0 and 0.6.1 committed by hand). Still open: the `TAP_TOKEN` secret, so `release.yml` updates the tap itself.
- [x] [brew] `service` block so `brew services start devbridge-agent` runs it as a user LaunchAgent; `launchd.js` replaced by `service.js` (`install`/`uninstall` without Homebrew).
- [x] [brew] `agentEnv()` puts `DEVBRIDGE_EXTRA_PATH`, `agent.json` `extraPath` (for rbenv/asdf), Homebrew and Node's folder first on PATH.
- [x] [brew] Check on a real Mac that the installed formula finds `xcrun`, `pod` and `idb_companion` under brew services: `setup --check` all ✓ (macOS 26.6, Xcode 27, 2026-10-21).
- [x] [brew] One log location, `~/Library/Logs/devbridge-agent.log` (rotated at 10 MB), and the README's troubleshooting section updated.
- [x] [setup] `devbridge-agent setup`: Xcode selected (`xcode-select`), license accepted and first launch done (`xcodebuild -runFirstLaunch`), an iOS runtime present (`xcodebuild -downloadPlatform iOS`), CocoaPods and idb_companion working, a default simulator created, the service started, the old LaunchAgent removed. Asks for sudo once, only where needed.
- [x] [setup] One-line install (`install.sh`) for people without Homebrew: installs Homebrew if missing, then the formula, runs setup, starts the service and runs `devbridge-agent pair`.
- [x] [setup] `doctor` checks Xcode at runtime (not in the formula), "Wake for network access", disk space, and warns when a reboot would leave the Mac at the login screen (no auto-login, FileVault on). It warns only; configuring auto-login is left to the user.
- [x] [setup] Keep the Mac awake while a PC is connected or a sync or build runs (a `caffeinate -i` assertion, released 2 minutes after).
- [x] [setup] `devbridge-agent clean`: old builds, `DerivedData`, unavailable simulators, with a disk-space summary.
- [x] [setup] One agent at a time: a second `serve` steps aside, and `install` refuses when Homebrew manages the agent.
- [x] [docs] README setup steps for brew, the Mac commands, and moving from `install-agent`; CONTRIBUTING for testing the formula and releasing.
- [x] [release] First release, v0.5.0 (published 2026-10-20), then the Mac checklist, passed on 0.6.1 on 2026-10-21 (moving from `install-agent` is gone since 0.6).

## M2. Rust client core and optional CLI

Goal: the Windows side no longer needs Node for iosway, and the window and the CLI share one core.
Done when: `iosway.exe` does everything the Node CLI does today, `iosway-agent.exe` runs on the core, and CI publishes prebuilt exes.

- [x] [core] Rust library crate `devbridge-core`: config, pairing, sync (ignore rules, hashing, tar upload), run ios with its build output stream, sim actions, logs, doctor. Ported from `src/client/*` and the Windows half of `src/cli.js` (about 900 lines). Golden tests check the sync against Node.
- [x] [core] Keep `devbridge-core` free of Windows-only code, so a Linux client later only needs a new simulator window (the current one is Direct3D). Windows-only bits are behind `cfg(windows)`; the `rust-linux` CI job builds it. Not yet run in CI.
- [x] [cli] Optional `devbridge.exe` CLI on the core, same commands as today. The known differences are listed in PROGRESS.md.
- [x] [core] `devbridge-view.exe` uses the core for config and the agent connection.
- [x] [tests] A test that runs the Rust client against the real agent (with fake tools): `crates/cli/tests/e2e.rs`, Node vs Rust transcripts.
- [x] [ci] Prebuilt `devbridge-view.exe` and `devbridge.exe` from CI; no Rust toolchain for users. The Node client stays until M4. `devbridge-windows-x64.zip` and `install.ps1`, in `ci.yml` and `release.yml`. Not run yet: needs the branch pushed and a tag.
- [x] [release] CI green on PR #1; v0.6.0 and v0.6.1 published. The M2 checklist passed on 2026-10-21 (`run android` skipped: no Android SDK on the test PC).

## M3. Connect without IPs, tokens or firewall rules

Goal: pick your Mac from a list, type a 6-digit code, and the app reaches Metro and your backend with no firewall or `.env` changes.
Done when: pairing a new PC takes no typing besides the code, and a fresh Windows install runs the app on the simulator with no firewall rule.

- [x] [pairing] Agent advertises `_devbridge._tcp` over Bonjour (`dns-sd -R` on the Mac, no new dependency). TXT record: agent id, Mac name, protocol version, port.
- [x] [pairing] The core browses for agents with its own one-shot legacy-unicast query (`simple-dns`, not `mdns-sd`), so no UDP 5353 rule or firewall prompt; `devbridge pair <ip>` stays as the manual fallback.
- [x] [pairing] Pairing by short code: `devbridge-agent pair` opens a pairing window (about 2 minutes) and shows a 6-digit code; on the PC, pick the Mac and type the code.
- [x] [pairing] Limit attempts (about 3 wrong codes closes the window) and make codes single-use.
- [x] [pairing] On success the agent issues a per-PC token that the client stores; the user never sees it. Replaces the single global token in `agent.json`.
- [x] [pairing] `devbridge-agent unpair` / list paired PCs, and token rotation; keep the one-PC-at-a-time rule and `--force`.
- [x] [network] Tunnel Metro over the agent connection: the agent listens on the Mac's `localhost:8081` and forwards each TCP connection to Metro on the PC, so the dev client opens `http://localhost:8081`. Removes the 8081 firewall rule, the "network must be Private" step and the wrong-NIC problem (VPN, WSL, Hyper-V). Keep direct LAN mode as an option.
- [x] [network] `devbridge reverse 3000`: the same tunnel for backend ports, like `adb reverse`, so `localhost:3000` in the iOS app reaches the PC.
- [x] [network] In direct mode: pick the PC address on the interface that routes to the Mac.
- [x] [setup] Wake-on-LAN from the PC when the Mac doesn't answer.
- [x] [release] v0.7.0 published; the M3 checklist passed on the real Mac on 2026-10-22 (two PCs tested with a stand-in second PC on one machine).

---

# P2: Product polish and the standout feature

## M4. Windows GUI app

Goal: the app is the product; the CLI is an optional extra.
Done when: a new user installs one MSI, follows the wizard and runs their app, without a terminal.

- Replaced 2026-12-04 by the maintainer: the Tauri 2 main window. M4 is now window-first `iosway` in the native window (spec `docs/superpowers/specs/2026-12-04-m4-window-first-iosway-design.md`, plan `docs/superpowers/plans/2026-12-04-m4-window-first-iosway.md`). Tray icon and start at login: not planned.
- [x] [gui] Plain `iosway`, from any folder, opens the window and keeps a small server in the terminal (keys v i r l d a c ? q). Replaced in M5 round 2 plan 2: plain `iosway` / `iwa start` opens the app and returns; the server and its keys are gone.
- [x] [gui] Home screen in the window: Paired, On this network, Paired before (Wake, Forget), refreshed every few seconds; a Macs button in the simulator view goes back to it.
- [x] [gui] Pairing in the window: the code box, wrong code with tries left, "Take over" when another PC uses the Mac.
- [x] [client] Several paired Macs, one current: `iosway macs`, `macs use <name>`, `unpair [<name>]`. No migration: a PC paired with 0.13.0 or earlier pairs again once.
- [x] [gui] Keep the simulator window native (`desktop/`, `iosway-agent`); the device menu and its questions use egui.
- [ ] [gui] Trim egui's built-in fonts: `iosway-agent` grew from 8.6 to 12.3 MB.
- [ ] [gui] Home screen: show the address when two paired Macs share a name.
- [ ] [view] The JPEG-fallback footer runs the reason into the status line.
- [ ] [view] `iosway view` with no device may reopen a same-named device on another runtime.
- [x] [host] A per-simulator "in use" count for shutting down a simulator the host booted for a window (M5 round 2 plan 1: a run counts its simulator as in use).
- [ ] [view] Windows: measure the title bar's size instead of the fixed allowance.
- [ ] [client] `doctor` on a Mac or Linux client says "This PC" and shows a Wake-on-LAN address of 02:00:00:00:00:00 when host and client are the same Mac.
- [ ] [host] setup marks the iOS runtime and simulator "Waiting for: Xcode components" even when runtimes are installed; the Mac block's Xcode line shows /Applications/Xcode.app when another Xcode is selected.
- [ ] [client] The Metro firewall hint (`crates/core/src/metro.rs`, `doctor.rs`) gives the Windows PowerShell rule on every OS; on macOS and Linux name the system firewall instead (the Node golden is Windows-only).
- [x] [view] Move Windows onto the winit + wgpu renderer (`desktop/src/gpu/`, as macOS and Linux since 0.8): Media Foundation behind `Decoder`, the clipboard and single instance; then delete `win/` and Direct2D. Needs a person on Windows.
- [ ] [gui] First-run wizard: find the Mac, pair with the code, run the checks with a fix button for each, pick the project, first build.
- [ ] [gui] Build progress by stage (dependencies, prebuild, pods, compile) instead of raw output, explaining that the first build takes several minutes.
- [ ] [gui] Mac status: versions, Xcode, idb_companion, disk space, connected PC, log tail. Offer missing installs through the agent where no sudo is needed ("idb_companion is missing: Install").
- [x] [gui] Dev server status: the window notices Expo's Metro on 8081–8085 from any folder and asks to run the app; the server runs it. "Start Metro" dropped (the user starts Expo; iosway never stops or restarts it).
- [ ] [gui] Backend ports to tunnel (`reverse`), as a list.
- [ ] [gui] "Copy diagnostics": versions, doctor results and recent logs from both machines in one bundle.
- [ ] [gui] "Quit it" button in the simulator window when Device Hub or Simulator holds the screen. A "Clean up the Mac" button (`iosway-host clean`).
- [ ] [installer] Tauri's MSI/NSIS built in CI, signed exes, Windows Firewall rule added where still needed, auto-update, "Add the CLI to PATH" option. Published on winget.
- [x] [gui] Retire the Node client (`src/client/`, the Windows half of `src/cli.js`). Done in 0.8: the CLI is gone; `test/client/` is the npm tests' driver.
- [ ] [setup] Install Xcode for the user (`setup` only says to get it from the App Store today). Moved from M1.
- [ ] [setup] Offer to turn on automatic login, where FileVault allows it (`doctor` only warns today). Moved from M1.
- [ ] [setup] Delete old simulator runtimes in `iosway-host clean` (today: Xcode > Settings > Components). Moved from M1.
- [x] [packaging] Publish to npm: `devbridge-host` (0.8, release.yml with the NPM_TOKEN secret).

## M5. AI agents drive the simulator

Goal: an agent on the PC (Claude Code, Cursor, others) builds the app, looks at the screen, reads the UI, taps through flows and checks the result, like Claude Code with an attached simulator on a Mac. Most of it maps onto idb_companion calls in `proto/idb.proto`: `screenshot`, `accessibility_info`, `accessibility_action`, `accessibility_quiescence`, `hid`, `launch`/`terminate`, `open_url`, `crash_list`/`crash_show`, `approve`, `ls`/`pull`/`push`, `xctest_run`.
Done when: Claude Code, through the MCP server, can run the app, sign in through a flow by element labels, and report what it saw.

- [x] [mcp] `iosway mcp`: a stdio MCP server on the PC that talks to the agent over the existing connection (0.11.0).
- [ ] [mcp] The app has a "Connect to Claude Code / Cursor / VS Code" button that writes the MCP config (M4).
- [ ] [mcp] Tools:
  - [x] `run_app` (Metro if none runs, sync, build if needed, install, launch; returns the build result and errors), `reload_app`, `app_status`
  - [x] `list_devices`, `boot_device` (0.13)
  - [x] `screenshot` (PNG, scaled to 400 px unless `full`), `describe_ui` (accessibility tree as compact JSON: role, label, value, frame, enabled; flags the red error screen)
  - [x] `tap` / `swipe` / `scroll` / `type_text` / `press_button` (home, lock), by coordinates or by element (label, accessibility id, text)
  - [x] `long_press` (0.13)
  - [ ] volume buttons (idb_companion's HID has no key for them)
  - [x] `wait_for` (element appears or disappears, or the UI goes idle via `accessibility_quiescence`)
  - [x] `open_url`, `set_appearance`, `set_location`, `grant_permission`, `send_push`, `erase_device` (0.13)
  - [x] `logs` (since the last call, capped: `metro` for an owned Metro, `native` for the app)
  - [x] `crashes` (the app's reports, capped) (0.13)
  - [ ] `pull_file` from the app's container
  - [x] `record_start` / `record_stop` for a video of what the agent did (0.13; the MP4 is saved on the PC)
- [x] [mcp] Structured results and clear errors ("element 'Sign in' not found; visible buttons: ..."), never just "failed".
- [ ] [mcp] Frameworks other than Expo (as `run ios`). Regression suites or test files, XCTest: not planned for M5.
- [x] [mcp] Agent activity in the simulator window: a banner "Claude is controlling this simulator", a dot where it taps, and a Stop button. (M5 round 2 plan 3, `docs/superpowers/plans/2026-12-06-m5r2-plan3-agents-in-the-app.md`.)
- [x] [host] M5 round 2 plan 1: one host serves several sessions from one PC or several (protocol 5; no active PC, `--force` or take-over), one native build at a time with a waiting step, a Mac port per Metro from 18081, and a fixed 9-digit host ID.
- [x] [gui] M5 round 2 plan 2, the app (phase 1): `iwa start` (plain `iosway`, `iosway-agent start`) opens one app per PC with many sessions (one Mac and one simulator each, on one Mac or several), a left panel, tabs, New/Stop session, an output panel per session, pop-outs (Back to the app / Close the session / Cancel), the Metro popup that connects a session and runs it through the core's `run_ios`, background tabs paused (`/live` pause/resume), a tunnel helper per Mac, and Quit asking first. The terminal server, its keys, the window link and the window registry are deleted. Real-machine check left for the maintainer (PROGRESS.md, 2026-12-05).
- [x] [mcp] M5 round 2 plan 3, agents in the app (phase 2): `iosway mcp` finds the app through `app.json` (or starts it and waits 15 s), uses one of its sessions (`list_sessions`, `attach_session`, `start_session`; 27 tools), hands its Metro to the session and runs through the app's run; the app shows an AI badge, a banner with Stop (the call in flight returns, the next call errors once) and a tap dot. Real-machine check left for the maintainer (PROGRESS.md, 2026-12-07).
- [x] [mcp] Safety: only the paired Mac, an optional read-only mode (`iosway mcp --read-only`), every action logged in the host log (0.13).
- Dropped 2026-12-04 by the maintainer: `iosway ui …` CLI commands and `--json` on every command.
- [x] [docs] `AGENTS.md` explaining the loop: run the app, describe UI, act, wait, screenshot, check logs (and `docs/guide/ai-agents.md`).

---

# P3: Open to every framework

## M6. Universal: recipes for contributors

Goal: anyone can add a framework by adding one recipe, with tests that don't need a Mac. Expo stays the only framework we build ourselves.
Done when: a contributor can follow CONTRIBUTING.md to add a recipe, and any project that builds with a command works through `iosway.json`.

- [ ] [recipes] The run request carries `devServerUrl` and an optional `recipe` id; `--recipe` in the CLI, a picker in the app.
- [ ] [recipes] `GET /recipes` so the app can list what the Mac supports.
- [ ] [recipes] The client stops assuming `package.json`: find the project root by any marker (`package.json`, `pubspec.yaml`, `*.xcodeproj`, `iosway.json`), and the recipe says what not to sync (Expo's prebuild mode skips `ios/`).
- [ ] [recipes] `iosway.json` at the project root: recipe, scheme, configuration, workspace, extra build args, pre/post steps, sync ignores, ports to tunnel.
- [ ] [recipes] A `custom` recipe built only from `iosway.json` steps (install / prepare / build / app path).
- [ ] [recipes] Watch mode (sync on save) as a core feature, since Flutter and native projects have no JS dev server pushing changes.
- [ ] [recipes] App wording and the wizard talk about "projects" and "dev servers", not Metro.
- [ ] [oss] CONTRIBUTING.md "Add a framework": the contract, the kit helpers, a copy-paste recipe skeleton, how to test on a Mac, and a checklist (detection doesn't steal other projects, fingerprint covers every native input, README section, sample project).
- [ ] [tests] Per-recipe tests with the fake tools and a sample project in `test/fixtures/<recipe>/`; detection checked against every other fixture.
- [ ] [oss] README "Supported frameworks" table (supported / community / wanted); `good first issue` labels on the recipes below.

Recipes for contributors, roughly in order:
- [ ] Bare React Native: `pod install` + `xcodebuild`; with the Metro tunnel the debug build's default `localhost:8081` just works.
- [ ] Native iOS (Swift/SwiftUI/Objective-C): pick the workspace or project, scheme and configuration; build, install, launch, logs.
- [ ] Capacitor / Ionic: `npx cap sync ios` + build; live reload through the dev server on the PC (Vite etc.) over the tunnel.
- [ ] Flutter: `flutter run` runs on the Mac and the agent relays its session to the PC (hot reload `r`, hot restart `R`, logs), with sync on save triggering hot reload. `flutter run -d ios` doesn't work from Windows.
- [ ] Kotlin Multiplatform: Gradle builds the shared framework on the Mac, then `xcodebuild`.
- [ ] .NET MAUI: `dotnet build -t:Run -f net*-ios` on the Mac (lower priority; Visual Studio has its own "Pair to Mac").

---

# P4: Beyond running the app

## M7. Testing

Goal: tests that agents and people can write and run from the PC.

- [ ] [testing] Maestro flows on the Mac from the PC (`iosway test flow.yaml`).
- [ ] [testing] XCUITest bundles through `xctest_run`, with results back on the PC.
- [ ] [testing] Screenshot comparison: baselines per device and appearance, differences reported as images.
- [ ] [testing] Repeatable screens: fixed status bar (`simctl status_bar override`: 9:41, full battery), fixed locale and appearance, permissions granted up front.

## M8. Xcode-level tools on Windows

Goal: what Xcode users get and Windows users don't.

- [ ] [tools] Hover inspector in the window: label, accessibility id and frame under the mouse (same data as `describe_ui`), plus an accessibility audit (missing labels, small tap targets).
- [ ] [tools] Browse the app's container (documents, caches, SQLite, AsyncStorage, `UserDefaults`), pull and push files.
- [ ] [tools] Crash reports on the PC, symbolicated, linked to the run that crashed.
- [ ] [tools] Several simulators side by side (iPhone SE, Pro Max, iPad) running the same build.
- [ ] [tools] Media and data for testing: photos and videos in the library, contacts, a GPX route for location.
- [ ] [tools] Explain build failures: match common Xcode, CocoaPods and signing errors to a short explanation and a fix, with "Ask your AI agent" handing it the log.

## M9. Ship and reach

Goal: from running on a simulator to shipping, on any Mac.

- [ ] [ship] Archive and upload to TestFlight from the PC (designed in section 9 of the brief), with an App Store Connect API key stored on the Mac.
- [ ] [ship] Signing made simple: create or fetch certificates and profiles with the API key; explain each signing error in plain words.
- [ ] [ship] App Store screenshots: run a flow on every required device size and appearance, save the set on the PC.
- [ ] [devices] Physical iPhones over the Mac (install, launch, logs, screen via `devicectl`).
- [ ] [remote] Tailscale support built in, and a guide for rented Macs (AWS EC2 Mac, MacStadium, Scaleway), with TLS (Hardening, section 14 of the brief).
- [ ] [remote] With TLS: use the pairing step to pin the agent's certificate (or run a PAKE such as SPAKE2), so the code also authenticates the channel.
- [ ] [remote] Share one Mac across a small team: one simulator per PC, queued builds.
- [ ] [start] "New project" in the app: create an Expo app with `expo-dev-client` ready to run, and open it on the simulator in one step.
- [ ] [start] A short in-app tour of the simulator window (gestures, shortcuts, record, screenshot).
