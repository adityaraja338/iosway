# devbridge agent protocol

This is the contract between the agent on the Mac (`src/agent/`) and its clients:
the Rust client core (`crates/core`), which the `devbridge` command (`crates/cli`)
and the simulator window `devbridge-view` (`desktop/`) are built on, on Windows,
macOS and Linux. It is written from the code; if the two disagree, the code wins
and this file needs fixing. (The Node client, `src/cli.js`, was removed in 0.8.
Its `src/client/` now lives in `test/client/` as a test driver.)

Protocol version described here: **2** (devbridge 0.8.0; protocol 2 came with
0.7.0), which also serves protocol-1 clients (devbridge 0.4.0 through 0.6.2)
that have their own token. Items marked **(0.7)** are new in protocol 2. Items
marked **(0.8)** are additions in 0.8 that need no protocol bump (see
`features`). Items marked **(unverified)** are read from the code but not
confirmed against a real Mac.

Since 0.5.0 the agent ships as its own command, `devbridge-host` (short alias
`dbh`), and the server runs as `devbridge-host serve` (`src/agent/cli.js`, which
calls `startAgent` in `src/agent/server.js`). Since 0.8 it is installed with npm
(`npm i -g devbridge-host && devbridge-host setup`, or `install-host.sh`) and
always runs as the LaunchAgent `com.devbridge.agent`; see
[docs/guide/install-host.md](guide/install-host.md). The protocol didn't change.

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

Every request and WebSocket upgrade, except `GET /health`, `POST /pair/code`
(client headers only) and the Mac-local `/admin` API, carries these headers (`Config::headers` in the Rust core):

| Header | Value |
| --- | --- |
| `authorization` | `Bearer <token>`: this PC's own token, 24 random bytes, base64url. See Tokens. |
| `x-devbridge-client` | This PC's client id: `^[A-Za-z0-9_-]{8,64}$`. Generated once per PC and saved in the PC's config.json as `clientId`: 16 random bytes in base64url, 22 characters (`new_client_id()` in the Rust core). config.json is in `%APPDATA%\devbridge` on Windows and `~/.config/devbridge` on macOS and Linux (`DEVBRIDGE_CLIENT_HOME` overrides it; `crates/core/src/config.rs`). It is the folder the Node client used, so a PC that ran it is the same PC to the agent. |
| `x-devbridge-client-name` | A display name: the hostname, with characters outside printable ASCII removed (`PC` if nothing is left). The agent strips other characters, cuts it to 80 and uses `another PC` if it's empty. |
| `x-devbridge-protocol` | **(0.7)** The newest protocol the client speaks, as a decimal integer (`2` from `devbridge` and the window). Sent with every request and upgrade, `GET /health` included. Clients before 0.7 (and the old Node client) send none, which means protocol 1. See Versioning. |

### Tokens

- **Own tokens (0.7).** The agent issues each PC its own token (code pairing,
  or `POST /token/rotate`) and stores only its SHA-256 (base64url) in
  `~/.devbridge/clients.json` (mode 0600). The PC saves it as config.json
  `token` with `tokenKind: "pc"` and `tokenIssuedAt`. Since 0.8 these are the
  only tokens the agent accepts.
- **The shared token (removed in 0.8).** Up to 0.7 a Mac upgraded from 0.6 had
  one token for every PC, agent.json `token`. A 0.8 agent deletes a leftover
  one from agent.json at start (and logs
  `Removed the devbridge 0.6 shared token: PCs that used it pair again with a code.`).
  `devbridge-host token` only says it was removed and exits 1. The Rust client
  still pairs with a shared token (`devbridge pair <mac-ip> <token>`), but only
  for older Macs (0.6 and 0.7 hosts); against a 0.7 host it then swaps it for
  its own token (`POST /token/rotate`) and says
  `This PC now has its own token for the Mac.`
- **Rotation.** A protocol-2 client rotates its own token when it is more than
  30 days old (or its issue time is missing). The previous token stays valid
  for 7 days (`prevTokenHash`, until `prevValidUntil`), so the window, the CLI
  and the tunnel helper, which reload config.json at different times, don't race.
- Tokens are compared in constant time. Every PC record is checked on each
  request, so the time taken doesn't say which one matched.

### Paired PCs and the active PC

The Mac remembers up to **16** paired PCs and works with **one at a time**, the
*active* PC. Pairing a 17th is refused with 403
`{ "code": "too-many-pcs", "error": "This Mac already has 16 paired PCs. Unpair one on the Mac first: devbridge-host pcs, then devbridge-host unpair <name>." }`.
Before 0.7 the Mac remembered one PC in `~/.devbridge/client.json`
`{ id, name, pairedAt }`. The agent migrates that file into `clients.json`
(one PC, `via: "shared"`, active, no token) and still writes `client.json`
(`{id,name,pairedAt}` of the active PC, or no file when there is none), so a
downgrade to 0.6 still knows its PC.

`clients.json`:

