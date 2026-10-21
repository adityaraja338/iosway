# devbridge agent protocol

This is the contract between the agent on the Mac (`src/agent/`) and its clients:
the Rust client core (`crates/core`), which `devbridge.exe` (`crates/cli`) and the
native Windows window (`desktop/`) are built on, and the Node client (`src/cli.js`,
`src/client/`). It is written from the code; if the two disagree, the code wins and
this file needs fixing.

Protocol version described here: **2** (devbridge 0.7.0), which also serves
protocol-1 clients (devbridge 0.4.0 through 0.6.2) as before. Items marked
**(unverified)** are read from the code but not confirmed against a real Mac.

> **M3 draft.** The protocol-2 sections (marked **(0.7)**) were written first,
> as the contract for the M3 work (docs/plans/m3-connect.md), and the code is
> being written to them. Until M3 is done, where this file and the code
> disagree about a (0.7) item, this file is the intent. Everything else
> describes the code as it is.

Since 0.5.0 the agent ships as its own command, `devbridge-agent` (Homebrew
formula `devbridge-agent`), and the server runs as `devbridge-agent serve`
(`src/agent/cli.js`, which calls `startAgent` in `src/agent/server.js`). The
protocol didn't change.

## Transport

- Plain HTTP/1.1 and WebSocket on one port, default **7878** (`DEFAULT_PORT` in
  `src/common.js`; the agent's `~/.devbridge/agent.json` `port`, `--port` or
  `DEVBRIDGE_PORT` override it). The agent listens on `0.0.0.0`.
- No TLS (M9). Traffic, tokens included, is plaintext on the LAN.
- **Discovery (0.7):** the agent advertises `_devbridge._tcp` with Bonjour
  (see Bonjour), and `devbridge pair` lists the Macs it finds. Pairing by
  address (`devbridge pair <mac-ip>`) always works too. Clients before 0.7 have
  no discovery: the user types the Mac's IP.
- JSON bodies are UTF-8 with `content-type: application/json`. The agent parses an
  empty body as `{}`.
- The agent never times a request out (`server.requestTimeout = 0`), because builds
  are long.
- WebSockets are uncompressed (`perMessageDeflate: false`) and accept messages up to
  1 MiB.

## Authentication and the paired PC

Every request and WebSocket upgrade, except `GET /health` and `POST /pair/code`,
carries these headers (`agentHeaders` in Node, `Config::headers` in the Rust core):

| Header | Value |
| --- | --- |
| `authorization` | `Bearer <token>`: this PC's own token (0.7), or the Mac's shared token. Both are 24 random bytes, base64url. See Tokens. |
| `x-devbridge-client` | This PC's client id: `^[A-Za-z0-9_-]{8,64}$`. Generated once per PC and saved in `%APPDATA%\devbridge\config.json` as `clientId`: 16 random bytes in base64url, 22 characters (`newClientId()` in Node, `new_client_id()` in the Rust core). Both clients share the file, so they are the same PC to the agent. |
| `x-devbridge-client-name` | A display name: the hostname, for both clients, with characters outside printable ASCII removed (`PC` if nothing is left). The agent strips other characters, cuts it to 80 and uses `another PC` if it's empty. |
| `x-devbridge-protocol` | **(0.7)** The newest protocol the client speaks, as a decimal integer (`2` from devbridge.exe and the window). Sent with every request and upgrade, `GET /health` included. The Node client and every client before 0.7 send none, which means protocol 1. See Versioning. |

### Tokens (0.7)

- **Own tokens.** The agent issues each PC its own token (code pairing, or
  `POST /token/rotate`) and stores only its SHA-256 (base64url) in
  `~/.devbridge/clients.json`. The PC saves it as config.json `token` with
  `tokenKind: "pc"`.
- **The shared token** is agent.json `token`, the only token before 0.7. It is
  kept on Macs upgraded from 0.6 for 0.7.x, never created on a fresh install,
  revoked with `devbridge-agent token --revoke`, and removed in 0.8. A PC that
  authenticates with it gets a record (`via: "shared"`). A protocol-2 client
  that still has it swaps it for its own token (`POST /token/rotate`) on its
  next command.
- **Rotation.** A protocol-2 client rotates its own token when it is more than
  30 days old. The previous token stays valid for 7 days (`prevTokenHash`, until
  `prevValidUntil`), so the window, the CLI and the tunnel helper, which reload
  config.json at different times, don't race.
