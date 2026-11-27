# Simple setup, interactive client, and clients on every OS

Date: 2026-11-27. Status: draft for approval.

## Why

devbridge should become an open-source tool where **any Mac hosts the iOS simulator and any Windows, Linux or Mac machine uses it**, with as few setup steps as possible. Expo is the first framework; more come later through recipes (TODO.md M6), so nothing here may assume Expo outside the Expo recipe.

Success: a new user installs the host with one command on the Mac, installs the client with one command on their machine, pairs with a code, and from then on types `devbridge` in their project and presses `i`.

## Goals

1. **Rename** the Mac side to `devbridge-host` (short form `dbh`) and keep the client as `devbridge` (short form `db`).
2. **Host without Homebrew:** `npm i -g devbridge-host && devbridge-host setup` gets a working, auto-starting host. Homebrew stays supported, not required.
3. **Interactive client:** `devbridge` with no arguments in a terminal opens a session driven by single keys, like Expo's CLI. Its own log (sync, build, tunnel, connection) streams in that terminal. Metro/Expo keeps running in its own terminal, started by the user as today.
4. **Checks of both machines from the client:** one key (and `devbridge doctor`) shows the client's and the host's checks together.
5. **Native simulator window on Windows, macOS and Linux,** looking professional on each.
6. **Client builds for macOS and Linux,** so a Mac can use another Mac's simulator.
7. **Pairing trail from the client:** when `devbridge pair` finds no host, it prints the one-line host install.
8. **Docs:** a `docs/` set with one page per topic, linked from a short README. Errors print their own fix so Troubleshooting shrinks.

## Non-goals (this round)

- `:expo` or any command that starts the dev server for the user (decided against: the two logs stay in separate terminals).
- Installing Xcode for the user. `setup` says it's missing and how to get it.
- Code signing, winget, auto-update, the Tauri GUI (M4).
- New framework recipes, installing prebuilt `.app` files, Safari shortcuts.
- Moving internal paths: `~/.devbridge`, `%APPDATA%\devbridge`, the launchd label `com.devbridge.agent` and `~/Library/Logs/devbridge-agent.log` keep their names, so existing installs need no migration.

## Anti-goals

- Anything that adds a setup step for an existing user.
- Breaking a paired 0.7 client or host: the protocol stays compatible (same `PROTOCOL` rules as today).
- Expo-specific code in the interactive session or the viewer.

## Constraints found in the code

- `devbridge-agent` appears in about 40 files (Node agent, Rust CLI messages, tests, CI, docs). The rename touches nearly everything, so it goes first and alone.
- The npm name `devbridge` is taken by another package; `devbridge-host` and `devbridge-agent` are free. The client isn't on npm (it's Rust); only the host is published there.
- idb_companion has a prebuilt `idb-companion.macos-arm64.tar.gz` on facebook/idb releases (v1.7.8), so setup can install it without Homebrew on Apple silicon. Intel Macs still need Homebrew for it.
- The window (`desktop/`) is built entirely on Windows APIs: Media Foundation decode, D3D11, Direct2D, DirectWrite.
- `crates/core` and `crates/cli` already compile on Linux; the CLI says the window is Windows-only there.
- One machine as both host and client: Metro on `:8081` and the host's tunnel listener on `localhost:8081` collide. The host's existing `DEVBRIDGE_TUNNEL_PORT_OFFSET` moves its listener, and the run already sends `http://localhost:{macPort}`.

## Approaches considered

**Host packaging.** (a) Homebrew only, as today: two steps for upgrades, Homebrew required. (b) npm package `devbridge-host`, setup installs the launchd service and fetches idb_companion itself; Homebrew formula kept as an alternative. (c) One self-contained binary (Node SEA or a Rust port): no Node needed, but a large port. **Picked (b):** the agent is already Node and its `install` already writes the LaunchAgent; (c) can come later.

**Interactive client.** (a) A full-screen TUI (ratatui): rich, but fights with copy/paste and scrollback. (b) A line-mode session: raw-mode key reading with crossterm, log lines printed normally, a one-line key hint redrawn at the bottom. **Picked (b):** same feel as Expo's CLI, small, keeps scrollback.

**Window on macOS and Linux.** (a) Browser window with WebCodecs: least work, but not native. (b) One cross-platform renderer (winit + wgpu) with a decoder per OS: VideoToolbox on macOS, Media Foundation on Windows (existing), openh264 on Linux. (c) A separate native renderer per OS. **Picked (b), at the user's request for a professional native feel;** (c) triples the drawing code. Whether Windows moves to the wgpu renderer or keeps D3D is the builder's call, as long as the look matches.

## Design

