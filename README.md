# devbridge

Work on your Expo app from a Windows PC and run it on the iOS Simulator of a Mac on your network, without leaving Windows. The Mac only runs the simulator and the occasional native build. Metro, the Android emulator, your backend and your editor stay on the PC.

```
Windows PC                                   Mac
──────────                                   ───
editor, Metro :8081, Android emulator,       devbridge agent :7878
backend                                        ├─ synced copy of your project
                                               ├─ npm/yarn/pnpm install (when lockfile changes)
devbridge run ios ──── sync changed files ──▶  ├─ expo prebuild + pod install + xcodebuild
                 ◀──── live build output ────  │    (only when native code changes)
                                               ├─ install + launch in the simulator
iOS app loads JS from Metro on the PC ◀──────  └─ dev client opens http://<pc-ip>:8081
```

## How it decides when to build

Every run computes a fingerprint of everything that affects the native binary, using Expo's `@expo/fingerprint` from your project when it's installed. If the fingerprint matches a cached build, the app is reinstalled in seconds with no Xcode work. Adding a native package, changing a config plugin or upgrading the Expo SDK changes the fingerprint and triggers a build. JS changes never need a build: Fast Refresh pushes them from Metro on the PC.

The Mac keeps the last three builds per project.

## Requirements

On the Mac:

- Xcode with an iOS simulator runtime (Xcode 26 or 27; Device Hub is supported)
- Node.js 20 or newer
- CocoaPods (`brew install cocoapods`)
- idb_companion for the real-time simulator window (`brew install facebook/fb/idb-companion`)
- Optional: AXe as a slower fallback for the window (`brew install cameroncooke/axe/axe`)
- Remote Login does not need to be enabled; the agent uses its own port

On the Windows PC:

- Node.js 20 or newer
- Your Expo project using `expo-dev-client`
- Both machines on the same network (wired is best)

## Setup

### 1. Install devbridge on both machines

Copy this folder to each machine, then inside it run:

```bash
npm install
npm install -g .
```

### 2. Start the agent on the Mac

Try it in a terminal first:

```bash
devbridge agent
```

Once it works, run it in the background at login instead:

```bash
devbridge install-agent
```

Both commands print a pairing command with the Mac's IP address and a secret token. Run `devbridge token` to see it again. The token is stored in `~/.devbridge/agent.json`.

The agent runs as a LaunchAgent inside your logged-in user session, not as a system daemon. That's deliberate: the simulator and code signing both need your session. Keep the Mac logged in (the screen can be locked or off).

### 3. Pair from Windows

```powershell
devbridge pair 192.168.1.20 <token>
```

The Mac works with one PC at a time: the one that paired last. Other PCs are refused even with the token. Pairing a different PC moves the Mac to it, unless the current PC is connected right now; then add `--force` to take over, and the old PC is disconnected with a message. `devbridge token` on the Mac shows which PC is paired.

While `devbridge view`, `run ios`, `logs` or `stream-test` runs, the PC and the Mac exchange a heartbeat every second. If either side stops answering (cable pulled, Wi-Fi dropped, the Mac asleep, the agent stopped), the other notices within about 3 seconds. The window dims and says so, then reconnects by itself when the Mac is back. Terminal commands stop with an error. The Mac ends anything it was running for the PC, such as live views and log streams, but a native build in progress finishes and is cached.

### 4. Allow Metro through Windows Firewall

The iOS app on the Mac loads its JavaScript from Metro on your PC, so Windows must accept connections on port 8081. In PowerShell as administrator:

```powershell
New-NetFirewallRule -DisplayName "Metro 8081" -Direction Inbound -Protocol TCP -LocalPort 8081 -Action Allow -Profile Private
```

Make sure your network is set to Private in Windows settings.

### 5. Check everything

```powershell
cd path\to\your-expo-app
npx expo start --dev-client
# in a second terminal:
devbridge doctor
```

## Daily use

```powershell
npx expo start --dev-client      # terminal 1: Metro for both platforms
devbridge run ios                # terminal 2: iOS on the Mac's simulator
devbridge run android            # or press "a" in the Metro terminal
```

The first `run ios` does a full native build and can take several minutes on a base Mac mini. Later runs skip the build unless native code changed.

Useful options:

