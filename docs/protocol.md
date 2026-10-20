# devbridge agent protocol

This is the contract between the agent on the Mac (`src/agent/`) and its clients:
the Rust client core (`crates/core`), which `devbridge.exe` (`crates/cli`) and the
native Windows window (`desktop/`) are built on, and the Node client (`src/cli.js`,
`src/client/`). It is written from the code; if the two disagree, the code wins and
this file needs fixing.

Protocol version described here: **1** (devbridge 0.4.0, unchanged in 0.5.0 and 0.6.0). Items marked
**(unverified)** are read from the code but not confirmed against a real Mac.

Since 0.5.0 the agent ships as its own command, `devbridge-agent` (Homebrew
formula `devbridge-agent`), and the server runs as `devbridge-agent serve`
(`src/agent/cli.js`, which calls `startAgent` in `src/agent/server.js`). The
protocol didn't change.

## Transport

- Plain HTTP/1.1 and WebSocket on one port, default **7878** (`DEFAULT_PORT` in
  `src/common.js`; the agent's `~/.devbridge/agent.json` `port`, `--port` or
  `DEVBRIDGE_PORT` override it). The agent listens on `0.0.0.0`.
- No TLS and no discovery. The user types the Mac's IP when pairing.
- JSON bodies are UTF-8 with `content-type: application/json`. The agent parses an
  empty body as `{}`.
- The agent never times a request out (`server.requestTimeout = 0`), because builds
  are long.
- WebSockets are uncompressed (`perMessageDeflate: false`) and accept messages up to
  1 MiB.

## Authentication and the paired PC

Every request and WebSocket upgrade, except `GET /health`, carries three headers:

| Header | Value |
| --- | --- |
| `authorization` | `Bearer <token>`. The token is generated on the Mac (24 random bytes, base64url) and stored in `~/.devbridge/agent.json`. Compared in constant time. |
| `x-devbridge-client` | This PC's client id: `^[A-Za-z0-9_-]{8,64}$`. Generated once per PC and saved in `%APPDATA%\devbridge\config.json` as `clientId`: 16 random bytes in base64url, 22 characters (`newClientId()` in Node, `new_client_id()` in the Rust core). Both clients share the file, so they are the same PC to the agent. |
| `x-devbridge-client-name` | A display name: the hostname, for both clients, with characters outside printable ASCII removed (`PC` if nothing is left). The agent strips other characters, cuts it to 80 and uses `another PC` if it's empty. |

**One paired PC** (`src/agent/clients.js`). The Mac works with one PC at a time,
recorded in `~/.devbridge/client.json` as `{ id, name, pairedAt }`.

- `POST /pair` makes the calling PC the paired one. It is refused with 409 if a
  *different* PC is paired and currently has a control connection open, unless the
  body has `force: true`.
- Pairing a different PC closes the old PC's `/session` sockets with close code
  **4003** and reason `This Mac was paired with <name>`, then destroys the old PC's
  other connections about 300 ms later.
- Every other authenticated request from a PC that isn't the paired one gets 403.
- If no PC is paired yet (an agent upgraded from before pairing), the first PC
  that sends a valid client id is paired automatically.

Order of checks for HTTP requests (`startAgent` in `src/agent/server.js`):

1. `GET /health` is answered without any checks.
2. Wrong or missing token: **401** `{ "error": "Bad or missing token. Pair again with \"devbridge pair\"." }`
3. `POST /pair`: missing or malformed `x-devbridge-client` gives **400**; otherwise it pairs (see above).
4. Missing or malformed `x-devbridge-client`: **403** `{ "error": "This PC runs an older devbridge. ...", "code": "other-client" }`.
5. A client id other than the paired one: **403** `{ "error": "This Mac is paired with <name>. ...", "code": "other-client" }`.
6. The route runs. The request's TCP socket is remembered so it can be cut when the PC goes away or is replaced.

## Errors

Unless a route says otherwise, a failure is a JSON body with the status set:

```json
{ "error": "human-readable message", "tail": ["last lines of a failed command", "..."] }
```

`tail` is only present for failures of Mac-side commands. Statuses used:

| Status | When |
| --- | --- |
| 400 | Bad input: invalid project id, unsafe path, missing field, invalid JSON body, unknown action. |
| 401 | Bad or missing token. |
| 403 | Not the paired PC (`code: "other-client"`). |
| 404 | No such route: `{ "error": "No route <METHOD> <path>" }`. Routes match on method and path, so a wrong method is also 404. |
| 409 | The Mac is busy with a sync or build (`The Mac is busy (sync). Try again when it finishes.`), or `POST /pair` while another PC is connected. |
| 413 | Body larger than the route's limit. |
| 500 | Anything else, such as a failed `simctl` call. |