```json
{ "version": 1, "active": "<clientId>",
  "pcs": [ { "id": "…", "name": "DESKTOP-1", "via": "code", "tokenHash": "<b64url sha256>",
             "prevTokenHash": null, "prevValidUntil": null, "tokenIssuedAt": "…",
             "pairedAt": "…", "lastSeenAt": "…" } ] }
```

`via` is how the PC first paired: `code`, or `shared` for a record migrated
from a 0.6 `client.json` or made while a 0.7 agent accepted the shared token.
A `shared` record has `tokenHash: null`, so since 0.8 it can't authenticate:
that PC pairs again with a code. `devbridge-host pcs` shows it as `no token`.
`lastSeenAt` and name changes are written at most once a minute.

A PC is **connected** while it has a `/session` open or its `/tunnel` control
connection up (not during the tunnel's grace).

Which PC a request is for is decided at step 8 of the order of checks below:

- **No active PC** (none paired yet, or the active one was unpaired): the PC
  becomes the active one.
- **The active PC** goes through.
- **Another paired PC (0.7):** it becomes the active PC if the active PC isn't
  connected. The old PC's `/session` and `/tunnel` get 4003 (it isn't
  connected, so that is only stray sockets such as live views), and the switch
  is logged. If the active PC is connected, the request gets
  **403** `{ "code": "in-use", "by": "<name>", "error": "This Mac is in use by <name> right now. Run \"devbridge pair --force\" on this PC to take it over." }`.

`POST /pair` (with a token) makes the calling PC the active one: 409
`{ "code": "in-use", "by", "error": "This Mac is in use by <name> right now. Pair again with --force to take it over." }`
if a *different* PC is connected, unless the body has `force: true`. With
`force`, or whenever the active PC changes, the previous PC's `/session` and
`/tunnel` are closed with **4003** and reason `This Mac was paired with <name>`,
and its other connections are destroyed about 300 ms later.

### Order of checks (0.8)

`startAgent` in `src/agent/server.js`, for HTTP requests and upgrades alike:

1. `GET /health`: no checks.
2. `/admin` and `/admin/*`, any method: the Mac-local admin API (see there).
   Never reaches the steps below.
3. `POST /pair/code`: no bearer token. A missing or malformed
   `x-devbridge-client` gives **400**
   `This PC runs an older devbridge. Update devbridge on this PC and run "devbridge pair" again.`;
   otherwise see Pairing by code.
4. **The bearer token:** its SHA-256 is looked up in `clients.json`, against
   each PC's `tokenHash`, and `prevTokenHash` while its grace hasn't run out. A
   match is that PC (`via: "pc"`, the only value since 0.8). Otherwise
   **401**: `{ "error": "This PC isn't paired with this Mac. Pair again: devbridge pair" }`,
   or, for a request without `x-devbridge-protocol` (a client before 0.7),
   `This Mac pairs with a code now. Install devbridge 0.8 on this PC and run devbridge pair.`
5. A missing or malformed `x-devbridge-client`: **403**
   `{ "code": "other-client", "error": "This PC runs an older devbridge. Update devbridge on this PC and run \"devbridge pair\" again." }`.
6. An `x-devbridge-client` other than the token's PC:
   **401** `{ "error": "This token belongs to another PC. Pair again: devbridge pair" }`.
7. The pairing routes run here, before admission: `POST /pair`, `DELETE /pair`,
   `POST /token/rotate`. So a PC that isn't the active one can still take the
   Mac over, unpair itself or rotate its token.
8. **Admission** (the rules under Paired PCs): 403 `in-use` if refused.
9. The route runs. The request's TCP socket is remembered (per PC) so it can be
   cut when the PC goes away, is replaced or is unpaired. A keep-alive socket
   belongs to the PC whose request came on it last.

Upgrades (`/session`, `/live`, `/tunnel`, `/tunnel/data`) go through steps 4–6
and 8; refusals stay bare HTTP responses (see Upgrade refusals).

**0.7 agents** also accepted the shared token at step 4 (`via: "shared"`, the
PC taken from `x-devbridge-client`), and said `Install devbridge 0.7` in the
401 above. **Agents before 0.7** check: the token (401 `Bad or missing token. Pair again with "devbridge pair".`),
then `POST /pair` (400 without a client id), then the client id (403
`other-client`), then the route.

### Close codes

On `/session` and `/tunnel` (and `/live` where noted there):

| Code | Meaning | Client |
| --- | --- | --- |
| 4001 | **(0.7)** This PC was unpaired (on the Mac, or by itself with `DELETE /pair`). Reason: `This PC was unpaired on the Mac. Pair again: devbridge pair`. | Final: stop and show the reason (the same text when there is none). |
| 4003 | Another PC became the active one. Reason: `This Mac was paired with <name>`. | Final. |
| 4009 | **(0.7, `/tunnel` only)** Replaced by a newer `/tunnel` from the same PC. Reason: `Replaced by a newer tunnel from this PC`. | The connection's owner (the tunnel helper) exits. |
| 1001 | The agent is stopping (reason `The agent is stopping` on `/session`, `agent stopping` on `/tunnel`). | Reconnect. |

