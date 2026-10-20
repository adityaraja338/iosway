# devbridge: product and engineering brief

> **How to use this document.** This is a self-contained handoff prompt. Paste it (or attach it) at the start of a new conversation with an AI assistant or give it to an engineer, together with the `devbridge.zip` source. It explains what devbridge is, why it exists, every design decision and its reasoning, how each part works internally, what has and hasn't been verified, and what is known to be weak. The final sections list open questions and suggested directions for turning it into a better product.

---

## 1. Your role and how to work

You are taking over **devbridge**, a working prototype at version **0.3.0**, and helping refine it into a robust product. Treat the code as the source of truth when this document and the code disagree, and say so when you find a discrepancy.

Constraints on how to work:

- **The Mac side cannot be fully tested without a Mac.** Much of the code was written and tested on Linux against fake versions of Apple's tools (`xcrun`, `xcodebuild`, `pod`, `npx`, `plutil`, `axe`, `idb_companion`). Anything that depends on real Apple behaviour is marked below as verified on real hardware, or verified only with fakes. When you change Mac-side code, ask the user to run it and send back logs (the agent log, `devbridge doctor` and `devbridge stream-test` output), and iterate.
- **Apple's simulator internals are private and change between Xcode releases.** Prefer stable boundaries (command-line tools, idb_companion's gRPC interface) over linking private frameworks directly, unless there's a strong reason.
- **The user is an Expo / React Native developer**, comfortable with terminals, using Windows as their main machine.

---

## 2. Why devbridge exists

### The user's actual problem

The user owns a **base-model Mac mini** (Apple silicon; exact RAM unknown, likely 16 GB; small SSD) and a much stronger **Windows PC** (Ryzen 7 5800X3D, Radeon RX 9060 XT 16 GB, 32 GB DDR4). Running the full mobile development stack on the Mac at once froze it badly: the iOS Simulator, the Android emulator, the Expo/Metro dev server (Expo Go or native development builds) and a backend server.

The goal is to **move everything except iOS onto the Windows PC**, and use the Mac only for what requires Apple hardware: the iOS Simulator and native iOS builds. The user wants **one machine to work from** (Windows), not switching between computers for Android and iOS work.

### Requirements the user stated, in their words and in order

1. "Help me use this Mac's Xcode and iOS simulator (now Device Hub) on any Windows laptop, shared via local network or internet."
2. "I do not want a screen share. I need close to native support." Repeated several times; see section 3.
3. The two things they need most: **an iOS simulator for testing**, and **product archive and distribution** (archive, export, App Store / TestFlight upload).
4. Many of their Expo apps need **native development builds**, not Expo Go.
5. The simulator window on Windows should look and act like the real Simulator: a phone frame with buttons, a device picker, "a proper sim which I need to use for development and testing."
6. Support **both Xcode 26 and Xcode 27**, so anyone on either can use devbridge. The user's Mac runs Xcode 27; their simulator runtime is iOS 26.5 (iPhone 17 Pro).

### Status of those requirements

| Requirement | Status |
|---|---|
| Native iOS dev builds driven from Windows | Built; verified working on the user's real Mac and PC |
| Logs from the Mac's simulator on Windows | Built; verified working |
| Simulator window on Windows (AXe screenshot mode) | Built; verified it shows a picture, but the user found it flickering and unusable |
| Real-time simulator window with live touch (idb_companion) | Built in 0.3.0; verified only against a fake companion; **not yet tried on the real Mac** |
| Archive, export and App Store / TestFlight upload | **Designed but never built** (see section 9) |
| Xcode 26 and 27 support | Designed in (via idb_companion and version-agnostic CLI use); unverified on Xcode 26 |
| Internet access (not just LAN) | Not built; recommended approach is Tailscale/WireGuard |

---

## 3. The "not a screen share" requirement, and what it really means

This came up repeatedly and shaped the architecture, so it needs to be understood precisely.

**What the user doesn't want:** remote-desktop-style screen sharing of the Mac (VNC, Chrome Remote Desktop and so on). That means the Mac's whole desktop, a blurry scaled picture, the Mac's mouse cursor, lag, and a Simulator window that has to be visible on the Mac.

**The physical constraint:** iOS cannot run on Windows. The simulator is a set of macOS processes running iOS frameworks that render with Metal on the Mac's GPU. There is no Windows build of UIKit, and macOS can't legally run on non-Apple hardware. So some representation of the screen has to travel from Mac to Windows. The user also asked whether a USB-A to USB-C cable could make the Mac appear to Windows as an iPhone; that doesn't work (USB host-to-host, cryptographic device identity, and no Windows tool to deploy to iOS).

**What "native" was turned into:** a native Windows window (phone frame, buttons, menus all drawn on Windows) showing the simulator's own display buffer (never the Mac's desktop), streamed as real hardware-encoded video at the display's rate. Input is delivered as real iOS touch, keyboard and button events over a persistent live connection. The bar is products like Parsec or Steam Remote Play, which feel native because of low latency and hardware video, not because they avoid sending pixels.

When explaining this to the user, be direct and brief; they understand it now, and long re-explanations frustrated them earlier.

---

## 4. Architecture overview

