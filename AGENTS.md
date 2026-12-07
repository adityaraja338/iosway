# Checking an app with iosway

If the `iosway` MCP server is connected (`iosway mcp`), check your changes on the simulator before saying they work:

1. `app_status` (or `list_sessions`), then `run_app` (it opens the iosway app, a session, Metro and your app if they aren't running; call it again after native changes, `reload_app` if Fast Refresh missed a JS change). With several sessions, `attach_session` to the one with your project, or `start_session`.
2. `describe_ui` to find your change on screen and what to tap; `errorScreen` means the red error screen is up.
3. Act by label: `tap`, `type_text`, `scroll`, `swipe`, `press_button`. Then `wait_for` the element you expect, or idle.
4. `screenshot` for layout and colours; `logs` (`metro` for JS errors, `native` for the app process) and `crashes` when something's off. `set_appearance`, `open_url`, `set_location`, `send_push`, `grant_permission` and `long_press` set up the case you're checking.
5. Fix what's wrong and repeat. Errors list what is on screen instead; use those labels, don't guess.
6. If a call says the user pressed Stop in iosway, they may be using the simulator: check with them, or `describe_ui`, before you carry on.

More: [docs/guide/ai-agents.md](docs/guide/ai-agents.md).