If a route fails after it has started streaming (`/run`, `/logs`, `/stream`), the
agent just ends the response.

**Busy lock.** Only one sync or build runs at a time. `POST /sync/manifest`,
`POST /sync/upload` and `POST /run` take the lock and return 409 while it's held.

## HTTP routes

`device` parameters accept a UDID, an exact name or part of a name
(`resolveDevice` in `src/agent/sim.js`). Without one, the agent picks a booted iOS
simulator, then the newest iPhone. An unknown device is a 500 with
`No simulator matches "<query>". ...`.

A device object is `{ "udid", "name", "state", "runtime", "rank" }`, for example
`{ "udid": "…", "name": "iPhone 17 Pro", "state": "Booted", "runtime": "iOS 26.0", "rank": 260000 }`.

| Method and path | Request | Response |
| --- | --- | --- |
| `GET /health` | No auth. Besides the PC, the Mac uses it on `127.0.0.1` to tell whether an agent is running: `devbridge-agent status` and `pair`, the `service` and `agent-version` checks of `setup` and `doctor`, and a second `serve`, which exits when a devbridge agent already answers on its port (`name` is how it tells one from another program). | `{ "ok": true, "name": "devbridge-agent", "version": "0.5.0", "protocol": 1, "platform": "darwin" }` |
| `POST /pair` | `{ "force"?: bool }` (64 KiB limit). | `{ "ok": true, "previous": "<old PC name>" \| null }` |
| `GET /info` | | `{ version, macos, xcode, developerDir, deviceHub, cocoapods, idbCompanion, hostApp, live, pairedWith, node, arch, memoryGB, freeMemoryGB, freeDiskGB, awake }`. Strings are `null` when the tool is missing; `deviceHub` is a bool; `hostApp` is `"Device Hub"` or `"Simulator"` when that app is running on the Mac, else `null`; `live` is the list from `liveStatus()`: `[{ device, udid, viewers, frames, streaming, quality }]`; `freeDiskGB` may be `null`; `awake` is `{ held, reasons, since }`: whether the agent is keeping the Mac from idle-sleeping (`caffeinate -i`), why (`"pc"` while a `/session` is open, `"sync"`, `"build"`), and since when (ISO time, or `null`). After the last reason ends, the Mac is kept awake about 2 more minutes while `held` is already `false`. |
| `GET /devices[?all]` | `all` (any value) includes non-iOS runtimes. | `{ "devices": [device, ...] }`, newest runtime first. |
| `GET /probe?url=` | An `http://` or `https://` URL the Mac should fetch (3 s timeout). Used to check that the Mac reaches Metro. | `{ "ok", "status", "body" }` (body cut to 200 chars), or `{ "ok": false, "error" }`. Always 200 once the URL is accepted. |
| `POST /sync/manifest` | `{ "project": id, "files": { "<rel path>": "<sha1 hex>" } }` (64 MiB limit). | `{ "need": ["<rel path>", ...], "deleted": n }`. See Sync. |
| `POST /sync/upload?project=` | Body: a gzip tar of the files in `need`. The client sends `content-type: application/gzip`; the agent doesn't check it. | `{ "ok": true, "files": n }` (n = number of paths that were pending). |
| `POST /run` | `{ "project", "device"?, "devServerUrl"?, "recipe"?, "rebuild"?: false, "clean"?: false, "cng"?: true, "showUI"?: false }`. `devServerUrl` is where the PC's dev server (Metro) is; `metroUrl` is still accepted as an older name for it. `recipe` picks the framework recipe by id (`expo`); without it the agent detects one. | 200 with an NDJSON stream; see Run events. 400 if the project id is invalid, it was never synced, `recipe` is unknown, or no recipe matches the project; 409 if busy. |
| `POST /sim` | `{ "action", "device"?, "value"?, "project"?, "bundleId"? }`. See the action table. | `{ "ok": true, "device": device }`; rotations add `"rotation": { from, to, reported, via, errors }`. |
| `GET /screenshot?device=` | | `image/png` bytes. |
| `GET /pasteboard?device=` | | `{ "text": "..." }` |
| `POST /pasteboard` | `{ "text": string, "device"? }` (1 MiB limit). | `{ "ok": true }`; 400 if `text` isn't a string. |
| `POST /record` | `{ "action": "start" \| "stop", "device"? }` | `start`: `{ "ok": true }`. `stop`: `video/mp4` bytes of the recording. 400 for any other action. |
| `GET /logs?project=&device=&all=` | All optional. Without `device`, the device of the project's last run. Without `all`, filtered to the last run's executable. | `text/plain; charset=utf-8`, streamed from `simctl spawn <udid> log stream --style compact` until the client closes. 400 if there's no device to use. |
| `GET /stream?device=&fps=` | `fps` 1 to 30, default 30. Boots the device if needed. | `multipart/x-mixed-replace; boundary=devbridgeframe` with header `x-device-udid`. Each part: `--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: <n>\r\n\r\n<jpeg>\r\n`. Frames are dropped, not queued, for a slow reader. This is the fallback view, from `simctl` screenshots (a few frames per second). |
| `GET /screen?device=` | | `{ "device": device, "points": { width, height, at } \| null, "stream": { mode, size, frames, viewers, lastError } \| null }`. `mode` is always `screenshot`; agents before 0.6 also sent `axe` and `axeFailures`. |
| `POST /input` | Fallback-view input, `{ "device"?, "kind", ... }` (64 KiB limit). See the input table. Sent through idb_companion's HID service (started if needed); a bad event is a 400. | `{ "ok": true }`. Events for one device run in order. |

