# iosway host protocol

This is the contract between the host on the Mac (`src/agent/`) and its clients:
the Rust client core (`crates/core`), which the `iosway` command (`crates/cli`)
and the simulator window `iosway-agent` (`desktop/`) are built on, on Windows,
macOS and Linux. It is written from the code; if the two disagree, the code wins
and this file needs fixing. (`test/client/` is a Node test driver that speaks
the same protocol.)

Protocol version described here: **2** (iosway 0.9.0). Items marked
**(unverified)** are read from the code but not
confirmed against a real Mac.

The host is the `iosway-host` command, and the server
runs as `iosway-host serve` (`src/agent/cli.js`, which calls `startAgent` in
`src/agent/server.js`). It is installed with npm (`install-host.sh` runs
`npm i -g iosway-host` and `iosway-host setup`) and runs as the
LaunchAgent `com.iosway.host`; see
[docs/guide/install-host.md](guide/install-host.md).

## Transport

- Plain HTTP/1.1 and WebSocket on one port, default **7878** (`DEFAULT_PORT` in
  `src/common.js`; the host's `~/.iosway/agent.json` `port`, `--port` or
  `IOSWAY_PORT` override it). The host listens on `0.0.0.0`.
- No TLS (M9). Traffic, tokens included, is plaintext on the LAN.
- **Discovery:** the host advertises `_iosway._tcp` with Bonjour
  (see Bonjour), and `iosway pair` lists the Macs it finds. Pairing by
  address (`iosway pair <mac-ip>`) always works too.
- JSON bodies are UTF-8 with `content-type: application/json`. The host parses an
  empty body as `{}`.
- The host never times a request out (`server.requestTimeout = 0`), because builds
  are long.
- WebSockets are uncompressed (`perMessageDeflate: false`) and accept messages up to
  1 MiB.

## Authentication and the paired PC

Every request and WebSocket upgrade, except `GET /health`, `POST /pair/code`
(client headers only) and the Mac-local `/admin` API, carries these headers (`Config::headers` in the Rust core):

| Header | Value |
| --- | --- |
| `authorization` | `Bearer <token>`: this PC's own token, 24 random bytes, base64url. See Tokens. |
| `x-iosway-client` | This PC's client id: `^[A-Za-z0-9_-]{8,64}$`. Generated once per PC and saved in the PC's config.json as `clientId`: 16 random bytes in base64url, 22 characters (`new_client_id()` in the Rust core). config.json is in `%APPDATA%\iosway` on Windows and `~/.config/iosway` on macOS and Linux (`IOSWAY_CLIENT_HOME` overrides it; `crates/core/src/config.rs`). |
| `x-iosway-client-name` | A display name: the hostname, with characters outside printable ASCII removed (`PC` if nothing is left). The host strips other characters, cuts it to 80 and uses `another PC` if it's empty. |
| `x-iosway-protocol` | The newest protocol the client speaks, as a decimal integer (`2` from `iosway` and the window). Sent with every request and upgrade, `GET /health` included. A missing header counts as protocol 1, which the host doesn't serve. See Versioning. |

### Tokens

- **Own tokens.** The host issues each PC its own token (code pairing,
  or `POST /token/rotate`) and stores only its SHA-256 (base64url) in
  `~/.iosway/clients.json` (mode 0600). The PC saves it as config.json
  `token` with `tokenKind: "pc"` and `tokenIssuedAt`. These are the only
  tokens.
- **Rotation.** The client rotates its own token when it is more than
  30 days old (or its issue time is missing). The previous token stays valid
  for 7 days (`prevTokenHash`, until `prevValidUntil`), so the window, the CLI
  and the tunnel helper, which reload config.json at different times, don't race.
- Tokens are compared in constant time. Every PC record is checked on each
  request, so the time taken doesn't say which one matched.

### Paired PCs

The Mac remembers up to **16** paired PCs and works with any number of them
at once (protocol 5; before it, one *active* PC at a time). Pairing a 17th is
refused with 403
`{ "code": "too-many-pcs", "error": "This Mac already has 16 paired PCs. Unpair one on the Mac first: iosway-host pcs, then iosway-host unpair <name>." }`.

`clients.json`:

```json
{ "version": 1,
  "pcs": [ { "id": "…", "name": "DESKTOP-1", "via": "code", "tokenHash": "<b64url sha256>",
             "prevTokenHash": null, "prevValidUntil": null, "tokenIssuedAt": "…",
             "pairedAt": "…", "lastSeenAt": "…" } ] }
```

`via` is how the PC first paired: always `code`.
`lastSeenAt` and name changes are written at most once a minute.

