# Where iosway stands (0.13.0 + M4, not released yet, 2026-12-04)

The setup the maintainer wants, step by step, and what iosway does today.

| Step | Today | Command |
|------|-------|---------|
| **Mac: install the host once** | Done. One command installs Node if needed, the host, runs the checks and starts it at login. | `curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh \| bash` |
| Mac: checks on install | Done. macOS, Node, Xcode (license, first launch, command line tools), iOS runtime, CocoaPods, idb_companion, a default simulator, disk, auto-login and restart settings. It fixes what it can in one go. It can't install Xcode itself (App Store). | `iwh setup` (fix), `iwh doctor` (check only) |
| Mac: start at login, or by hand | Done. A LaunchAgent starts it at login; or run it in a terminal. | `iwh install` / `iwh uninstall`, `iwh serve` |
| **PC (Windows, Linux, Mac): install the client** | Done. One command; checks are optional. | Windows: `irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 \| iex`; macOS/Linux: `curl -fsSL …/install-client.sh \| sh`; checks: `iosway doctor` |
| **Find the Mac on the network** | Done. The window lists the Macs: paired, on this network, and paired before (not answering now). | `iosway` opens the window; `iosway pair` and `iosway macs` in the terminal |
| **Pair** | Done, in the window or the terminal (6-digit code from the Mac). A PC can pair with several Macs and uses one at a time. | Mac: `iwh pair`; PC: pick the Mac in the window, or `iosway pair` |
| **Pick a simulator, start it** | Yes, in the terminal and in the window's device menu. | `iosway devices`, `iosway sim boot -d "iPhone 17 Pro"`, `iosway view` |
| **Run the app** | Yes: from the window's Expo question, the `i` key in iosway's terminal, or one command. | `iosway` (keys: i iOS · r reload · v window · l logs · d checks · q quit), or `iosway run ios` |
| **Notice Expo is running and offer to run the app** | Done. Started from any folder, the window notices Expo's dev server (ports 8081–8085) and asks to run the app on the simulator. | `iosway` |
| AI agent checks its own changes | Done (0.11–0.12); 0.13 adds 12 more tools (dark mode, links, location, push, permissions, long press, recording, crash reports…), a read-only mode and a log of what the agent did. | `claude mcp add iosway -- iosway mcp` |
| **Connect over the internet, not just the local network** | **No.** Local network only (Bonjour). Today: set up Tailscale or WireGuard yourself and pair by address. | — (planned: M9) |

## The gaps against the requirement

1. **Internet connections**, encrypted, with no manual VPN. Planned in M9.

Finding and pairing a Mac in the window, and the offer to run the app when Expo starts, are done (M4, not released yet).

## Names

- `iosway-host` (short: `iwh`): the Mac side.
- `iosway`: the command on the PC. With no command, in a terminal, it opens the window and stays as a small server.
- `iosway-agent`: the window on the PC (started by `iosway`, `iosway view`, the `v` key, or `run ios`).
- `iosway mcp`: the server an AI agent connects to.