```
Windows PC                                                Mac mini
──────────                                                ────────
editor, Metro :8081 (Expo dev server),                    devbridge-agent (Node, brew service, port 7878)
Android emulator, backend                                   ├─ project mirror ~/.devbridge/projects/<id>/src
                                                            ├─ JS deps install (from lockfile)
devbridge CLI (Node)                                        ├─ native build: expo prebuild → pod install → xcodebuild
 ├─ run ios ──── HTTP: sync, build, install, launch ──────▶ ├─ simctl / devicectl: boot, install, launch, settings
 ├─ logs, sim, doctor, stream-test ─── HTTP ──────────────▶ ├─ live view: idb_companion per simulator (gRPC)
 └─ view: starts devbridge-view.exe (Rust, desktop/)        │    ├─ video_stream (H.264 from the simulator framebuffer)
      └─ native window (Direct3D, hardware H.264 decode)    │    └─ hid (touch, keys, buttons)
           ├─ WebSocket /live, direct ─────────────────────▶│
           │    ◀── H.264 frames      input events ──▶      └─ fallback view: simctl screenshots    
           └─ HTTP (fallback stream, screenshots, settings)

iOS dev build in the simulator loads JS from Metro on the PC: http://<pc-ip>:8081
```

**Language and runtime:** Node.js 20+ on both machines, ES modules, one npm package (`devbridge`) with two commands. Since 0.5.0 the Mac gets `devbridge-agent`, installed by a Homebrew formula from the packed release tgz (`packaging/homebrew/`, `install.sh`); Windows gets `devbridge` with `npm install -g .` from a checkout. Node was chosen because every Expo developer already has it on both machines, and it lets one codebase serve as both the Mac agent and the Windows client.

**Dependencies:** `tar` (sync bundles), `ws` (WebSockets), `@grpc/grpc-js` and `@grpc/proto-loader` (talking to idb_companion). Mac-side tools it shells out to: Xcode command-line tools (`xcodebuild`, `xcrun simctl`, `plutil`), CocoaPods, npm/yarn/pnpm/bun, `idb_companion` (live view), and optionally `axe` (fallback view).

---

## 5. File map

```
bin/devbridge.js            CLI entry; prints errors (and stack with DEVBRIDGE_DEBUG=1)
bin/devbridge-agent.js      Mac agent command entry (devbridge-agent)
src/cli.js                  Windows commands, argument parsing (node:util parseArgs), terminal output;
                            on the Mac the old agent commands forward to devbridge-agent until 0.6
src/agent/cli.js            devbridge-agent: serve, token, pair, status, logs; loads the others
src/agent/setup.js          devbridge-agent setup (check, ask, sudo once, fix) and doctor
src/agent/checks.js         The setup/doctor checks, as data: probe, fix commands, manual hints
src/agent/service.js        devbridge-agent install/uninstall: the non-brew LaunchAgent (com.devbridge.agent)
src/agent/clean.js          devbridge-agent clean: old builds, idle DerivedData, unavailable simulators
src/agent/awake.js          Keeps the Mac awake (caffeinate -i) while a PC is connected or a build runs
src/agent/paths.js          Log file, status file, LaunchAgent labels and folder, isMac, installedViaBrew
src/agent/runtime.js        The running agent's status file (pid, port, manager, busy, awake)
src/agent/macinfo.js        Mac probes: macOS and Xcode versions, developer dir, free disk
src/common.js               Version, ports, ignore rules, lockfile→install command table, hashing,
                            glob→regex, safe-path checks, colours, concurrency helper
src/agent/server.js         Mac HTTP server, auth, routes, sync, run pipeline, sim actions, logs,
                            fallback stream routes, WebSocket upgrade for /live, shutdown handling
src/agent/state.js          Agent home (~/.devbridge), token/port config, per-project paths and state
src/agent/exec.js           Process runner; agentEnv() fixes PATH and locale for LaunchAgent context
src/agent/sim.js            simctl wrappers: list, resolve, boot, install, launch, openurl, appearance,
                            location, push, screenshot, erase; showUI() opens Device Hub or Simulator
src/agent/build.js          Dependency install, native fingerprint, prebuild/pods/xcodebuild, build cache,
                            reading the built app's Info.plist
src/agent/screen.js         Fallback view: simctl screenshot stream hub, structural JPEG splitter,
                            coordinate mapping, input over idb_companion HID (AXe removed in 0.6)
src/agent/live.js           Live view: idb_companion lifecycle, H.264 access-unit assembly, shared
                            sessions, GOP cache, backpressure, live HID input, keyboard mapping
src/client/config.js        Windows config (%APPDATA%\devbridge\config.json: host, port, token)
src/client/http.js          HTTP client to the agent; finds the PC's own IP as seen by the Mac
src/client/sync.js          Project discovery, project id, prebuild-mode detection, file listing,
                            hash cache, manifest exchange, tar.gz upload
desktop/                    The simulator window (Rust, devbridge-view.exe): live decoder, fallback decoder,
                            input. It replaced the browser window (view.js, viewer.html), removed in 0.6
proto/idb.proto             Vendored from facebook/idb (MIT), unchanged apart from a header comment
README.md                   User-facing setup and usage documentation
```

The automated test suite is in `test/` (`npm test`). It runs the real agent against fake Mac tools in `test/fakes/`, so it works on Windows and Linux; CI also runs a macOS job that installs the Homebrew formula.

---

## 6. Phase 1: building and running native iOS dev builds from Windows

### Pairing and transport

