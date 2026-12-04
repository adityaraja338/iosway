# M5: an AI agent checks its own changes on the simulator (`iosway mcp`)

Date: 2026-12-04. Status: design, waiting for the maintainer's approval.

## Intent

The maintainer edits an Expo app with Claude Code on a Windows (or Linux, or Mac) PC. After Claude Code changes the app, it should check its own work the way a person would: look at the screen, tap through the flow it touched, see that it behaves, and fix what's wrong before saying it's done. The simulator runs on a Mac on the network (iosway's host); the agent runs on the PC.

If nothing is running when the agent starts checking (no Metro, no app on the simulator, the Mac asleep), it starts everything itself.

**Done when:** on the maintainer's Windows PC, with nothing running, Claude Code is asked to change a visible text and a button's behaviour in the test app (`C:\Users\adi\simcast-test`), and through `iosway mcp` alone it: starts Metro and the app, finds the changed text in the screen description, taps the button by its label, waits for the result, and reports what it saw, including a screenshot. A second run where the change has a JS error shows the agent reading the red error screen and Metro's error and fixing it.

## Goals

- One MCP server, `iosway mcp` (stdio), in the existing Rust client. Set up with one command: `claude mcp add iosway -- iosway mcp` (run in the project folder or with `--project`).
- The agent can: bring the app up (start Metro, sync/build/install/launch, wake the Mac), reload it, see it (screenshot and the screen as text), act on it by element label (tap, type, scroll, swipe, home), wait for it to settle or for an element, and read what went wrong (Metro output with JS `console.*` and bundling errors, native logs).
- Errors say what to do next: "No element labelled 'Sign in'. Interactable elements now: 'Log in' (button), 'Email' (text field), …", never just "failed".

## Non-goals (later, M5 follow-ups)

- Video recording, push notifications, location, permissions, appearance, erase/reset, files from the app container, crash-report tools.
- Regression suites or test files; XCTest.
- The GUI's "Connect to Claude Code" button (M4); `iosway ui …` CLI commands (thin wrappers over the same host routes, can follow).
- The "Claude is controlling this simulator" banner in the window and a read-only mode.
- Frameworks other than Expo (same as `run ios` today).

## Anti-goals

- Never stop or restart a Metro (or app, or tunnel) the user started. The MCP server only stops what it started itself.
- Never act on anything but the paired Mac's simulators (no shell, no file access on the Mac, no arbitrary URLs beyond `open_url` into the simulator).
- No new setup step on the Mac and no new network listener on either side.
- Don't flood the agent's context: screenshots scaled down by default, screen descriptions compact (interactable elements by default), logs returned since the last read with a cap.

## Constraints

- Client: Rust, `crates/core` (protocol, client) + `crates/cli` (commands). Runs on Windows, macOS, Linux. Host: Node, `src/agent/*`. No users besides the maintainer: no back-compat needed, but the client must say "update the Mac" against an older host (existing protocol/version check).
- Screen reading and input go through idb_companion, which the host already runs for the live view (`src/agent/live.js`: `companionFor(udid)`, `sendHid`). The vendored `proto/idb.proto` has `accessibility_info` (formats, `filter: FILTER_INTERACTABLE`, `match`, `marker`), `accessibility_action` (tap/scroll/set value/drag/wait by marker or point) and `accessibility_quiescence`. Whether the idb_companion build that `iwh setup` installs supports each of these fields is **unverified**; step 1 of the plan is a spike on the real Mac to confirm (the proto notes older servers silently fall back to the legacy format).
- **If the spike finds the installed idb_companion too old** (my call, not the maintainer's): use the newer fields where the companion supports them, and otherwise do the work in the host: read `accessibility_info` in the basic format, filter and match labels in Node, tap at the element's frame through the existing `hid` path, and poll for "idle" by comparing screen descriptions. Raising the pinned idb_companion version in `src/agent/checks.js` (v1.7.8 today, arm64 tarball; Intel via Homebrew) is allowed when a newer release has what we need: `iwh setup` already installs and upgrades it, so that isn't a new setup step. Every feature must still work on whatever setup installs, Intel included, through the host-side fallback.
- idb_companion is optional today (the window falls back to a slow view-only mode without it). For `iosway mcp` it is required: tools that need it fail with "idb_companion isn't installed on the Mac: run `iwh setup --only idb-companion` on the Mac".
- Tests never touch the real host (port 7878, `~/.iosway`, `~/.config/iosway`, LaunchAgents); use the existing fakes (`test/fakes/`) and the e2e fake host.

## Approaches considered

1. **MCP server inside the Rust client (chosen).** Reuses discovery, wake, the authenticated connection, sync, `run ios` and the tunnel; owns Metro, so it can hand the agent Metro's output. The host gains a few routes for the screen-as-text and element actions. Cost: new Rust code for the MCP server and Metro process management.
2. A Node MCP shim calling `iosway ui … --json` per action: quick, but a new process and connection per action, and it can't own Metro across calls without becoming approach 1 with an extra layer.
3. MCP server on the Mac host: closest to the simulator, but the Mac can't start Metro or the build from the PC, and it adds a network service on the Mac.

The maintainer picked 1.

## Design

### The MCP server (`iosway mcp`, crates/cli + crates/core)

- stdio JSON-RPC MCP server. Started by the agent with the project folder as its working directory; `--project <dir>` overrides. Finds the project root the way `run ios` does.
- Holds one client connection to the paired Mac for its lifetime (reconnects and wakes the Mac like the session does).
- **Owns Metro when it has to:** if nothing answers on the project's Metro port (8081 by default), it starts the Expo dev server with the same command doctor recommends (`metro::expo_start_command`, `--dev-client` only when the project has expo-dev-client), in the background, non-interactive (no TTY: CI-style env so Expo doesn't prompt), and keeps the last N lines (e.g. 2000) of its output in memory. If Metro was already running, it uses it and says so; its output is then not available (the tool says where it is: the user's own terminal).
- Starts the tunnel and runs the app through the same code as `iosway run ios` (sync, build only when native code changed, install, launch), returning the result and any build errors.
- On exit (stdin closed), stops only the Metro it started. The tunnel helper stays as today.

### Tools (first version)

| Tool | Does |
|---|---|
| `app_status` | Mac reachable/awake, paired, idb_companion present, Metro running (and whether this server owns it), app installed/running on which simulator. Cheap; the agent calls it first. |
| `run_app` | Everything needed to get the app on screen: wake the Mac, start Metro if needed, tunnel, sync, build if needed, install, launch. Optional `device`. Returns steps taken, build errors, and a compact screen description when done. |
| `reload_app` | Reload JS (Metro's reload; falls back to relaunching the app). For when Fast Refresh didn't pick a change up. |
| `screenshot` | PNG, scaled to a max width (default ~400 px; `full: true` for full size). |
| `describe_ui` | The screen as compact JSON: role, label, value, identifier, frame, enabled. Interactable elements by default; `all: true` for everything; `match: "text"` to filter. Also flags the Expo red error screen when present. |
| `tap` | By `label` (or `id`, or `text` match) or by `x`,`y`. Not found → error listing the visible interactable labels. |
| `type_text` | Into the focused field, or into the field with `label` (tap first). |
| `scroll` / `swipe` | Direction and amount, or from/to points. |
| `press_button` | `home`, plus whatever idb's `hid` supports cheaply (lock, volume) only if trivial. |
| `wait_for` | Until an element with `label`/`text` appears or disappears, or until the UI is idle (`accessibility_quiescence`); timeout with what the screen showed instead. |
| `logs` | `source: "metro"` (JS console and bundling errors, from the Metro it owns) or `"native"` (the app's simulator log, as `iosway logs`). Returns lines since the last call, capped. |

Tool names, exact argument names and the result JSON shapes are the builder's call, as long as the table's behaviour holds and results are structured.

### Host routes (src/agent, Node)

New authenticated routes beside `POST /input`, served through the device's idb_companion:

- `POST /ui/describe` → `accessibility_info` (format COMPLETE when supported, else NESTED/LEGACY normalised to one compact shape; filter, match).
- `POST /ui/action` → `accessibility_action` (tap/scroll/set value/drag/wait by marker or point), with the "not found" case returning the interactable labels.
- `POST /ui/idle` → `accessibility_quiescence` with a timeout.
- Coordinate taps, swipes, typing and the home button reuse the existing `POST /input` / `hid` path.
- Each action is logged in the host log ("ui tap 'Sign in' on iPhone 17e (agent)").
- The protocol doc (`docs/protocol.md`) gains these routes. The client refuses with "update the Mac" when the host is older than the version that added them.

### Docs

- `docs/guide/ai-agents.md`: what it does, the `claude mcp add` line (and Cursor/VS Code equivalents), the loop (app_status → run_app → describe_ui → act → wait_for → screenshot/logs), limits.
- `AGENTS.md` (or a short Claude Code skill) describing that loop for agents.
- README Guide list entry; PROGRESS/TODO updates.

### Testing

- Host: tests for the three routes against a fake idb_companion (extend `test/fakes/`), including not-found errors and the older-format fallback.
- Client: MCP protocol tests over stdio (initialize, tools/list, a tool call) against the e2e fake host; Metro ownership tests with a fake `npx` (starts only when the port is free; never stops a Metro it didn't start).
- Real Mac + Windows PC: the "Done when" run above.

## Left to the builder

- The MCP implementation (the `rmcp` crate if it fits the workspace's tokio, else a small hand-rolled JSON-RPC loop), tool argument names, result shapes, log and screenshot caps.
- How the accessibility JSON is normalised and which fields are kept.
- How Metro is started without a TTY on each OS and how its port is detected.
- Release: 0.11.0, with the plan's split into commits.