- Tokens are compared in constant time.

### Paired PCs and the active PC

The Mac remembers up to **16** paired PCs (pairing a 17th is refused) and works
with **one at a time**, the *active* PC. Before 0.7 it remembered one PC in
`~/.devbridge/client.json` `{ id, name, pairedAt }`; 0.7 migrates that file into
`clients.json` (one PC, `via: "shared"`, active) and keeps writing `client.json`
(`{id,name,pairedAt}` of the active PC) throughout 0.7.x, so a downgrade to 0.6
still knows its PC.

A PC is **connected** while it has a `/session` or a `/tunnel` open.

- **Automatic switch (0.7):** a request from a paired PC that isn't the active
  one makes it the active PC if the active PC isn't connected. The old PC's
  stray sockets are destroyed and the switch is logged.
- Otherwise it gets **403** `{ "code": "in-use", "error": "This Mac is in use by <name> right now. Run \"devbridge pair --force\" on this PC to take it over." }`
  (agents before 0.7: 403 `other-client`, "This Mac is paired with <name>. …").
- `POST /pair` (with a token) makes the calling PC the active one: 409 `in-use`
  if a *different* PC is connected, unless the body has `force: true`. With
  `force`, the other PC's `/session` and `/tunnel` are closed with **4003** and
  reason `This Mac was paired with <name>`, and its other connections are
  destroyed about 300 ms later.
- If no PC is paired yet (an agent upgraded from before pairing), the first PC
  that sends a valid client id is paired automatically.

### Order of checks (0.7)

`startAgent` in `src/agent/server.js`, for HTTP requests and upgrades alike:

1. `GET /health`: no checks.
2. `/admin/*`: the Mac-local admin API (see there). Never reaches the steps below.
3. `POST /pair/code`: no bearer token. A missing or malformed
   `x-devbridge-client` gives **400**; otherwise see Pairing by code.
4. **The bearer token:**
   - its SHA-256 is looked up in `clients.json`, against each PC's `tokenHash`,
     and `prevTokenHash` while its grace hasn't run out: a match is that PC
     (`via: "pc"`);
   - otherwise, if the shared token exists and matches: `via: "shared"`, the
     PC taken from `x-devbridge-client`;
   - otherwise **401** `{ "error": "This PC isn't paired with this Mac. Pair again: devbridge pair" }`.
     A client without `x-devbridge-protocol` on a Mac without a shared token
     gets instead: `This Mac pairs with a code now. Install devbridge 0.7 on this PC and run devbridge pair.`
5. A missing or malformed `x-devbridge-client`: **403** `{ "error": "This PC runs an older devbridge. ...", "code": "other-client" }`.
6. With `via: "pc"`, an `x-devbridge-client` other than the token's PC:
   **401** `{ "error": "This token belongs to another PC. Pair again: devbridge pair" }`.
7. The pairing routes run here: `POST /pair`, `DELETE /pair`, `POST /token/rotate`.
8. **Admission** (the active PC rule above): 403 `in-use` if refused. A PC with
   the shared token and no record gets a record first.
9. The route runs. The request's TCP socket is remembered (per PC) so it can be
   cut when the PC goes away, is replaced or is unpaired.

Upgrades (`/session`, `/live`, `/tunnel`, `/tunnel/data`) go through the same
checks; refusals stay bare HTTP responses (see Upgrade refusals).

**Agents before 0.7** check: the token (401 `Bad or missing token. Pair again with "devbridge pair".`),
then `POST /pair` (400 without a client id), then the client id (403
`other-client`), then the route.

### Close codes

On `/session` and `/tunnel` (and `/live` where noted there):

| Code | Meaning | Client |
| --- | --- | --- |
| 4001 | **(0.7)** This PC was unpaired on the Mac, or its token (or the shared token it used) was revoked. | Final: stop and show the reason, default `This PC was unpaired on the Mac. Pair again: devbridge pair`. |
| 4003 | Another PC took the Mac over. The reason says which. | Final. |
| 4009 | **(0.7, `/tunnel` only)** Replaced by a newer `/tunnel` from the same PC. | The connection's owner (the tunnel helper) exits. |
| 1001 | The agent is stopping. | Reconnect. |

## Errors

Unless a route says otherwise, a failure is a JSON body with the status set:

