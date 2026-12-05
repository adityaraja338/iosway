# M5 round 2: one iosway app, many sessions, agents attach to them

Approved by the maintainer on 2026-12-05 (brainstorm and spec review). This design follows `2026-12-04-m5-round1-more-agent-tools-design.md` (0.13) and replaces parts of `2026-12-04-m4-window-first-iosway-design.md` (0.14): the terminal server and the server ↔ window link are removed.

## Intent

An AI agent on the PC should use the same simulator that the person is watching, not start a separate one of its own. The person should see what the agent does and be able to stop it. So on each PC there is **one iosway app**: a window that holds every **session** (one Mac and one simulator). The person drives the sessions from it, and AI agents (`iosway mcp`) find the running app, list its sessions and attach to one. A Mac's host serves several sessions at once, from one PC or from several.

## Words

- **The app:** the `iosway-agent` process started by `iwa start` (or `iosway-agent start`). It owns a main window, and it is also the server on the PC. Closing the main window (after a confirmation) quits the app.
- **Session:** one paired Mac plus one simulator, shown as a tab in the app. It has an optional Metro (port + project root) connected to it. Two sessions never share a simulator. Several sessions may use the same Mac.
- **Agent:** an `iosway mcp` process (Claude Code, Cursor, …) attached to a session.

## Goals