## Errors

Unless a route says otherwise, a failure is a JSON body with the status set:

```json
{ "error": "human-readable message", "tail": ["last lines of a failed command", "..."] }
```

`tail` is only present for failures of Mac-side commands. Statuses used:

| Status | When |
| --- | --- |
| 400 | Bad input: invalid project id, unsafe path, missing field, invalid JSON body, unknown action; (0.7) `POST /pair/code` without a valid client id. |
| 401 | Bad or missing token, or (0.7) another PC's token. |
| 403 | A missing or malformed client id (`code: "other-client"`), another PC is connected (0.7, `code: "in-use"`), 16 PCs already paired (0.7, `code: "too-many-pcs"`), or a pairing-code refusal (0.7, see Pairing by code). |
| 404 | No such route: `{ "error": "No route <METHOD> <path>" }`. Routes match on method and path, so a wrong method is also 404. |
| 409 | The Mac is busy with a sync or build (`The Mac is busy (sync). Try again when it finishes.`), or `POST /pair` / `POST /pair/code` while another PC is connected (0.7: `code: "in-use"`). |
| 413 | Body larger than the route's limit. |
| 500 | Anything else, such as a failed `simctl` call. |

A JSON error can carry more fields next to `error`: `code` (0.7) and, for some
codes, `by` or `attemptsLeft`.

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
| `GET /health` | No auth. Besides the PC, the Mac uses it on `127.0.0.1` to tell whether an agent is running: `devbridge-host status` and `pair`, the `service` and `agent-version` checks of `setup` and `doctor`, and a second `serve`, which exits when a devbridge agent already answers on its port (`name` is how it tells one from another program). | `{ "ok": true, "name": "devbridge-host", "version": "0.8.0", "protocol": 2, "protocolMin": 1, "protocolMax": 2, "agentId": "…", "macName": "Studio", "pairing": false, "platform": "darwin", "features": ["doctor"] }`. `protocol` is the negotiated one (see Versioning): 1 for a request without `x-devbridge-protocol`. **(0.7)** `protocolMin` and `protocolMax` are the agent's range; `agentId` is agent.json `agentId` (16 random bytes, base64url, created at first start); `macName` is `scutil --get ComputerName`, else the hostname without `.local`; `pairing` is true while a code window is open. **(0.8)** `features` lists capabilities added without a protocol bump (today `doctor`: `GET /doctor`); clients check it rather than `protocol` for these, and treat a missing list as empty. Agents before 0.7 send only `ok, name, version, protocol, platform`. |
| `POST /pair` | `{ "force"?: true }` (64 KiB limit). (0.7) Makes this PC the active one; see Paired PCs. | `{ "ok": true, "previous": "<old PC name>" \| null }`; 409 `in-use` while another PC is connected and `force` isn't `true`. |
| `GET /info` | | `{ version, macos, xcode, developerDir, deviceHub, cocoapods, idbCompanion, hostApp, live, pairedWith, node, arch, memoryGB, freeMemoryGB, freeDiskGB, awake }`. Strings are `null` when the tool is missing; `deviceHub` is a bool; `hostApp` is `"Device Hub"` or `"Simulator"` when that app is running on the Mac, else `null`; `live` is the list from `liveStatus()`: `[{ device, udid, viewers, frames, streaming, quality }]`; `freeDiskGB` may be `null`; `awake` is `{ held, reasons, since }`: whether the agent is keeping the Mac from idle-sleeping (`caffeinate -i`), why (`"pc"` while a `/session` is open, `"sync"`, `"build"`), and since when (ISO time, or `null`). After the last reason ends, the Mac is kept awake about 2 more minutes while `held` is already `false`. **(0.7)** Also `agentId`, `macName`; `pcs` (the number of paired PCs); `wake`: `{ mac, interface, address, netmask }` of the Mac's interface this request came in on (`req.socket.localAddress` matched against `os.networkInterfaces()`), or `null`; `tunnel`: this PC's `{ connected, ports }` as `GET /tunnel/ports`; `bonjour`: `{ state: "starting" \| "registered" \| "failed" \| "off", name }`. `awake.reasons` can also hold `"tunnel"` (while a tunnel data stream is open). |
| `GET /doctor` | **(0.8)** Only when `/health` `features` has `doctor`. Checked like `/info` (token, then admission). | `{ "checks": [ { id, title, status, detail, fix, manual } ] }`: the Mac's own checks, as `devbridge-host doctor` runs them (`runChecks({ scope: "doctor" })` in `src/agent/checks.js`, through `publicResult`). `status` is `ok`, `warn`, `fail` or `skipped`. `fix` is `{ commands, sudo, slow }` (`commands` a list of argv lists, or `null`) or `null`; `manual` is a hint for the user, or empty. `devbridge doctor` shows these under "The Mac (<name>)". An older agent answers 404. |
| `GET /devices[?all]` | `all` (any value) includes non-iOS runtimes. | `{ "devices": [device, ...] }`, newest runtime first. |
| `GET /probe?url=` | An `http://` or `https://` URL the Mac should fetch (3 s timeout). Used to check that the Mac reaches Metro. | `{ "ok", "status", "body" }` (body cut to 200 chars), or `{ "ok": false, "error" }`. Always 200 once the URL is accepted. |
| `POST /sync/manifest` | `{ "project": id, "files": { "<rel path>": "<sha1 hex>" } }` (64 MiB limit). | `{ "need": ["<rel path>", ...], "deleted": n }`. See Sync. |
| `POST /sync/upload?project=` | Body: a gzip tar of the files in `need`. The client sends `content-type: application/gzip`; the agent doesn't check it. | `{ "ok": true, "files": n }` (n = number of paths that were pending). |
| `POST /run` | `{ "project", "device"?, "devServerUrl"?, "recipe"?, "rebuild"?: false, "clean"?: false, "cng"?: true, "showUI"?: false }`. `devServerUrl` is where the PC's dev server (Metro) is; `metroUrl` is still accepted as an older name for it, and is what the client sends. `recipe` picks the framework recipe by id (`expo`); without it the agent detects one. | 200 with an NDJSON stream; see Run events. 400 if the project id is invalid, it was never synced, `recipe` is unknown, or no recipe matches the project; 409 if busy. |
| `POST /sim` | `{ "action", "device"?, "value"?, "project"?, "bundleId"? }`. See the action table. | `{ "ok": true, "device": device }`; rotations add `"rotation": { from, to, reported, via, errors }`. |
| `GET /screenshot?device=` | | `image/png` bytes. |
| `GET /pasteboard?device=` | | `{ "text": "..." }` |
| `POST /pasteboard` | `{ "text": string, "device"? }` (1 MiB limit). | `{ "ok": true }`; 400 if `text` isn't a string. |
| `POST /record` | `{ "action": "start" \| "stop", "device"? }` | `start`: `{ "ok": true }`. `stop`: `video/mp4` bytes of the recording. 400 for any other action. |
| `GET /logs?project=&device=&all=` | All optional. Without `device`, the device of the project's last run. Without `all`, filtered to the last run's executable. | `text/plain; charset=utf-8`, streamed from `simctl spawn <udid> log stream --style compact` until the client closes. 400 if there's no device to use. |
| `GET /stream?device=&fps=` | `fps` 1 to 30, default 30. Boots the device if needed. | `multipart/x-mixed-replace; boundary=devbridgeframe` with header `x-device-udid`. Each part: `--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: <n>\r\n\r\n<jpeg>\r\n`. Frames are dropped, not queued, for a slow reader. This is the fallback view, from `simctl` screenshots (a few frames per second). |
| `GET /screen?device=` | | `{ "device": device, "points": { width, height, at } \| null, "stream": { mode, size, frames, viewers, lastError } \| null }`. `mode` is always `screenshot`; agents before 0.6 also sent `axe` and `axeFailures`. |
| `POST /input` | Fallback-view input, `{ "device"?, "kind", ... }` (64 KiB limit). See the input table. Sent through idb_companion's HID service (started if needed); a bad event is a 400. | `{ "ok": true }`. Events for one device run in order. |
| `POST /pair/code` | **(0.7)** No bearer token; needs a valid `x-devbridge-client` (else 400). `{ "code": "123456", "force"?: true }` (64 KiB limit; spaces and dashes in `code` are stripped). See Pairing by code. | `{ "ok": true, "token", "agentId", "macName", "previous": "<old PC name>" \| null, "active": true }` |
| `DELETE /pair` | **(0.7)** | `{ "ok": true }`. Removes this PC's record and token, and closes its connections with 4001. Agents before 0.7 answer 404. |
| `POST /token/rotate` | **(0.7)** No body. Needs the PC's own token. | `{ "token", "agentId", "macName", "issuedAt" }`: a new token; the old one stays valid for 7 days. (0.7 agents also gave a PC on the shared token its first own token here, or 409 `has-own-token` if it already had one.) |
| `GET /tunnel/ports` | **(0.7)** | `{ "connected": bool, "ports": [ { "port", "pcPort", "macPort", "listening": bool, "error"?, "connections" } ] }` for this PC. `connected` is whether its `/tunnel` is up (false during the grace); `connections` counts the port's waiting and open streams; `error` is there when `listening` is false. With no tunnel: `{ "connected": false, "ports": [] }`. |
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
`test/client/sync.js`, `project_id` in `crates/core/src/sync/project.rs`): the
folder name with characters outside `[A-Za-z0-9._-]` replaced by `-`, cut to 60
characters (`app` if empty), then `-`, then the first 8 hex characters of the
SHA-1 of the lowercased absolute path (as UTF-8). For example `my-app-1a2b3c4d`.
"Characters" are UTF-16 code units, as in JavaScript: an emoji is two units, so it
becomes `--`, and the cut at 60 can fall inside it. The Rust core counts the same
way as the Node client did (the golden tests check it against
`test/client/sync.js`), so a project keeps its id and its copy on the Mac. The agent accepts any id matching `^[A-Za-z0-9._-]{1,120}$`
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