A PC is **connected** while it has a `/session` open or its `/tunnel` control
connection up (not during the tunnel's grace). The status file's `connected`
and `GET /info`'s `connectedPcs` list the connected PCs' names. Pairing
another PC, or another PC's requests, never disconnect a PC.

### Order of checks

`startAgent` in `src/agent/server.js`, for HTTP requests and upgrades alike:

1. `GET /health`: no checks.
2. `/admin` and `/admin/*`, any method: the Mac-local admin API (see there).
   Never reaches the steps below.
3. `POST /pair/code`: no bearer token. A missing or malformed
   `x-iosway-client` gives **400**
   `This PC runs an older iosway. Update iosway on this PC and run "iosway pair" again.`;
   otherwise see Pairing by code.
4. **The bearer token:** its SHA-256 is looked up in `clients.json`, against
   each PC's `tokenHash`, and `prevTokenHash` while its grace hasn't run out. A
   match is that PC (`via: "pc"`, the only value). Otherwise
   **401**: `{ "error": "This PC isn't paired with this Mac. Pair again: iosway pair" }`.
5. A missing or malformed `x-iosway-client`: **403**
   `{ "code": "other-client", "error": "This PC runs an older iosway. Update iosway on this PC and run \"iosway pair\" again." }`.
6. An `x-iosway-client` other than the token's PC:
   **401** `{ "error": "This token belongs to another PC. Pair again: iosway pair" }`.
7. The pairing routes: `DELETE /pair`, `POST /token/rotate`.
8. The route runs. The request's TCP socket is remembered (per PC) so it can be
   cut when the PC goes away or is unpaired. A keep-alive socket belongs to
   the PC whose request came on it last.

Upgrades (`/session`, `/live`, `/tunnel`, `/tunnel/data`) go through steps
4–6; refusals stay bare HTTP responses (see Upgrade refusals).

### Close codes

On `/session` and `/tunnel` (and `/live` where noted there):

| Code | Meaning | Client |
| --- | --- | --- |
| 4001 | This PC was unpaired (on the Mac, or by itself with `DELETE /pair`). Reason: `This PC was unpaired on the Mac. Pair again: iosway pair`. | Final: stop and show the reason (the same text when there is none). |
| 4010 | (`/live` only) Another PC watches this simulator (one PC per simulator; its paused viewers count). Reason: `<simulator name> is in use by <PC name>.`, cut to 120 bytes. Viewers from the same PC (a tab and a pop-out, reconnects) are let in. | Final: stop and show the reason; no retry, no fallback to `/stream`. |
| 4009 | (`/tunnel` only) Replaced by a newer `/tunnel` from the same PC. Reason: `Replaced by a newer tunnel from this PC`. | The connection's owner (the tunnel helper) exits. |
| 1001 | The host is stopping (reason `The host is stopping` on `/session`, `host stopping` on `/tunnel`). | Reconnect. |

## Errors

Unless a route says otherwise, a failure is a JSON body with the status set:

```json
{ "error": "human-readable message", "tail": ["last lines of a failed command", "..."] }
```

`tail` is only present for failures of Mac-side commands. Statuses used:

| Status | When |
| --- | --- |
| 400 | Bad input: invalid project id, unsafe path, missing field, invalid JSON body, unknown action; `POST /pair/code` without a valid client id. |
| 401 | Bad or missing token, or another PC's token. |
| 403 | A missing or malformed client id (`code: "other-client"`), 16 PCs already paired (`code: "too-many-pcs"`), or a pairing-code refusal (see Pairing by code). |
| 404 | No such route: `{ "error": "No route <METHOD> <path>" }`. Routes match on method and path, so a wrong method is also 404. |
| 409 | The app under test isn't known yet (`code: "no-app"`, `Run the app first, so iosway knows which app this is.`: `POST /sim` `push` and `grant`, `GET /crashes`). |
| 413 | Body larger than the route's limit. |
| 500 | Anything else, such as a failed `simctl` call. |

A JSON error can carry more fields next to `error`: `code` and, for some
codes, `by` or `attemptsLeft`.

If a route fails after it has started streaming (`/run`, `/logs`, `/stream`), the
host just ends the response.

**Locks** (`src/agent/locks.js`). Nothing is refused for being busy; a request
waits its turn:

- **A project lock:** `POST /sync/manifest`, `POST /sync/upload` and the whole
  of `POST /run` take turns per project (two PCs may share a project). Syncs
  and runs of different projects go at once.
- **The build slot:** one native build at a time on the Mac. A run that has to
  wait emits the step `Waiting for the build of <project> from <PC name>` and
  goes on by itself when that build ends, failed or not.
- **Simulators in use:** a run counts its simulator as in use, and the idle
  shutdown leaves a simulator in use running.

Every held lock keeps the Mac awake. The status file's `busy` lists the
holders (`<project> from <PC name>`, joined with `, `), or `null`; `clean`
and `doctor` read it.

## HTTP routes

`device` parameters accept a UDID, an exact name or part of a name
(`resolveDevice` in `src/agent/sim.js`). Without one, the host picks a booted iOS
simulator, then the newest iPhone. An unknown device is a 500 with
`No simulator matches "<query>". ...`.

A device object is `{ "udid", "name", "state", "runtime", "rank" }`, for example
`{ "udid": "…", "name": "iPhone 17 Pro", "state": "Booted", "runtime": "iOS 26.0", "rank": 260000 }`.

| Method and path | Request | Response |
| --- | --- | --- |
| `GET /health` | No auth. Besides the PC, the Mac uses it on `127.0.0.1` to tell whether a host is running: `iosway-host status` and `pair`, the `service` and `agent-version` checks of `setup` and `doctor`, and a second `serve`, which exits when a iosway host already answers on its port (`name` is how it tells one from another program). | `{ "ok": true, "name": "iosway-host", "version": "0.9.0", "protocol": 5, "protocolMin": 5, "protocolMax": 5, "agentId": "740078558", "macName": "Studio", "pairing": false, "platform": "darwin", "features": ["doctor"] }`. `protocol` is the negotiated one (see Versioning): 5 for a request without `x-iosway-protocol`, so an old client is told to update. `protocolMin` and `protocolMax` are the host's range; `agentId` is the host ID: 9 digits, the first 8 bytes (big-endian) of `sha256("iosway-host-id:" + IOPlatformUUID)` mod 10⁹, zero-padded. The UUID comes from `ioreg -rd1 -c IOPlatformExpertDevice`, so the ID is the same across reinstalls and a deleted `IOSWAY_HOME`, and it is never stored. A Mac without a readable UUID refuses to start (`Can't read this Mac's hardware ID (ioreg)`). `iosway-host status` and `iosway macs` show it grouped by three (`740 078 558`); `macName` is `scutil --get ComputerName`, else the hostname without `.local`; `pairing` is true while a code window is open. `features` lists capabilities added without a protocol bump (today `doctor`: `GET /doctor`); a client can check it rather than `protocol` for these, treating a missing list as empty (`iosway doctor` just calls `GET /doctor`). |
| `GET /info` | | `{ version, macos, xcode, developerDir, deviceHub, cocoapods, idbCompanion, hostApp, live, connectedPcs, node, arch, memoryGB, freeMemoryGB, freeDiskGB, awake }`. Strings are `null` when the tool is missing; `deviceHub` is a bool; `hostApp` is `"Device Hub"` or `"Simulator"` when that app is running on the Mac, else `null`; `connectedPcs` (protocol 5) is the names of the PCs connected right now; `live` is the list from `liveStatus()`: `[{ device, udid, viewers, frames, streaming, quality }]`; `freeDiskGB` may be `null`; `awake` is `{ held, reasons, since }`: whether the host is keeping the Mac from idle-sleeping (`caffeinate -i`), why (`"pc"` while a `/session` is open, `"sync"`, `"build"`), and since when (ISO time, or `null`). After the last reason ends, the Mac is kept awake about 2 more minutes while `held` is already `false`. Also `agentId`, `macName`; `pcs` (the number of paired PCs); `wake`: `{ mac, interface, address, netmask }` of the Mac's interface this request came in on (`req.socket.localAddress` matched against `os.networkInterfaces()`), or `null`; `tunnel`: this PC's `{ connected, ports }` as `GET /tunnel/ports`; `bonjour`: `{ state: "starting" \| "registered" \| "failed" \| "off", name }`. `awake.reasons` can also hold `"tunnel"` (while a tunnel data stream is open). |
| `GET /doctor` | Advertised as `doctor` in `/health` `features`. Checked like `/info` (token, then admission). | `{ "checks": [ { id, title, status, detail, fix, manual } ] }`: the Mac's own checks, as `iosway-host doctor` runs them (`runChecks({ scope: "doctor" })` in `src/agent/checks.js`, through `publicResult`). `status` is `ok`, `warn`, `fail` or `skipped`. `fix` is `{ commands, sudo, slow }` (`commands` a list of argv lists, or `null`) or `null`; `manual` is a hint for the user, or empty. `iosway doctor` shows these under "The Mac (<name>)". |
| `GET /devices[?all]` | `all` (any value) includes non-iOS runtimes. | `{ "devices": [device, ...] }`, newest runtime first. A simulator whose `/live` another PC holds has `inUseBy: "<PC name>"` (one PC per simulator; see close code 4010); the asking PC's own simulators don't. |
| `GET /probe?url=` | An `http://` or `https://` URL the Mac should fetch (3 s timeout). Used to check that the Mac reaches Metro. | `{ "ok", "status", "body" }` (body cut to 200 chars), or `{ "ok": false, "error" }`. Always 200 once the URL is accepted. |
| `POST /sync/manifest` | `{ "project": id, "files": { "<rel path>": "<sha1 hex>" } }` (64 MiB limit). | `{ "need": ["<rel path>", ...], "deleted": n }`. See Sync. |
| `POST /sync/upload?project=` | Body: a gzip tar of the files in `need`. The client sends `content-type: application/gzip`; the host doesn't check it. | `{ "ok": true, "files": n }` (n = number of paths that were pending). |
| `POST /run` | `{ "project", "device"?, "devServerUrl"?, "recipe"?, "rebuild"?: false, "clean"?: false, "cng"?: true, "showUI"?: false }`. `devServerUrl` is where the PC's dev server (Metro) is. `recipe` picks the framework recipe by id (`expo`); without it the host detects one. | 200 with an NDJSON stream; see Run events. 400 if the project id is invalid, it was never synced, `recipe` is unknown, or no recipe matches the project. |
| `POST /sim` | `{ "action", "device"?, "value"?, "project"?, "bundleId"? }`. See the action table. | `{ "ok": true, "device": device }`; rotations add `"rotation": { from, to, reported, via, errors }`. |
| `GET /screenshot?device=&width=` | `width` (protocol 3): a whole number of pixels, clamped to 16 to 4000; the PNG is scaled with `sips -Z <width>`, so its longer side is at most that. A non-number is a 400. | `image/png` bytes. |
| `GET /pasteboard?device=` | | `{ "text": "..." }` |
| `POST /pasteboard` | `{ "text": string, "device"? }` (1 MiB limit). | `{ "ok": true }`; 400 if `text` isn't a string. |
| `POST /record` | `{ "action": "start" \| "stop", "device"? }` | `start`: `{ "ok": true }`. `stop`: `video/mp4` bytes of the recording. 400 for any other action. |
| `GET /crashes?project=&bundleId=&since=` | Protocol 4. The app is `bundleId`, else the project's last run's (else 409 `no-app`). `since`: an ISO 8601 time (else 400); older reports are left out. | `{ "crashes": [ { "file", "time", "exception", "reason", "frames": [string] } ] }`: the app's `.ips` reports in `~/Library/Logs/DiagnosticReports` (the header line's `bundleID`), newest first, at most 5. `time` is ISO; `exception` like `EXC_CRASH (SIGABRT)`; `reason` the exception's `subtype`, else the first application-specific line (`abort() called`), else `null`; `frames` the crashed thread's top 10, `symbol (image)`, or `image + 0x<offset>` without a symbol. Never the raw report. |
| `GET /logs?project=&device=&all=` | All optional. Without `device`, the device of the project's last run. Without `all`, filtered to the last run's executable. | `text/plain; charset=utf-8`, streamed from `simctl spawn <udid> log stream --style compact` until the client closes. 400 if there's no device to use. |
| `GET /stream?device=&fps=` | `fps` 1 to 30, default 30. Boots the device if needed. 409 `<simulator name> is in use by <PC name>.` while another PC's `/live` holds it. | `multipart/x-mixed-replace; boundary=ioswayframe` with header `x-device-udid`. Each part: `--ioswayframe\r\nContent-Type: image/jpeg\r\nContent-Length: <n>\r\n\r\n<jpeg>\r\n`. Frames are dropped, not queued, for a slow reader. This is the fallback view, from `simctl` screenshots (a few frames per second). |
| `GET /screen?device=` | | `{ "device": device, "points": { width, height, at } \| null, "stream": { mode, size, frames, viewers, lastError } \| null }`. `mode` is always `screenshot`. |
| `POST /input` | Fallback-view input, `{ "device"?, "kind", ... }` (64 KiB limit). See the input table. Sent through idb_companion's HID service (started if needed); a bad event is a 400. | `{ "ok": true }`. Events for one device run in order. |
| `POST /ui/describe` | Protocol 3. `{ "device"?, "all"?: bool, "match"?: string }` (64 KiB limit). See `/ui` routes. | `{ "device": "<name>", "elements": [Element], "errorScreen": null \| { "title", "message" }, "notReady"?: "<what to do>" }` |
| `POST /ui/action` | Protocol 3 (`longpress` and `seconds`: 4). `{ "device"?, "action": "tap" \| "longpress" \| "type" \| "scroll" \| "swipe", "label"?, "id"?, "text"?, "index"?, "x"?, "y"?, "seconds"?, "direction"?, "amount"? }` (64 KiB limit). | `{ "ok": true, "element"?: Element }`; 404 `{ error, code: "not-found", visible: [Element] }`; 409 `{ error, code: "ambiguous", matches: [Element] }`; 400 for a bad request. |
| `POST /ui/idle` | Protocol 3. `{ "device"?, "timeoutMs"? (default 5000, max 30000), "label"?, "text"?, "gone"?: bool }` (64 KiB limit). | `{ "ok": bool, "waitedMs", "elements": [Element] }` |
| `POST /pair/code` | No bearer token; needs a valid `x-iosway-client` (else 400). `{ "code": "123456" }` (64 KiB limit; spaces and dashes in `code` are stripped). See Pairing by code. | `{ "ok": true, "token", "agentId", "macName" }` |
| `DELETE /pair` | | `{ "ok": true }`. Removes this PC's record and token, and closes its connections with 4001. |
| `POST /token/rotate` | No body. Needs the PC's own token. | `{ "token", "agentId", "macName", "issuedAt" }`: a new token; the old one stays valid for 7 days. |
| `GET /tunnel/ports` | | `{ "connected": bool, "ports": [ { "port", "pcPort", "macPort", "listening": bool, "error"?, "connections" } ] }` for this PC. `connected` is whether its `/tunnel` is up (false during the grace); `connections` counts the port's waiting and open streams; `error` is there when `listening` is false. With no tunnel: `{ "connected": false, "ports": [] }`. |
| `GET /tunnel/data?id=` | An upgrade (`Upgrade: iosway-tcp`), not a plain request. See Tunnel. | `101`, then raw bytes. |