- `devbridge-agent serve` (normally run by `brew services`) listens on `0.0.0.0:7878` over plain HTTP. On first start it generates a random token (24 bytes, base64url) and saves it in `~/.devbridge/agent.json` with mode 0600.
- `devbridge pair <mac-ip> <token>` on Windows checks `/health` and `/info`, then saves `{host, port, token}`.
- Every request except `GET /health` needs `Authorization: Bearer <token>`, compared in constant time.
- There's no TLS and no discovery: the user types the Mac's IP. Bonjour was proposed but not built.
- Only one sync or build runs at a time (a simple `busy` lock; other requests get HTTP 409).

**Why HTTP plus token rather than SSH:** SSH on Windows plus macOS Remote Login is more setup for the user, and an agent gives structured, streamable responses. The trade-off is that security is now devbridge's responsibility (section 11).

### `devbridge run ios`, step by step

1. **Find the project and Metro address (Windows).** Walk up to the nearest `package.json`. Work out the PC's IP as the Mac sees it by opening a TCP socket to the agent and reading `socket.localAddress`. Metro URL = `http://<that-ip>:8081`. Warn if Metro isn't running locally (`GET /status` should contain `packager-status:running`).
2. **Sync (Windows → Mac), one way.**
   - Project id = sanitised folder name + first 8 hex chars of SHA-1 of the lowercased absolute path.
   - Files are listed while skipping `node_modules`, `.git`, `.expo`, `.devbridge`, `.turbo`, `.next`, `coverage`, `Pods`, `.DS_Store`, `Thumbs.db`, `.gradle` and `.idea` at any depth, plus root-level `android/`, `dist/` and `web-build/`, plus patterns from an optional `.devbridgeignore`.
   - `ios/` is skipped in **prebuild mode** (no `ios/` folder, or `ios/` in `.gitignore`), and synced otherwise (**synced mode**).
   - SHA-1 hashes are cached per file by size and mtime in the Windows config folder, not in the repo.
   - `POST /sync/manifest` sends `{path: sha1}`. The Mac answers with the paths it needs: hash differs, or the file's size or mtime changed on the Mac (catches files that `expo prebuild` rewrote). The Mac also deletes files that disappeared from the manifest.
   - The needed files are sent as one gzip tar to `POST /sync/upload` and extracted with node-tar's path-traversal protection. The Mac then records new hashes and mtimes.