```json
{ "error": "human-readable message", "tail": ["last lines of a failed command", "..."] }
```

`tail` is only present for failures of Mac-side commands. Statuses used:

| Status | When |
| --- | --- |
| 400 | Bad input: invalid project id, unsafe path, missing field, invalid JSON body, unknown action. |
| 401 | Bad or missing token, or (0.7) another PC's token. |
| 403 | Not the paired PC (`code: "other-client"`), another PC is connected (0.7, `code: "in-use"`), or a pairing-code refusal (0.7, see Pairing by code). |
| 404 | No such route: `{ "error": "No route <METHOD> <path>" }`. Routes match on method and path, so a wrong method is also 404. |
| 409 | The Mac is busy with a sync or build (`The Mac is busy (sync). Try again when it finishes.`), or `POST /pair` / `POST /pair/code` while another PC is connected (0.7: `code: "in-use"`). |
| 410 | **(0.7)** `GET /tunnel/data` for a connection that expired. |
| 501 | **(0.7 skeleton only)** A route that exists but isn't written yet. |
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
| `GET /health` | No auth. Besides the PC, the Mac uses it on `127.0.0.1` to tell whether an agent is running: `devbridge-agent status` and `pair`, the `service` and `agent-version` checks of `setup` and `doctor`, and a second `serve`, which exits when a devbridge agent already answers on its port (`name` is how it tells one from another program). | `{ "ok": true, "name": "devbridge-agent", "version": "0.7.0", "protocol": 2, "protocolMin": 1, "protocolMax": 2, "agentId": "…", "macName": "Studio", "pairing": false, "platform": "darwin" }`. `protocol` is the negotiated one (see Versioning): 1 for a request without `x-devbridge-protocol`. **(0.7)** `protocolMin` and `protocolMax` are the agent's range; `agentId` is agent.json `agentId` (16 random bytes, base64url, created at first start); `macName` is `scutil --get ComputerName`, else the hostname without `.local`; `pairing` is true while a code window is open. Agents before 0.7 send only `ok, name, version, protocol, platform`. |
| `POST /pair` | `{ "force"?: bool }` (64 KiB limit). (0.7) Makes this PC the active one; see Paired PCs. | `{ "ok": true, "previous": "<old PC name>" \| null }`; 409 `in-use` while another PC is connected and `force` isn't set. |
| `GET /info` | | `{ version, macos, xcode, developerDir, deviceHub, cocoapods, idbCompanion, hostApp, live, pairedWith, node, arch, memoryGB, freeMemoryGB, freeDiskGB, awake }`. Strings are `null` when the tool is missing; `deviceHub` is a bool; `hostApp` is `"Device Hub"` or `"Simulator"` when that app is running on the Mac, else `null`; `live` is the list from `liveStatus()`: `[{ device, udid, viewers, frames, streaming, quality }]`; `freeDiskGB` may be `null`; `awake` is `{ held, reasons, since }`: whether the agent is keeping the Mac from idle-sleeping (`caffeinate -i`), why (`"pc"` while a `/session` is open, `"sync"`, `"build"`), and since when (ISO time, or `null`). After the last reason ends, the Mac is kept awake about 2 more minutes while `held` is already `false`. **(0.7)** Also `agentId`, `macName`; `pcs` (the number of paired PCs); `wake`: `{ mac, interface, address, netmask }` of the Mac's interface this request came in on (`req.socket.localAddress` matched against `os.networkInterfaces()`), or `null`; `tunnel`: this PC's `{ connected, ports }` as `GET /tunnel/ports`; `bonjour`: `{ state: "registered" \| "failed" \| "off", name }`. `awake.reasons` can also hold `"tunnel"` (while a tunnel data stream is open). |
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
| `POST /pair/code` | **(0.7)** No bearer token; needs a valid `x-devbridge-client` (else 400). `{ "code": "123456", "force"?: bool }` (64 KiB limit; spaces and dashes in `code` are stripped). See Pairing by code. | `{ "ok": true, "token", "agentId", "macName", "previous": "<old PC name>" \| null, "active": true }` |
| `DELETE /pair` | **(0.7)** | `{ "ok": true }`. Removes this PC's record and token, and closes its connections with 4001. |
| `POST /token/rotate` | **(0.7)** No body. | `{ "token", "agentId", "macName", "issuedAt" }`. Through the shared token: this PC's first own token. Through its own token: a new one; the old one stays valid for 7 days. |
| `GET /tunnel/ports` | **(0.7)** | `{ "connected": bool, "ports": [ { "port", "pcPort", "macPort", "listening": bool, "error"?, "connections" } ] }` for this PC. `connected` is whether its `/tunnel` is up; `connections` counts the port's waiting and open streams. |
| `GET /tunnel/data?id=` | **(0.7)** An upgrade (`Upgrade: devbridge-tcp`), not a plain request. See Tunnel. | `101`, then raw bytes. |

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