### `POST /sim` actions

`project` is the client's project id. If it's valid, its last run's bundle id is
the default for `push` and `grant`; with neither that nor `bundleId`, they are a
409 `no-app`.

| `action` | `value` |
| --- | --- |
| `boot`, `shutdown`, `erase`, `show` (open Device Hub or Simulator on the Mac), `dark`, `light` | unused |
| `rotate-left`, `rotate-right` | unused. Needs idb_companion. Returns `rotation`: `from` and `reported` are what the companion reports before and after (or null), `to` is the target (`PORTRAIT`, `LANDSCAPE_LEFT`, `PORTRAIT_UPSIDE_DOWN`, `LANDSCAPE_RIGHT`), `via` lists which routes worked (`set_orientation`, `hid`), `errors` lists failures. |
| `url` | the URL to open (required) |
| `location` | `"lat,lon"` or `"clear"` |
| `push` | a JSON payload object (default `{ aps: { alert: "Hello from iosway" } }`); `bundleId` overrides the last run's |
| `grant` | Protocol 4. A service for `simctl privacy <udid> grant <service> <bundleId>`: `all`, `calendar`, `contacts`, `location`, `location-always`, `photos`, `photos-add`, `media-library`, `microphone`, `motion`, `reminders`, `siri`, `camera` (else 400); `bundleId` overrides the last run's |

### The agent action log (protocol 4)

A request with `x-iosway-caller: mcp` (sent by `iosway mcp`) to `POST /sim`,
`POST /record`, `POST /input` or `POST /run` is one line in the host's log
(`~/Library/Logs/iosway-host.log`), before it runs:
`[<ISO time>] <path> <action> '<target>' on <device> (agent)`, for example
`/sim url 'myapp://settings' on iPhone 17 Pro (agent)`. The target is the URL,
the location, the service, the bundle id for `push`, the button or point for
`/input`, the project for `/run`, or empty. Typed text and push payloads are
never logged. `POST /ui/action` is always logged (see `/ui` routes).

### `POST /input` events (fallback view)

