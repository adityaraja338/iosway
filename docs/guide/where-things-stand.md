# Where iosway stands (0.12.0, 2026-12-04)

The setup the maintainer wants, step by step, and what iosway does today.

| Step | Today | Command |
|------|-------|---------|
| **Mac: install the host once** | Done. One command installs Node if needed, the host, runs the checks and starts it at login. | `curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh \| bash` |
| Mac: checks on install | Done. macOS, Node, Xcode (license, first launch, command line tools), iOS runtime, CocoaPods, idb_companion, a default simulator, disk, auto-login and restart settings. It fixes what it can in one go. It can't install Xcode itself (App Store). | `iwh setup` (fix), `iwh doctor` (check only) |
| Mac: start at login, or by hand | Done. A LaunchAgent starts it at login; or run it in a terminal. | `iwh install` / `iwh uninstall`, `iwh serve` |
| **PC (Windows, Linux, Mac): install the client** | Done. One command; checks are optional. | Windows: `irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 \| iex`; macOS/Linux: `curl -fsSL …/install-client.sh \| sh`; checks: `iosway doctor` |
| **Find the Mac on the network** | In the terminal: yes. In the window: **no**. | `iosway pair` lists the Macs it finds |
| **Pair** | In the terminal: yes (6-digit code from the Mac). In the window: **no**. | Mac: `iwh pair`; PC: `iosway pair` |
| **Pick a simulator, start it** | Yes, in the terminal and in the window's device menu. | `iosway devices`, `iosway sim boot -d "iPhone 17 Pro"`, `iosway view` |
| **Run the app** | Yes: one command, or the `i` key in the session. | `iosway run ios`, or `iosway` (keys: i iOS · r reload · v window · l logs · d checks · q quit) |
| **Notice Expo is running and offer to run the app** | **Partly.** The `iosway` session notices Metro starting and stopping but only says so; you press `i`. The window doesn't notice it. | `iosway` |
| AI agent checks its own changes | Done (0.11–0.12); 0.13 adds 12 more tools (dark mode, links, location, push, permissions, long press, recording, crash reports…), a read-only mode and a log of what the agent did. | `claude mcp add iosway -- iosway mcp` |
| **Connect over the internet, not just the local network** | **No.** Local network only (Bonjour). Today: set up Tailscale or WireGuard yourself and pair by address. | — (planned: M9) |

## The gaps against the requirement

1. **The window can't find or pair a Mac** (today it shows an error until you run `iosway pair` in a terminal). Planned in M4.
2. **Nothing offers to run the app when Expo starts**; you press `i` or run `iosway run ios`. Planned in M4 ("dev server status").
3. **Internet connections**, encrypted, with no manual VPN. Planned in M9.

## Names

- `iosway-host` (short: `iwh`): the Mac side.
- `iosway`: the command on the PC.
- `iosway-agent`: the simulator window on the PC (started by `iosway view`, the `v` key, or `run ios`).
- `iosway mcp`: the server an AI agent connects to.
