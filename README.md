# devbridge

Use a Mac's iOS Simulator from Windows, Linux or another Mac. Any Mac on your network hosts the simulator and does the occasional native build; your editor, dev server, Android emulator and backend stay on your own computer. The simulator opens in a native window on your desktop, and your app loads its JavaScript from your computer through a tunnel. Expo is the first framework it supports.

```
Your computer (Windows, macOS, Linux)        Mac
─────────────────────────────────────        ───
editor, dev server (Metro :8081),            devbridge-host :7878
Android emulator, backend                      ├─ synced copy of your project
                                               ├─ installs dependencies (when the lockfile changes)
devbridge ───────── sync changed files ────▶   ├─ native build, only when native code changes
          ◀──────── live build output ──────   ├─ install + launch in the simulator
                                               └─ app opens http://localhost:8081
app loads JS from your dev server ◀─────────
                 (through the tunnel)
```

## Quick start

1. **On the Mac**, install the host (Xcode must already be installed):

   ```bash
   curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash
   ```

   It sets up the Mac and ends by showing a pairing code.

2. **On your computer**, install the client. Windows, in PowerShell:

   ```powershell
   irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex
   ```

   macOS or Linux:

   ```bash
   curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-client.sh | sh
   ```

3. **Pair**, and type the code the Mac shows:

   ```bash
   devbridge pair
   ```

4. **Run.** Start your dev server (`npx expo start --dev-client`), then in a second terminal, inside your project:

   ```bash
   devbridge
   ```

   Press `i` to run on iOS, `v` to open the simulator window, `?` for the other keys.

## Guide

- [Set up the Mac](docs/guide/install-host.md): requirements, what setup does, updating, Mac commands, upgrading from 0.7
- [Install the client](docs/guide/install-client.md): Windows, macOS and Linux
- [Pairing](docs/guide/pairing.md): codes, several computers, lost connections, checks
- [Daily use](docs/guide/daily-use.md): the interactive session, its keys, and every command
- [The simulator window](docs/guide/simulator-window.md): mouse and keyboard, recording, quality, fallback mode
- [Your backend and other ports](docs/guide/backend-ports.md): the tunnel, `devbridge reverse`, direct mode, one Mac as both sides
- [Sync and builds](docs/guide/sync.md): what's synced, when it builds
- [Troubleshooting](docs/guide/troubleshooting.md)
- [Security](docs/guide/security.md)
- [Architecture](docs/guide/architecture.md): the pieces, the tunnel, the live view, adding frameworks

## Credits

The live view is built on Meta's [idb](https://github.com/facebook/idb) (MIT License). `proto/idb.proto` is copied from it unchanged apart from a header comment.

## License

[MIT](LICENSE). Contributions are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).