### `POST /sim` actions

`project` is the client's project id. If it's valid, its last run's bundle id is
the default for `push`.

| `action` | `value` |
| --- | --- |
| `boot`, `shutdown`, `erase`, `show` (open Device Hub or Simulator on the Mac), `dark`, `light` | unused |
| `rotate-left`, `rotate-right` | unused. Needs idb_companion. Returns `rotation`: `from` and `reported` are what the companion reports before and after (or null), `to` is the target (`PORTRAIT`, `LANDSCAPE_LEFT`, `PORTRAIT_UPSIDE_DOWN`, `LANDSCAPE_RIGHT`), `via` lists which routes worked (`set_orientation`, `hid`), `errors` lists failures. |
| `url` | the URL to open (required) |
| `location` | `"lat,lon"` or `"clear"` |
| `push` | a JSON payload object (default `{ aps: { alert: "Hello from devbridge" } }`); `bundleId` overrides the last run's |

### `POST /input` events (fallback view)

`nx`, `ny` are 0..1 fractions of the screen; the agent converts them to points (idb_companion's screen size, else worked out from the last frame).

| `kind` | Fields |
| --- | --- |
| `tap` | `nx`, `ny` |
| `longpress` | `nx`, `ny`, `ms`? (default 800, 300 to 5000) |
| `swipe` | `nx`, `ny`, `nx2`, `ny2`, `ms`? (default 300, 50 to 2000) |
| `button` | `button`: `home`, `lock`, `side-button`, `siri`, `apple-pay` |
| `text` | `text`: 1 to 2000 characters a US keyboard can type (others are refused; paste them through `/pasteboard`) |
| `key` | `key`: HID keycode 0 to 255 |

## Sync

The client mirrors the project into `~/.devbridge/projects/<id>/src` on the Mac.

**Project id.** The client derives it from the project root (`projectId` in
`src/client/sync.js`, `project_id` in `crates/core/src/sync/project.rs`): the
folder name with characters outside `[A-Za-z0-9._-]` replaced by `-`, cut to 60
characters (`app` if empty), then `-`, then the first 8 hex characters of the
SHA-1 of the lowercased absolute path (as UTF-8). For example `my-app-1a2b3c4d`.
"Characters" are UTF-16 code units, as in JavaScript: an emoji is two units, so it
becomes `--`, and the cut at 60 can fall inside it. The Rust core counts the same
way, so both clients give a project the same id and share its copy on the Mac. The agent accepts any id matching `^[A-Za-z0-9._-]{1,120}$`
other than `.` and `..` (`isValidProjectId` in `src/common.js`) and returns 400
otherwise.

**Paths.** Manifest keys are POSIX relative paths. The agent rejects the whole
manifest with 400 `Unsafe path: <p>` if any path fails `isSafeRelPath`:

- not an empty string, no NUL, no backslash;
- not absolute (`/…`) and no drive letter (`C:…`);
- no empty, `.` or `..` segment (so no leading, trailing or doubled `/`).

**Exchange.**

1. `POST /sync/manifest` with every file the client wants mirrored and its SHA-1.
   The agent answers with `need`: paths that are new, whose hash differs, or whose
   size or mtime on the Mac changed since the agent recorded them (for example,
   rewritten by `expo prebuild`). It deletes mirrored files that are missing from
   the manifest and counts them in `deleted`. `need` is saved as the project's
   pending list.
2. If `need` is not empty, `POST /sync/upload?project=<id>` with a gzip tar of
   exactly those files, paths relative to the project root. Clients drop any path
   in `need` that wasn't in their manifest, so an agent can't ask for a file from
   outside the project. The agent extracts it
   with node-tar in strict mode (which refuses entries that escape the folder),
   then records hash, size and mtime for each pending path that now exists.

Which files the client lists (ignore rules, `.devbridgeignore`, prebuild mode) is
client policy, not protocol. **(unverified)** Files in the tar that weren't in
`need` are extracted but not recorded, so the next manifest asks for them again.

## Run events (`POST /run`)

After the 200 header, the body is `application/x-ndjson`: one JSON object per line,
each with a type in `t`. The stream always ends with exactly one `done` event and
then the response ends. A client that sees the stream end without `done` should
treat the run as lost.

| `t` | Fields | Meaning |
| --- | --- | --- |
| `step` | `msg` | A new phase: `Preparing simulator`, `Checking JS dependencies`, `Fingerprinting native code`, `Building native iOS app (...)`, `Installing app`, `Launching`, plus build sub-steps. Clients show these as headers. |
| `info` | `msg` | Detail for the current step (device name, dependency status, fingerprint, opened URL). |
| `warn` | `msg` | Something the user should fix but the run continues (Metro unreachable from the Mac, no expo-dev-client). |
| `log` | `line`, `stream` | One line of output from a Mac-side command; `stream` is `stdout` or `stderr`. |
| `done` | `ok`, `ms`, `logFile`; on failure also `error` and `tail` (array of the last lines, possibly empty) | The result. `logFile` is the full log's path on the Mac. |

Clients should ignore unknown `t` values and unknown fields.

## Control WebSocket (`/session`)

`ws://<mac>:<port>/session`, with the three headers. A long-running client command
(and the native window, for its whole life) keeps one open so both sides notice a
lost connection within about 3 seconds.

- Right after the upgrade the agent sends one text message:
  `{ "t": "hello", "version": "0.4.0", "protocol": 1 }`. Agents before protocol 1
  send no `protocol`.
- Nothing else is sent on it today. Clients send nothing.
- **Heartbeat** (`heartbeat` in `src/common.js`, `pump` in `crates/core/src/ws.rs`):
  each side sends a WebSocket ping every 1000 ms. Any pong or message counts as a
  sign of life. After 3000 ms without one, that side drops the connection.
- When the paired PC's session dies (heartbeat timeout, or close code 1006) and no
  other session of that PC is still answering, the agent destroys all of that PC's
  connections: run and log streams, live views, fallback streams.
- Close code **4003** means the Mac was paired with another PC; the reason says
  which. Clients stop and show it rather than reconnecting.
- Clients reconnect after other losses: the Node CLI 1 s later when asked to, the
  window straight away and then every second while the Mac is unreachable.

### Upgrade refusals

For `/session` and `/live`, a refused upgrade is a bare HTTP response (no body)
with the reason in a URI-encoded `x-devbridge-error` header:

| Status | When |
| --- | --- |
| 404 | Path other than `/live` or `/session`. Clients take this as an agent too old to have the endpoint. |
| 401 | Bad or missing token. |
| 403 | Not the paired PC, or a missing client id. |

## Live-view WebSocket (`/live`)

`ws://<mac>:<port>/live?device=<udid or name>&quality=<q>`, with the three
headers. Real-time video and touch through idb_companion on the Mac
(`src/agent/live.js`). `quality` is `sharp`, `balanced` or `light`; anything else
keeps the device's current quality (initially `balanced`). The agent pings it like
`/session`, so a silent drop closes it and lifts any finger still down. Viewers of
the same device share one stream; changing quality restarts it for all of them.

### Agent to client: binary

Each binary message is one H.264 access unit (a whole frame):

```
byte 0     1 if this is a keyframe (IDR), else 0
byte 1..   Annex B NAL units, each preceded by 00 00 00 01; SPS/PPS travel with the frame they belong to
```

A joining viewer is first sent the frames since the last keyframe, if the agent
has them, else it waits for the next keyframe. A viewer whose send buffer is over
about 250 ms of video skips to the next keyframe.

### Agent to client: text (JSON)

| `t` | Fields | Meaning |
| --- | --- | --- |
| `status` | `msg` | Progress before video starts (`Starting idb_companion for <name>…`). |
| `info` | `device` (name), `udid`, `quality`, `points: { w, h }`, `pixels: { w, h }`, `density` | Screen geometry from the companion. Sent when the viewer joins and again to all viewers once video starts. Points are portrait; 0 when unknown. |
| `warn` | `msg` | A recoverable problem: no picture yet, video restarting, companion restarted, characters that can't be typed. |
| `error` | `msg` | One action failed (bad input message, a HID call failed). The connection stays open. |
| `fatal` | `msg` | The live view can't run here (for example idb_companion missing). The agent then closes with 1011 `live view unavailable`; clients fall back to `/stream` and `/input`. |

Close codes from the agent: **1011** after `fatal` or if attaching failed;
**1001** when the device's live session ends (reasons `idle`, `agent stopping`).
The live session ends 30 s after its last viewer leaves.

### Client to agent: text (JSON)

Binary messages from the client are ignored. Coordinates `x`, `y` are 0..1
fractions of the picture as displayed (the agent maps them using the last
`orientation`).

| `t` | Fields | Effect |
| --- | --- | --- |
| `touch` | `p`: `down` \| `move` \| `up`, `x`, `y`, `fling`? | One finger. `down` starts a gesture, `move` drags it live, `up` ends it. `fling: false` on `up` adds a final hold at the point so the gesture doesn't fling. |
| `scroll` | `x`, `y`, `dx`, `dy` | A short drag from (x, y) by (-dx, -dy) **points**, each clamped to 45% of the screen. |
| `button` | `name`, `hold`? (seconds, max 5) | `HOME`, `LOCK`, `SIDE_BUTTON`, `SIRI`, `VOLUME_UP`, `VOLUME_DOWN`, `APPLE_PAY`. |
| `key` | `code` (HID usage 4 to 231), `shift`?, `ctrl`?, `alt`?, `meta`? | A key press with modifiers held. |
| `text` | `text` (first 2000 characters used) | Typed as US-keyboard key presses. Other characters are skipped with a `warn`. |
| `orientation` | `landscape`: bool | Tells the agent the picture's current shape so touch coordinates follow it. Sent when the decoded frame size changes. |

An unknown `t` gets an `error` reply (`Unknown message <t>`).

### Clients

- The native window (`desktop/src/net.rs`, using `connect_ws` in
  `crates/core/src/ws.rs`) connects directly. It treats a refused upgrade (401/403)
  as code 4003 (stop and show the reason) and an unreachable Mac as 4000 (wait and
  retry); a 404 becomes a `fatal` saying the agent is too old.
- It is the only `/live` client. The browser window and its local relay were
  removed in 0.6.

## Versioning

- `PROTOCOL` in `src/common.js` (and its copy, `PROTOCOL` in
  `crates/core/src/version.rs`, which `desktop/src/net.rs` re-exports) is a single
  integer. `test/version.test.js` checks that the two are equal. The agent reports it as `protocol` in
  `GET /health` and in the `/session` `hello`.
- **Agent and client are compatible when their protocols are equal.**
- A missing `protocol` field means **protocol 0**: an agent from before versioning
  (devbridge 0.4.0 and older). For now clients keep working with protocol 0
  agents where the agent has what they need, and report "too old" only where an
  endpoint is actually missing (a 404 such as `POST /pair` on an agent from before
  pairing, or `/record` and `/pasteboard` in the window).
- When the protocols differ (and the agent's isn't 0), the client stops and says
  which side to update:
  - Mac older: `The Mac runs devbridge <X> (protocol <N>). Update it to <Y> and restart the agent.`
  - PC older: `This PC runs devbridge <X> but the Mac expects protocol <N>. Update devbridge on this PC.`
- Where it's checked: `devbridge pair` (from `/health`, before pairing),
  `devbridge doctor` (reports both protocols), and the native window (from the
  `hello`; a mismatch is shown as a refused Mac).
- **Bump `PROTOCOL`** when a change would break the other side: a route, message
  or field removed or renamed, a meaning changed, or a new required request field.
  Bump both copies together.
- **Don't bump** for additions the other side can ignore: new routes, new
  optional request fields, new response fields, new event or message types.
  Clients must ignore unknown fields and unknown `t` values, and must not send
  new required fields to an agent of the same protocol.
