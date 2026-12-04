# M4: window-first `iosway`

Status: draft for the maintainer's approval (2026-12-04).

## Intent

The maintainer wants iosway to feel like one simple app. Install the host on a Mac once; install the client on any PC; type `iosway`. A window opens that finds the Macs, pairs, shows the simulator, and notices when Expo starts. The terminal that started it stays open as a small server that prints what iosway is doing. Every step also stays a command for people who prefer the terminal.

Today the pieces exist but are split: pairing and discovery are terminal-only, the window exits with an error when the PC isn't paired, `iosway` with no arguments only works inside a project and only reports Metro starting, and the window has two separate implementations (Win32/Direct2D on Windows, winit + wgpu on macOS and Linux).

## Goals

1. **Plain `iosway`, from any folder** (in a terminal): starts the server and opens the window.
   - The terminal prints iosway's log lines (window events, runs, Metro seen or gone) and keeps a few keys: `v` opens a new window, `i` runs iOS, `r` reloads, `l` native logs, `d` checks, `?` keys, `q` quits (the existing session keys; `v` now always opens a fresh window).
   - Not in a terminal (scripts, pipes): prints help, as today.
2. **The home screen lists Macs in three groups** (sketch below):
   - **Paired:** Macs this PC is paired with that answer now. Picking one opens its simulator view.
   - **On this network:** Macs found by Bonjour that aren't paired. Picking one asks for the code the Mac shows (`iwh pair`), pairs, and moves it to Paired.
   - **Paired before:** paired Macs that don't answer now. Actions: Wake (when a Wake-on-LAN address is saved), Forget.
   - The list refreshes on its own (every few seconds) and has a Refresh button.
   ```
   ┌ iosway ───────────────────────────────────┐
   │ Paired                                     │
   │  ● Aditya's Mac mini      online   Open ›  │
   │ On this network                            │
   │  ○ Studio Mac             not paired Pair ›│
   │ Paired before                              │
   │  ◌ Office MacBook Pro     offline  Wake ›  │
   └────────────────────────────────────────────┘
   ```
3. **Pairing in the window:** a 6-digit code box, errors in plain words (wrong code, attempts left, the Mac is in use by another PC with a "Take over" choice = `--force`).
4. **The simulator view** is today's window (phone frame, toolbar, device picker, live video, input), opened for the chosen Mac. A "Macs" button goes back to the home screen.
5. **Expo noticed from any folder:** the window polls `http://127.0.0.1:<port>/status` for ports 8081–8085; a Metro answers with header `X-React-Native-Project-Root: <folder>` (checked on Expo SDK 57). When a new one appears, the window asks: "Expo is running for <project folder name>. Run it on <device>?" [Run] [Not now]. Run is done by the server (below); its steps show in the terminal and as a progress line in the window; errors show in the window. "Not now" doesn't ask again for that Metro until it restarts.
6. **Closing the window asks:** [Close the window] [Stop iosway] [Cancel]. Close: the window goes, the server stays and prints "Window closed. Press v for a new one, q to quit." Stop: the window and the server both end. Reopening is a fresh window (home screen, or straight to the simulator view if a Mac is paired and online), not a restored one. Window closed without the server (killed): the server notices and prints the same line.
7. **The PC remembers several Macs.** The client config holds a list of paired Macs and which one is current. CLI: `iosway pair` adds one and makes it current; `iosway macs` lists them; `iosway macs use <name>` switches; `iosway unpair [<name>]` removes one (default: current). Every other command uses the current Mac, as today.
8. **Every step stays a command** (`iosway pair`, `devices`, `sim boot`, `run ios`, `view`, …); `iosway view` keeps opening a window on its own, without the server.

## Non-goals

- Internet connections (M9), a tray icon, start at login on the PC, an installer/MSI/winget, auto-update, Android in the window.
- Starting Metro from the window (the user starts Expo; the window notices it).
- A settings screen.
- Tauri or any web view (the old M4 plan is replaced by this one).
- Migrating old client configs: the maintainer's two machines pair again once (no users besides the maintainer; see "no back-compat before users").

