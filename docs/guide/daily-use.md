# Daily use

Start your dev server as usual in one terminal, then `simcast` in a second one, inside your project:

```bash
npx expo start --dev-client      # terminal 1: Metro, as today
simcast                        # terminal 2: then press i
```

The dev server's own output stays in its terminal. simcast's (sync, build, tunnel, connection) streams in the second one.

## The interactive session

`simcast` with no arguments, in a terminal and inside a project, opens a session driven by single keys. A hint line at the bottom lists them:

```
 i iOS · a Android · r reload · v window · d checks · l logs · ? keys · q quit
```

| Key | What it does |
|---|---|
| `i` | Run on iOS: sync, build on the Mac if native code changed, install and launch in the simulator (as `simcast run ios`) |
| `a` | Run on Android on this computer (as `simcast run android`). It runs in this terminal; the session comes back when it ends |
| `r` | Reload the app, through the dev server's reload message on Metro's port |
| `v` | Open the [simulator window](simulator-window.md) |
| `d` | Checks of both machines: this computer's, then the Mac's (as `simcast doctor`) |
| `l` | Follow the app's native logs from the simulator, on and off |
| `c` | Clear the screen |
| `?` | List the keys |
| `q` or Ctrl+C | Quit |

Keys work in upper or lower case. While an iOS run is going, other keys say `Busy: iOS run in progress`, except `q`. Quitting during a run stops waiting for it; the Mac keeps building, and the build is cached for next time.

The session keeps the connection to the Mac open while it runs. If the Mac stops answering, it says so and reconnects by itself; you don't have to restart it.

Outside a project, or when the output isn't a terminal (a script, a pipe), `simcast` prints its help instead.

The first iOS run does a full native build and can take several minutes on a base Mac mini. Later runs skip the build unless native code changed (see [Sync and builds](sync.md)).

A run starts a small helper in the background that keeps the tunnel to the Mac up, so the app keeps reloading from your dev server after the session ends. `simcast tunnel` shows it, and `simcast tunnel stop` ends it.

## Commands

Everything the keys do is also a command, for scripts or when you prefer them:

| Command | What it does |
|---|---|
| `simcast run ios` | Sync, build if native code changed, install, launch |
| `simcast run ios --device "iPhone 16e"` | Pick a simulator by name, partial name or UDID |
| `simcast run ios --rebuild` | Force a native build |
| `simcast run ios --clean` | Regenerate `ios/` and wipe the Xcode build folder |
| `simcast run ios --verbose` | Show the full build output |
| `simcast run ios --show-mac` | Also open Device Hub or Simulator on the Mac |
| `simcast run ios --direct` | Let the Mac connect to Metro on this computer's address instead of the tunnel (see [Direct mode](backend-ports.md#direct-mode)) |
| `simcast run ios --metro-port 8082` | Metro's port on this computer, when it isn't 8081 |
| `simcast run android` | Run `npx expo run:android` on this computer |
| `simcast view` | Open the [simulator window](simulator-window.md) |
| `simcast doctor` | Check this computer and the Mac |
| `simcast sync` | Copy changed project files to the Mac without building |
| `simcast reverse 3000` | Make `localhost:3000` on the Mac reach port 3000 on this computer (see [Your backend](backend-ports.md)) |
| `simcast tunnel` | Show the tunnel to the Mac and its ports (`simcast tunnel stop` ends it) |
| `simcast wake` | Wake the Mac with Wake-on-LAN |
| `simcast unpair` | Forget the Mac, here and on the Mac |
| `simcast devices` | List simulators on the Mac |
| `simcast sim dark` / `light` | Switch appearance |
| `simcast sim url myapp://profile/42` | Open a deep link |
| `simcast sim location 37.33,-122.01` | Set the simulated location (`clear` to reset) |
| `simcast sim push payload.json` | Send a push notification to your app |
| `simcast sim screenshot` | Save a screenshot on this computer |
| `simcast sim erase` | Reset the simulator to factory state |
| `simcast logs` | Stream your app's native logs (`--all` for everything) |
| `simcast stream-test` | Check the simulator's screen stream without the window |

`simcast --help` lists them all. JS `console.log` output appears in the dev server's terminal as usual.