| Command | What it does |
|---|---|
| `devbridge run ios --device "iPhone 16e"` | Pick a simulator by name, partial name or UDID |
| `devbridge run ios --rebuild` | Force a native build |
| `devbridge run ios --clean` | Regenerate `ios/` and wipe the Xcode build folder |
| `devbridge run ios --verbose` | Show the full build output |
| `devbridge run ios --metro-host 192.168.1.30` | Override the PC address the Mac uses for Metro |
| `devbridge devices` | List simulators on the Mac |
| `devbridge sim dark` / `light` | Switch appearance |
| `devbridge sim url myapp://profile/42` | Open a deep link |
| `devbridge sim location 37.33,-122.01` | Set the simulated location (`clear` to reset) |
| `devbridge sim push payload.json` | Send a push notification to your app |
| `devbridge sim screenshot` | Save a screenshot on the PC |
| `devbridge sim erase` | Reset the simulator to factory state |
| `devbridge logs` | Stream your app's native logs (`--all` for everything) |

JS `console.log` output appears in the Metro terminal as usual.

## The simulator window

```powershell
devbridge view
devbridge view --device "iPhone 16e"
devbridge view --quality sharp
```

This opens the simulator in its own window on your PC, inside a phone frame with working hardware buttons, a device picker, and buttons for Home, rotation, dark mode, screenshots and screen recording.

The window is a native Windows app (`desktop/`, written in Rust). Each window shows one simulator, and all windows share one connection to the Mac. The terminal isn't needed once a window is open.

- `devbridge view` brings your most recently used window to the front, or opens one.
- `devbridge view --device "iPhone 16e"` brings that device's window to the front if it's open. If not, it asks whether to switch your most recent window to it (which shuts that window's simulator down on the Mac) or open a new window. `--new-window` and `--replace` answer for you.
- Picking a different device in a window's device list asks the same question in a popup. Picking one that's already open in another window brings that window forward. It decodes the video with Windows' hardware decoder straight into the GPU and draws with Direct3D, so it uses very little CPU.

Build it once on the PC (needs [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools):

```powershell
cd desktop
cargo build --release
```

Until it's built, `devbridge view` falls back to the older browser window (Edge or Chrome in app mode). `devbridge view --browser` always uses the browser window.

### How it works

On the Mac, devbridge starts Meta's `idb_companion` for the simulator you open. The companion reads the simulator's own screen and encodes it with the Mac's hardware H.264 encoder, sending a frame only when the screen changes. Your PC decodes it with its GPU's hardware decoder. One connection carries the video one way and your input the other way, as it happens: a drag moves the iOS finger while you move the mouse.

idb_companion handles the differences between Xcode versions itself (it uses the Indigo input path on Xcode 26 and the newer `dtuhidd` service on Xcode 27), so devbridge works the same on both.

**Close Device Hub (Xcode 27) or Simulator (Xcode 26) on the Mac while you use the window.** When either app shows a simulator, it takes that simulator's screen and the window gets no picture. `devbridge run ios` no longer opens them; add `--show-mac` if you want it to.

### Using it

| On Windows | In the simulator |
|---|---|
| Click | Tap |
| Click and hold | Long press |
| Drag | A finger that follows your mouse live (scrolling, sliders, maps, swipe-back) |
| Mouse wheel or touchpad scroll | A short scroll gesture |
| Typing | Hardware keyboard input, including Shift, Backspace, Enter, Tab and arrows |
| Ctrl + key | Command + key in iOS (Ctrl+A select all, Ctrl+C copy, Ctrl+Z undo) |
| Ctrl+V | Pastes your Windows clipboard text in iOS |
| Ctrl+Shift+H | Home |
| Ctrl+S | Screenshot to your Downloads folder |
| Rotate button | Turns the device left; right-click turns it right |
| Record button | Records the screen; click again to stop and save an MP4 to your Downloads folder |
| Left edge of the frame | Volume up and down |
| Right edge of the frame | Side button (hold for Siri) |

The clipboard works both ways. Ctrl+V puts your Windows clipboard on the simulator's pasteboard and pastes it, so any text works, not just what a US keyboard can type. Text you copy in iOS (Ctrl+C, Ctrl+X, or iOS's own Copy menu) is on the Windows clipboard by the time you switch to another app. Only new iOS copies come across, so whatever you copy in Windows meanwhile isn't overwritten.

A recording is made on the Mac and saved on the PC when you stop it. One left running stops by itself after 15 minutes. Closing the window or switching it to another device stops and saves it, unless it was the last window.

The footer shows the mode (Live or Fallback), the frame rate and the decode time, and the recording time while you record.

Quality presets trade sharpness for bandwidth and Mac load: `sharp` is full resolution at about 14 Mbit/s, `balanced` (the default) is 75% resolution at about 8 Mbit/s, and `light` is half resolution at about 4 Mbit/s for Wi-Fi or a busy Mac.

Several windows can watch the same simulator; they share one stream. The companion stops 30 seconds after the last window closes, so it doesn't use the Mac's resources when you're not looking.

### Fallback mode

If idb_companion isn't installed or can't start, the window switches to the older AXe mode automatically and says why. That mode is much slower: around 10 frames per second, and drags are sent as one swipe when you release the mouse.

Current limits in live mode: pinch and other two-finger gestures aren't supported yet, and typing uses a US keyboard layout.

## Your backend

`localhost` inside the iOS simulator means the Mac, not your PC. Point the app at the PC's address instead, for example with an environment variable in `.env`:

```
EXPO_PUBLIC_API_URL=http://192.168.1.30:3000
```

Allow that port through Windows Firewall the same way as Metro. On the Android emulator, use `http://10.0.2.2:3000` or `adb reverse tcp:3000 tcp:3000`.

## What gets synced

Your project folder is mirrored one way, PC to Mac, and only changed files are sent. These are never synced: `node_modules`, `.git`, `.expo`, `Pods`, and the root `android/`, `dist/` and `web-build/` folders. Dependencies are installed on the Mac from your lockfile, because native binaries built on Windows don't work on macOS.

The `ios/` folder is handled in one of two ways:

- **Prebuild mode** (the usual Expo setup): if your project has no `ios/` folder, or `ios/` is in `.gitignore`, the Mac generates it with `expo prebuild`.
- **Synced mode**: if your project has an `ios/` folder that you commit, it's synced from the PC and prebuild is skipped.

To skip more files, add a `.devbridgeignore` file at the project root with one pattern per line (`*.mp4`, `/scripts/large-data`, `docs/`).

## Troubleshooting

**The window stays on "waiting for the screen" in live mode.** Quit Device Hub or Simulator on the Mac; the window also tells you when it detects one of them. If that's not it, check `~/Library/Logs/devbridge-agent.log` on the Mac for lines starting with `live:`, which include idb_companion's own messages.

**Touches don't land.** Make sure the Mac's agent and idb_companion are up to date (`brew upgrade idb-companion`), since Xcode releases change the input path. The agent log records each HID error.

**The simulator window says "view only".** AXe isn't installed on the Mac, or the agent can't find it. Install it with `brew install cameroncooke/axe/axe`, then restart the agent (`devbridge install-agent` again).

**The window shows no picture.** Run `devbridge stream-test` on Windows. It checks the live stream without the window and prints what the Mac reports. If AXe starts but sends no frames, the agent switches to slower simctl screenshots after 8 seconds, so you still get a picture (touch keeps using AXe). The Mac logs every stream event to `~/Library/Logs/devbridge-agent.log`.

**The window stays on "Connecting".** Run `devbridge doctor`, and make sure you're logged in on the Mac (the agent runs in your user session).

**"The Mac can't reach Metro."** Check the firewall rule, that Windows calls the network Private, and that Metro is running. `devbridge doctor` tests this from the Mac's side.

**The app opens but shows the dev client launcher.** Metro probably wasn't reachable when it launched. Fix the connection, then run `devbridge run ios` again (it won't rebuild).