**Tunnel mode (0.7).** `devbridge run ios` against a protocol-2 agent uses the
tunnel unless told not to (`--direct`, `--metro-host`, or
`DEVBRIDGE_NETWORK=direct`). It sends `metroUrl: "http://localhost:<macPort>"`
once the Mac listens on the Metro port (see Tunnel), so the app on the
simulator reaches Metro through the Mac's loopback. In direct mode it sends
`http://<pc-address>:<port>`, as before 0.7. The recipe checks Metro
(`/status`) at that URL, and the `warn` it sends when Metro doesn't answer
depends on the mode:

- a loopback URL (`localhost`, `127.0.0.1` or `::1`) on a port the tunnel listens on: `Metro on the PC didn't answer through the tunnel (<error>). Is "npx expo start" running on the PC?`
- a `localhost` URL on a port no tunnel listens on: `No tunnel from the PC for port <p>. Run devbridge run ios again, or devbridge tunnel to check it.`
- any other URL (direct mode): the text as before, with the Local Network hint for EHOSTUNREACH.

## Control WebSocket (`/session`)

`ws://<mac>:<port>/session`, with the headers. A long-running client command
(and the native window, for its whole life) keeps one open so both sides notice a
lost connection within about 3 seconds.

- Right after the upgrade the agent sends one text message:
  `{ "t": "hello", "version": "0.8.0", "protocol": 2 }`. `protocol` is the
  negotiated one (from the upgrade's `x-devbridge-protocol`, as for `/health`).
  Agents before protocol 1 send no `protocol`.
- Nothing else is sent on it today. Clients send nothing.
- **Heartbeat** (`heartbeat` in `src/common.js`, `pump` in `crates/core/src/ws.rs`):
  each side sends a WebSocket ping every 1000 ms. Any pong or message counts as a
  sign of life. After 3000 ms without one, that side drops the connection.
- When a PC's session dies (heartbeat timeout, or close code 1006) and no
  other session of that PC is still answering, and (0.7) its `/tunnel` isn't
  connected either, the agent destroys all of that PC's connections: run and
  log streams, live views, fallback streams.
- The agent keeps the Mac awake (reason `pc`) while a session is open.
- Close code **4003** means the Mac was paired with another PC; the reason says
  which. **(0.7)** **4001** means this PC was unpaired.
  Clients stop and show the reason rather than reconnecting (see Close codes).
- Clients reconnect after other losses: straight away, and then every second
  while the Mac is unreachable.

### Upgrade refusals

For `/session`, `/live`, `/tunnel` and `/tunnel/data`, a refused upgrade is a
bare HTTP response (no body) with the reason in a URI-encoded
`x-devbridge-error` header:

| Status | When |
| --- | --- |
| 404 | Path other than `/live`, `/session`, `/tunnel` or `/tunnel/data`. Clients take this as an agent too old to have the endpoint. Also (0.7) a `/tunnel/data` id that is unknown or belongs to another PC: `No such tunnel connection.` |
| 400 | **(0.7)** `/tunnel/data` without `Upgrade: devbridge-tcp`. |
| 401 | Bad or missing token, or (0.7) another PC's token. |
| 403 | A missing or malformed client id (`other-client`), or (0.7) another PC is connected (`in-use`). |
| 410 | **(0.7)** `/tunnel/data` for a connection that has expired or was already used (for 60 s afterwards): `This tunnel connection has expired.` |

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

- The window (`desktop/src/core/net.rs`, using `connect_ws` in
  `crates/core/src/ws.rs`) connects directly. It treats a refused upgrade (401/403)
  as code 4003 (stop and show the reason) and an unreachable Mac as 4000 (wait and
  retry); a 404 becomes a `fatal` saying the agent is too old.
- It is the only `/live` client. The browser window and its local relay were
  removed in 0.6.

## Pairing by code (0.7)

The way to pair from 0.7. The user opens a pairing window on the Mac
(`devbridge-host pair`, through the admin API) and types the 6-digit code it
shows into `devbridge pair` on the PC.

**The window** (`src/agent/pairing.js`, in memory only): 2 minutes by default
(10 s to 10 minutes with `devbridge-host pair --seconds N`), 3 tries, single
use. The code is `crypto.randomInt(0, 1e6)`, zero-padded to 6 digits. Only its
SHA-256 is kept, and it is compared in constant time. Opening a window replaces
any open one. While one is open, `/health` has `pairing: true`. The agent
restarting closes it.

**`POST /pair/code { code, force? }`** (no bearer token; a valid
`x-devbridge-client` is required, else 400). The cases, in the order they are
checked:

| Case | Answer | The window |
| --- | --- | --- |
| No window open (never opened, expired, used, locked or cancelled) | 403 `{ "code": "pairing-closed", "error": "Pairing isn't open on the Mac. Run devbridge-host pair on the Mac." }` | |
| Wrong code (anything but the 6 digits), tries left | 403 `{ "code": "wrong-code", "attemptsLeft": n, "error": "That code is wrong. <n> tries left." }` (`1 try left.` for one) | one try used |
| Wrong code, the third | 403 `{ "code": "pairing-locked", "error": "Too many wrong codes, so the Mac closed pairing. Run devbridge-host pair on the Mac for a new code." }` | closed (`locked`) |
| Right code, but 16 other PCs are paired | 403 `too-many-pcs` (see Paired PCs) | unchanged |
| Right code, another PC connected, `force` isn't `true` | 409 `{ "code": "in-use", "by": "<name>", "error": "This Mac is in use by <name> right now. Pair again with --force to take it over." }` | unchanged: no try counted, the code still works, so the PC can resend with `force` |
| Right code | 200 `{ ok, token, agentId, macName, previous, active: true }` | used up and closed (`paired`) |

On success the PC's record is created or updated with a new own token
(`via: "code"`, only its hash stored, any previous token of that PC dropped)
and it becomes the active PC. The PC that was active before gets 4003. Two PCs
sending the same code at once: the first wins and the second gets
`pairing-closed`.

Anyone on the LAN can burn the 3 tries; that only closes the window, and the
user opens a new one. The odds of guessing are 3 in 10⁶ per window.

**The PC side** (`pairing::pair_with_code`): `GET /health` first (with
`x-devbridge-protocol`). A protocol-1 agent can't pair by code: the client says
`The Mac runs devbridge <v>, which pairs with a token. Update it on the Mac (curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash), or pair with: devbridge pair <mac-ip> <token> (devbridge-host token on the Mac prints it).`
After `POST /pair/code` it saves config.json with `host`, `port`, `token`,
`tokenKind: "pc"`, `tokenIssuedAt`, `agentId`, `macName` and `wake` (from
`GET /info`), keeping `clientId`. On `in-use` it asks whether to take the Mac
over and resends with `force: true`.

**The shared-token path**, for older Macs only (0.6 and 0.7 hosts; a 0.8 host
has no shared token): `devbridge pair <ip> <token>` does `POST /pair` with the
shared token, and against a 0.7 host then swaps it for its own token with
`POST /token/rotate`.

**Taking over without a code:** a PC that already has its own token takes the
Mac over with `POST /pair { force: true }` (`devbridge pair --force` with no
address).

**Unpairing from the PC:** `DELETE /pair`, then the PC forgets `host`, `token`
and the Mac's keys, keeping `clientId`. If the Mac can't be reached, or
answers 401 or 404, the PC only forgets it locally.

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
| `ports` | `ports: [ { port, pcPort, macPort, listening: true } \| { port, pcPort, macPort, listening: false, error } ]` | Right after the hello, and after every change to the PC's ports. |
| `open` | `id`, `port` (the Mac port), `pcPort` | A connection was accepted on the Mac. `id` is 16 random bytes, base64url. |
| `error` | `msg` | A message from the PC was bad: not JSON text (`Messages on /tunnel are JSON text.`), no `t` (`A message needs a type in "t".`), or a bad `ports` list (`"ports" must be a list.`, `Not a port: <value>.`, `At most 16 ports can be tunnelled; port <p> was left out.`). |

A port's `error` is one of:

- `Port <macPort> is in use on the Mac.`
- `Ports below 1024 can't be used on the Mac.`
- `Port <macPort> is the devbridge agent's own port.`
- `Port <macPort> can't be used on the Mac.` (above 65535 with the test
  offset), or `Port <macPort> can't be used on the Mac (<error code>).`

PC to agent:

| `t` | Fields | When |
| --- | --- | --- |
| `ports` | `ports: [ { port, pcPort, name: "metro" \| "reverse" } ]` | The whole wanted set: after the hello and after every change. `pcPort` defaults to `port`. The agent reconciles: it opens new ports, closes removed ones (connections already open on a removed port keep going), and tries ports that failed again. Duplicates are ignored. |
| `refused` | `id`, `msg` | The PC's local port for `id` didn't answer. |

**Limits:** at most 16 ports per PC (more are left out, with an `error`); ports
1024–65535 only; never the agent's own port. `macPort = port +
DEVBRIDGE_TUNNEL_PORT_OFFSET`, an offset for tests on one machine that is 0 in
real use (so the Mac port equals the PC port). The PC's `devbridge reverse`
refuses a PC port that differs from the Mac port unless that offset is set.

**Mac listeners:** for each port, `net.createServer({ pauseOnConnect: true,
allowHalfOpen: true })` on `127.0.0.1:macPort` and on `[::1]:macPort`
(`localhost` may resolve to `::1` first, for the dev client and for the
agent's own Metro check). If `::1` fails with EADDRNOTAVAIL or EAFNOSUPPORT
(no IPv6 loopback), that is ignored; any other failure on either address makes
the port `listening: false` with its error. On macOS the agent first tries to
connect to `127.0.0.1:macPort` (300 ms): a program already listening on all
addresses (Metro on the Mac, say) makes the port "in use", since binding the
loopback alone would succeed. Only the Mac's own loopback is listened on;
other local users of the Mac can reach these ports. At most 256 connections
waiting or open per PC; beyond that a new connection is destroyed.

**An accepted connection** is kept paused in `pending[id]` and the agent sends
`open`. If no data stream for `id` arrives within **5 s**, or the PC sends
`refused`, the Mac-side socket is reset (`resetAndDestroy`) and the agent logs
`PC's port <pcPort> didn't answer`.

**Losing the control connection:** the PC's listeners stay up for a **10 s
grace**. Connections that arrive during it wait, paused, for the tunnel to come
back (up to 5 s each), and are announced with `open` on the new control
connection. After the grace, the listeners close and all of the PC's waiting
connections and data streams are reset. On 4001 or 4003, and on 1001 when the
agent stops, everything of that PC closes at once. A 4009 hands the PC's
listeners, waiting connections and streams over to the newer `/tunnel`.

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
the same PC (else 404 `No such tunnel connection.`; 410
`This tunnel connection has expired.` for 60 s after it expired or was used),
and the request must have `Upgrade: devbridge-tcp` (else 400). The agent
answers exactly

```
HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: devbridge-tcp\r\n\r\n
```

then writes any bytes that arrived after the request's header to the Mac-side
socket, pipes both ways and resumes the Mac-side socket. From then on the bytes
are raw in both directions. This upgrade never goes through the WebSocket
server. While at least one data stream is open, the agent keeps the Mac awake
(reason `tunnel`).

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
- It does the local connect and the upgrade at the same time (the connection
  to the agent and its answer get 3 s each, inside the agent's 5 s); if either
  fails, it closes both (and sends `refused` if the local side failed).
- It copies with `copy_bidirectional` (64 KiB buffers each way), with
  `TCP_NODELAY` on both sockets.
- A background helper (`devbridge tunnel serve`) holds the tunnel so it
  outlives `devbridge run ios`. It is single-instance (`tunnel.lock`), reads
  `tunnel.json` every 500 ms, writes `tunnel-state.json` and logs to
  `tunnel.log` (truncated at 1 MB), all in the PC's config folder. It reloads
  config.json before each connect and reconnects 1 s after a loss. It exits on
  401/403, 4001, 4003, 4009, a protocol mismatch, `devbridge tunnel stop`,
  `devbridge unpair`, or a change of Mac. `devbridge tunnel` shows its state.

## Bonjour (0.7)

After it starts listening, the agent runs

```
dns-sd -R "<macName>" _devbridge._tcp local <port> id=<agentId> name=<macName> proto=2 port=<port> ver=<version>
```

The instance name is `macName`, cut to 63 bytes (a DNS label). Each TXT string
is cut to 255 bytes.

| TXT key | Value |
| --- | --- |
| `id` | `agentId`, the Mac's identity (stable across address changes) |
| `name` | `macName` |
| `proto` | the agent's newest protocol (`protocolMax`) |
| `port` | the agent's port (also in the SRV record) |
| `ver` | the agent's version |

Clients should ignore TXT keys they don't know.

The registration (`Name Registered`, or a `Name Conflict` when the name is
taken) is logged and written to the status file as `bonjour: { state, name }`,
also in `GET /info`. `state` is `starting` (before the first registration),
`registered`, `failed` (dns-sd exited, couldn't start, or the name was taken)
or `off`. `name` is the name mDNSResponder registered, which can differ from
the one asked for after a conflict. If dns-sd exits it is restarted with a
backoff from 1 s up to 30 s; it is killed when the agent stops. agent.json
`bonjour: false` or `DEVBRIDGE_BONJOUR=0` (also `false`, `off` or `no`) turns
it off; PCs then pair by address. **(unverified)** Whether `dns-sd` started by
the agent under launchd needs macOS's Local Network permission isn't known
yet; `devbridge-host doctor` shows the Local Network hint when Bonjour failed.

**Clients** find agents with one-shot legacy-unicast mDNS queries
(RFC 6762 §5.1 and §6.7) from an ephemeral UDP port, never binding 5353: a PTR
query for `_devbridge._tcp.local` to 224.0.0.251:5353 from each up, non-loopback
IPv4 interface, three times over 2 s. Responders answer by unicast; the host is
the A record on the receiving interface's subnet, else the packet's source.
When SRV or TXT is missing from an answer, a follow-up query asks for them.
Results are deduplicated by `id`, sorted by name, and each is checked with
`GET /health` (1.5 s), which gives the real protocol and version; a Mac whose
`/health` doesn't answer is left out. `DEVBRIDGE_MDNS_TARGET=<ip:port>` sends
the queries there instead; `DEVBRIDGE_MDNS_TARGET=off` (or any value that
isn't an address) turns discovery off. Tests always set it.

A client that knows the Mac's `agentId` re-finds it this way (2 s) when its
saved address stops answering, or answers with another `agentId`, and saves
the new address. A window that is already open isn't re-pointed; the next
`devbridge view` is.

## Wake-on-LAN (0.7)

Not a route of its own: the client saves `GET /info` `wake` (`{ mac, interface,
address, netmask }`) in config.json at pairing, and `devbridge doctor`
refreshes it. When the Mac doesn't answer (a timeout, EHOSTUNREACH or
ENETUNREACH, not a refused connection), the client sends the magic packet
(6 × 0xFF, then 16 copies of the MAC address) to `255.255.255.255:9` and to the
Mac's directed broadcast on ports 9 and 7, from each local IPv4 interface,
three times 300 ms apart, then polls `/health` every second for up to 30 s.
The window sends it once when the Mac becomes unreachable. A Mac on Wi-Fi
usually can't wake this way, and "Wake for network access" must be on.
`DEVBRIDGE_WAKE_TARGET=<ip:port>` sends the packets there instead, and `off`
sends nothing (tests).

## Mac-local admin API (0.7)

**Not part of the client protocol**: only `devbridge-host` on the Mac uses it
(`pair`, `pcs`, `unpair`, `status` while the agent runs). Every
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
| `GET /admin/pcs` | | `{ pcs: [ { id, name, via, pairedAt, lastSeenAt, tokenIssuedAt, ownToken, active, connected, tunnel: { connected, ports } } ] }`. No hashes. |
| `DELETE /admin/pcs/:id` | | `{ ok: true, pc }`, or 404 when no PC has that id. Unpairs one PC: 4001 to its connections, its sockets destroyed, its tunnel listeners closed. |

Without a running agent, `devbridge-host pcs` and `unpair` read and edit
`clients.json` directly (the agent loads it at start). `devbridge-host pair`
needs the running agent. 0.7 also had `POST /admin/token/revoke`
(`devbridge-host token --revoke`), which deleted the shared token; it went
with the shared token in 0.8.

## Versioning

- **The range rule (0.7):** an agent serves clients of protocol
  `[MIN_CLIENT_PROTOCOL, PROTOCOL]` (`src/common.js`), and a client works with
  agents of protocol `[MIN_AGENT_PROTOCOL, PROTOCOL]`
  (`crates/core/src/version.rs`). Each release keeps the previous protocol. In
  0.7 and 0.8: `PROTOCOL = 2`, `MIN_CLIENT_PROTOCOL = 1`, `MIN_AGENT_PROTOCOL = 1`.
  `test/version.test.js` checks that the two copies of `PROTOCOL` and
  `MIN_CLIENT_PROTOCOL` are equal; `desktop/src/core/net.rs` re-exports the core's.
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
    need protocol 2; **(0.8)** `GET /doctor` comes from `/health` `features`;
  - below (including 0 or missing: agents from 0.4.0 and older, dropped in
    0.7): `The Mac runs devbridge <X> (protocol <N>). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash`;
  - above: `This PC runs devbridge <X> but the Mac expects protocol <N>. Update devbridge on this PC.`
- Where it's checked: `devbridge pair` (from `/health`, before pairing),
  `devbridge doctor` (reports both protocols), every command through
  `ensure_ready`, and the native window (from the `hello`; a mismatch is shown
  as a refused Mac).
- **Timeline:** 0.7 added protocol 2 and kept protocol 1 (0.6 PCs and Macs kept
  working, with the shared token). 0.8 keeps both protocols but removes the
  shared token, so a 0.6 PC is told to pair with a code
  (`This Mac pairs with a code now. …`). See Deprecation timeline.
- **Bump `PROTOCOL`** when a change would break the other side: a route, message
  or field removed or renamed, a meaning changed, or a new required request field.
  Bump both copies together.
- **Don't bump** for additions the other side can ignore: new routes, new
  optional request fields, new response fields, new event or message types.
  A new route a client wants to rely on gets a name in `/health` `features`
  (as `doctor` in 0.8), so the client knows whether to call it.
  Clients must ignore unknown fields and unknown `t` values, and must not send
  new required fields to an agent of the same protocol.

## Deprecation timeline

| What | 0.7 | 0.8 |
| --- | --- | --- |
| Protocol 1 (clients without `x-devbridge-protocol`, and agents before 0.7) | Served, and spoken to, as before | Still served and spoken to; a protocol-1 PC needs its own token, so a 0.6 PC is told to pair with a code |
| Protocol 0 (agents from before versioning) | Dropped: `The Mac runs devbridge <X> (protocol 0). Update it on the Mac: …` | |
| The shared token (agent.json `token`, `devbridge pair <mac-ip> <token>`) | Kept on Macs upgraded from 0.6, never created on a fresh install, revocable with `devbridge-host token --revoke`. Protocol-2 PCs swap it for their own token | Removed: the agent deletes a leftover one at start. The client keeps `devbridge pair <mac-ip> <token>` for older Macs |
| `client.json` on the Mac | Written next to `clients.json`, so a downgrade to 0.6 works | Still written |
| The Node client (`src/cli.js`, protocol 1) | Deprecated: works with the shared token or a token the Rust client got; no code pairing, tunnel or `reverse` | Removed (M4). `src/client/` is now `test/client/`, a test driver |
