# iosway

Use a Mac's iOS Simulator from Windows, Linux or another Mac. Any Mac on your network hosts the simulator and does the occasional native build; your editor, dev server, Android emulator and backend stay on your own computer. The simulator opens in a native window on your desktop, and your app loads its JavaScript from your computer through a tunnel. Expo is the first framework it supports.

```
Your computer (Windows, macOS, Linux)        Mac
─────────────────────────────────────        ───
editor, dev server (Metro :8081),            iosway-host :7878
Android emulator, backend                      ├─ synced copy of your project
                                               ├─ installs dependencies (when the lockfile changes)
iosway ───────── sync changed files ────▶   ├─ native build, only when native code changes
          ◀──────── live build output ──────   ├─ install + launch in the simulator
                                               └─ app opens http://localhost:18081
app loads JS from your dev server ◀─────────
                 (through the tunnel)
```

## Quick start

1. **On the Mac**, install the host (Xcode must already be installed):

   ```bash
   curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash
   ```

   It sets up the Mac and ends by showing a pairing code.

2. **On your computer**, install the client. Windows, in PowerShell:

   ```powershell
   irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 | iex
   ```

   macOS or Linux:

   ```bash
   curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-client.sh | sh
   ```

3. **Open iosway.** In a terminal, in any folder:

   ```bash
   iosway
   ```

   The iosway app opens, and the command returns. New session lists the Macs on your network. Pick yours, type the code the Mac shows (`iwh pair` shows a new one), and pick a simulator: it opens in a tab. Add more sessions, on the same Mac or another, as tabs.

4. **Run.** Start your dev server in your project (`npx expo start --dev-client`). The app notices it and asks which session to connect it to, then syncs, builds and launches there; the steps show in that session's output panel. Or run `iosway run ios` in the project.

Every step is also a command, if you prefer the terminal: `iosway pair`, `iosway view`, `iosway run ios` (see [Daily use](docs/guide/daily-use.md)).

## Guide

- [Set up the Mac](docs/guide/install-host.md): requirements, what setup does, updating, Mac commands
- [Install the client](docs/guide/install-client.md): Windows, macOS and Linux
- [Pairing](docs/guide/pairing.md): codes, several Macs, several computers, lost connections, checks
- [Daily use](docs/guide/daily-use.md): the window and its server, the keys, and every command
- [The simulator window](docs/guide/simulator-window.md): mouse and keyboard, recording, quality, fallback mode
- [Your backend and other ports](docs/guide/backend-ports.md): the tunnel, `iosway reverse`, direct mode, one Mac as both sides
- [Sync and builds](docs/guide/sync.md): what's synced, when it builds
- [AI agents](docs/guide/ai-agents.md): `iosway mcp`, so Claude Code, Cursor and others check their own changes on the simulator
- [Troubleshooting](docs/guide/troubleshooting.md)
- [Security](docs/guide/security.md)
- [Architecture](docs/guide/architecture.md): the pieces, the tunnel, the live view, adding frameworks

## Code signing

The Windows programs (`iosway.exe` and `iosway-agent.exe`) are not code-signed yet. Install them with the PowerShell command above. On Windows 11 with Smart App Control turned on, Windows blocks unsigned programs and has no per-app exception, so iosway can't run there until it is signed.

Privacy: this program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. (iosway only talks to the Mac you pair it with.)

## Credits

The live view is built on Meta's [idb](https://github.com/facebook/idb) (MIT License). `proto/idb.proto` is copied from it unchanged apart from a header comment.

## License

[MIT](LICENSE). Contributions are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).