## Anti-goals

- Never stop or restart a Metro the user started.
- No new network listener on the PC (the window and server talk over the child process's pipes).
- No regression on Windows: video decode speed, input latency, clipboard, multiple windows, high-DPI.
- The agent tools (`iosway mcp`) and every existing command keep working unchanged.

## Approaches (picked: A)

- **A. Windows onto the shared winit + wgpu window, then the new screens with egui** (egui, egui-winit, egui-wgpu) in that one window. One codebase for three OSes; text entry, lists and buttons come from egui. Cost: the Windows migration first (already on TODO: Media Foundation behind the `Decoder` trait, clipboard, single instance; then delete `desktop/src/win/` and Direct2D), tested on the maintainer's Windows PC. **Picked by the maintainer.**
- B. Keep two renderers, build each screen twice (native Win32 controls; hand-drawn on macOS/Linux). Rejected: double work forever, two looks.
- C. Tauri app for the screens next to the native simulator window (the old M4 plan). Rejected: two windows instead of one, bigger installs, a system web engine on Linux.

## How (decided)

- **Order:** (1) Windows on winit + wgpu with feature parity, checked on the Windows PC; (2) egui in the window, moving the device menu and the in-window question onto it (the phone frame and video stay custom-drawn); (3) multi-Mac config + CLI; (4) home screen and pairing; (5) server + window link, Expo prompt, close question.
- **Server ↔ window link:** the server spawns the window as a child with piped stdin/stdout, one JSON message per line.
  - window → server: `{"log": "<line>"}` (printed in the terminal), `{"run": {"project": "<folder>", "device": "<udid>", "metroPort": <port>}}`, `{"stop": true}`.
  - server → window: `{"run": {"line": "<text>"}}`, `{"run": {"done": true, "ok": <bool>, "error": "<text>"?}}`.
  - Window started by `iosway view` (no server): no pipes, so no Run prompt; it shows "Expo is running; run `iosway run ios` in <folder>" instead.
- **Runs** reuse `cmd::run::run_ios_with` (the same path as `iosway run ios` and `iosway mcp`), with the project root from Metro's header and the Metro port it was found on.
- **Discovery and pairing** reuse `iosway_core::discovery::browse` and `iosway_core::pairing::pair_with_code`.
- **Windows GPU fallback:** if wgpu finds no adapter, use its software (WARP/DX12) adapter; if that fails too, show a native error box saying why.

## Calls made after the builder check (the maintainer can overrule)

- **One current Mac per PC.** Opening a Mac in the window makes it the current Mac for the CLI too (the terminal prints "Now using <Mac>"). All windows show the current Mac (different simulators, same Mac); a window can't show a second Mac at the same time. A Mac serves one PC at a time anyway.
- **One client ID per PC**, shared by every paired Mac (the host keys its pairing on it). Each Mac entry has its own token, and the 30-day token rotation runs per entry.
- **"Online"** = the saved address answers `/health`; when it doesn't and the entry has an `agentId`, Bonjour re-finds it by that ID (the existing `discovery::find`). A Bonjour result whose `agentId` matches a paired entry is listed only once, under Paired.
- **The server with no Mac or no project:** it starts anyway. Keys that need a Mac (`i`, `r`, `l`, `d`) say "Pick a Mac in the window first" until one is current. `i`/`r`/`l` act on the project in the current folder if there is one, else on the project of the last Metro the window found, else say "Start Expo in your project first". `a` (Android) and `c` (clear) stay.
- **Single instance:** `iosway view` keeps its window registry and the "replace or new window?" question. Windows opened by the server's `v` are always new windows (as `--new-window`).
- **Order and the Windows check:** phase 1 (Windows on wgpu) is checked on the Windows PC through the Windows session before `desktop/src/win/` and Direct2D are deleted; phases 2–3 may go ahead while that check runs; phases 4–5 start after it passes.

## Left to the builder

The exact look within egui's defaults (matching today's dark theme), poll intervals, the window size of the home screen, how the multi-Mac list is stored in `config.json`, message wording within the plain-words rule, and the order of tests.