**Tunnel mode (0.7).** A protocol-2 client sends
`devServerUrl: "http://localhost:<macPort>"` when its tunnel is up (see
Tunnel), so the app on the simulator reaches Metro through the Mac's loopback.
The recipe checks Metro (`/status`) at that URL, and the `warn` it sends when
Metro doesn't answer depends on the mode:

- tunnel up: `Metro on the PC didn't answer through the tunnel (<error>). Is "npx expo start" running on the PC?`
- a localhost URL with no tunnel listening on that port: `No tunnel from the PC for port <p>. Run devbridge run ios again, or devbridge tunnel to check it.`
- any other URL (direct mode): the text as before.

## Control WebSocket (`/session`)

`ws://<mac>:<port>/session`, with the headers. A long-running client command
(and the native window, for its whole life) keeps one open so both sides notice a
lost connection within about 3 seconds.

- Right after the upgrade the agent sends one text message:
  `{ "t": "hello", "version": "0.7.0", "protocol": 2 }`. `protocol` is the
  negotiated one (from the upgrade's `x-devbridge-protocol`, as for `/health`).
  Agents before protocol 1 send no `protocol`.
- Nothing else is sent on it today. Clients send nothing.
- **Heartbeat** (`heartbeat` in `src/common.js`, `pump` in `crates/core/src/ws.rs`):
  each side sends a WebSocket ping every 1000 ms. Any pong or message counts as a
  sign of life. After 3000 ms without one, that side drops the connection.
- When the paired PC's session dies (heartbeat timeout, or close code 1006) and no
  other session of that PC is still answering, the agent destroys all of that PC's
  connections: run and log streams, live views, fallback streams.
- Close code **4003** means the Mac was paired with another PC; the reason says
  which. **(0.7)** **4001** means this PC was unpaired (or its token revoked).
  Clients stop and show the reason rather than reconnecting (see Close codes).
- Clients reconnect after other losses: the Node CLI 1 s later when asked to, the
  window straight away and then every second while the Mac is unreachable.

### Upgrade refusals

For `/session`, `/live`, `/tunnel` and `/tunnel/data`, a refused upgrade is a
bare HTTP response (no body) with the reason in a URI-encoded
`x-devbridge-error` header:

| Status | When |
| --- | --- |
| 404 | Path other than `/live`, `/session`, `/tunnel` or `/tunnel/data`. Clients take this as an agent too old to have the endpoint. Also an unknown `/tunnel/data` id. |
| 401 | Bad or missing token, or (0.7) another PC's token. |
| 403 | Not the paired PC, a missing client id, or (0.7) `in-use`. |
| 410 | **(0.7)** `/tunnel/data` for a connection that has expired. |

## Live-view WebSocket (`/live`)

`ws://<mac>:<port>/live?device=<udid or name>&quality=<q>`, with the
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

## Pairing by code (0.7)

The way to pair from 0.7. The user opens a pairing window on the Mac
(`devbridge-agent pair`, through the admin API) and types the 6-digit code it
shows into `devbridge pair` on the PC.

**The window** (`src/agent/pairing.js`, in memory only): 2 minutes, 3 tries,
single use. The code is `crypto.randomInt(0, 1e6)`, zero-padded to 6 digits,
compared in constant time. Opening a window replaces any open one. While one is
open, `/health` has `pairing: true`.

**`POST /pair/code { code, force? }`** (no bearer token; a valid
`x-devbridge-client` is required, else 400):

| Case | Answer | The window |
| --- | --- | --- |
| No window open (never opened, expired, used, locked or cancelled) | 403 `{ "code": "pairing-closed", "error": "Pairing isn't open on the Mac. Run devbridge-agent pair on the Mac." }` | |
| Wrong code, tries left | 403 `{ "code": "wrong-code", "attemptsLeft": n, "error" }` | one try used |
| Wrong code, the third | 403 `{ "code": "pairing-locked", "error" }` | closed (`locked`) |
| Right code, another PC connected, no `force` | 409 `{ "code": "in-use", "by": "<name>", "error" }` | unchanged: no try counted, the code still works, so the PC can resend with `force` |
| Right code | 200 `{ ok, token, agentId, macName, previous, active: true }` | used up and closed (`paired`) |

On success the PC's record is created or updated with a new own token
(`via: "code"`, only its hash stored) and it becomes the active PC; with
`force`, the PC that was connected gets 4003. Two PCs sending the same code at
once: the first wins and the second gets `pairing-closed`.

Anyone on the LAN can burn the 3 tries; that only closes the window. The odds of
guessing are 3 in 10⁶ per window.

**The PC side** (`pairing::pair_with_code`): `GET /health` first (with
`x-devbridge-protocol`). A protocol-1 agent can't pair by code: the client says
`The Mac runs devbridge <v>, which pairs with a token. …`. After `POST /pair/code`
it saves config.json with `token`, `tokenKind: "pc"`, `tokenIssuedAt`,
`agentId`, `macName` and `wake` (from `GET /info`), keeping `clientId`.

**The shared-token path** stays for 0.7.x: `devbridge pair <ip> <token>` does
`POST /pair` with the shared token, and a protocol-2 client then swaps it for
its own token with `POST /token/rotate`.

## Tunnel (0.7)

Metro and `devbridge reverse` ports reach `localhost` on the Mac without the
Mac ever opening a connection to the PC (so no Windows Firewall rule, and no
macOS Local Network permission for the agent): the Mac listens on its own
loopback, and the PC opens every connection.

One TCP connection accepted on the Mac becomes one TCP connection from the PC,
upgraded to a raw byte stream. TCP itself then gives backpressure, half-close
and reset, and a big bundle download can't stall HMR messages. The cost is one
extra handshake per new connection.

### Control WebSocket (`/tunnel`)

`ws://<mac>:<port>/tunnel`, with the headers. One per PC: a newer `/tunnel`
from the same PC closes the old one with **4009**. Heartbeat as `/session`
(each side pings every 1 s, drops after 3 s of silence). It counts as
"connected" for the active-PC rule. The agent holds the awake reason `tunnel`
only while at least one data stream of the PC is open.

Messages are JSON text with a type in `t`. Unknown `t` values are ignored.

Agent to PC:

| `t` | Fields | When |
| --- | --- | --- |
| `hello` | `version`, `protocol` | First, as on `/session` (negotiated protocol). |
| `ports` | `ports: [ { port, pcPort, macPort, listening: true } \| { port, pcPort, macPort, listening: false, error } ]` | After every change to the PC's ports. `error` is `Port 3000 is in use on the Mac.` or `Ports below 1024 can't be used on the Mac.` |
| `open` | `id`, `port` (the Mac port), `pcPort` | A connection was accepted on the Mac. `id` is 16 random bytes, base64url. |
| `error` | `msg` | A message from the PC was bad. |

PC to agent:

| `t` | Fields | When |
| --- | --- | --- |
| `ports` | `ports: [ { port, pcPort, name: "metro" \| "reverse" } ]` | The whole wanted set: after the hello and after every change. The agent reconciles: it opens new ports and closes removed ones; connections already open on a removed port keep going. |
| `refused` | `id`, `msg` | The PC's local port for `id` didn't answer. |

**Limits:** at most 16 ports per PC; ports 1024–65535 only; never the agent's
own port. `macPort = port + DEVBRIDGE_TUNNEL_PORT_OFFSET`, an offset for tests
on one machine that is 0 in real use (so the Mac port equals the PC port).

**Mac listeners:** for each port, `net.createServer({ pauseOnConnect: true,
allowHalfOpen: true })` on `127.0.0.1:macPort` and on `[::1]:macPort`
(`localhost` may resolve to `::1` first, for the dev client and for the
agent's own Metro check). If `::1` fails with EADDRNOTAVAIL (no IPv6
loopback), that is ignored; any other failure on either address makes the port
`listening: false` with its error. Only the Mac's own loopback is listened on;
other local users of the Mac can reach these ports. At most 256 connections
waiting or open per PC; beyond that a new connection is destroyed.

**An accepted connection** is kept paused in `pending[id]` and the agent sends
`open`. If no data stream for `id` arrives within **5 s**, or the PC sends
`refused`, the Mac-side socket is reset (`resetAndDestroy`) and the agent logs
`PC's port <pcPort> didn't answer`.

**Losing the control connection:** the PC's listeners stay up for a **10 s
grace**. Connections that arrive during it wait, paused, for the tunnel to come
back (up to 5 s each). After the grace, the listeners close and all of the PC's
data streams are destroyed. On 4001, 4003 or 4009 everything of that PC closes
at once.

### Data streams (`GET /tunnel/data`)

For each `open`, the PC opens a new TCP connection to the agent's port and sends:

```
GET /tunnel/data?id=<id> HTTP/1.1
Host: <mac>:<port>
Connection: Upgrade
Upgrade: devbridge-tcp
authorization: Bearer <token>
x-devbridge-client: <client id>
x-devbridge-client-name: <name>
x-devbridge-protocol: 2
```

It goes through the usual checks; the id must belong to a pending connection of
the same PC (else 404; 410 once it has expired). The agent answers exactly

```
HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: devbridge-tcp\r\n\r\n
```

then writes any bytes that arrived after the request's header to the Mac-side
socket, pipes both ways and resumes the Mac-side socket. From then on the bytes
are raw in both directions. This upgrade never goes through the WebSocket server.

| Event | Propagated as |
| --- | --- |
| FIN on either side | `end()` / `shutdown()` on the other side (half-close kept) |
| Error or reset on either side | A reset on the other (`resetAndDestroy` on the agent; linger 0 and drop on the PC) |
| The control connection is lost and the grace ends | All of the PC's data streams destroyed |

Backpressure: `pipe()` on the agent, `copy_bidirectional` on the PC.

**The PC's side** (`crates/core/src/tunnel.rs`):

- It reads the response into a buffer up to `\r\n\r\n` (8 KiB at most). Bytes
  after the header belong to the stream and are written to the local socket
  first.
- It connects only to `127.0.0.1:pcPort`, then `[::1]:pcPort` (2 s each), and
  only for ports in its own allowlist (`tunnel.json`): an agent can't make the
  PC connect anywhere else.
- It does the local connect and the upgrade at the same time; if either fails,
  it closes both (and sends `refused` if the local side failed).
- A background helper (`devbridge tunnel serve`) holds the tunnel so it
  outlives `devbridge run ios`. It reloads config.json before each connect and
  reconnects 1 s after a loss; it exits on 401/403, 4001, 4003, 4009, a protocol
  mismatch, `devbridge tunnel stop`, or a change of Mac.

## Bonjour (0.7)

After it starts listening, the agent runs

```
dns-sd -R "<macName>" _devbridge._tcp local <port> id=<agentId> name=<macName> proto=2 port=<port> ver=<version>
```

| TXT key | Value |
| --- | --- |
| `id` | `agentId`, the Mac's identity (stable across address changes) |
| `name` | `macName` |
| `proto` | the agent's newest protocol (`protocolMax`) |
| `port` | the agent's port (also in the SRV record) |
| `ver` | the agent's version |

`Name Registered` and `Name Conflict` in its output are logged and written to
the status file as `bonjour: { state, name }` (also in `GET /info`). If it exits
it is restarted with a backoff from 1 s up to 30 s; it is killed when the agent
stops. agent.json `bonjour: false` or `DEVBRIDGE_BONJOUR=0` turns it off.

**Clients** find agents with one-shot legacy-unicast mDNS queries
(RFC 6762 §5.1 and §6.7) from an ephemeral UDP port, never binding 5353: a PTR
query for `_devbridge._tcp.local` to 224.0.0.251:5353 from each up, non-loopback
IPv4 interface, three times over 2 s. Responders answer by unicast; the host is
the A record on the receiving interface's subnet, else the packet's source.
Results are deduplicated by `id`, and each is checked with `GET /health`
(1.5 s), which gives the real protocol and version. `DEVBRIDGE_MDNS_TARGET=<ip:port>`
sends the queries there instead; `DEVBRIDGE_MDNS_TARGET=off` turns discovery off
(tests always set it).

A client that knows the Mac's `agentId` re-finds it this way when its saved
address stops answering, and saves the new address.

## Mac-local admin API (0.7)

**Not part of the client protocol**: only `devbridge-agent` on the Mac uses it
(`pair`, `pcs`, `unpair`, `token --revoke` while the agent runs). Every
`/admin/*` request must come from a socket on `127.0.0.1` or `::1` (else 403)
and carry `authorization: Bearer <adminToken>` (agent.json `adminToken`, 24
random bytes, created at first start; else 401). Errors are `{ error }`.

| Method and path | Request | Response |
| --- | --- | --- |
| `POST /admin/pairing` | `{ "seconds"?: 120 }` | `{ code, expiresAt, attemptsLeft: 3 }`. Replaces any open window. |
| `GET /admin/pairing` | | `{ open, expiresAt, attemptsLeft, closedBecause: "paired" \| "expired" \| "locked" \| "cancelled" \| null, pairedPC: { id, name } \| null }` |
| `DELETE /admin/pairing` | | Closes the window (`cancelled`). |
| `GET /admin/pcs` | | The paired PCs, each with `active` and `connected`. |
| `DELETE /admin/pcs/:id` | | Unpairs one PC: 4001 to its connections, its sockets destroyed, its tunnel listeners closed. |
| `POST /admin/token/revoke` | | Deletes the shared token. PCs still on it get 401, and 4001 on their open sessions. |

## Versioning

- **The range rule (0.7):** an agent serves clients of protocol
  `[MIN_CLIENT_PROTOCOL, PROTOCOL]` (`src/common.js`), and a client works with
  agents of protocol `[MIN_AGENT_PROTOCOL, PROTOCOL]`
  (`crates/core/src/version.rs`). Each release keeps the previous protocol. In
  0.7: `PROTOCOL = 2`, `MIN_CLIENT_PROTOCOL = 1`, `MIN_AGENT_PROTOCOL = 1`.
  `test/version.test.js` checks that the two copies of `PROTOCOL` and
  `MIN_CLIENT_PROTOCOL` are equal; `desktop/src/net.rs` re-exports the core's.
- **Negotiation:** a protocol-2 client sends `x-devbridge-protocol: <its
  PROTOCOL>` with every request and upgrade. The agent works out `p`:
  - header missing (or not a decimal integer): `p = 1`, since every client
    before 0.7 is protocol 1;
  - otherwise `p = min(header, PROTOCOL)`;
  - if `p < MIN_CLIENT_PROTOCOL`, it reports `PROTOCOL` instead, so the client
    says "update this PC".

  It reports `protocol: p` in `GET /health` and in the hellos of `/session` and
  `/tunnel`, plus `protocolMin` and `protocolMax` (its range) in `/health`.
  `DEVBRIDGE_FAKE_PROTOCOL=1` (tests only) makes an agent's range `[1, 1]`.
- **The client's check** (`protocol_problem`) on the reported `protocol`:
  - in `[MIN_AGENT_PROTOCOL, PROTOCOL]`: fine. What the agent can do follows
    from it (`Features`): code pairing, own tokens, the tunnel and `reverse`
    need protocol 2;
  - below (including 0 or missing: agents from 0.4.0 and older, dropped in
    0.7): `The Mac runs devbridge <X> (protocol <N>). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent`;
  - above: `This PC runs devbridge <X> but the Mac expects protocol <N>. Update devbridge on this PC.`
- **The Node client** (deprecated, removed in 0.8) is protocol 1
  (`CLIENT_PROTOCOL` in `src/client/http.js`) and sends no header. It keeps the
  0.6 rule: compatible when the agent reports exactly 1, or 0.
- Where it's checked: `devbridge pair` (from `/health`, before pairing),
  `devbridge doctor` (reports both protocols), every command through
  `ensure_ready`, and the native window (from the `hello`; a mismatch is shown
  as a refused Mac).
- **Timeline:** 0.7 adds protocol 2 and keeps protocol 1 (0.6 PCs and Macs keep
  working, with the shared token). 0.8 drops protocol 1 and the shared token: a
  0.6 PC is then told to update, instead of getting 401s.
- **Bump `PROTOCOL`** when a change would break the other side: a route, message
  or field removed or renamed, a meaning changed, or a new required request field.
  Bump both copies together.
- **Don't bump** for additions the other side can ignore: new routes, new
  optional request fields, new response fields, new event or message types.
  Clients must ignore unknown fields and unknown `t` values, and must not send
  new required fields to an agent of the same protocol.
