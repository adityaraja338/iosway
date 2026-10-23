# devbridge

Work on your Expo app from a Windows PC and run it on the iOS Simulator of a Mac on your network, without leaving Windows. The Mac only runs the simulator and the occasional native build. Metro, the Android emulator, your backend and your editor stay on the PC.

```
Windows PC                                   Mac
──────────                                   ───
editor, Metro :8081, Android emulator,       devbridge-agent :7878
backend                                        ├─ synced copy of your project
                                               ├─ npm/yarn/pnpm install (when lockfile changes)
devbridge run ios ──── sync changed files ──▶  ├─ expo prebuild + pod install + xcodebuild
                 ◀──── live build output ────  │    (only when native code changes)
                                               ├─ install + launch in the simulator
iOS app loads JS from Metro on the PC ◀──────  └─ dev client opens http://localhost:8081
                 (through the tunnel)
```

The app on the Mac reaches Metro at `localhost:8081`. The agent listens there, on the Mac's own loopback, and passes each connection through a tunnel that the PC opens. The Mac never connects to the PC, so Windows needs no firewall rule.

## How it decides when to build

Every run computes a fingerprint of everything that affects the native binary, using Expo's `@expo/fingerprint` from your project when it's installed. If the fingerprint matches a cached build, the app is reinstalled in seconds with no Xcode work. Adding a native package, changing a config plugin or upgrading the Expo SDK changes the fingerprint and triggers a build. JS changes never need a build: Fast Refresh pushes them from Metro on the PC.

The Mac keeps the last three builds per project.

## Requirements

On the Mac:

- macOS 14 or newer
- Xcode with an iOS simulator runtime (Xcode 26 or 27; Device Hub is supported). Install Xcode from the App Store yourself; `devbridge-agent setup` does the rest, including the runtime.
- Homebrew. The one-line installer below installs it if it's missing.
- Node.js and CocoaPods come with the Homebrew formula. idb_companion, for the real-time simulator window, is installed by `devbridge-agent setup`.
- Remote Login does not need to be enabled; the agent uses its own port

On the Windows PC:

- Node.js 20 or newer for Expo and Metro (`npx expo start`). devbridge.exe itself doesn't need Node.
- Your Expo project using `expo-dev-client`
- Both machines on the same network (wired is best)

## Setup

### 1. Set up the Mac

Install the agent with Homebrew:

```bash
brew install adityaraja338/devbridge/devbridge-agent
```

Or use the one-line installer. It installs Homebrew if it's missing, then the agent, and runs the next three steps for you:

```bash
curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install.sh | bash
```

Check the Mac and fix what's missing:

```bash
devbridge-agent setup
```

Setup checks that Xcode is installed and selected for command-line builds, that its license is accepted and its first-launch components are installed, that an iOS simulator runtime and an iPhone simulator exist, that CocoaPods and idb_companion are installed, that the agent runs as a service, and that Wake for network access is on. It lists what it can fix and asks before it changes anything. Fixes that need your admin password are marked, and it asks for the password once. It asks separately before downloading the iOS runtime (about 8 GB) and before turning on Wake for network access. It's safe to run again: it only touches what's still missing. `devbridge-agent setup --check` shows what it would do and changes nothing.

Start the agent, now and at every login (setup offers to do this too):

```bash
brew services start devbridge-agent
```

The agent runs as you, inside your logged-in session, not as a system daemon. That's deliberate: the simulator and code signing both need your session. Keep the Mac logged in (the screen can be locked or off), and never run `brew services` with `sudo`.

Then pair your PC with a code (step 3):

```bash
devbridge-agent pair
```

It shows a 6-digit code to type into `devbridge pair` on the PC.

### 2. Install devbridge on Windows

In PowerShell (no admin rights needed):

```powershell
irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex
```

It downloads `devbridge-windows-x64.zip` from the latest release and checks its sha256. Then it puts `devbridge.exe` and the simulator window, `devbridge-view.exe`, in `%LOCALAPPDATA%\Programs\devbridge`, and adds that folder to the front of your user PATH.