`nx`, `ny` are 0..1 fractions of the screen; the host converts them to points (idb_companion's screen size, else worked out from the last frame).

| `kind` | Fields |
| --- | --- |
| `tap` | `nx`, `ny` |
| `longpress` | `nx`, `ny`, `ms`? (default 800, 300 to 5000) |
| `swipe` | `nx`, `ny`, `nx2`, `ny2`, `ms`? (default 300, 50 to 2000) |
| `button` | `button`: `home`, `lock`, `side-button`, `siri`, `apple-pay` |
| `text` | `text`: 1 to 2000 characters a US keyboard can type (others are refused; paste them through `/pasteboard`) |
| `key` | `key`: HID keycode 0 to 255 |

### `/ui` routes (agents, protocol 3)

For AI agents (`iosway mcp`): the screen as text and acting on it by label,
through the device's idb_companion (`src/agent/ui.js`). Without idb_companion
they are a 503 with `code: "no-idb-companion"` and
`idb_companion isn't installed on the Mac: run "iwh setup --only idb-companion" on the Mac`.

- **Element:** `{ "role", "label", "value", "id", "frame": { x, y, width, height }, "enabled" }`,
  frames in points. `role` is the accessibility type (`Button`, `StaticText`,
  `TextField`, `GenericElement`, ...); `id` the accessibility identifier.
- **Reading:** `accessibility_info` with format `COMPLETE` and client type
  `CLIENT_TYPE_XCTEST` (the default client misses native controls such as tab
  bars). An older companion answers with the LEGACY or NESTED shape instead;
  either is accepted. The tree is flattened, empty containers dropped, and
  repeats (same role, label and frame, which XCTEST produces) kept once.
  Without `all`, only interactable elements (buttons, links, fields, switches,
  sliders, tabs, cells, React Native pressables) are returned. `match` keeps
  elements whose label, value or id contains it (case-insensitive).
- **notReady:** a React Native app only builds its tree when
  `com.apple.Accessibility ApplicationAccessibilityEnabled` is on as it starts.
  The host turns it on before every launch (`POST /run`); a tree that is only
  the app's root turns it on and answers `elements: []` with `notReady` saying
  to relaunch the app. Just after a launch the tree can briefly be root-only too.
- **errorScreen:** Expo's red error screen (a `Log N of M` text and a
  `Dismiss` element): `title` and `message` are the two texts after `Log N of M`.
- **Finding the target** (`label`, `id`, `text`; `/ui/action` and `/ui/idle`):
  `id` exactly; `label` exactly, else as a case-insensitive part of a label;
  `text` the same over labels and values. Where an interactable element and
  others match, the interactable ones win. More than one match without `index`
  (0-based) is the 409, listing each with its frame; none is the 404, listing
  the interactable elements on screen. The host never guesses.
