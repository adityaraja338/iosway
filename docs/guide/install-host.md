# Set up the Mac (iosway-host)

The Mac runs `iosway-host`. It keeps a synced copy of your project, builds it when native code changes, runs the iOS Simulator, and streams its screen to your computer. Any Mac on your network can be the host.

## What you need

- macOS 14 or newer.
- Xcode with an iOS simulator runtime (Xcode 26 or 27; Device Hub is supported). Install Xcode from the App Store yourself; `iosway-host setup` does the rest, including the runtime.
- Node.js 20 or newer. The one-line installer installs it if it's missing.
- Remote Login doesn't need to be on; the host uses its own port, 7878.

Homebrew isn't needed. If it's there, setup uses it.

## Install

On the Mac, in Terminal:

```bash
curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash
```

It installs Node.js if it's missing (with Homebrew when you have it, otherwise the official installer from nodejs.org, which asks for your admin password once), then runs the three steps below for you.

Or do them by hand, when you already have Node.js:

```bash
npm i -g iosway-host
iosway-host setup
iosway-host pair
```

`iwh` is a short name for `iosway-host`: `iwh setup`, `iwh pair` and every other command work the same.

## What setup does

`iosway-host setup` checks:

- that Xcode is installed and selected for command-line builds, its license is accepted and its first-launch components are installed;
- that an iOS simulator runtime and an iPhone simulator exist;
- that idb_companion (for the live simulator window) and CocoaPods are installed;
- that the host runs at login as a LaunchAgent;
- that Wake for network access is on.

It lists what it can fix and asks before it changes anything. Fixes that need your admin password are marked, and it asks for the password once. It asks separately before downloading the iOS runtime (about 8 GB) and before turning on Wake for network access. It's safe to run again: it only touches what's still missing. `iosway-host setup --check` shows what it would do and changes nothing.

Without Homebrew, setup downloads idb_companion from Meta's releases into `~/.iosway/bin` and checks its checksum, and installs CocoaPods for your user with the system Ruby (no admin password). Meta only publishes idb_companion for Apple silicon, so on an Intel Mac setup asks you to install Homebrew first and run it again.

The host runs as you, inside your logged-in session, not as a system daemon. That's deliberate: the simulator and code signing both need your session. Keep the Mac logged in (the screen can be locked or off). The LaunchAgent is `~/Library/LaunchAgents/com.iosway.host.plist`; `iosway-host uninstall` removes it and `iosway-host install` puts it back.

Next: [pair your computer](pairing.md).

## Updating

```bash
npm i -g iosway-host@latest
```

The running host notices the new version and restarts itself as soon as it's idle, never in the middle of a sync or build. `iosway-host status` shows the running version.

## Mac commands

| Command | What it does |
|---|---|
| `iosway-host setup` | Check this Mac and fix what's missing, after asking |
| `iosway-host setup --check` | Only show what setup would fix |
| `iosway-host setup --yes` | Fix without asking; add `--download` to also download the iOS runtime |
| `iosway-host doctor` | Run every check and change nothing, including disk space, what happens after a restart, and whether Simulator or Device Hub is open |
| `iosway-host status` | Whether the host is running, its version, port, uptime, what started it, the log path, the active client, the number of paired clients, keep-awake, Bonjour and the active client's tunnel |
| `iosway-host pair` | Show a 6-digit code to type into `iosway pair` on your computer. It works once, for 2 minutes (`--seconds N` for another length, up to 600). Ctrl+C closes pairing |
| `iosway-host pcs` | List the paired computers: which one is active and whether it's connected |
| `iosway-host unpair <name>` | Unpair a computer by name or the start of its id (`--all` for every one). It's disconnected and has to pair again |
| `iosway-host serve` | Run the host in this terminal (`--port N` for another port) |
| `iosway-host install` | Run the host at login as a LaunchAgent (`--port N` for another port). Setup does this for you |
| `iosway-host uninstall` | Remove that LaunchAgent |
| `iosway-host logs` | Show the last 50 lines of the host's log (`-n N` for more, `-f` to keep following) |
| `iosway-host clean` | Free disk space (see below) |
| `--json` | Machine-readable output for `pair`, `pcs`, `unpair`, `status`, `setup --check`, `doctor` and `clean` |

`iosway-host clean` shows what it would delete and how much space that frees, then asks. It removes old builds (keeping the newest one per project), the build folders of projects not used in 14 days, and simulators whose runtime is gone. `--projects` also removes whole idle projects (the next run syncs and builds again), and `--xcode-derived-data` also empties `~/Library/Developer/Xcode/DerivedData`. `--keep-builds N` and `--idle-days N` change the limits, and `--dry-run` only shows the list. It won't run while a build or sync is going on, unless you add `--force`.

## Keeping the Mac reachable

- The host keeps the Mac awake while a client is connected and while a sync or build runs, and lets it sleep 2 minutes after the last one ends. `iosway-host status` shows it as Keep-awake.
- This stops idle sleep only. A MacBook with its lid closed and no external display still sleeps.
- Turn on Wake for network access (setup offers to), so your computer can reach the Mac while it sleeps.
- When the Mac doesn't answer, `iosway` sends it a Wake-on-LAN packet and waits up to 30 seconds. `iosway wake` sends one by hand. This works only when the Mac is on Ethernet with Wake for network access on; a Mac on Wi-Fi usually doesn't wake this way.
- The host advertises the Mac on your network with Bonjour. If the Mac gets a new IP address, `iosway` finds it again and saves the new address.
- After a restart with FileVault on, the Mac waits at the unlock screen, and the host starts only once you log in. Without FileVault, automatic login brings it back by itself. `iosway-host doctor` warns about both.

## Uninstalling

```bash
iosway-host uninstall
npm uninstall -g iosway-host
```

Your pairings, settings and build caches are in `~/.iosway`; delete that folder to remove them too.