**CocoaPods errors about encoding or Ruby.** The agent sets a UTF-8 locale. If you use rbenv or asdf for Ruby, put its shims first by setting `DEVBRIDGE_EXTRA_PATH` in the LaunchAgent plist at `~/Library/LaunchAgents/com.devbridge.agent.plist`, then run `devbridge install-agent` again.

**The Mac still freezes.** Run `devbridge doctor`. Below about 25 GB free disk, macOS struggles to swap. Remove old simulators with `xcrun simctl delete unavailable`, old runtimes in Xcode > Settings > Components, and old Xcode caches in `~/Library/Developer/Xcode/DerivedData`. Keep Xcode's own window closed; devbridge doesn't need it.

**Something failed during a build.** The full log of every run is saved on the Mac, and its path is printed at the end of a failed run. The agent's own log is at `~/Library/Logs/devbridge-agent.log`.

## Security

The agent can build and run code it receives, so treat the token like a password. The agent only allows one build or sync at a time, rejects requests without the token, and refuses file paths outside the project folder. Traffic isn't encrypted yet, so use it on your home network only. To reach the Mac from outside, put both machines on Tailscale or WireGuard rather than opening the port on your router.

## Credits

The live view is built on Meta's [idb](https://github.com/facebook/idb) (MIT License). `proto/idb.proto` is copied from it unchanged apart from a header comment.

## What's next

Pinch and two-finger gestures, rotation, and an installer for the native window.