- **Actions:** `longpress` (protocol 4): at the element's centre or `x`,`y`,
  held `seconds` (default 1, 0.3 to 5), as `POST /input` `longpress`; the same
  404 and 409 as `tap`. `tap` at the element, or at `x`,`y` (points): by label through
  `accessibility_action` (`depth: 50`) when no other element's label contains
  that label, else (or when the companion can't) at the element's centre through
  the HID path of `POST /input`. `type`: taps the element first if one is
  given, then types `text` (US keyboard, as `POST /input`). `scroll` and
  `swipe`: `direction` `up`, `down`, `left` or `right`, `amount` a fraction of
  the screen (0.1 to 0.9, default 0.5), from the element's centre, `x`,`y`, or
  the screen's centre; a swipe's direction is the finger's, a scroll's is where
  the content goes (`down` shows what's below). Each action is logged:
  `ui <action> '<label|x,y>' on <device> (agent)` (typed text never is).
- **Idle:** with `label` or `text`, until a matching element is there (or,
  with `gone`, isn't). Otherwise until the app is quiet:
  `accessibility_quiescence` (until `QUIET`, quiet window 300 ms) where the
  companion has it, else until two reads in a row are equal. On timeout,
  `ok: false` with the last read's elements.

## Sync

The client mirrors the project into `~/.iosway/projects/<id>/src` on the Mac.

**Project id.** The client derives it from the project root (`projectId` in
`test/client/sync.js`, `project_id` in `crates/core/src/sync/project.rs`): the
folder name with characters outside `[A-Za-z0-9._-]` replaced by `-`, cut to 60
characters (`app` if empty), then `-`, then the first 8 hex characters of the
SHA-1 of the lowercased absolute path (as UTF-8). For example `my-app-1a2b3c4d`.
"Characters" are UTF-16 code units, as in JavaScript: an emoji is two units, so it
becomes `--`, and the cut at 60 can fall inside it. The Rust core counts the same
way as `test/client/sync.js` (the golden tests check it). The host accepts any id matching `^[A-Za-z0-9._-]{1,120}$`
other than `.` and `..` (`isValidProjectId` in `src/common.js`) and returns 400
otherwise.

**Paths.** Manifest keys are POSIX relative paths. The host rejects the whole
manifest with 400 `Unsafe path: <p>` if any path fails `isSafeRelPath`:

- not an empty string, no NUL, no backslash;
- not absolute (`/…`) and no drive letter (`C:…`);
- no empty, `.` or `..` segment (so no leading, trailing or doubled `/`).

**Exchange.**

1. `POST /sync/manifest` with every file the client wants mirrored and its SHA-1.
   The host answers with `need`: paths that are new, whose hash differs, or whose
   size or mtime on the Mac changed since the host recorded them (for example,
   rewritten by `expo prebuild`). It deletes mirrored files that are missing from
   the manifest and counts them in `deleted`. `need` is saved as the project's
   pending list.
2. If `need` is not empty, `POST /sync/upload?project=<id>` with a gzip tar of
   exactly those files, paths relative to the project root. Clients drop any path
   in `need` that wasn't in their manifest, so a host can't ask for a file from
   outside the project. The host extracts it
   with node-tar in strict mode (which refuses entries that escape the folder),
   then records hash, size and mtime for each pending path that now exists.

Which files the client lists (ignore rules, `.ioswayignore`, prebuild mode) is
client policy, not protocol. **(unverified)** Files in the tar that weren't in
`need` are extracted but not recorded, so the next manifest asks for them again.

## Run events (`POST /run`)

After the 200 header, the body is `application/x-ndjson`: one JSON object per line,
each with a type in `t`. The stream always ends with exactly one `done` event and
then the response ends. A client that sees the stream end without `done` should
treat the run as lost.

| `t` | Fields | Meaning |
| --- | --- | --- |
| `step` | `msg` | A new phase: `Preparing simulator`, `Checking JS dependencies`, `Fingerprinting native code`, `Building native iOS app (...)`, `Installing app`, `Launching`, plus build sub-steps, and while it waits for a lock `Waiting for <project> from <PC name>` (another run or sync of the project) or `Waiting for the build of <project> from <PC name>` (see Locks). Clients show these as headers. |
| `info` | `msg` | Detail for the current step (device name, dependency status, fingerprint, opened URL). |
| `warn` | `msg` | Something the user should fix but the run continues (Metro unreachable from the Mac). |
| `log` | `line`, `stream` | One line of output from a Mac-side command; `stream` is `stdout` or `stderr`. |
| `done` | `ok`, `ms`, `logFile`; on failure also `error` and `tail` (array of the last lines, possibly empty) | The result. `logFile` is the full log's path on the Mac. |

Clients should ignore unknown `t` values and unknown fields.

**Tunnel mode.** `iosway run ios` uses the
tunnel unless told not to (`--direct`, `--metro-host`, or
`IOSWAY_NETWORK=direct`). It sends `devServerUrl: "http://localhost:<macPort>"`
once the Mac listens on the Metro port (see Tunnel), so the app on the
simulator reaches Metro through the Mac's loopback. In direct mode it sends
`http://<pc-address>:<port>`. The recipe checks Metro
(`/status`) at that URL, and the `warn` it sends when Metro doesn't answer
depends on the mode:

- a loopback URL (`localhost`, `127.0.0.1` or `::1`) on a port the tunnel listens on: `Metro on the PC didn't answer through the tunnel (<error>). Is "npx expo start" running on the PC?`
- a `localhost` URL on a port no tunnel listens on: `No tunnel from the PC for port <p>. Run iosway run ios again, or iosway tunnel to check it.`
- any other URL (direct mode): `The Mac can't reach Metro at <url> (<error>). Is "npx expo start" running, and is port <p> allowed through your computer's firewall?`, or for EHOSTUNREACH a hint to allow node under Local Network on the Mac.

## Control WebSocket (`/session`)

`ws://<mac>:<port>/session`, with the headers. A long-running client command
(and the native window, for its whole life) keeps one open so both sides notice a
lost connection within about 20 seconds.

- Right after the upgrade the host sends one text message:
  `{ "t": "hello", "version": "0.9.0", "protocol": 2 }`. `protocol` is the
  negotiated one (from the upgrade's `x-iosway-protocol`, as for `/health`).
- Nothing else is sent on it today. Clients send nothing.
- **Heartbeat** (`heartbeat` in `src/common.js`, `pump` in `crates/core/src/ws.rs`):
  each side sends a WebSocket ping every 1000 ms. Any pong or message counts as a
  sign of life. After 20000 ms without one, that side drops the connection
  (long, because a Mac short on memory can freeze for seconds while it swaps).
  When the host's own timer fires more than 2 s late, the host was the one
  frozen: it restarts the PC's window instead of judging it on that tick.
  `IOSWAY_HEARTBEAT_TIMEOUT_MS` overrides the timeout on both sides, for tests only.
- When a PC's session dies (heartbeat timeout, or close code 1006) and no
  other session of that PC is still answering, and its `/tunnel` isn't
  connected either, the host destroys all of that PC's connections: run and
  log streams, live views, fallback streams.
- The host keeps the Mac awake (reason `pc`) while a session is open.
- Close code **4001** means this PC was unpaired.
  Clients stop and show the reason rather than reconnecting (see Close codes).
- Clients reconnect after other losses: straight away, and then every second
  while the Mac is unreachable.

### Upgrade refusals

For `/session`, `/live`, `/tunnel` and `/tunnel/data`, a refused upgrade is a
bare HTTP response (no body) with the reason in a URI-encoded
`x-iosway-error` header:

| Status | When |
| --- | --- |
| 404 | Path other than `/live`, `/session`, `/tunnel` or `/tunnel/data`. Clients take this as a host too old to have the endpoint. Also a `/tunnel/data` id that is unknown or belongs to another PC: `No such tunnel connection.` |
| 400 | `/tunnel/data` without `Upgrade: iosway-tcp`. |
| 401 | Bad or missing token, or another PC's token. |
| 403 | A missing or malformed client id (`other-client`). |
| 410 | `/tunnel/data` for a connection that has expired or was already used (for 60 s afterwards): `This tunnel connection has expired.` |

## Live-view WebSocket (`/live`)

`ws://<mac>:<port>/live?device=<udid or name>&quality=<q>`, with the
headers. Real-time video and touch through idb_companion on the Mac
(`src/agent/live.js`). `quality` is `sharp`, `balanced` or `light`; anything else
keeps the device's current quality (initially `balanced`). The host pings it like
`/session`, so a silent drop closes it and lifts any finger still down. Viewers of
the same device share one stream; changing quality restarts it for all of them.

### Host to client: binary

Each binary message is one H.264 access unit (a whole frame):

```
byte 0     1 if this is a keyframe (IDR), else 0
byte 1..   Annex B NAL units, each preceded by 00 00 00 01; SPS/PPS travel with the frame they belong to
```

A joining viewer is first sent the frames since the last keyframe, if the host
has them, else it waits for the next keyframe. A viewer whose send buffer is over
about 250 ms of video skips to the next keyframe.

### Host to client: text (JSON)

| `t` | Fields | Meaning |
| --- | --- | --- |
| `status` | `msg` | Progress before video starts (`Starting idb_companion for <name>…`). |
| `info` | `device` (name), `udid`, `quality`, `points: { w, h }`, `pixels: { w, h }`, `density` | Screen geometry from the companion. Sent when the viewer joins and again to all viewers once video starts. Points are portrait; 0 when unknown. |
| `warn` | `msg` | A recoverable problem: no picture yet, video restarting, companion restarted, characters that can't be typed. |
| `error` | `msg` | One action failed (bad input message, a HID call failed). The connection stays open. |
| `fatal` | `msg` | The live view can't run here (for example idb_companion missing). The host then closes with 1011 `live view unavailable`; clients fall back to `/stream` and `/input`. |

Close codes from the host: **1011** after `fatal` or if attaching failed;
**1001** when the device's live session ends (reasons `idle`, `host stopping`);
**4010** right away, with nothing sent, when another PC's viewers (paused ones too)
hold the simulator: one PC per simulator.
The live session ends 30 s after its last viewer leaves.

### Client to host: text (JSON)

Binary messages from the client are ignored. Coordinates `x`, `y` are 0..1
fractions of the picture as displayed (the host maps them using the last
`orientation`).

| `t` | Fields | Effect |
| --- | --- | --- |
| `touch` | `p`: `down` \| `move` \| `up`, `x`, `y`, `fling`? | One finger. `down` starts a gesture, `move` drags it live, `up` ends it. `fling: false` on `up` adds a final hold at the point so the gesture doesn't fling. |
| `scroll` | `x`, `y`, `dx`, `dy` | A short drag from (x, y) by (-dx, -dy) **points**, each clamped to 45% of the screen. |
| `button` | `name`, `hold`? (seconds, max 5) | `HOME`, `LOCK`, `SIDE_BUTTON`, `SIRI`, `VOLUME_UP`, `VOLUME_DOWN`, `APPLE_PAY`. |
| `key` | `code` (HID usage 4 to 231), `shift`?, `ctrl`?, `alt`?, `meta`? | A key press with modifiers held. |
| `text` | `text` (first 2000 characters used) | Typed as US-keyboard key presses. Other characters are skipped with a `warn`. |
| `orientation` | `landscape`: bool | Tells the host the picture's current shape so touch coordinates follow it. Sent when the decoded frame size changes. |
| `pause` | | The host stops sending video to this viewer; the connection, its input and text messages stay (protocol 5). |
| `resume` | | The host sends the current GOP (the frames since the last keyframe), then live frames; with none, it waits for the next keyframe (protocol 5). |

An unknown `t` gets an `error` reply (`Unknown message <t>`).

### Clients

- The window (`desktop/src/core/net.rs`, using `connect_ws` in
  `crates/core/src/ws.rs`) connects directly. It treats a refused upgrade (401/403)
  as final (stop and show the reason) and an unreachable Mac as 4000 (wait and
  retry); a 404 becomes a `fatal` saying the host is too old.
- It is the only `/live` client.

## Pairing by code

The user opens a pairing window on the Mac
(`iosway-host pair`, through the admin API) and types the 6-digit code it
shows into `iosway pair` on the PC.

**The window** (`src/agent/pairing.js`, in memory only): 2 minutes by default
(10 s to 10 minutes with `iosway-host pair --seconds N`), 3 tries, single
use. The code is `crypto.randomInt(0, 1e6)`, zero-padded to 6 digits. Only its
SHA-256 is kept, and it is compared in constant time. Opening a window replaces
any open one. While one is open, `/health` has `pairing: true`. The host
restarting closes it.

**`POST /pair/code { code }`** (no bearer token; a valid
`x-iosway-client` is required, else 400). The cases, in the order they are
checked:

| Case | Answer | The window |
| --- | --- | --- |
| No window open (never opened, expired, used, locked or cancelled) | 403 `{ "code": "pairing-closed", "error": "Pairing isn't open on the Mac. Run iosway-host pair on the Mac." }` | |
| Wrong code (anything but the 6 digits), tries left | 403 `{ "code": "wrong-code", "attemptsLeft": n, "error": "That code is wrong. <n> tries left." }` (`1 try left.` for one) | one try used |
| Wrong code, the third | 403 `{ "code": "pairing-locked", "error": "Too many wrong codes, so the Mac closed pairing. Run iosway-host pair on the Mac for a new code." }` | closed (`locked`) |
| Right code, but 16 other PCs are paired | 403 `too-many-pcs` (see Paired PCs) | unchanged |
| Right code | 200 `{ ok, token, agentId, macName }` | used up and closed (`paired`) |

On success the PC's record is created or updated with a new own token
(`via: "code"`, only its hash stored, any previous token of that PC dropped).
PCs already connected stay connected. Two PCs sending the same code at once: the first wins and the second gets
`pairing-closed`.

Anyone on the LAN can burn the 3 tries; that only closes the window, and the
user opens a new one. The odds of guessing are 3 in 10⁶ per window.

**The PC side** (`pairing::pair_with_code`): `GET /health` first (with
`x-iosway-protocol`); a host of another protocol is refused as in
Versioning. After `POST /pair/code` it saves config.json with `host`, `port`, `token`,
`tokenKind: "pc"`, `tokenIssuedAt`, `agentId`, `macName` and `wake` (from
`GET /info`), keeping `clientId`.

**Unpairing from the PC:** `DELETE /pair`, then the PC forgets `host`, `token`
and the Mac's keys, keeping `clientId`. If the Mac can't be reached, or
answers 401 or 404, the PC only forgets it locally.

## Tunnel

Metro and `iosway reverse` ports reach `localhost` on the Mac without the
Mac ever opening a connection to the PC (so no Windows Firewall rule, and no
macOS Local Network permission for the host): the Mac listens on its own
loopback, and the PC opens every connection.

One TCP connection accepted on the Mac becomes one TCP connection from the PC,
upgraded to a raw byte stream. TCP itself then gives backpressure, half-close
and reset, and a big bundle download can't stall HMR messages. The cost is one
extra handshake per new connection.

### Control WebSocket (`/tunnel`)

`ws://<mac>:<port>/tunnel`, with the headers. One per PC: a newer `/tunnel`
from the same PC closes the old one with **4009**. Heartbeat as `/session`
(each side pings every 1 s, drops after 3 s of silence). It counts as
"connected" for the active-PC rule. The host holds the awake reason `tunnel`
only while at least one data stream of the PC is open.

Messages are JSON text with a type in `t`. Unknown `t` values are ignored.

Host to PC:

| `t` | Fields | When |
| --- | --- | --- |
| `hello` | `version`, `protocol` | First, as on `/session` (negotiated protocol). |
| `ports` | `ports: [ { port, pcPort, macPort, listening: true } \| { port, pcPort, macPort, listening: false, error } ]` | Right after the hello, and after every change to the PC's ports. |
| `open` | `id`, `port` (the Mac port), `pcPort` | A connection was accepted on the Mac. `id` is 16 random bytes, base64url. |
| `error` | `msg` | A message from the PC was bad: not JSON text (`Messages on /tunnel are JSON text.`), no `t` (`A message needs a type in "t".`), or a bad `ports` list (`"ports" must be a list.`, `Not a port: <value>.`, `At most 16 ports can be tunnelled; port <p> was left out.`). |

A port's `error` is one of:

- `Port <macPort> is in use on the Mac.`
- `Ports below 1024 can't be used on the Mac.`
- `Port <macPort> is the iosway host's own port.`
- `Port <macPort> can't be used on the Mac.` (above 65535 with the test
  offset), or `Port <macPort> can't be used on the Mac (<error code>).`
- `No free port for Metro on the Mac (18081–18180).` (a Metro port; its
  `macPort` is then 0)

PC to host:

| `t` | Fields | When |
| --- | --- | --- |
| `ports` | `ports: [ { port, pcPort, name: "metro" \| "reverse" } ]` | The whole wanted set: after the hello and after every change. `pcPort` defaults to `port`. The host reconciles: it opens new ports, closes removed ones (connections already open on a removed port keep going), and tries ports that failed again. Duplicates are ignored. |
| `refused` | `id`, `msg` | The PC's local port for `id` didn't answer. |

**Mac ports:** each port named `metro` gets its own Mac port: the lowest from
**18081** up (`METRO_BASE`, 100 ports, to 18180) that no port of any PC holds
and that the host can listen on (one in use by another program is skipped).
It keeps that `macPort` while it stays in the PC's wanted set, so re-sending
the same ports changes nothing. So two sessions never collide, from one PC or
several, and every PC's Metro can stay on 8081; `iosway run ios` sends the
`macPort` it gets back as `devServerUrl`. Changing a port's `name` reopens it.
`IOSWAY_TUNNEL_METRO_BASE` moves the range, for tests only. A `reverse` port
listens on `port + IOSWAY_TUNNEL_PORT_OFFSET`, an offset for tests on one
machine that is 0 in real use (so the Mac port equals the PC port). The PC's
`iosway reverse` refuses a PC port that differs from the Mac port unless that
offset is set.

**Limits:** at most 16 ports per PC (more are left out, with an `error`); ports
1024–65535 only; never the host's own port.

**Mac listeners:** for each port, `net.createServer({ pauseOnConnect: true,
allowHalfOpen: true })` on `127.0.0.1:macPort` and on `[::1]:macPort`
(`localhost` may resolve to `::1` first, for the dev client and for the
host's own Metro check). If `::1` fails with EADDRNOTAVAIL or EAFNOSUPPORT
(no IPv6 loopback), that is ignored; any other failure on either address makes
the port `listening: false` with its error. On macOS the host first tries to
connect to `127.0.0.1:macPort` (300 ms): a program already listening on all
addresses (Metro on the Mac, say) makes the port "in use", since binding the
loopback alone would succeed. Only the Mac's own loopback is listened on;
other local users of the Mac can reach these ports. At most 256 connections
waiting or open per PC; beyond that a new connection is destroyed.

**An accepted connection** is kept paused in `pending[id]` and the host sends
`open`. If no data stream for `id` arrives within **5 s**, or the PC sends
`refused`, the Mac-side socket is reset (`resetAndDestroy`) and the host logs
`PC's port <pcPort> didn't answer`.

**Losing the control connection:** the PC's listeners stay up for a **10 s
grace**. Connections that arrive during it wait, paused, for the tunnel to come
back (up to 5 s each), and are announced with `open` on the new control
connection. After the grace, the listeners close and all of the PC's waiting
connections and data streams are reset. On 4001, and on 1001 when the
host stops, everything of that PC closes at once. A 4009 hands the PC's
listeners, waiting connections and streams over to the newer `/tunnel`.

### Data streams (`GET /tunnel/data`)

For each `open`, the PC opens a new TCP connection to the host's port and sends:

```
GET /tunnel/data?id=<id> HTTP/1.1
Host: <mac>:<port>
Connection: Upgrade
Upgrade: iosway-tcp
authorization: Bearer <token>
x-iosway-client: <client id>
x-iosway-client-name: <name>
x-iosway-protocol: 2
```

It goes through the usual checks; the id must belong to a pending connection of
the same PC (else 404 `No such tunnel connection.`; 410
`This tunnel connection has expired.` for 60 s after it expired or was used),
and the request must have `Upgrade: iosway-tcp` (else 400). The host
answers exactly

```
HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: iosway-tcp\r\n\r\n
```

then writes any bytes that arrived after the request's header to the Mac-side
socket, pipes both ways and resumes the Mac-side socket. From then on the bytes
are raw in both directions. This upgrade never goes through the WebSocket
server. While at least one data stream is open, the host keeps the Mac awake
(reason `tunnel`).

| Event | Propagated as |
| --- | --- |
| FIN on either side | `end()` / `shutdown()` on the other side (half-close kept) |
| Error or reset on either side | A reset on the other (`resetAndDestroy` on the host; linger 0 and drop on the PC) |
| The control connection is lost and the grace ends | All of the PC's data streams destroyed |

Backpressure: `pipe()` on the host, `copy_bidirectional` on the PC.

**The PC's side** (`crates/core/src/tunnel.rs`):

- It reads the response into a buffer up to `\r\n\r\n` (8 KiB at most). Bytes
  after the header belong to the stream and are written to the local socket
  first.
- It connects only to `127.0.0.1:pcPort`, then `[::1]:pcPort` (2 s each), and
  only for ports in its own allowlist (that Mac's `tunnel-<agentId>.json`): a host can't make the
  PC connect anywhere else.
- It does the local connect and the upgrade at the same time (the connection
  to the host and its answer get 3 s each, inside the host's 5 s); if either
  fails, it closes both (and sends `refused` if the local side failed).
- It copies with `copy_bidirectional` (64 KiB buffers each way), with
  `TCP_NODELAY` on both sockets.
- A background helper per Mac (`iosway tunnel serve --mac <agentId>`) holds
  that Mac's tunnel so it outlives `iosway run ios`, and one helper serves the
  app, `run ios`, `reverse` and `mcp` alike. Each Mac has its own files in the
  PC's config folder: it is single-instance per Mac (`tunnel-<agentId>.lock`),
  reads `tunnel-<agentId>.json` every 500 ms, writes
  `tunnel-<agentId>-state.json` and logs to `tunnel-<agentId>.log` (truncated
  at 1 MB). Adding or removing a port for one Mac never touches another Mac's
  file. It reloads that Mac's entry in config.json before each connect and
  reconnects 1 s after a loss. It exits on 401/403, 4001, 4009, a protocol
  mismatch, `iosway tunnel stop`, `iosway unpair` of that Mac, or when that
  Mac has no tunnel ports left; the current Mac changing is no reason.
  `iosway tunnel` shows each Mac's helper.

## Bonjour

After it starts listening, the host runs

```
dns-sd -R "<macName>" _iosway._tcp local <port> id=<agentId> name=<macName> proto=<PROTOCOL> port=<port> ver=<version>
```

The instance name is `macName`, cut to 63 bytes (a DNS label). Each TXT string
is cut to 255 bytes.

| TXT key | Value |
| --- | --- |
| `id` | `agentId`, the Mac's identity (stable across address changes) |
| `name` | `macName` |
| `proto` | the host's newest protocol (`protocolMax`) |
| `port` | the host's port (also in the SRV record) |
| `ver` | the host's version |

Clients should ignore TXT keys they don't know.

The registration (`Name Registered`, or a `Name Conflict` when the name is
taken) is logged and written to the status file as `bonjour: { state, name }`,
also in `GET /info`. `state` is `starting` (before the first registration),
`registered`, `failed` (dns-sd exited, couldn't start, or the name was taken)
or `off`. `name` is the name mDNSResponder registered, which can differ from
the one asked for after a conflict. If dns-sd exits it is restarted with a
backoff from 1 s up to 30 s; it is killed when the host stops. agent.json
`bonjour: false` or `IOSWAY_BONJOUR=0` (also `false`, `off` or `no`) turns
it off; PCs then pair by address. **(unverified)** Whether `dns-sd` started by
the host under launchd needs macOS's Local Network permission isn't known
yet; `iosway-host doctor` shows the Local Network hint when Bonjour failed.

**Clients** find hosts with one-shot legacy-unicast mDNS queries
(RFC 6762 §5.1 and §6.7) from an ephemeral UDP port, never binding 5353: a PTR
query for `_iosway._tcp.local` to 224.0.0.251:5353 from each up, non-loopback
IPv4 interface, three times over 2 s. Responders answer by unicast; the host is
the A record on the receiving interface's subnet, else the packet's source.
When SRV or TXT is missing from an answer, a follow-up query asks for them.
Results are deduplicated by `id`, sorted by name, and each is checked with
`GET /health` (1.5 s), which gives the real protocol and version; a Mac whose
`/health` doesn't answer is left out. `IOSWAY_MDNS_TARGET=<ip:port>` sends
the queries there instead; `IOSWAY_MDNS_TARGET=off` (or any value that
isn't an address) turns discovery off. Tests always set it.

A client that knows the Mac's `agentId` re-finds it this way (2 s) when its
saved address stops answering, or answers with another `agentId`, and saves
the new address. A window that is already open isn't re-pointed; the next
`iosway view` is.

## Wake-on-LAN

Not a route of its own: the client saves `GET /info` `wake` (`{ mac, interface,
address, netmask }`) in config.json at pairing, and `iosway doctor`
refreshes it. When the Mac doesn't answer (a timeout, EHOSTUNREACH or
ENETUNREACH, not a refused connection), the client sends the magic packet
(6 × 0xFF, then 16 copies of the MAC address) to `255.255.255.255:9` and to the
Mac's directed broadcast on ports 9 and 7, from each local IPv4 interface,
three times 300 ms apart, then polls `/health` every second for up to 30 s.
The window sends it once when the Mac becomes unreachable. A Mac on Wi-Fi
usually can't wake this way, and "Wake for network access" must be on.
`IOSWAY_WAKE_TARGET=<ip:port>` sends the packets there instead, and `off`
sends nothing (tests).

## Mac-local admin API

**Not part of the client protocol**: only `iosway-host` on the Mac uses it
(`pair`, `pcs`, `unpair`, `status` while the host runs). Every
`/admin` request must come from a socket on `127.0.0.1` or `::1` (else 403
`The admin API only answers on this Mac.`) and carry
`authorization: Bearer <adminToken>` (agent.json `adminToken`, 24 random bytes,
created at first start; else 401 `Bad or missing admin token (agent.json adminToken).`).
Errors are `{ error }`; an unknown admin route is 404.

| Method and path | Request | Response |
| --- | --- | --- |
| `POST /admin/pairing` | `{ "seconds"?: 120 }` (at most 600; 64 KiB limit) | `{ code, expiresAt, attemptsLeft: 3 }`. `code` is the 6 digits, `expiresAt` an ISO time. Replaces any open window. |
| `GET /admin/pairing` | | `{ open, expiresAt, attemptsLeft, closedBecause: "paired" \| "expired" \| "locked" \| "cancelled" \| null, pairedPC: { id, name } \| null }`. `attemptsLeft` is 0 once closed. |
| `DELETE /admin/pairing` | | `{ ok: true, cancelled: bool }`. Closes the window (`cancelled`); `cancelled` is false when none was open. |
| `GET /admin/pcs` | | `{ pcs: [ { id, name, via, pairedAt, lastSeenAt, tokenIssuedAt, ownToken, connected, tunnel: { connected, ports } } ] }`. No hashes. |
| `DELETE /admin/pcs/:id` | | `{ ok: true, pc }`, or 404 when no PC has that id. Unpairs one PC: 4001 to its connections, its sockets destroyed, its tunnel listeners closed. |

Without a running host, `iosway-host pcs` and `unpair` read and edit
`clients.json` directly (the host loads it at start). `iosway-host pair`
needs the running host.

## PC-local: the app endpoint (`app.json`)

**Not host protocol**, and no protocol bump: it never leaves the PC. The iosway
app (`desktop/`) serves it, and `iosway mcp` (`crates/cli/src/mcp/`) uses it.
Both sides are `iosway_core::app_link` (`crates/core/src/app_link.rs`).

- **The file:** `app.json` in the client's folder (`IOSWAY_CLIENT_HOME`, else
  `%APPDATA%\iosway`, else `~/.config/iosway`):
  `{"port": 50123, "token": "…", "pid": 4242}`. `token` is 16 random bytes,
  base64url, new at every start. On Unix the file is mode 0600, also when it
  replaces an older file. The app writes it at start and removes it at quit,
  only when the file still holds its own pid.
- **Loopback only:** the app listens on `127.0.0.1` on a free port, nothing else.
- **Framing:** one JSON object per line, `\n`-terminated, tagged by `t`.
- **Hello:** the agent's first line is
  `{"t":"hello","token":"…","client":"claude-code"}` (`client` is MCP's
  `clientInfo.name`). The app answers `{"t":"welcome"}`. A first line that
  isn't a hello with the right token, or no line within 5 s, closes the
  connection with nothing written. A bad line, or a second hello, later closes
  it too.
- **Requests** carry an `id`; the reply is `{"t":"reply","id":n, …}` with
  `error`, `sessions`, `session` or `run`. Replies can come in any order.
- **Stale file:** the agent counts no app when the file is missing or
  unreadable, its `pid` isn't alive, the port refuses, or no welcome comes
  within 5 s. Then `iosway mcp` runs `iosway-agent start` once and retries every
  100 ms for up to 15 s.

A session (`SessionInfo`) is
`{"id":1,"mac":"<config key>","macName":"Mac mini","udid":"…","simulator":"iPhone 17","project":"/p/app"|null,"metroPort":8081|null,"macPort":18081|null,"agents":["claude-code"]}`.

| Agent sends | App answers |
| --- | --- |
| `{"id":1,"t":"list"}` | `sessions`: every session. |
| `{"id":2,"t":"attach","session":3}` | `session` (the agent is now on it), or `sessions` when 3 is gone. |
| `{"id":3,"t":"start","mac":null,"device":"iPad Air"}` | `session`: a new session (a new, selected tab) on `mac` (name or key; null: the current Mac) with `device` (null: a free simulator), the agent on it; or `error` (`No simulator matches "iPad Air".`). |
| `{"id":4,"t":"metro","session":3,"port":8081,"root":"/p/app"}` | `session`. The Metro becomes the session's only when it has none, so the app's Metro popup never asks about it; the agent compares `project` with its own. |
| `{"id":5,"t":"run","session":3,"rebuild":false,"relaunch":false}` | `run`: `{ok, lost, error, tail, macPort, lines: [{style, text}]}` when the app's run ends. `relaunch` skips the sync. `error` when a run is already going or the session has no project. |
| `{"t":"action","session":3,"kind":"tap","x":120.5,"y":300.0}` | Nothing. Where the agent acted, in points, for the tap dot; `x`/`y` null for `type_text`, `scroll`, `press_button`. |
| `{"t":"busy","session":3,"busy":true}` | Nothing. A tool call on the session started (`true`) or ended (`false`: done, failed or stopped). The banner shows while a call runs and for 3 s after. Calls that touch no session (`list_sessions`, `list_devices`, `app_status` with none attached, errors before one is picked, the once-only Stop text) send none. |

The app also sends, unasked, `{"t":"stop","session":3,"at":"14:02"}` to the
agents on a session when the person presses Stop on its banner. The agent's
call in flight returns; its next call errors once. The banner hides at once
(a `busy` false that follows is ignored) and the agent stays attached (see
[AI agents](guide/ai-agents.md#watching-it-and-stop)).

## Versioning

- **The range rule:** a host serves clients of protocol
  `[MIN_CLIENT_PROTOCOL, PROTOCOL]` (`src/common.js`), and a client works with
  hosts of protocol `[MIN_AGENT_PROTOCOL, PROTOCOL]`
  (`crates/core/src/version.rs`). `PROTOCOL` and both minimums are 5:
  protocol 3 added the `/ui` routes and `/screenshot?width=`, protocol 4
  `longpress`, `grant`, `GET /crashes` and the agent action log, and protocol
  5 serves several PCs at once (no active PC, no `in-use`, no `POST /pair`,
  `connectedPcs` in `/info`). A 0.14 PC (protocol 4) is told to update, then
  pairs again. `test/version.test.js` checks that the two copies of
  `PROTOCOL` and `MIN_CLIENT_PROTOCOL` are equal; `desktop/src/core/net.rs`
  re-exports the core's.
- **Negotiation:** the client sends `x-iosway-protocol: <its PROTOCOL>` with
  every request and upgrade. The host works out `p`:
  - header missing (or not a decimal integer): `p = 1`;
  - otherwise `p = min(header, PROTOCOL)`;
  - if `p < MIN_CLIENT_PROTOCOL`, it reports `PROTOCOL` instead, so the client
    says "update this PC".

  It reports `protocol: p` in `GET /health` and in the hellos of `/session` and
  `/tunnel`, plus `protocolMin` and `protocolMax` (its range) in `/health`.
- **The client's check** (`protocol_problem`) on the reported `protocol`:
  - in `[MIN_AGENT_PROTOCOL, PROTOCOL]`: fine;
  - below (including 0 or missing): `The Mac runs iosway <X> (protocol <N>). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash`;
  - above: `This PC runs iosway <X> but the Mac expects protocol <N>. Update iosway on this PC.`
- Where it's checked: `iosway pair` (from `/health`, before pairing),
  `iosway doctor` (reports both protocols), every command through
  `ensure_ready`, and the native window (from the `hello`; a mismatch is shown
  as a refused Mac).
- **Bump `PROTOCOL`** when a change would break the other side: a route, message
  or field removed or renamed, a meaning changed, or a new required request field.
  Bump both copies together.
- **Don't bump** for additions the other side can ignore: new routes, new
  optional request fields, new response fields, new event or message types.
  A new route a client wants to rely on gets a name in `/health` `features`
  (as `doctor`), so the client knows whether to call it.
  Clients must ignore unknown fields and unknown `t` values, and must not send
  new required fields to a host of the same protocol.