1. **`iwa start` / `iosway-agent start`** starts the app in the background (detached from the terminal) and opens the main window. If the app is already running, it brings the main window to the front and exits.
2. **Main window:**
   - a left panel listing the sessions (Mac, simulator, project, Metro state, an "AI" badge when an agent is attached)
   - tabs across the top for switching quickly
   - **New session** on any available paired Mac (the M4 home screen's Mac list and pairing are reused for picking or pairing a Mac)
   - **Stop session** on any session
   - optional **pop-out**: the session also opens in its own window (same process). The tab stays, with its video and controls: one session, two places to control it. Closing a pop-out asks: **Back to the app** (the window closes, the session stays alive in its tab), **Close the session**, or **Cancel**
   - a per-session **output panel** for run output and logs (this replaces the terminal server's output)
3. **Metro popup:** when a Metro starts on the PC (Expo's, found on 8081–8085 as today), one popup in the main window reads "Metro started for <project> on :<port>. Connect it to: [each session] [New session]". If exactly one session has no Metro, it is pre-selected. Connecting runs the app on that session (the existing run path) with that project and port.
4. **Fast tab switching:** only the tab on screen (and any pop-out window) gets video. Background sessions keep their connection to the host open but paused, and the app keeps each session's last frame. Switching shows the last frame at once and resumes the video, with no reconnecting.
5. **Agents use the app:**
   - `iosway mcp` finds the running app. If none runs, it starts it (`iosway-agent start`) and waits for it to be ready.
   - New MCP tools: `list_sessions` (each session's id, Mac, simulator, project, Metro port, attached agents), `attach_session {id}`, `start_session {mac?, device?}` (a new tab in the app).
   - Every existing tool acts on the attached session's Mac, simulator, project and Metro. With exactly one session and none attached, the first tool call attaches to it. With several, a tool call before `attach_session` is an error that lists them.
   - `run_app`, when the session has no Metro: it starts Metro as today, and the app connects it to that session directly (no popup).
6. **The agent shows in the app:** an "AI" badge on the tab and in the left panel, a banner inside the session ("Claude is using this session", with the agent's client name from MCP `initialize`), a dot where it taps, and a **Stop** button.
7. **Stop** (in the banner): cancels the agent's call in flight, and that agent's next call returns, once, an error like "The user pressed Stop in iosway at 14:02 and may be using the simulator. Nothing was done. Check with them or look at the screen (describe_ui) before you continue." After that the agent carries on normally. Nothing the person has to click to hand control back. The app, the session, Metro and the simulator keep running.
8. **The host serves several sessions at once:**
   - several paired PCs connected at once (the "one PC at a time" / `active` / 403 in-use / `force` take-over rule goes)
   - several simulators streaming at once, to one PC or several
   - native builds (`xcodebuild`) queue, one at a time: a second run waiting for a build gets a step "Waiting for the build of <other session>". Syncs, installs, launches, UI actions, screenshots and video never wait for a build.
   - **a Metro port on the Mac per session:** when a session connects a Metro, the host assigns it its own Mac port from a range (first free from 18081 up), and the tunnel maps that Mac port to the session's Metro on its PC. The app is launched with `http://localhost:<assigned port>` as its dev server URL. So two sessions never collide, whether they come from one PC or several, and each PC's Metro can stay on 8081. The client learns the port from the run/session reply and shows it in the session. (The tunnel's test-only port offset already proves Expo's dev client works with a remapped port.) Backend ports from `iosway reverse` are not remapped and get no new handling: today's "port in use on the Mac" error stays. Apps reach a backend through a public URL (ngrok, a deployed API) or the PC's LAN IP and port, which already works because the simulator uses the Mac's network.
   - a per-simulator "in use" count, so the host shuts down a simulator it booted only when no session uses it (TODO M4 follow-up)
9. **A host ID that never changes, readable by a person:** each host's ID is a 9-digit number shown in groups of three (e.g. `482 915 306`), derived from the Mac's hardware UUID (`IOPlatformUUID`): SHA-256 of an iosway-specific prefix plus the UUID, reduced to 9 digits, so the raw hardware ID is never sent. It replaces the 16 random bytes in `~/.iosway/agent.json` as `agentId` everywhere (Bonjour TXT, `/health`, pairing, the client's config). Uninstalling and reinstalling iosway-host (even deleting `~/.iosway`) keeps the same ID, so the app and the client recognise the same Mac (its tokens are gone, so the PC pairs again, onto the same entry). The app, `iwh status` and `iosway macs` show it, so a person can read it out ("my Mac is 482 915 306"). No fallback to a random ID. (A billion values is plenty to tell one person's or one team's Macs apart; it is an identity, not a secret.)
10. **Last, optional (cut if it slows the rest):** `pull_file {path}` (a file from the app's container, saved on the PC like `record_stop`), and a "Connect an AI agent" button in the app that writes the MCP config for Claude Code (`claude mcp add`), Cursor (`.cursor/mcp.json`) or VS Code (`.vscode/mcp.json`) in a folder the person picks.

## Non-goals

- Volume buttons (idb_companion's HID has no key for them; simctl neither).
- Frameworks other than Expo (M6 recipes).
- Builds running side by side on one Mac.
- Internet connections (M9), tray icon, start at login.

## Anti-goals

- No back-compat: the terminal server, its keys and the server ↔ window link are deleted, not kept behind a flag (no users before 0.8 policy).
- Never stop or restart a Metro the person started.
- The app's local endpoint must not be reachable from another machine or usable by another user on the same machine.
- No regression in video latency, input, clipboard or high-DPI on Windows, macOS and Linux.
- Never hand an agent raw video or unbounded logs (unchanged from round 1).

## Approaches

How agents reach the app (picked: A):

- **A. Local TCP on a port the OS picks, plus a file.** The app listens on `127.0.0.1:0` and writes `app.json` (port, a random token, pid) in iosway's config folder, readable only by the user. The file is how anything finds the app; the token proves it is the same user. Same code on Windows, macOS and Linux with tokio. No fixed port, so it cannot collide with the host on 7878 when one Mac runs both. **Picked.**
- B. Unix socket / Windows named pipe. Permissions come from the OS, but two code paths and a new dependency.
- C. A fixed port (e.g. 7877). Rejected: two users on one machine collide, and a token file is still needed.

Where the server lives (picked: the app is the server):

- **The window app is the server, one process.** "Close the window = quit the server" holds by construction. **Picked.**
- A headless daemon plus a GUI client. Rejected: two processes and a lifecycle to keep in sync, for robustness the maintainer doesn't need.
- The M4 terminal server, extended. Rejected by the maintainer ("keep it simple"; one windowed app).

## How (decided)

- **Who runs agent tools:** `iosway mcp` keeps running its tools against the host itself, as today (the same `crates/cli/src/mcp/` code), using the attached session's Mac, simulator, project and Metro port. The app is the coordinator: it holds the session list, Metro and video, and the agent's connection to the app carries: attach/detach, each action's kind and point (for the tap dot), and Stop (app → agent, which cancels the call in flight).
- **One run path** for `iosway run ios`, the app (Metro popup, session panel) and `iosway mcp`: the app cannot call into `crates/cli`, so the run pipeline moves to where both can use it (see Left to the builder).
- **Delete:** `crates/cli/src/cmd/session.rs` (the terminal server and its keys), `crates/core/src/link.rs` and the window's `--link` mode, and the M4 window registry / "replace or new window?" question for the app's windows. `iosway view` and the other CLI commands keep working as standalone commands.
- **Host protocol** goes up one version for the multi-session routes; `app_status` and the client check it as they do today.
- **Docs:** `docs/guide/ai-agents.md`, `AGENTS.md`, the M4 guide pages, `docs/protocol.md`, TODO.md (tick the M5 items, move the M4 follow-up about per-simulator in-use), PROGRESS.md.

## Order (phases, each releasable)

1. **The app:** `iwa start`, the main window with left panel, tabs, sessions (several at once, same or different Macs), per-session output panel, pop-out, Metro popup, paused background video and fast switching, close confirmation. Delete the terminal server and link. Needs the host to stream several simulators to one PC (part of phase 3) — phase 1 may start with sessions on different simulators of one Mac if the host already allows it, otherwise phase 3's host part comes first.
2. **Agents in the app:** `app.json` endpoint, `iosway mcp` starting/finding the app, `list_sessions` / `attach_session` / `start_session`, the AI badge, banner, tap dot and Stop.
3. **The host for several PCs:** drop the active-PC rule, build queue with the waiting step, per-simulator in-use count, the hardware-derived host ID.
4. **Optional:** `pull_file`, the "Connect an AI agent" button.

## Constraints

- Another session is changing the window's fonts in `desktop/`; stay out of the font code until it lands.
- Tests never touch the real host or config (port 7878, `~/.iosway`, `~/.config/iosway`, `~/Library/LaunchAgents`, `~/.local/bin`); use temp homes and test hosts on 7979/7980.
- No new crates without the maintainer's OK.

## Calls made after the builder check (the maintainer can overrule)

- **No sessions yet:** an agent tool that needs a session, with none in the app, starts one itself (the current Mac, a free simulator; `--device` if given) and attaches, so today's "just call `run_app`" flow still works. `start_session` is for a second one.
- **Stop during `run_app`:** the agent's call returns at once, but a sync or build already running on the Mac finishes (as when `iosway run ios` is interrupted today); its result is cached for the next run. No host cancel route.
- **Same project in two sessions:** sync and build of one project are serialised by a per-project lock on the host (syncs of different projects don't wait for builds).
- **Plain `iosway`** (and `iwa`) with no command does what `iwa start` does. `iosway run ios` and the other commands stay standalone; they don't report into the app.
- **Agent's project vs the session's:** the agent's project is its `--project` (default: its folder). If the attached session's Metro serves a different project, `run_app` refuses and says which project the session runs and to use `start_session` or `attach_session`; it never replaces another project's Metro.

## Left to the builder

- Where the shared run pipeline goes (into `iosway_core`, or a small new crate both use) and how the app streams its output into the session panel.
- The wire format between `iosway mcp` and the app (JSON lines over the TCP connection is the obvious fit), and the exact error texts.
- The egui layout details: panel widths, tab look, popup placement, the tap dot's look and how long it stays.
- How background sessions pause on the host's `/live` WebSocket (a pause/resume message, or stop reading and let the host's existing skip-to-keyframe logic drop frames).
- How the app picks a free simulator for a new session, and how it names sessions.
