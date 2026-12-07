# Daily use

Type `iosway` (or `iwa`, its short name) in a terminal, in any folder:

```bash
iosway
```

It opens the iosway app and returns at once; `iosway start` does the same. There is one app per computer: running it again brings the app's window forward. Start your dev server as usual in your project:

```bash
npx expo start --dev-client
```

The dev server's own output stays in its terminal. What iosway does for a session (sync, build, launch) shows in that session's output panel in the app.

## The app

The app holds sessions. A session is one paired Mac and one of its simulators. You can have several at once, on the same Mac or on different Macs.

- **The left panel** lists the sessions: the Mac, the simulator, the project and its Metro (`No Metro`, `Metro :8081 → Mac :18081`, or `Metro stopped`). The selected one has **Stop** and **Pop out**. **New session** is at the bottom. A session an AI agent uses has an **AI** badge (see [AI agents](ai-agents.md)).
- **Stop** asks "Stop <simulator>?" first. Then the session ends and its simulator shuts down on the Mac, unless another session shows the same simulator. **Close the session** on a pop-out does the same (its own question already asked), and **Quit** shuts down every simulator the app has a session on, whoever booted it.
- **One PC per simulator.** While one computer shows a simulator, another computer can't open it: New session shows it greyed out as "in use by <computer>", and a session that tries anyway shows "<simulator> is in use by <computer>." It becomes free once the first computer's sessions on it end. Your own tab and pop-out of the same simulator are fine.
- **The tabs** across the top switch sessions. A tab is named after its simulator, plus the Mac when two sessions use simulators with the same name. Switching is instant: a session in a background tab keeps its connection and its last picture, and the Mac stops sending it video until you come back.
- **The output panel** at the bottom shows the selected session's run: sync, build, launch, and errors.
- **Pop out** moves a session into its own window, sized to the phone. Its tab stays, and both control the same simulator. Closing a pop-out asks: **Back to the app** (the session keeps running in its tab), **Close the session**, or **Cancel**.

New session first shows the home screen, which lists the Macs in three groups:

- **Paired:** Macs this computer is paired with that answer now. Open goes on to pick one of that Mac's simulators.
- **On this network:** Macs Bonjour finds that aren't paired. Pair asks for the code the Mac shows (`iwh pair`). See [Pairing](pairing.md).
- **Paired before:** paired Macs that don't answer now. Wake (when the Mac's Wake-on-LAN address is known) or Forget.

The list refreshes by itself every few seconds, and has a Refresh button. Then you pick a simulator that no session on that Mac uses yet, and the new session opens in its own tab. A session's simulator stays fixed; for another simulator, start another session.

Opening a Mac in the app doesn't change the Mac the commands use. Only pairing does, or `iosway macs use` (`iosway macs` shows it).

The simulator itself is described in [The simulator window](simulator-window.md).

## Expo, noticed

The app looks for Expo's dev server on this computer, on ports 8081 to 8085, whatever folder you started it in. When one starts, it asks:

```
Metro started for my-app on :8081.
Connect it to:
  [iPhone 17]
  [iPad Air]
  [New session]
                       [Not now]
```

When exactly one session has no running Metro, it is picked already, and Enter connects it. Connect does what `iosway run ios` does in that project, on that session's Mac and simulator: sync, build on the Mac if native code changed, install and launch. The steps show in that session's output panel. New session opens a new session first, then connects it. After Not now, it asks again only once that dev server has stopped and started again.

Two Expo apps (on 8081 and 8082, say) can each be connected to their own session, on one Mac or two. Each gets its own port on the Mac.

iosway never starts, stops or restarts a dev server you started.

## Closing the app

Closing the main window asks **Quit iosway?**, with how many sessions end and that their simulators shut down. Quit shuts those simulators down on their Macs (it waits up to about 3 seconds for the Macs to hear it), stops every session (a recording in progress is saved first), closes the pop-outs and removes the sessions' Metro ports from the tunnel; Cancel keeps everything.

The first iOS run does a full native build and can take several minutes on a base Mac mini. Later runs skip the build unless native code changed (see [Sync and builds](sync.md)).

A run starts a small helper in the background, one per Mac, that keeps the tunnel to that Mac up, so the app keeps reloading from your dev server after a run ends. It exits by itself once that Mac has no tunnel ports left. `iosway tunnel` shows the helpers, and `iosway tunnel stop` ends them.

When the output isn't a terminal (a script, a pipe), plain `iosway` prints its help instead.

## Commands

Everything the app does is also a command, for scripts or when you prefer them. Commands use the Mac in use (`iosway macs`):

| Command | What it does |
|---|---|
| `iosway run ios` | Sync, build if native code changed, install, launch |
| `iosway run ios --device "iPhone 16e"` | Pick a simulator by name, partial name or UDID |
| `iosway run ios --rebuild` | Force a native build |
| `iosway run ios --clean` | Regenerate `ios/` and wipe the Xcode build folder |
| `iosway run ios --verbose` | Show the full build output |
| `iosway run ios --show-mac` | Also open Device Hub or Simulator on the Mac |
| `iosway run ios --direct` | Let the Mac connect to Metro on this computer's address instead of the tunnel (see [Direct mode](backend-ports.md#direct-mode)) |
| `iosway run ios --metro-port 8082` | Metro's port on this computer, when it isn't 8081 |
| `iosway run android` | Run `npx expo run:android` on this computer |
| `iosway pair` | Pair with a Mac (see [Pairing](pairing.md)) |
| `iosway start` | Open the app, or bring it forward (plain `iosway` does the same) |
| `iosway view --device "iPhone 16e"` | Open the app on that simulator of the Mac in use: its tab if a session has it, otherwise a new session |
| `iosway doctor` | Check this computer and the Mac |
| `iosway sync` | Copy changed project files to the Mac without building |
| `iosway reverse 3000` | Make `localhost:3000` on the Mac reach port 3000 on this computer (see [Your backend](backend-ports.md)) |
| `iosway tunnel` | Show the tunnel to the Mac and its ports (`iosway tunnel stop` ends it) |
| `iosway wake` | Wake the Mac with Wake-on-LAN |
| `iosway macs` | List the paired Macs, the one in use first (●) |
| `iosway macs use Studio` | Use the Mac called Studio from now on |
| `iosway unpair` | Forget the Mac in use, here and on the Mac (`iosway unpair Studio` forgets that one) |
| `iosway devices` | List simulators on the Mac |
| `iosway sim dark` / `light` | Switch appearance |
| `iosway sim url myapp://profile/42` | Open a deep link |
| `iosway sim location 37.33,-122.01` | Set the simulated location (`clear` to reset) |
| `iosway sim push payload.json` | Send a push notification to your app |
| `iosway sim screenshot` | Save a screenshot on this computer |
| `iosway sim erase` | Reset the simulator to factory state |
| `iosway logs` | Stream your app's native logs (`--all` for everything) |
| `iosway stream-test` | Check the simulator's screen stream without the window |
| `iosway mcp` | Serve the simulator to an AI agent over MCP (see [AI agents](ai-agents.md)) |

`iosway --help` lists them all. JS `console.log` output appears in the dev server's terminal as usual.
