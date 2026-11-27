# Architecture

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
devbridge-view ◀─── simulator video ────────   idb_companion
               ──── touches and keys ───────▶
```

The Mac only runs the simulator and the occasional native build. Your dev server, the Android emulator, your backend and your editor stay on your computer.

## The pieces

| Piece | Where | What it is |
|---|---|---|
| `devbridge-host` | `src/agent/` (Node.js) | The host on the Mac: HTTP and WebSocket server on port 7878, sync, builds, the simulator, pairing, the tunnel's Mac side, the live view |
| `devbridge` | `crates/cli/` (Rust) | The client command and its interactive session |
| client core | `crates/core/` (Rust) | Pairing, sync, the protocol, the tunnel's client side, checks; shared by the command and the window |
| `devbridge-view` | `desktop/` (Rust) | The native simulator window, on Windows, macOS and Linux |

The wire protocol between them is described in [docs/protocol.md](../protocol.md). A client and a host one minor version apart work together; new features are advertised by the host, and the client skips what an older host doesn't have.

## The tunnel

The app on the Mac reaches your dev server at `localhost:8081`. The host listens there, on the Mac's own loopback, and passes each connection through a tunnel that your computer opens. The Mac never connects to your computer, so your computer needs no firewall rule. Ports you add with `devbridge reverse` go through the same tunnel. See [Your backend and other ports](backend-ports.md).

## The heartbeat

While a session, a window or a streaming command runs, the two sides exchange a heartbeat every second, so each notices within about 3 seconds when the other is gone. See [Pairing](pairing.md#when-the-connection-drops).

## The live view

On the Mac, the host starts Meta's `idb_companion` for the simulator you open. The companion reads the simulator's own screen and encodes it with the Mac's hardware H.264 encoder, sending a frame only when the screen changes. The window on your computer decodes it with your system's decoder (see [Video decoding](simulator-window.md#video-decoding)). One connection carries the video one way and your input the other way, as it happens: a drag moves the iOS finger while you move the mouse.

idb_companion handles the differences between Xcode versions itself (it uses the Indigo input path on Xcode 26 and the newer `dtuhidd` service on Xcode 27), so devbridge works the same on both.

## Frameworks

How a project is synced, built and launched comes from a recipe in `src/agent/recipes/`. Expo (`expo.js`) is the first; the session, the window, the tunnel and pairing don't depend on it. Adding a framework means adding a recipe; see [CONTRIBUTING.md](../../CONTRIBUTING.md).