3. **Prepare the simulator (Mac).** Resolve the device by UDID, exact name or partial name; the default is a booted device, then the newest iPhone. Boot it if needed (`simctl boot`, then `simctl bootstatus -b`). Since 0.3.0 it does **not** open Device Hub unless `--show-mac` is passed (section 8 explains why).
4. **JS dependencies (Mac).** Pick the install command by lockfile (`bun.lock(b)`, `pnpm-lock.yaml`, `yarn.lock`, `package-lock.json`, else `npm install`). Run it only when the lockfile hash changed or `node_modules` is missing, with `CI=1`. Native binaries from Windows `node_modules` won't work on macOS, which is why dependencies are installed on the Mac.
5. **Fingerprint (Mac).** Use the project's own `@expo/fingerprint` (`createFingerprintAsync`, iOS platform). In prebuild mode it passes `ignorePaths: ['ios/**', 'android/**']`, so the Mac-generated `ios/` folder doesn't change the hash on every run. Fallback: SHA-1 over `package.json`, lockfiles, `app.json`/`app.config.*`, `eas.json`, a `plugins/` folder and (in synced mode) `ios/` without Pods, build output and xcuserdata.
6. **Build only if needed (Mac).** If `~/.devbridge/projects/<id>/builds/<hash>/*.app` exists and no `--rebuild`/`--clean` was given, reuse it. Otherwise:
   - `npx expo prebuild --platform ios --no-install [--clean]` (prebuild mode only, with `CI=1`)
   - `pod install` in `ios/`
   - `xcodebuild -workspace ios/<X>.xcworkspace -scheme <X> -configuration Debug -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' -derivedDataPath <project>/DerivedData ARCHS=<arm64|x86_64> ONLY_ACTIVE_ARCH=NO COMPILER_INDEX_STORE_ENABLE=NO build`
   - Environment: `SKIP_BUNDLING=1` (don't embed JS; Metro on Windows serves it) and `RCT_NO_LAUNCH_PACKAGER=1` (don't start a Metro on the Mac). Index store is disabled to save time and disk on a small Mac.
   - The `.app` is copied into the build cache; only the 3 most recent builds per project are kept.
7. **Install and launch (Mac).** Read `Info.plist` with `plutil -convert json` to get the bundle id, executable name and URL schemes. `simctl terminate`, then `simctl install`. Check that the Mac can reach Metro on the PC (`/status`) and warn about Windows Firewall if not. If the app has an `exp+<slug>` scheme (expo-dev-client), open `exp+<slug>://expo-development-client/?url=<encoded metro url>`; otherwise `simctl launch`.
8. **Progress output.** The Mac streams NDJSON events to the CLI and writes a full log per run under `projects/<id>/logs/`. The CLI shows step headers and important lines (errors, `** BUILD`, CocoaPods `[!]`); `--verbose` shows everything. On failure it prints the error, the last lines and the Mac log path.

**Why `xcodebuild` directly instead of `npx expo run:ios`:** Xcode 27 removed Simulator.app, which broke older Expo CLIs that looked for it. Running xcodebuild directly also gives control over the flags that keep the Mac's load down (no bundling, no packager, no index store).

### Other Phase 1 commands

- **`devbridge run android`:** runs `npx expo run:android` locally on Windows.
- **`devbridge devices`:** lists simulators.
- **`devbridge sim <action>`:** `boot`, `shutdown`, `erase`, `show`, `dark`, `light`, `url <link>`, `location <lat,lon|clear>`, `push [payload.json]` (uses the last-run bundle id), `screenshot [file]`.
- **`devbridge logs [--all]`:** `simctl spawn <udid> log stream --style compact`, filtered by default to `process == "<CFBundleExecutable>"` from the last run.
- **`devbridge doctor`:** checks pairing, agent version, macOS, Xcode, Device Hub presence, CocoaPods, idb_companion, whether Device Hub/Simulator is open, Node, RAM (warns at ≤8 GB), free disk (warns under 25 GB, a likely cause of the original freezes), local Metro, Metro reachability from the Mac (prints the Windows Firewall command if it fails), and project mode.
- **On the Mac, `devbridge-agent`:** `setup` and `doctor` (check and fix Xcode, the runtime, CocoaPods, idb_companion, the service), `status`, `pair` and `token` (reprint the pairing command), `serve`, `install`/`uninstall` (a LaunchAgent without Homebrew), `logs` and `clean`. The old `devbridge agent`, `install-agent`, `uninstall-agent` and `token` forward to it on the Mac until 0.6.
- **`sync`:** syncs without building.

### Why it runs as a LaunchAgent

The agent runs as a LaunchAgent, not a system LaunchDaemon: `homebrew.mxcl.devbridge-agent` from the formula's `service` block (`brew services start devbridge-agent`), or `com.devbridge.agent` from `devbridge-agent install` without Homebrew. Both use `KeepAlive {SuccessfulExit: false}`, `ProcessType Interactive` and the log at `~/Library/Logs/devbridge-agent.log`. The simulator needs the user's GUI session, and code signing needs the user's login keychain. `agentEnv()` in `exec.js` puts `DEVBRIDGE_EXTRA_PATH`, `agent.json` `extraPath`, the Homebrew paths and Node's folder first on PATH and sets `LANG=en_US.UTF-8`, which CocoaPods requires. Only one agent runs: a second `serve` exits when one answers `/health`, and `install` refuses when Homebrew manages the agent.

---

## 7. The Expo model the product relies on

- **Expo Go vs development builds.** Expo Go is a prebuilt App Store app with a fixed set of native modules. A development build is the user's own app compiled with Xcode, including `expo-dev-client` and whatever native modules the project uses. Most of the user's apps need development builds.
- **Native code vs JS.** A development build's native shell is compiled once. Its JavaScript always comes from Metro over HTTP, and Fast Refresh keeps that connection open. So the native build happens on the Mac, but the dev server runs on Windows: `npx expo start --dev-client`. Pressing `i` in Metro doesn't work on Windows; `devbridge run ios` replaces it.
- **When a rebuild is needed:** only when native things change (native packages, config plugins, native `app.json` settings, Expo SDK upgrades). That's exactly what the fingerprint detects.
- **Backends:** `localhost` inside the iOS simulator means the Mac, not the PC. The app must call the PC's IP (for example via `EXPO_PUBLIC_API_URL`). Android emulators use `10.0.2.2` or `adb reverse`.
- **Windows Firewall** must allow inbound TCP 8081 (and any backend port) on the Private profile. Creating the rule needs an admin PowerShell; the user hit "Access is denied" without one.

---

## 8. Phase 2: the simulator window on Windows

`devbridge view [--device <name>] [--quality sharp|balanced|light] [--port N]`.

### The Windows side

**Since 0.6 this browser window is gone.** `devbridge view` starts the native window, `devbridge-view.exe` (Rust, `desktop/`), which connects to the agent directly and decodes with Windows' hardware decoder. `--no-open` and `--browser` were removed. The rest of this section describes the 0.3 browser window.

- The CLI starts a local HTTP server on `127.0.0.1` (random port) with a random session key. It serves `viewer.html` and proxies a fixed allowlist of `/api/*` calls to the Mac, adding the pairing token. The page never sees the token.
- Requests must carry the session key (`x-devbridge-key` header or `k` query parameter), which stops other local programs and web pages from driving the simulator.
- It opens the page as a chromeless app window: `start "" msedge --app=<url> --window-size=460,960`, then Chrome, then the default browser.
- **Why a browser app window and not WinUI/Tauri:** it could be built and partly tested without a Windows machine, it gets WebCodecs hardware video decoding for free, and it looks like a normal app window. A packaged app (Tauri with WebView2, which has the same capabilities) is a natural next step.

### Live mode (0.3.0, the main path): idb_companion

**Why idb_companion:**
- Meta's idb, and its FBSimulatorControl framework, is the best-maintained public body of knowledge about simulator internals, and it supports Xcode 27.
- Its README says a booted simulator's screen is available as an IOSurface-backed framebuffer, which it encodes with VideoToolbox. By default it sends frames only when the screen changes.
- Its HID layer uses the reverse-engineered Indigo protocol on older Xcodes and the `dtuhidd` XPC service on Xcode 27. That's because Xcode 27 drops Indigo button and keyboard events and delivers Indigo touch unreliably, which matches touch failures other tools reported on iOS 27.
- Its Swift libraries change often, but **its gRPC interface is described as the project's compatibility boundary**. Linking the Swift libraries would mean writing uncompilable-here code against a moving API, so devbridge talks gRPC to the prebuilt `idb_companion` (`brew install facebook/fb/idb-companion`). That gives Xcode 26 and 27 support without version-specific devbridge code.

**Two facts learned from idb's documentation and another project (umide):**
- **A simulator shown in Device Hub or Simulator.app has its framebuffer taken by that app**, so other processes get no picture. devbridge therefore no longer opens Device Hub. The live session checks `pgrep -x DeviceHub`/`Simulator` and warns in the window if no frames arrive within 6 seconds while one is open.
- **A plain `simctl boot` may leave the simulator without a rendering surface** for idb's capture. devbridge therefore boots with `idb_companion --boot <udid>` first (180 s timeout) and falls back to `simctl boot`. Whether a companion-booted simulator stays alive after that process exits is **unverified** (section 13).

**Companion lifecycle (`live.js`):**
- One `idb_companion --udid <udid> --grpc-port <free port>` per simulator, started on first viewer and launched with `agentEnv()`.
- Readiness: poll the `describe` RPC (3 s deadline each) for up to 45 s. `describe` returns `screen_dimensions` (pixels, density, points). Startup fails clearly if the process exits early, and the last 2000 characters of its output are kept for error messages.
- The companion is killed 30 s after the last viewer leaves, on agent SIGTERM/SIGINT/SIGHUP, and on startup failure. A companion crash notifies viewers and retries after 2 s.
- Detection uses `command -v idb_companion` inside `agentEnv()`; only a positive result is cached, so installing it later works without restarting the agent.

**Video pipeline:**
- gRPC `video_stream` (bidirectional). Request: `start { fps: 0, format: H264, scale_factor, avg_bitrate, key_frame_rate: 2 }`. `fps: 0` should mean the display's own rate or change-driven frames (based on proto comments; unverified).
- Quality presets: `sharp` = scale 1.0 at 14 Mbit/s; `balanced` (default) = 0.75 at 8 Mbit/s; `light` = 0.5 at 4 Mbit/s. One stream per simulator, shared by all viewers; a viewer asking for a different quality restarts the stream ("last wins").
- Responses carry `payload.data` (H.264 Annex B) or `log_output`, which is logged.
- **`AnnexBAssembler`** finds start codes, extracts NAL units, and groups them into access units (frames). A new frame starts at AUD/SPS/PPS/SEI, or at a slice NAL whose `first_mb_in_slice` is 0, once the current frame already has a slice. SPS/PPS are held until their slice arrives. It **flushes 4 ms after data stops**, which assumes the companion sends whole frames per message (VideoToolbox outputs whole samples). Without the flush, a static screen would hold back the last frame until the next change. If the companion ever splits a frame across messages with a gap over 4 ms, frames would be corrupted. That's a known assumption to verify.
- **Frame message to viewers:** 1 byte (1 = keyframe/IDR, 0 = delta) + Annex B access unit.
- **GOP cache:** frames since the last keyframe (up to 48 MB) are replayed to newly joining viewers, so they start on a keyframe with the current picture, not garbage.
- **Backpressure:** if a viewer's WebSocket buffer exceeds 6 MB, it skips frames until the next keyframe instead of lagging further behind. With keyframes every 2 s, that's the worst-case recovery time.

**Input pipeline:**
- The window sends JSON over the same WebSocket.
- **Touch:** `{t:'touch', p:'down'|'move'|'up', x, y}` with x/y normalised 0–1. The Mac multiplies by the screen size in points; the proto documents points as the coordinate space for tap/swipe. The companion reports portrait points, so the window sends `{t:'orientation', landscape}` when the decoded frame's aspect changes and the Mac swaps width/height.
- **One gRPC `hid` client stream per gesture:** `down` opens the stream and writes a touch DOWN; each `move` writes another touch DOWN at the new point (idb's own swipe implementation represents moves as repeated DOWN events); `up` writes UP and ends the stream. Moves are coalesced to one per display refresh (`requestAnimationFrame`). If the window closes mid-gesture, the Mac lifts the finger.
  - **Why per gesture:** if the companion processes events as they arrive, the drag is live. If it buffers until the stream ends, the gesture still completes correctly on release. Testing confirmed devbridge sends moves live (≈60 ms apart as sent); whether the real companion acts on them live is **unverified**.
- **Scroll (mouse wheel):** deltas accumulated for 50 ms, converted to points; the Mac sends down, 6 interpolated moves 12 ms apart, then up, clamped to 45% of the screen.
- **Buttons:** `HOME`, `LOCK`, `SIDE_BUTTON`, `SIRI`, `VOLUME_UP`, `VOLUME_DOWN`, `APPLE_PAY` (from the proto). A side button held over 600 ms sends a long hold (Siri).
- **Keys:** the window maps `KeyboardEvent.code` to HID usage codes (letters 4–29, digits 30–39, Enter 40, Esc 41, Backspace 42, Tab 43, Space 44, punctuation, arrows 79–82, Home/End/PageUp/PageDown/Delete). Each keydown becomes one gRPC call: modifier downs, key down, key up, modifier ups. **Ctrl is sent as Command** (`meta`) so Ctrl+A/C/Z behave like on a Mac. Reserved shortcuts: Ctrl+Shift+H (Home), Ctrl+S (screenshot of the canvas), Ctrl+V (paste).
- **Text (paste):** converted on the Mac to key presses using a US layout table (letters, digits, shifted symbols, newline, tab). Characters outside the table are skipped, with a warning.
- Every HID error is logged and sent to the window as a toast.

**Window decoding (`viewer.html`, the 0.3 browser window; removed in 0.6):**
- `VideoDecoder` (WebCodecs) configured from the keyframe's SPS: codec string `avc1.PPCCLL` from profile, constraints and level; **no `description`, so the decoder expects Annex B**; `optimizeForLatency: true`; `hardwareAcceleration: 'prefer-hardware'`. Each frame is drawn to a canvas in a CSS phone frame sized to the frame's aspect.
- If the decode queue exceeds 6, deltas are dropped until the next keyframe.
- Three decoder errors in a row, or a `fatal` message, or a WebSocket that never opens, switches the window to fallback mode with a toast explaining why. Browsers without WebCodecs go straight to fallback.
- The footer shows the mode badge (Live/Fallback), frames per second and a smoothed decode time (enqueue to output).
- Light/dark theming follows Windows settings.

**WebSocket protocol (`/live?device=&quality=` on the agent, relayed through `/api/live?k=` on Windows):**

| Direction | Message | Meaning |
|---|---|---|
| Mac → window (text) | `status {msg}` | Progress, such as "Starting idb_companion…" |
| | `info {device, udid, quality, points{w,h}, pixels{w,h}, density}` | Screen geometry |
| | `warn {msg}` | Non-fatal problem, such as no picture or a video restart |
| | `error {msg}` | An input or command failed |
| | `fatal {msg}` | Live view impossible (window switches to fallback) |
| Mac → window (binary) | `[1\|0] + Annex B frame` | Video |
| window → Mac (text) | `touch`, `scroll`, `button`, `key`, `text`, `orientation` | Input, as described above |

### Fallback mode: AXe and screenshots (`screen.js`)

This was the first viewer (0.2.x), kept as an automatic fallback. **Since 0.6 AXe is gone:** the fallback streams simctl screenshots only, and its input goes through idb_companion's HID service like the live view. The notes below are the history.

- **Video:** `axe stream-video --udid <u> --fps 30 --format mjpeg`, split into JPEGs and re-served to the window as `multipart/x-mixed-replace` with `Content-Length` per part. The window parses parts by `Content-Length` and decodes with `createImageBitmap`, falling back to an `<img>` decode.
- **Watchdog:** if AXe sends no frames for 8 s, it's force-killed (SIGTERM, then SIGKILL after 1.5 s) and the stream switches to `simctl io screenshot --type=jpeg` in a loop, capped at about 6 fps.
- **Input:** one `axe` process per event (`tap`, `touch --down --up --delay` for long press, `swipe` with duration, `button`, `type`, `key`), queued per device. Coordinates come from `axe describe-ui` (largest frame) or a scale guess from the frame size.
- **Why it was unusable:** AXe's stream is screenshot-based; it reported about 11.6 fps on the user's Mac, with each frame a full-size JPEG of about half a megabyte. Every input started a new process (plus a simulator list call), costing hundreds of milliseconds. And drags could only be sent as one swipe after release, because AXe can't move a finger that's already down.
- **Two bugs found and fixed on the way:**
  - **JPEG thumbnails (0.2.2):** AXe's JPEGs contain an embedded thumbnail with its own end-of-image marker. The original splitter cut every frame at the thumbnail's marker, producing hundreds of "frames" that were all broken. The window showed nothing while the screenshot button worked. Fixed with a splitter that walks JPEG segment lengths (skipping APP segments) and scans the scan data for the real EOI. Verified against synthetic thumbnail frames and progressive JPEGs.
  - **Hung processes (0.2.1):** a hung AXe ignored SIGTERM, which blocked the fallback until it exited. Fixed with force-kill and an immediate fallback start. Streams are also stopped on agent shutdown so nothing keeps eating the Mac's resources.
- **`devbridge stream-test`** checks the fallback stream from the terminal (frames received, fps, first-frame time, size, the Mac's last error). It predates live mode and **doesn't test the live WebSocket path yet**.

---

## 9. Designed but not built: archive and distribution

This was one of the user's two core needs and was designed early but never implemented. The intended design:

- **Archive:** `xcodebuild archive -workspace … -scheme … -configuration Release -destination 'generic/platform=iOS' -archivePath …`, run as a job on the Mac with streamed logs, from a commit (git) rather than a working tree for reproducibility.
- **Export:** `xcodebuild -exportArchive -archivePath … -exportOptionsPlist … -exportPath …`. The `ExportOptions.plist` `method` decides App Store Connect, ad hoc (release-testing), enterprise or debugging builds.
- **Upload:** `destination = upload` in ExportOptions (uploads directly, no local IPA), or `xcrun altool --upload-app` with an App Store Connect API key. altool was deprecated for notarization but is still used for uploading. There have been reports that `destination=upload` and automatic build numbering only worked with an Apple ID signed into Xcode; verify, and fall back to altool.
- **Signing:** automatic signing with `-allowProvisioningUpdates` plus `-authenticationKeyPath/-authenticationKeyID/-authenticationKeyIssuerID`, so profiles are fetched without opening Xcode. Signing from a background process fails with errors like `errSecInternalComponent` unless the login keychain is unlocked and key access allows `codesign`. The LaunchAgent design (user session) is a prerequisite; a dedicated keychain may be needed.
- **Build numbers:** App Store Connect rejects build numbers that aren't strictly greater than previous uploads for that version. Read the latest from the App Store Connect API and increment automatically.
- **Windows UI:** a Release screen (scheme/configuration, method, live log, validate, upload, processing status, ad hoc IPA download). TestFlight groups and testers can be managed straight from Windows via the App Store Connect REST API.
- **Alternatives:** EAS Build and EAS Submit (cloud) for users who'd rather not build on the Mac.

---

## 10. When it works and when it doesn't

### It works when

- Both machines are on the same network (wired is best), the agent is running in a logged-in Mac session, and the PC is paired.
- Windows Firewall allows port 8081 (and backend ports) on a Private network, and Metro is running with `--dev-client`.
- The project uses `expo-dev-client`, so the `exp+<slug>` deep link exists. Without it, the app is launched without a Metro URL, with a warning.
- Xcode, an iOS runtime and CocoaPods are installed on the Mac, and prebuild can run non-interactively (for example, a bundle identifier is set in the app config).
- For live view: `idb_companion` is installed and compatible with the installed Xcode, **Device Hub/Simulator.app is closed on the Mac**, and the window runs in Edge or Chrome with WebCodecs and H.264 support.

### It doesn't work, or degrades, when

| Situation | What happens |
|---|---|
| Firewall blocks 8081 or the network is Public | App opens on the dev-client launcher; `doctor` reports the Mac can't reach Metro |
| Mac logged out, or asleep | Agent unreachable or simulator unavailable |
| Device Hub/Simulator open on the Mac showing the simulator | Live view gets no picture (warning after 6 s) |
| idb_companion missing or incompatible with Xcode | Window falls back to simctl screenshots, view-only (input needs idb_companion) |
| Low disk on the Mac (under ~25 GB) | macOS can swap badly and freeze; `doctor` warns |
| Prebuild needs interactive input | Fails under `CI=1`; the error appears in the run output |
| CocoaPods/Ruby issues (rbenv/asdf) | Add `extraPath` to `~/.devbridge/agent.json` and restart the service |
| Non-US keyboard layouts, emoji, non-ASCII paste | Characters outside the US table are skipped |
| Pinch, rotate or other multi-finger gestures | Not supported |
| Device rotation | No control from the window; coordinate swap only follows the frame's aspect |
| Internet access without a VPN | Not supported; plain HTTP/WS must not be exposed publicly |
| Physical iPhones | Not supported |
| Several Macs | Not supported; one paired Mac per Windows config |

---

## 11. Security model

- Bearer token over plain HTTP/WS on the LAN. Traffic is **not encrypted**; anyone on the network can sniff the token and video. The agent accepts source code and builds it, so it's effectively remote code execution for whoever holds the token.
- Protections in place: constant-time token comparison; project ids restricted to `[A-Za-z0-9._-]`; relative-path validation for sync; node-tar extraction without absolute or `..` paths; one job at a time; `/probe` only allows http(s) URLs; the local viewer binds to 127.0.0.1 with a per-session key and an API allowlist; the token never reaches the browser.
- Not done: TLS or mutual TLS, token rotation, pairing by short code, rate limiting, per-client permissions, audit log. For internet use, the recommendation is Tailscale or WireGuard, never port forwarding.
- Licensing notes: idb is MIT and the proto is vendored with attribution. Using one's own Mac remotely is fine; offering Macs to others has Apple macOS licence implications to review.

---

## 12. What has been verified, and how

**On the user's real hardware (Xcode 27, iOS 26.5 iPhone 17 Pro runtime, Windows PC):**
- Pairing, sync, native builds, install and launch, Metro on Windows serving the simulator app, native logs streamed to Windows.
- Windows Firewall setup (after using an admin PowerShell).
- The AXe fallback viewer showing a picture after the 0.2.2 JPEG fix; the user judged it flickering and unusable.

**Only with fakes on Linux:**
- Sync: initial, unchanged, changed, added and deleted files; ignore rules; `.devbridgeignore`.
- Run pipeline: the order and arguments of prebuild, pod and xcodebuild; build cache reuse across simulators; rebuild after an `app.json` change; the Metro probe; failure output.
- Fallback stream: about 22 fps through the proxy; thumbnail-JPEG splitting; watchdog fallback; cleanup.
- Live view against a fake gRPC companion built from the real proto, streaming real libx264 Annex B video (402×874, 60 fps, keyframe every 60 frames, with AUD NALs):
  - The first frame delivered is a keyframe, and the SPS-derived codec string is correct (`avc1.64001f`).
  - A second viewer joining mid-GOP starts on a keyframe.
  - A drag's moves reach the companion live, about 60 ms apart as sent.
  - Points are converted correctly (0.5 × 402 = 201).
  - Shift+A, typed text ("Hi!" → the correct shifted codes), buttons and scrolls all map correctly; an invalid button is rejected.
  - "idb_companion missing" produces a `fatal` message, and the WebSocket closes with code 1011.
  - The companion is killed when the agent stops.
- **Never executed:** `viewer.html` in a real browser; the WebCodecs decode path; Edge app-window launching (all three removed in 0.6 with the browser window); the real `idb_companion`; the real AXe; real `xcrun`/`xcodebuild` beyond what the user ran.

The fake harness (scripts under `/home/claude/t` in the original session) **wasn't shipped**. Rebuilding it as a proper test suite is recommended (section 14).

---

## 13. Open questions to answer first, on the real Mac

1. Does `brew install facebook/fb/idb-companion` install a build that works with Xcode 27 (and 26)? Which version?
2. Does `idb_companion --boot <udid>` boot headlessly and exit, leaving the simulator running? Or does the simulator's lifetime depend on that process? Are there flags (such as headless options) needed?
3. With Device Hub closed, does `video_stream` H.264 deliver frames from a companion-booted simulator? From a `simctl`-booted one?
4. Does the companion send one whole frame per gRPC message? (The 4 ms flush assumes it does.)
5. What does `fps: 0` actually do: change-driven, the display rate, or nothing?
6. Does the companion's `hid` handler act on events as they arrive within a stream (live drag), or only when the stream ends?
7. Are touch coordinates in points for both the Indigo (Xcode 26) and `dtuhidd` (Xcode 27) transports? Do landscape coordinates need rotating?
8. Real latency and frame rate in the footer for `sharp`, `balanced` and `light`, over Wi-Fi and wired.
9. Does Edge on the user's Radeon hardware-decode the H.264 stream at the simulator's full portrait resolution (1206×2622 needs H.264 level 5.1)?
10. Is the hardware keyboard setting in the simulator needed for HID key events to type into fields?

---

## 14. Suggested directions for the product

These are suggestions to evaluate, not commitments.

**Reliability and verification**
- Extend `stream-test` to the live path: open the WebSocket, count keyframes and deltas, measure first-frame time, and send a test tap.
- Add a `devbridge doctor --live` that runs questions 1–7 from section 13 automatically and prints a report the user can paste.
- Build a real test suite from the fake-tool approach: fake `xcrun`/`xcodebuild`/`pod`/`npx`/`plutil`/`axe`, plus a fake gRPC companion serving ffmpeg-generated H.264. Run it in CI on Linux, with an optional macOS CI job that boots a real simulator.

**Live view quality**
- Measure end-to-end latency, for example by flashing a pixel on tap and timing it.
- Consider HEVC where Windows supports it, adaptive bitrate from the buffered amount, and rendering through WebGL or `VideoFrame` timing to avoid jitter.
- Two-finger gestures: the proto has `HIDPinch` (center, scale, duration, radius); map Ctrl+wheel or Alt+drag to pinch. True two-finger touch exists inside idb's Swift layer but not in the gRPC proto.
- Device rotation via `set_orientation` (proto), a rotate button, and correct coordinate mapping in landscape.
- Proper bezels per device model (drawn, not Apple artwork), notch/Dynamic Island cutouts, and a keyboard layout setting.

**Packaging and UX**
- A packaged Windows app (Tauri/WebView2 or WinUI 3) with a tray icon, auto-start, and device and build status. Replace the terminal-bound `devbridge view`.
- A one-command Mac installer that checks and installs Xcode CLI tools, CocoaPods, idb_companion and Node, and sets up the LaunchAgent. (Done in 0.5.0: the brew formula, `install.sh` and `devbridge-agent setup`; installing Xcode itself is still manual.)
- Bonjour/mDNS discovery and pairing by short code instead of typing IP and token.
- Watch mode, so syncing happens continuously instead of only on `run ios`.
- Integration with editors (a VS Code extension with Run on iOS, logs and simulator panel).

**Missing features**
- Archive, export and upload (section 9), with a release screen.
- Physical iPhones (devicectl for screen/apps/logs; touch needs something like WebDriverAgent).
- Internet access over Tailscale, with TLS/mTLS for the agent.
- Multiple Macs, and several users on one Mac.

**Hardening**
- TLS or mutual TLS, token rotation, and safer handling of the build-anything nature of the agent.
- Structured logging with log levels, and a support bundle command that collects logs and versions.

---

## 15. Glossary

- **Agent:** the devbridge process on the Mac (`devbridge-agent serve`, normally run by `brew services`).
- **Prebuild mode / CNG:** Expo's Continuous Native Generation; `ios/` is generated by `expo prebuild` (on the Mac here) rather than committed.
- **Fingerprint:** a hash of everything affecting the native binary; decides whether to rebuild.
- **Device Hub:** Xcode 27's replacement for Simulator.app (`com.apple.dt.Devices`).
- **idb / idb_companion:** Meta's iOS automation tool; the companion is its macOS gRPC server.
- **AXe:** an open-source simulator automation CLI built on idb's frameworks; used for the fallback view until 0.6.
- **Indigo / dtuhidd:** the two simulator input paths; Indigo before Xcode 27, `dtuhidd` from Xcode 27.
- **Annex B, NAL, access unit, IDR, SPS/PPS, GOP:** H.264 byte-stream format and its parts: start-code-delimited units, a whole frame, a keyframe, the stream parameter sets, and the frames from one keyframe to the next.
- **WebCodecs:** the browser API for hardware video decoding (`VideoDecoder`).
