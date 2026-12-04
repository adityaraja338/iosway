# AI agents

`iosway mcp` lets an AI coding agent (Claude Code, Cursor, VS Code's agent mode, anything that speaks MCP) check its own changes on the Mac's simulator. After it edits your app, it can start the app, read the screen, tap through the flow it touched, wait for the result, look at a screenshot and read the logs, then fix what's wrong before it tells you it's done.

The agent runs on your computer; the simulator runs on the paired Mac. If nothing is running when the agent starts checking (no Metro, no app, the Mac asleep), it starts everything itself.

## Setup

Pair with the Mac first ([Pairing](pairing.md)), and make sure the Mac has idb_companion (`iwh setup` installs it; `iwh setup --only idb-companion` adds just that).

**Claude Code:** in your project folder, run

```bash
claude mcp add iosway -- iosway mcp
```

**Cursor** (`.cursor/mcp.json` in the project) and **VS Code** (`.vscode/mcp.json`; VS Code calls the key `servers` instead of `mcpServers`):

```json
{
  "mcpServers": {
    "iosway": { "command": "iosway", "args": ["mcp"] }
  }
}
```

The server works on the project in the folder it is started in. If the agent starts it somewhere else, add `--project <folder>`. Other options: `--metro-port <n>` (default 8081) and `--device "<simulator name>"`.

## The loop

1. `app_status`: is the Mac reachable, does it have the agent tools and idb_companion, is Metro running.
2. `run_app`: starts Metro if nothing runs on its port, syncs, builds only if native code changed, installs, launches, and returns the run's steps, any build errors and the screen.
3. `describe_ui`: the screen as JSON, to check the change and find what to tap.
4. Act: `tap`, `type_text`, `scroll`, `swipe`, `press_button`.
5. `wait_for`: until an element appears or goes, or the UI is idle.
6. `screenshot` for what text can't show (layout, colours, images), and `logs` when something didn't work.

After a JS change, Fast Refresh usually updates the app; `reload_app` is there when it doesn't. After a native change, call `run_app` again.

## Tools

| Tool | Does |
|---|---|
| `app_status` | Mac reachable, its version, agent tools and idb_companion; Metro running and whether this server started it; project and simulator. Cheap; call it first. |
| `run_app` | Gets the app on screen: wakes the Mac, starts Metro if needed, syncs, builds if needed, installs, launches, then describes the screen. `device`, `rebuild`. |
| `reload_app` | Reloads the JavaScript through Metro (relaunches the app if Metro doesn't answer), then returns the screen once it settles. |
| `screenshot` | PNG, 400 px wide (`full: true` for full size). |
| `describe_ui` | Elements with role, label, value, id (testID), frame in points and enabled. Interactable ones by default; `all: true` for everything, `match` to filter. `errorScreen` is set when the red error screen shows. |
| `tap` | By `label`, `id` or `text`, or at `x`,`y`. None or several matching is an error listing them; `index` picks one. |
| `type_text` | Types `text` into the focused field, or taps the field `label` first. |
| `scroll` | `direction` up, down, left or right; `amount` 0.1–0.9 of the screen. |
| `swipe` | From `x`,`y` to `x2`,`y2` (points). |
| `press_button` | `home` or `lock`. |
| `wait_for` | Until `label` or `text` appears (or is `gone`), or with neither until the UI is idle. `timeout_ms` up to 30000 (default 5000). Times out with what the screen showed. |
| `logs` | `source: "metro"` (JS console and bundling errors) or `"native"` (the app's simulator log): new lines since the last call, 200 at a time. |

Failures come back as tool errors that say what to do next ("No element labelled 'Sign in'. Interactable elements now: 'Log in' (button), …"), and the server keeps serving.

## Limits

- **Metro you started yourself** is used as is and never stopped. Its output is in your terminal, so `logs` with `metro` can't return it. Metro the server started stops when the agent closes the server.
- **Expo only**, like `iosway run ios`.
- Labels come from the accessibility tree: give elements an `accessibilityLabel` or `testID` when their text isn't unique.
- `describe_ui` lists interactable elements by default (`all: true` for static text too), while `wait_for` with `text` matches any element. `run_app` and `reload_app` wait (up to 90 s) for the JS bundle to load; if it's still loading, the screen comes back with `notReady`.
- Not in it yet: video recording, push notifications, location, permissions, appearance, erase/reset, files from the app's container, crash reports, the "an agent is controlling this simulator" banner in the window, a read-only mode, and `iosway ui …` commands. Use the matching `iosway sim …` commands yourself meanwhile.

## Troubleshooting

**"idb_companion isn't installed on the Mac".** The screen tools need it. On the Mac: `iwh setup --only idb-companion`.

**"The Mac's iosway-host is too old for agent tools".** The Mac's host predates the agent routes (protocol 3). On the Mac: `npm i -g iosway-host@latest`.

**"The app was started before accessibility was on; relaunch it".** The simulator's accessibility was switched on after the app launched, so the screen reads as empty. `describe_ui` relaunches the app once by itself; if it still says so, call `reload_app` or `run_app`.

**The agent doesn't see the tools.** Check that `iosway mcp` starts in the project folder (or has `--project`), and that `iosway doctor` passes there.