Or do it by hand: download `devbridge-windows-x64.zip` from the [latest release](https://github.com/adityaraja338/devbridge/releases/latest), unzip it anywhere, and add that folder to your user PATH. The `README.txt` in the zip has the same steps.

Open a new terminal and check that the new command is the one that runs:

```powershell
Get-Command devbridge
devbridge --version
```

`Get-Command` should show `devbridge.exe` in the install folder.

The exes aren't code-signed yet, so Windows SmartScreen may say "Windows protected your PC". Click "More info", then "Run anyway". Or unblock them in PowerShell, in the folder with the exes: `Get-ChildItem *.exe | Unblock-File`. install.ps1 does this for you after it checks the download.

**Upgrading.** Run the installer again. It closes a devbridge window started from the install folder first, because Windows can't replace a running exe.

**Coming from the Node CLI.** If you installed devbridge with npm before, both commands are called `devbridge`. install.ps1 puts `devbridge.exe` first in new terminals; if you set PATH by hand, put its folder above `%APPDATA%\npm`. Your pairing, settings and sync cache are shared, so you don't pair again, and the next sync sends only what changed. Then remove the old one:

```powershell
npm uninstall -g devbridge
```

**Uninstalling.** Run `devbridge tunnel stop` to end the background tunnel helper, and `devbridge unpair` if the Mac should forget this PC too. Then delete `%LOCALAPPDATA%\Programs\devbridge`, and remove that folder from your user PATH (search the Start menu for "Edit environment variables for your account"). To also forget the pairing, delete `%APPDATA%\devbridge`.

**The Node CLI (deprecated).** It still works, but it's removed in 0.8. It doesn't pair with a code or use the tunnel. It needs Node.js 20 or newer and a checkout of this repository. Inside it, run `npm install`, then `npm install -g .`. On Windows it prints a deprecation notice on `--help` and `doctor`. Its `devbridge view` uses the same window, `devbridge-view.exe`, so install that with install.ps1 or build it (see [The simulator window](#the-simulator-window)).

### 3. Pair with a code

On the Mac:

```bash
devbridge-agent pair
```

It shows a 6-digit code. The code works once, for 2 minutes. Then, on the PC:

```powershell
devbridge pair
```

It looks for Macs on your network with Bonjour, lets you pick one if it finds several, and asks for the code. If it doesn't find your Mac, give the Mac's address instead: `devbridge pair 192.168.1.20`. You can also pass the code on the command line with `--code 482913`. Three wrong codes close pairing; run `devbridge-agent pair` again for a new code.

There's no token to copy. Each PC gets its own token, and the Mac stores only a hash of it. If the Mac's address changes later, devbridge finds it again by itself.

The Mac works with one PC at a time, the active one. Another PC paired with a code becomes the active one by itself when the active PC isn't connected. If it is connected, `devbridge pair` asks whether to take the Mac over (`--force` answers yes), and the other PC is disconnected with a message. `devbridge-agent pcs` on the Mac lists the paired PCs, and `devbridge-agent unpair <name>` removes one. On the PC, `devbridge unpair` forgets the Mac.

**PCs with devbridge 0.6.** A Mac upgraded from 0.6 keeps its old shared token until 0.8, so 0.6 PCs keep working. `devbridge-agent token` prints the command for them, and `devbridge-agent token --revoke` stops accepting the token. A 0.7 PC that still uses it gets its own token on its next command. Fresh installs have no shared token.

While `devbridge view`, `run ios`, `logs` or `stream-test` runs, the PC and the Mac exchange a heartbeat every second. If either side stops answering (cable pulled, Wi-Fi dropped, the Mac asleep, the agent stopped), the other notices within about 3 seconds. The window dims and says so, then reconnects by itself when the Mac is back. Terminal commands stop with an error. The Mac ends anything it was running for the PC, such as live views and log streams, but a native build in progress finishes and is cached.

### 4. Check everything

```powershell
cd path\to\your-expo-app
npx expo start --dev-client
# in a second terminal:
devbridge doctor
```

You don't need a Windows Firewall rule for Metro. `devbridge run ios` opens a tunnel from the PC to the Mac, and the app loads Metro through it.

### Direct mode (optional)

With `devbridge run ios --direct` (or `DEVBRIDGE_NETWORK=direct`), the Mac connects to Metro on your PC's address instead of using the tunnel. `--metro-host <ip>` picks that address and also means direct mode. devbridge uses direct mode by itself against a Mac agent older than 0.7. Direct mode needs Windows to accept connections on port 8081. In PowerShell as administrator:

```powershell
New-NetFirewallRule -DisplayName "Metro 8081" -Direction Inbound -Protocol TCP -LocalPort 8081 -Action Allow -Profile Private
```

Make sure your network is set to Private in Windows settings.

## The Mac agent

### Mac commands

| Command | What it does |
|---|---|
| `devbridge-agent setup` | Check this Mac and fix what's missing, after asking |
| `devbridge-agent setup --check` | Only show what setup would fix |
| `devbridge-agent setup --yes` | Fix without asking; add `--download` to also download the iOS runtime |
| `devbridge-agent doctor` | Run every check and change nothing, including disk space, what happens after a restart, and whether Simulator or Device Hub is open |
| `devbridge-agent status` | Whether the agent is running, its version, port, uptime, what started it, the log path, the active PC, the number of paired PCs, keep-awake, Bonjour and the active PC's tunnel |
| `devbridge-agent pair` | Show a 6-digit code to type into `devbridge pair` on your PC. It works once, for 2 minutes (`--seconds N` for another length, up to 600). Ctrl+C closes pairing |
| `devbridge-agent pcs` | List the paired PCs: which one is active, whether each has its own token or the shared one, and whether it's connected |
| `devbridge-agent unpair <name>` | Unpair a PC by name or the start of its id (`--all` for every PC). It's disconnected and has to pair again |
| `devbridge-agent token` | Print the shared token and pairing command for devbridge 0.6 PCs, on a Mac upgraded from 0.6. `--revoke` deletes the token |
| `devbridge-agent serve` | Run the agent in this terminal (`--port N` for another port) |
| `devbridge-agent install` | Without Homebrew: run the agent at login as a LaunchAgent (`--port N` for another port) |
| `devbridge-agent uninstall` | Remove that LaunchAgent |
| `devbridge-agent logs` | Show the last 50 lines of the agent's log (`-n N` for more, `-f` to keep following) |
| `devbridge-agent clean` | Free disk space (see below) |
| `--json` | Machine-readable output for `pair`, `pcs`, `unpair`, `status`, `token`, `setup --check`, `doctor` and `clean` |

`devbridge-agent clean` shows what it would delete and how much space that frees, then asks. It removes old builds (keeping the newest one per project), the build folders of projects not used in 14 days, and simulators whose runtime is gone. `--projects` also removes whole idle projects (the next run syncs and builds again), and `--xcode-derived-data` also empties `~/Library/Developer/Xcode/DerivedData`. `--keep-builds N` and `--idle-days N` change the limits, and `--dry-run` only shows the list. It won't run while a build or sync is going on, unless you add `--force`.

### Without Homebrew

You need Node.js 20 or newer. From a checkout of this repository on the Mac, run `npm install`, then:

```bash
node bin/devbridge-agent.js setup
node bin/devbridge-agent.js install
```

`install` adds a LaunchAgent (`~/Library/LaunchAgents/com.devbridge.agent.plist`) that starts the agent at login, and `uninstall` removes it. `install` refuses when Homebrew already manages the agent, since two agents would fight over the port.

### Moving from `devbridge install-agent`

Your token, pairing and build caches stay in `~/.devbridge`, so the PC doesn't need to pair again.

1. `brew install adityaraja338/devbridge/devbridge-agent`.
2. Remove the old `com.devbridge.agent` LaunchAgent: `devbridge-agent uninstall`. (A devbridge older than 0.6 can do the same with `devbridge uninstall-agent`; from 0.6 that command no longer works.)
3. `devbridge-agent setup`.

If you skip step 2, `setup` finds the old LaunchAgent once Homebrew manages the agent and offers to remove it. Then run `brew services restart devbridge-agent`, and `devbridge-agent status` should say it was started by brew.

Since 0.6, `devbridge agent`, `devbridge install-agent`, `devbridge uninstall-agent` and `devbridge token` only say that the command runs on the Mac and how to install `devbridge-agent`, then exit with an error. Use the `devbridge-agent` commands above instead.

### Keeping the Mac reachable

- The agent keeps the Mac awake while a PC is connected and while a sync or build runs, and lets it sleep 2 minutes after the last one ends. `devbridge-agent status` shows it as Keep-awake.
- This stops idle sleep only. A MacBook with its lid closed and no external display still sleeps.
- Turn on Wake for network access (setup offers to), so the PC can reach the Mac while it sleeps.
- When the Mac doesn't answer, devbridge sends it a Wake-on-LAN packet and waits up to 30 seconds. `devbridge wake` sends one by hand. This works only when the Mac is on Ethernet with Wake for network access on; a Mac on Wi-Fi usually doesn't wake this way. devbridge saves the Mac's Wake-on-LAN address when you pair, or with the next command while the Mac is awake.
- The agent advertises the Mac on your network with Bonjour. If the Mac gets a new IP address, devbridge finds it again and saves the new address.
- After a restart with FileVault on, the Mac waits at the unlock screen, and the agent starts only once you log in. Without FileVault, automatic login brings it back by itself. `devbridge-agent doctor` warns about both.

## Daily use

```powershell
npx expo start --dev-client      # terminal 1: Metro for both platforms
devbridge run ios                # terminal 2: iOS on the Mac's simulator
devbridge run android            # or press "a" in the Metro terminal
```

The first `run ios` does a full native build and can take several minutes on a base Mac mini. Later runs skip the build unless native code changed.

`run ios` starts a small helper in the background that keeps the tunnel to the Mac up, so the app keeps reloading from Metro after the command ends. `devbridge tunnel` shows it, and `devbridge tunnel stop` ends it.

Useful options:

| Command | What it does |
|---|---|
| `devbridge run ios --device "iPhone 16e"` | Pick a simulator by name, partial name or UDID |
| `devbridge run ios --rebuild` | Force a native build |
| `devbridge run ios --clean` | Regenerate `ios/` and wipe the Xcode build folder |
| `devbridge run ios --verbose` | Show the full build output |
| `devbridge run ios --direct` | Let the Mac connect to Metro on the PC's address instead of the tunnel (see [Direct mode](#direct-mode-optional)) |
| `devbridge run ios --metro-host 192.168.1.30` | Direct mode, with this PC address for Metro |
| `devbridge reverse 3000` | Make `localhost:3000` on the Mac reach port 3000 on the PC (`--list`, `--remove 3000`, `--remove-all`) |
| `devbridge tunnel` | Show the tunnel to the Mac and its ports (`devbridge tunnel stop` ends it) |
| `devbridge wake` | Wake the Mac with Wake-on-LAN |
| `devbridge unpair` | Forget the Mac, on this PC and on the Mac |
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

This opens the simulator in its own window on your PC, inside a phone frame with working hardware buttons, a device picker, and buttons for Home, dark mode, screenshots and screen recording.

The window is a native Windows app (`desktop/`, written in Rust). Each window shows one simulator, and all windows share one connection to the Mac. The terminal isn't needed once a window is open.

- `devbridge view` brings your most recently used window to the front, or opens one.
- `devbridge view --device "iPhone 16e"` brings that device's window to the front if it's open. If not, it asks whether to switch your most recent window to it (which shuts that window's simulator down on the Mac) or open a new window. `--new-window` and `--replace` answer for you.
- Picking a different device in a window's device list asks the same question in a popup. Picking one that's already open in another window brings that window forward. It decodes the video with Windows' hardware decoder straight into the GPU and draws with Direct3D, so it uses very little CPU.

install.ps1 and the release zip include the window. To build it yourself (needs [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools), run this in PowerShell from the root of a checkout:

```powershell
cargo build --release -p devbridge-view
```

The exe lands in `target\release`. `devbridge.exe` looks for the window next to itself, or at the path in `DEVBRIDGE_VIEW_EXE`. The Node CLI also looks in the install folder and in the checkout's `target\release`. The older browser window is gone since 0.6.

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
| Record button | Records the screen; click again to stop and save an MP4 to your Downloads folder |
| Left edge of the frame | Volume up and down |
| Right edge of the frame | Side button (hold for Siri) |

The clipboard works both ways. Ctrl+V types your Windows clipboard text into iOS. Text a US keyboard can't type (emoji, other scripts) goes through the simulator's pasteboard instead, and iOS asks "Allow Paste?" for it; to stop that for an app, set Settings › that app › Paste from Other Apps to Allow. Text you copy in iOS (Ctrl+C, Ctrl+X, or iOS's own Copy menu) is on the Windows clipboard by the time you switch to another app. Only new iOS copies come across, so whatever you copy in Windows meanwhile isn't overwritten.

A recording is made on the Mac and saved on the PC when you stop it. One left running stops by itself after 15 minutes. Closing the window or switching it to another device stops and saves it, unless it was the last window.

The footer shows the mode (Live or Fallback), the frame rate and the decode time, and the recording time while you record.

Quality presets trade sharpness for bandwidth and Mac load: `sharp` is full resolution at about 14 Mbit/s, `balanced` (the default) is 75% resolution at about 8 Mbit/s, and `light` is half resolution at about 4 Mbit/s for Wi-Fi or a busy Mac.

Several windows can watch the same simulator; they share one stream. The companion stops 30 seconds after the last window closes, so it doesn't use the Mac's resources when you're not looking.

### Fallback mode

If the live video can't start, the window switches to a fallback mode automatically and says why. It shows simctl screenshots, a few frames per second, and drags are sent as one swipe when you release the mouse. Touch and typing in that mode still go through idb_companion, so without idb_companion the window is view-only.

Current limits in live mode: pinch and other two-finger gestures aren't supported yet, and typing uses a US keyboard layout.

## Your backend

`localhost` inside the iOS simulator means the Mac, not your PC. To reach a backend running on the PC, send its port through the tunnel:

```powershell
devbridge reverse 3000
```

Now `http://localhost:3000` in the app on the Mac reaches port 3000 on your PC, with no firewall rule. The port stays in the tunnel until you remove it (`devbridge reverse --remove 3000`), and `devbridge reverse --list` shows the ports. The same port must be free on the Mac.

On the Android emulator, use `http://10.0.2.2:3000` or `adb reverse tcp:3000 tcp:3000`.

## What gets synced

Your project folder is mirrored one way, PC to Mac, and only changed files are sent. These are never synced: `node_modules`, `.git`, `.expo`, `Pods`, and the root `android/`, `dist/` and `web-build/` folders. Dependencies are installed on the Mac from your lockfile, because native binaries built on Windows don't work on macOS.

The `ios/` folder is handled in one of two ways:

- **Prebuild mode** (the usual Expo setup): if your project has no `ios/` folder, or `ios/` is in `.gitignore`, the Mac generates it with `expo prebuild`.
- **Synced mode**: if your project has an `ios/` folder that you commit, it's synced from the PC and prebuild is skipped.

To skip more files, add a `.devbridgeignore` file at the project root with one pattern per line (`*.mp4`, `/scripts/large-data`, `docs/`).

## Troubleshooting

**Start with the Mac's own checks.** `devbridge-agent status` says whether the agent is running, and `devbridge-agent doctor` checks everything else. The agent's log is at `~/Library/Logs/devbridge-agent.log`; `devbridge-agent logs -f` follows it.

**Updating the agent.** Run `brew upgrade devbridge-agent && brew services restart devbridge-agent`. `devbridge-agent status` tells you when the running agent is older than the installed one.

**"Another devbridge agent is already running."** Only one agent runs at a time, so a second one (say, `devbridge-agent serve` in a terminal while brew services runs it) says which one is running and exits. Use the running one, or stop it first (`brew services stop devbridge-agent`). If the port is used by another program instead, stop that program or give the agent another port with `--port`.

**The service doesn't start, or starts in the wrong place.** Never run `brew services` with `sudo`: the agent must run as you, in your login session. Starting it over SSH can also put it in a session without access to the screen, so run `brew services start devbridge-agent` from a terminal on the Mac's own desktop. `devbridge-agent doctor` reports when the service is loaded but not answering.

**The window stays on "waiting for the screen" in live mode.** Quit Device Hub or Simulator on the Mac; the window also tells you when it detects one of them. If that's not it, check `~/Library/Logs/devbridge-agent.log` on the Mac for lines starting with `live:`, which include idb_companion's own messages.

**Touches don't land.** Make sure the Mac's agent and idb_companion are up to date (`brew upgrade idb-companion`), since Xcode releases change the input path. The agent log records each HID error.

**Touches and typing do nothing in fallback mode.** idb_companion isn't installed on the Mac, or can't start. Run `devbridge-agent setup` on the Mac (or `brew install facebook/fb/idb-companion`), then restart the agent (`brew services restart devbridge-agent`).

**The window shows no picture.** Run `devbridge stream-test` on Windows. It checks the fallback stream (simctl screenshots) without the window and prints what the Mac reports. The Mac logs every stream event to `~/Library/Logs/devbridge-agent.log`.

**The window stays on "Connecting".** Run `devbridge doctor`, and make sure you're logged in on the Mac (the agent runs in your user session). On the Mac, `devbridge-agent status` shows whether the agent is running.

**`devbridge pair` says "No Mac found on this network."** Check that the agent runs on the Mac (`devbridge-agent status`) and that both machines are on the same network. Some networks, such as guest or office Wi-Fi, block the multicast that Bonjour uses. Then pair by address: `devbridge pair <mac-ip>`. `devbridge-agent pair` prints the Mac's address too.

**"Pairing isn't open on the Mac…"** The code lasts 2 minutes and works once. Run `devbridge-agent pair` on the Mac for a new one. If it says the running agent is older, restart it: `brew services restart devbridge-agent`.

**"Metro on the PC didn't answer through the tunnel…"** Check that Metro is running on the PC (`npx expo start --dev-client`), then run `devbridge tunnel` to see the tunnel and its ports. `devbridge doctor` checks Metro through the tunnel from the Mac's side.

**"No tunnel from the PC for port 8081."** The tunnel helper isn't running or lost the Mac. Run `devbridge run ios` again, which starts it, or `devbridge tunnel` to see why it stopped.

**"Port 8081 is in use on the Mac…"** Something on the Mac already listens on that port, often a Metro started on the Mac itself. Stop it, or run with `--direct`. The same goes for ports you add with `devbridge reverse`.

**The bundle loads, but assets or reloads fail.** If Expo's manifest points the app at your PC's LAN address instead of `localhost`, those requests skip the tunnel. Start Metro with `npx expo start --dev-client --localhost`.

**"The Mac can't reach Metro."** This is direct mode (`--direct`, or a Mac agent older than 0.7). Check the firewall rule under [Direct mode](#direct-mode-optional), that Windows calls the network Private, and that Metro is running. `devbridge doctor` tests this from the Mac's side.

**"The Mac can't reach Metro (EHOSTUNREACH)", but the app loads.** macOS's Local Network privacy is keeping the agent off your network (the simulator's apps have their own permission). This only matters in direct mode, where the Mac connects to the PC, and possibly for Bonjour; the tunnel doesn't need it. On the Mac, turn on **node** in System Settings › Privacy & Security › Local Network, then run `brew services restart devbridge-agent`. If `devbridge-agent doctor` says Bonjour failed, the same switch may fix it, and pairing by address works either way.

**The app opens but shows the dev client launcher.** Metro probably wasn't reachable when it launched. Fix the connection, then run `devbridge run ios` again (it won't rebuild).

**CocoaPods errors about encoding or Ruby.** The agent sets a UTF-8 locale. If you use rbenv or asdf for Ruby, put its shims first on the agent's PATH with an `extraPath` entry in `~/.devbridge/agent.json`, next to the keys already there (use full paths; `~` isn't expanded):

```json
{
  "port": 7878,
  "extraPath": ["/Users/you/.rbenv/shims"]
}
```

Then run `brew services restart devbridge-agent`. Without Homebrew, you can instead run `DEVBRIDGE_EXTRA_PATH=$HOME/.rbenv/shims devbridge-agent install`, which puts it in the LaunchAgent and restarts the agent.

**The Mac still freezes, or runs out of disk.** Run `devbridge-agent doctor`. Below about 25 GB free disk, macOS struggles to swap. `devbridge-agent clean` removes old builds, idle build folders and dead simulators; add `--xcode-derived-data` to also empty Xcode's own `~/Library/Developer/Xcode/DerivedData`. Old runtimes are removed in Xcode > Settings > Components. Keep Xcode's own window closed; devbridge doesn't need it.

**Something failed during a build.** The full log of every run is saved on the Mac, and its path is printed at the end of a failed run. The agent's own log is at `~/Library/Logs/devbridge-agent.log`.

## Security

The agent can build and run code it receives, so treat a PC's pairing like a password. Each PC has its own token, which the Mac stores only as a hash, and you can unpair a PC on the Mac at any time (`devbridge-agent unpair`). A pairing code works once, for 2 minutes, and three wrong codes close pairing. The agent only allows one build or sync at a time, rejects requests without a valid token, and refuses file paths outside the project folder. The tunnel listens only on the Mac's own loopback, but other users logged in to the Mac can reach those ports while it runs. Traffic isn't encrypted yet, so use it on your home network only. To reach the Mac from outside, put both machines on Tailscale or WireGuard rather than opening the port on your router. See [SECURITY.md](SECURITY.md) for more.

## Credits

The live view is built on Meta's [idb](https://github.com/facebook/idb) (MIT License). `proto/idb.proto` is copied from it unchanged apart from a header comment.

## What's next

Pinch and two-finger gestures, and a signed Windows installer that updates itself.
