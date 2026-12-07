# Where iosway stands (0.14.0, 2026-12-05)

The setup the maintainer wants, step by step, and what iosway does today.

| Step | Today | Command |
|------|-------|---------|
| **Mac: install the host once** | Done. One command installs Node if needed, the host, runs the checks and starts it at login. | `curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh \| bash` |
| Mac: checks on install | Done. macOS, Node, Xcode (license, first launch, command line tools), iOS runtime, CocoaPods, idb_companion, a default simulator, disk, auto-login and restart settings. It fixes what it can in one go. It can't install Xcode itself (App Store). | `iwh setup` (fix), `iwh doctor` (check only) |
| Mac: start at login, or by hand | Done. A LaunchAgent starts it at login; or run it in a terminal. | `iwh install` / `iwh uninstall`, `iwh serve` |
| **PC (Windows, Linux, Mac): install the client** | Done. One command; checks are optional. | Windows: `irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 \| iex`; macOS/Linux: `curl -fsSL …/install-client.sh \| sh`; checks: `iosway doctor` |
| **Find the Mac on the network** | Done. The app lists the Macs: paired, on this network, and paired before (not answering now). | `iosway` opens the app; `iosway pair` and `iosway macs` in the terminal |
| **Pair** | Done, in the app or the terminal (6-digit code from the Mac). A PC can pair with several Macs; the app uses them all at once, the commands use one. | Mac: `iwh pair`; PC: pick the Mac in the app, or `iosway pair` |
| **Pick a simulator, start it** | Yes, in the terminal and in the app (New session picks a simulator; several sessions run at once, on one Mac or several). | `iosway devices`, `iosway sim boot -d "iPhone 17 Pro"`, `iosway view -d "iPhone 17 Pro"` |
| **Run the app** | Yes: from the app's Metro popup (connect it to a session), or one command. | `iosway`, or `iosway run ios` |
| **Notice Expo is running and offer to run the app** | Done. Started from any folder, the app notices Expo's dev server (ports 8081–8085) and asks which session to connect it to. | `iosway` |
| AI agent checks its own changes | Done (0.11–0.12); 0.13 adds 12 more tools (dark mode, links, location, push, permissions, long press, recording, crash reports…), a read-only mode and a log of what the agent did. Next release (M5 round 2): the agent works through the app's sessions, and the app shows it (AI badge, a banner with Stop, a dot where it taps). | `claude mcp add iosway -- iosway mcp` |
| **Connect over the internet, not just the local network** | **No.** Local network only (Bonjour). Today: set up Tailscale or WireGuard yourself and pair by address. | — (planned: M9) |

## The gaps against the requirement

1. **Internet connections**, encrypted, with no manual VPN. Planned in M9.

Finding and pairing a Mac in the window, and the offer to run the app when Expo starts, are done (M4, 0.14.0).

## Names

- `iosway-host` (short: `iwh`): the Mac side.
- `iosway`: the command on the PC. With no command, in a terminal, it opens the app (as `iosway start`) and returns.
- `iosway-agent`: the app on the PC, one per computer (started by `iosway`, `iosway start` or `iosway view`).
- `iosway mcp`: the server an AI agent connects to.
