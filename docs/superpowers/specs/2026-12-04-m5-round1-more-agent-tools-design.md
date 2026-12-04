# M5 round 1: more agent tools, a read-only mode, every action logged

Approved 2026-12-04 (short design). Follows `2026-12-04-m5-agent-mcp-design.md` (0.11/0.12 shipped `iosway mcp` with 12 tools).

## Why

The maintainer wants M5 finished before M6. An agent checking a change often needs more than tap and look: dark mode, a deep link, a location, a push, a long press, a crash report, a video of what it did. The user also wants a way to let an agent look without touching, and a record of what it did, without new storage.

## Goals

- New MCP tools, **one per action** (approach A; picked by the maintainer):
  - `list_devices` — the Mac's simulators (name, udid, OS, booted).
  - `boot_device {device}` — boot one; later calls use it (same as `--device`).
  - `open_url {url}` — open a link in the simulator (deep links, universal links).
  - `set_appearance {mode: dark|light}`.
  - `set_location {lat, lon}` or `{clear: true}`.
  - `send_push {payload}` — an APNs JSON payload to the app under test.
  - `long_press {label|id|text|x,y, seconds?}` — default 1 s.
  - `record_start` / `record_stop {path?}` — screen video; `record_stop` saves the MP4 on the PC (default: the OS temp folder) and returns the path, never the bytes.
  - `crashes {since?}` — the app's crash reports on the Mac (newest first, capped), with the crashing thread's top frames.
  - `grant_permission {service}` — camera, photos, location, microphone, contacts, … for the app under test.
  - `erase_device` — wipe the simulator (all apps and data). Description says so plainly.
- `iosway mcp --read-only`: only the tools that don't change anything (`app_status`, `list_devices`, `screenshot`, `describe_ui`, `wait_for`, `logs`, `crashes`). The others aren't listed, and calling one anyway is an `isError` result.
- Every action an agent takes is a line in the Mac host's log (`~/Library/Logs/iosway-host.log`), as `ui tap` already is: the tool, its target and the device, marked `(agent)`. No new files or storage.

## Non-goals

- `iosway ui …` CLI commands and `--json` on every command (the maintainer dropped them).
- The window banner, tap dot and Stop button (round 2).
- Volume buttons (idb has no HID code for them), `pull_file`, other frameworks (M6), the GUI's connect button (M4).

## Anti-goals

- No new setup on the Mac, no new listener on either side, no new storage.
- Never hand the agent raw video or huge logs: paths and capped text only.

## How (decided)

- Reuse what `iosway sim` and the window already call: `POST /sim` (boot, erase, dark/light, url, location, push), `POST /record`, `GET /devices`. Each new tool is a thin wrapper in `crates/cli/src/mcp/tools.rs`.
- New on the host: long press (touch down, wait, touch up through the existing input path), `GET /crashes` (the simulator app's `.ips` reports in `~/Library/Logs/DiagnosticReports`, matched to the last launched app), `POST /sim` action `grant` (`simctl privacy <udid> grant <service> <bundleId>`). The app under test is the one the host last launched on that device.
- The agent marks its calls with a request header (`X-Iosway-Caller: mcp`), and the host logs those actions. `PROTOCOL` goes to 4 for the new routes; `app_status` and the new tools check it the way `ui_supported` does today.

## Left to the builder

Exact tool descriptions, how the crash summary is cut, the default `record_stop` file name, the read-only error text.
