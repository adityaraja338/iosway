# Troubleshooting

Most errors print their fix on the line below them, so start there. This page covers what simcast can't detect by itself.

**Start with the checks.** `simcast doctor` (or `d` in the interactive session) checks this computer and the Mac. On the Mac, `simcast-host status` says whether the host is running, `simcast-host doctor` checks everything else, and `simcast-host logs -f` follows the host's log.

**The host doesn't start, or starts without access to the screen.** The host must run as you, in your login session. Never start it with `sudo`. Starting it over SSH can also put it in a session without access to the screen, so run `simcast-host setup` from a terminal on the Mac's own desktop. `simcast-host doctor` reports when the LaunchAgent is loaded but not answering.

**"Another simcast agent is already running."** Only one host runs at a time, so a second one (say, `simcast-host serve` in a terminal while the LaunchAgent runs it) says which one is running and exits. Use the running one, or stop it first (`simcast-host uninstall`). If the port is used by another program instead, stop that program or give the host another port with `--port`.

**"Port 8081 is in use on the Mac…"** Something on the Mac already listens on that port, often a Metro started on the Mac itself. Stop it, or run with `--direct`. The same goes for ports you add with `simcast reverse`.

**The window stays on "waiting for the screen" in live mode.** Quit Device Hub or Simulator on the Mac; the window also tells you when it sees one of them. If that's not it, run `simcast-host logs` on the Mac and look for lines starting with `live:`, which include idb_companion's own messages.

**Touches don't land.** Xcode releases change the simulator's input path, so update the host and idb_companion: `npm i -g simcast-host@latest`, then `simcast-host setup`. The host's log records each input error.

**Touches and typing do nothing in fallback mode.** idb_companion isn't installed on the Mac, or can't start. Run `simcast-host setup` on the Mac.

**The window shows no picture.** Run `simcast stream-test`. It checks the fallback stream (simctl screenshots) without the window and prints what the Mac reports. The Mac logs every stream event in its log (`simcast-host logs`).

**The bundle loads, but assets or reloads fail.** If Expo's manifest points the app at your computer's LAN address instead of `localhost`, those requests skip the tunnel. Start Metro with `npx expo start --dev-client --localhost`.

**The app opens but shows the dev client launcher.** Metro probably wasn't reachable when it launched. Fix the connection, then run on iOS again (`i`, or `simcast run ios`); it won't rebuild.

**Bonjour doesn't find the Mac, though the host runs.** Some networks, such as guest or office Wi-Fi, block the multicast Bonjour uses, and macOS's Local Network privacy can block it too: on the Mac, turn on **node** in System Settings › Privacy & Security › Local Network. Pairing by address works either way: `simcast pair <mac-ip>`.

**CocoaPods errors about encoding or Ruby.** The host sets a UTF-8 locale. If you use rbenv or asdf for Ruby, put its shims first on the host's PATH:

```bash
SIMCAST_EXTRA_PATH=$HOME/.rbenv/shims simcast-host install
```

This puts it in the LaunchAgent and restarts the host. Or add an `extraPath` entry to `~/.simcast/agent.json`, next to the keys already there (use full paths; `~` isn't expanded), then run `simcast-host install` to restart the host:

```json
{
  "port": 7878,
  "extraPath": ["/Users/you/.rbenv/shims"]
}
```

**The Mac freezes, or runs out of disk.** Run `simcast-host doctor`. Below about 25 GB free disk, macOS struggles to swap. `simcast-host clean` removes old builds, idle build folders and dead simulators; add `--xcode-derived-data` to also empty Xcode's own `~/Library/Developer/Xcode/DerivedData`. Old runtimes are removed in Xcode > Settings > Components. Keep Xcode's own window closed; simcast doesn't need it.

Still stuck? Open an issue with the output of `simcast doctor` and the end of `simcast-host logs`.