### 1. Rename (sequential, first)
- npm package and bin `devbridge-host`, plus bin `dbh`. Bin `devbridge-agent` stays one version as a shim that prints a notice and forwards.
- Every user-facing message, test, CI step, formula (`devbridge-host.rb`, old formula name kept as an alias for one version), install script and doc says `devbridge-host`.
- Client: ships `db` alongside `devbridge` (a symlink on Unix, a copy or `.cmd` shim on Windows; builder's call).

### 2. Host packaging (stream A)
- `devbridge-host setup` does everything after `npm i -g`: Xcode checks (unchanged), iOS runtime, a simulator, idb_companion (Homebrew if present, else the GitHub arm64 tarball into `~/.devbridge/bin`, checksum verified), CocoaPods only when needed, installs and starts the LaunchAgent, Wake for network access, then offers `pair`.
- After an `npm i -g devbridge-host@latest`, the running host notices the installed version is newer and restarts itself between requests (never during a sync or build).
- `install.sh` installs Node if missing (official pkg or Homebrew), then the npm package, then setup.

### 3. Interactive client (stream B)
- `devbridge` with no arguments in a TTY inside a project opens the session; outside a TTY or with `--help` it prints the help as today.
- Keys: `i` run iOS (as `devbridge run ios`), `a` run Android (as today), `r` reload the app (Metro's `/message` websocket `reload`, framework-agnostic through the recipe's dev-server URL later), `v` open the simulator window, `d` checks on both machines, `l` follow the app's native logs on/off, `c` clear, `?` keys, `q` quit. Ctrl+C quits.
- The session holds the heartbeat while open, shows connection loss and reconnects by itself.
- Host route `GET /doctor` returns the host's `runChecks` results (read-only, authenticated); `devbridge doctor` prints client checks then host checks.

### 4. Window everywhere (stream C)
- `devbridge-view` builds on Windows, macOS and Linux with the same layout, device frame, toolbar, gestures, keyboard, clipboard, recording and fallback (JPEG) mode as today.
- Client CLI (`view.rs`, `platform.rs`) launches it on every OS.

### 5. Pairing trail, errors, docs (stream D)
- `devbridge pair` with no host found prints the host one-liner and the `devbridge pair <ip>` fallback.
- Each Troubleshooting entry becomes an error that prints its fix, where the code allows.
- `docs/`: install-host, install-client, pairing, daily-use (interactive keys), simulator-window, backend-ports, sync, troubleshooting, security, architecture. README shrinks to what it is, a 4-step quick start, and links.

### 6. Integration (sequential, last)
- `release.yml`/`ci.yml`: npm publish of `devbridge-host`, client zips/tarballs for Windows x64, macOS arm64/x64 and Linux x64, the `db`/`dbh` aliases.
- One machine as both sides: the host already supports `DEVBRIDGE_TUNNEL_PORT_OFFSET` (its tunnel listens on port + offset and the run sends that URL), so the same-Mac test sets it instead of new code.
- End-to-end test on this Mac as host and client.

## Calls made after review (correct any of these)

1. **This is 0.8.** As the README already promises for 0.8: the deprecated Node client (`src/client/`, the client half of `src/cli.js`, its bin, tests and CI) is deleted, and the 0.6 shared token (`devbridge-agent token`) is removed. The npm package then ships only the host bins, so it can't clash with the Rust `devbridge` on a Mac client. The Node-vs-Rust e2e transcripts keep their Rust half.
2. **One service for every install.** The host always runs as the LaunchAgent `com.devbridge.agent`, written by `setup`, whether it came from npm or Homebrew. The formula, renamed `devbridge-host`, drops its `service` block. `setup` finds a running `brew services` agent, stops it and moves it to the LaunchAgent (the reverse of today's legacy check). Existing Homebrew users run `devbridge-host setup` once after upgrading; the upgraded agent's status and the client's version message say so.
3. **Self-restart** after an upgrade works the same for npm and Homebrew, since both run under the same LaunchAgent: the host compares its version with the one on disk and restarts when idle.
4. **CocoaPods** is installed by `setup` (always, Expo being the first framework): with Homebrew if present, else `gem install --user-install cocoapods` on the system Ruby, with that gem bin folder added to the agent's PATH. No admin password.
5. **H.264 on Linux:** use the system's libavcodec (FFmpeg) when present; otherwise download Cisco's prebuilt openh264 on first use, as Firefox does, since only Cisco's own binary is covered by its patent licence. Nothing H.264 is compiled into the release.
6. **Client install on macOS and Linux:** `curl -fsSL …/install-client.sh | sh` puts `devbridge`, `db` and `devbridge-view` in `~/.local/bin` (curl downloads aren't quarantined by Gatekeeper). The host script becomes `install-host.sh`; `install.sh` stays as a copy for old links.
7. **`a` key:** kept, as asked. It suspends the session's raw mode, runs `run android` in the same terminal, and resumes when it ends.

## Left to the builder
- Library choices inside the window (wgpu version, openh264 crate vs bindings, text rendering).
- Exact wording of messages and docs, in the project's existing voice.
- Whether the old Homebrew formula name redirects or is a copy.
