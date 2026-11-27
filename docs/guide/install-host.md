# Set up the Mac (devbridge-host)

The Mac runs `devbridge-host`. It keeps a synced copy of your project, builds it when native code changes, runs the iOS Simulator, and streams its screen to your computer. Any Mac on your network can be the host.

## What you need

- macOS 14 or newer.
- Xcode with an iOS simulator runtime (Xcode 26 or 27; Device Hub is supported). Install Xcode from the App Store yourself; `devbridge-host setup` does the rest, including the runtime.
- Node.js 20 or newer. The one-line installer installs it if it's missing.
- Remote Login doesn't need to be on; the host uses its own port, 7878.

Homebrew isn't needed. If it's there, setup uses it.

## Install

On the Mac, in Terminal:

```bash
curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash
```

It installs Node.js if it's missing (with Homebrew when you have it, otherwise the official installer from nodejs.org, which asks for your admin password once), then runs the three steps below for you.

Or do them by hand, when you already have Node.js:

```bash
npm i -g devbridge-host
devbridge-host setup
devbridge-host pair
```

`dbh` is a short name for `devbridge-host`; `dbh setup` works the same.

With Homebrew, `brew install adityaraja338/devbridge/devbridge-host` instead of the npm line works too. Then run `devbridge-host setup` the same way.

## What setup does

`devbridge-host setup` checks:

- that Xcode is installed and selected for command-line builds, its license is accepted and its first-launch components are installed;
- that an iOS simulator runtime and an iPhone simulator exist;
- that idb_companion (for the live simulator window) and CocoaPods are installed;
- that the host runs at login as a LaunchAgent;
- that Wake for network access is on.

It lists what it can fix and asks before it changes anything. Fixes that need your admin password are marked, and it asks for the password once. It asks separately before downloading the iOS runtime (about 8 GB) and before turning on Wake for network access. It's safe to run again: it only touches what's still missing. `devbridge-host setup --check` shows what it would do and changes nothing.

Without Homebrew, setup downloads idb_companion from Meta's releases into `~/.devbridge/bin` and checks its checksum, and installs CocoaPods for your user with the system Ruby (no admin password). Meta only publishes idb_companion for Apple silicon, so on an Intel Mac setup asks you to install Homebrew first and run it again.

The host runs as you, inside your logged-in session, not as a system daemon. That's deliberate: the simulator and code signing both need your session. Keep the Mac logged in (the screen can be locked or off). The LaunchAgent is `~/Library/LaunchAgents/com.devbridge.agent.plist`; `devbridge-host uninstall` removes it and `devbridge-host install` puts it back.

Next: [pair your computer](pairing.md).

## Updating

```bash
npm i -g devbridge-host@latest
```

The running host notices the new version and restarts itself as soon as it's idle, never in the middle of a sync or build. With Homebrew, `brew upgrade devbridge-host` does the same. `devbridge-host status` shows the running version.

## Mac commands

| Command | What it does |
|---|---|
| `devbridge-host setup` | Check this Mac and fix what's missing, after asking |
| `devbridge-host setup --check` | Only show what setup would fix |
| `devbridge-host setup --yes` | Fix without asking; add `--download` to also download the iOS runtime |
| `devbridge-host doctor` | Run every check and change nothing, including disk space, what happens after a restart, and whether Simulator or Device Hub is open |
| `devbridge-host status` | Whether the host is running, its version, port, uptime, what started it, the log path, the active client, the number of paired clients, keep-awake, Bonjour and the active client's tunnel |
| `devbridge-host pair` | Show a 6-digit code to type into `devbridge pair` on your computer. It works once, for 2 minutes (`--seconds N` for another length, up to 600). Ctrl+C closes pairing |
| `devbridge-host pcs` | List the paired computers: which one is active and whether it's connected |
| `devbridge-host unpair <name>` | Unpair a computer by name or the start of its id (`--all` for every one). It's disconnected and has to pair again |
| `devbridge-host serve` | Run the host in this terminal (`--port N` for another port) |
| `devbridge-host install` | Run the host at login as a LaunchAgent (`--port N` for another port). Setup does this for you |
| `devbridge-host uninstall` | Remove that LaunchAgent |
| `devbridge-host logs` | Show the last 50 lines of the host's log (`-n N` for more, `-f` to keep following) |
| `devbridge-host clean` | Free disk space (see below) |
| `--json` | Machine-readable output for `pair`, `pcs`, `unpair`, `status`, `setup --check`, `doctor` and `clean` |

`devbridge-host clean` shows what it would delete and how much space that frees, then asks. It removes old builds (keeping the newest one per project), the build folders of projects not used in 14 days, and simulators whose runtime is gone. `--projects` also removes whole idle projects (the next run syncs and builds again), and `--xcode-derived-data` also empties `~/Library/Developer/Xcode/DerivedData`. `--keep-builds N` and `--idle-days N` change the limits, and `--dry-run` only shows the list. It won't run while a build or sync is going on, unless you add `--force`.

## Keeping the Mac reachable

- The host keeps the Mac awake while a client is connected and while a sync or build runs, and lets it sleep 2 minutes after the last one ends. `devbridge-host status` shows it as Keep-awake.
- This stops idle sleep only. A MacBook with its lid closed and no external display still sleeps.
- Turn on Wake for network access (setup offers to), so your computer can reach the Mac while it sleeps.
- When the Mac doesn't answer, `devbridge` sends it a Wake-on-LAN packet and waits up to 30 seconds. `devbridge wake` sends one by hand. This works only when the Mac is on Ethernet with Wake for network access on; a Mac on Wi-Fi usually doesn't wake this way.
- The host advertises the Mac on your network with Bonjour. If the Mac gets a new IP address, `devbridge` finds it again and saves the new address.
- After a restart with FileVault on, the Mac waits at the unlock screen, and the host starts only once you log in. Without FileVault, automatic login brings it back by itself. `devbridge-host doctor` warns about both.

## Uninstalling

```bash
devbridge-host uninstall
npm uninstall -g devbridge-host
```

Your pairings, settings and build caches are in `~/.devbridge`; delete that folder to remove them too.

## Upgrading from 0.7

In 0.8 the host always runs as the LaunchAgent `com.devbridge.agent`, however you installed it. If 0.7 ran under `brew services`, run this once after upgrading:

```bash
brew upgrade devbridge-host
devbridge-host setup
```

If Homebrew says there's no `devbridge-host` to upgrade, your 0.7 install used the old formula name: run `brew uninstall devbridge-agent`, then `npm i -g devbridge-host` and `devbridge-host setup`.

Setup finds the `brew services` agent, stops it and moves it to the LaunchAgent, so two hosts never fight over port 7878. Don't start it with `brew services` again. Your pairings and build caches stay in `~/.devbridge`, so your computer doesn't pair again.

You can switch from Homebrew to npm at the same time: `brew uninstall devbridge-host`, then `npm i -g devbridge-host` and `devbridge-host setup`.

The command used to be called `devbridge-agent`. That name still works in 0.8, prints a notice and runs `devbridge-host`; it goes away in a later version. The host's log keeps its old name, `~/Library/Logs/devbridge-agent.log`, so existing setups need no changes.

The 0.6 shared token is gone in 0.8 (`devbridge-host token` no longer exists). A computer that still pairs with it has to pair again with a code.
