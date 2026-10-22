# M3 plan: Connect without IPs, tokens or firewall rules

This plan covers the "M3" section of TODO.md. It proposes five things:
- Bonjour discovery.
- Pairing with a 6-digit code.
- A token for each PC, with migration from the global token.
- Unpair and listing paired PCs.
- A tunnel for Metro and `reverse` ports, plus a direct mode that picks the right interface, and Wake-on-LAN.

PROTOCOL goes to 2 and the two sides agree on a version on each request (a "negotiated" protocol, described in section 2.1). Clients and agents from 0.6.x keep working for one version in both directions.

The release would be **0.7.0** (Q3). The Node client only keeps working; it gets none of the new features (Q5). In `desktop/`, only `net.rs` changes. `viewer.rs` and `chrome.rs` are not touched, and the desktop crate is never `cargo fmt`'d.

Lessons from the real-Mac test, and how the plan handles each:
- **Local Network privacy:** in tunnel mode the agent never opens a connection to the PC. It only listens on the Mac's loopback and accepts connections. The PC opens every connection.
- **Windows Firewall:** the PC only makes outbound connections, plus its own loopback, so the 8081 inbound rule and the "network must be Private" step go away. Discovery uses one-shot mDNS queries from an ephemeral port, so Windows Firewall's default "allow unicast response to multicast" lets the answers in. No rule is needed for UDP 5353 either.
- **iOS 27:** the recipe's launch-first-then-1.5 s order stays. In tunnel mode only the URL changes, to `http://localhost:<port>`. ATS allows http to localhost.
- **Private repo, releases by hand:** nothing in this plan downloads anything. The checklist installs from the zip and tgz, as in M2.

---

## 1. Scope

**In:**
- **Discovery:** the agent advertises `_devbridge._tcp` with `dns-sd -R`. The core browses for it and re-finds a Mac whose IP changed, using its agent id.
- **Pairing:** a code window on the Mac (`devbridge-agent pair`, 2 min, 3 tries, single-use). `devbridge pair` on the PC lists the Macs, you pick one and type the code. `devbridge pair <ip>` asks for the code without discovery. `devbridge pair <ip> <token>` stays as the old shared-token path for 0.7.x.
- **Tokens:**
  - The agent issues a token for each PC and stores only its hash.
  - The global token becomes the "shared token". It is kept on upgraded Macs for 0.7.x, never created on fresh installs, and removed in 0.8 (Q4).
  - A PC still using the shared token swaps it for its own token automatically.
  - Rotation is PC-initiated with a grace period for the old token (Q12, can be cut).
- **Managing PCs:**
  - On the Mac: `devbridge-agent pcs`, `unpair`, and `token --revoke`.
  - On the PC: `devbridge unpair`.
  - Still one PC at a time. The Mac switches to a paired PC automatically when the current one isn't connected (Q7), and `--force` takes over when it is.
- **Tunnel:**
  - The PC holds a `/tunnel` control WebSocket. The agent listens on the Mac's `127.0.0.1` and `::1` for each port.
  - Each accepted TCP connection becomes one PC-opened `GET /tunnel/data` upgraded to a raw TCP stream (`Upgrade: devbridge-tcp`).
  - A background helper on the PC, `devbridge tunnel serve`, keeps the tunnel up after `run ios` exits.
  - `devbridge reverse <port>` uses the same tunnel for backend ports.
- **Direct mode:** `--direct`, `--metro-host`, `DEVBRIDGE_NETWORK=direct`, or automatic against a 0.6 agent. It picks the PC address the Mac can actually reach.
- **Wake-on-LAN:** `devbridge wake`, and an automatic try when the Mac doesn't answer.

**Out (deferred):**
- TLS, PAKE or certificate pinning (M9).
- A PC-initiated pairing request that shows the code in a macOS notification (Q14, M4).
- Re-finding a moved Mac from inside an already-open window (Q17).
- IPv6 discovery.
- Mac ports that differ from PC ports, except a test-only offset (Q11).
- The GUI (M4).

---

## 2. Protocol 2 (`docs/protocol.md`)

### 2.1 Negotiation (replaces "compatible when equal")
- **Clients:** protocol-2 clients send `x-devbridge-protocol: 2` with every request and every upgrade. `Config::headers()` adds it, so the CLI, the core and the window all send it.
- **Agents:** the agent's range is `MIN_CLIENT_PROTOCOL = 1` to `PROTOCOL = 2`. It works out `p` as follows:
  - header missing: `p = 1` (every client before 0.7 is protocol 1)
  - otherwise: `p = min(header, PROTOCOL)`
  - if `p < MIN_CLIENT_PROTOCOL`, the agent reports `PROTOCOL` and the client says "update this PC"

  It reports `protocol: p` in `/health` and in the `hello` of `/session` and `/tunnel`. It also reports `protocolMin: 1` and `protocolMax: 2`.
- **Results:** a 0.6 client gets `protocol: 1` and is happy. The Node client in this repo doesn't send the header, so it also gets 1, and it becomes the test stand-in for 0.6 clients.
- **Core (`version.rs`):**
  - `PROTOCOL = 2`; `MIN_AGENT_PROTOCOL = 1`.
  - `protocol_problem`:
    - theirs in [1, 2]: None
    - theirs 0 (or missing): `mac_too_old` (protocol 0 is dropped, Q2)
    - below 1: `mac_too_old`
    - above 2: `pc_too_old`
  - `Features::of(&Health)` gives `{ code_pairing, own_tokens, tunnel, reverse }`, all equal to `protocol >= 2`.
- **Node:** `src/common.js` `PROTOCOL = 2` (the agent's), plus `MIN_CLIENT_PROTOCOL = 1`. `src/client/http.js` gets `CLIENT_PROTOCOL = 1` and compares with it; it sends no header. `test/version.test.js` still checks that the two `PROTOCOL` constants are equal.
- **Why bump if everything is additive?** Two behaviours change:
  - the 403 rule (automatic switch to a paired PC)
  - the shared token, which becomes legacy and goes in 0.8

  Negotiation lets 0.8 drop protocol 1 with a clear "update this PC" message instead of 401s. The rule for the future, written into protocol.md: an agent serves clients of `[MIN_CLIENT_PROTOCOL, PROTOCOL]`, and a client works with agents of `[MIN_AGENT_PROTOCOL, PROTOCOL]`. Each release keeps the previous protocol (Q1).

### 2.2 Identity and `/health`
- **`agent.json`** gets three new keys, filled in at start if missing:
  - `agentId`: 16 random bytes, base64url
  - `adminToken`: 24 bytes
  - `bonjour`: optional, default true
- **`token`** becomes the shared token. It stays where it is and is never created on a fresh install.
- **Mac name:** `scutil --get ComputerName`, else `os.hostname()` without `.local`.
- **`/health`** (still no auth) adds `agentId`, `macName`, `protocolMin` and `protocolMax`. It also adds `pairing`, true while a code window is open.

### 2.3 Authentication (agent, in this order)
1. `GET /health`: no checks.
2. `/admin/*`: the socket must come from `127.0.0.1` or `::1`, and `authorization: Bearer <adminToken>` must match. Otherwise 403, or 401 with `{error}`.
3. `POST /pair/code`: no bearer token. It needs a valid `x-devbridge-client`, else 400.
4. **The bearer token**, through `clients.authenticate(req)`:
   - sha256(token) is looked up in `clients.json`, against each PC's `tokenHash` and `prevTokenHash` (the latter only while its grace hasn't run out). A match gives `{record, via: "pc"}`.
   - Otherwise, if the shared token exists and matches (constant time), it gives `{via: "shared"}` with the identity taken from the header.
   - Otherwise 401. The message is "This PC isn't paired with this Mac. Pair again: devbridge pair". For a client without the protocol header when no shared token exists, it is "This Mac pairs with a code now. Install devbridge 0.7 on this PC and run devbridge pair."
5. A missing or malformed client id: 403 `other-client`, as today.
6. With `via: "pc"` and a header id other than the record's id: 401 "This token belongs to another PC. Pair again: devbridge pair".
7. Pairing routes: `POST /pair` (claim), `DELETE /pair` and `POST /token/rotate`.
8. `clients.admit(client)`:
   - The active PC goes through.
   - A different paired PC goes through if the active PC has no `/session` or `/tunnel` open. It then becomes the active PC: the old PC's stray sockets are destroyed, and the change is logged.
   - Otherwise 403 `{ code: "in-use", error: "This Mac is in use by <name> right now. Run \"devbridge pair --force\" on this PC to take it over." }`.
   - A PC with the shared token but no record gets a record (`via: "shared"`) and is then admitted the same way. This is equivalent to what the shared token already allows through `POST /pair`.
9. The socket is tracked and the route runs.

Upgrades (`/session`, `/live`, `/tunnel`, `/tunnel/data`) go through the same checks. Refusals stay bare HTTP responses with `x-devbridge-error`.

**New close codes:**
| Code | Meaning | Client |
| --- | --- | --- |
| 4001 | This PC was unpaired, or its token was revoked | Final. The reason is "This PC was unpaired on the Mac. Pair again: devbridge pair". |
| 4003 | Another PC took over (as today) | Final. |
| 4009 | Replaced by a newer `/tunnel` from the same PC | That helper exits. |
| 1001 | The agent is stopping | Reconnect. |

### 2.4 Agent storage
- `~/.devbridge/clients.json` (mode 0600) replaces `client.json`:
  ```json
  { "version": 1, "active": "<clientId>|null",
    "pcs": [ { "id": "...", "name": "DESKTOP-1", "via": "code|shared", "tokenHash": "<b64url sha256>|null",
               "prevTokenHash": null, "prevValidUntil": null, "tokenIssuedAt": "...",
               "pairedAt": "...", "lastSeenAt": "..." } ] }
  ```
- **Migration at load:** an existing `client.json` `{id,name,pairedAt}` becomes one PC with `via: "shared"`, no `tokenHash`, and `active` set to it.
- **For downgrades:** throughout 0.7.x the agent also writes `client.json` (`{id,name,pairedAt}` of the active PC). An agent downgraded to 0.6 then still knows its PC.
- **Limits and writes:** at most 16 PCs (Q16); pairing a 17th is refused. `lastSeenAt` and name updates are written at most once a minute.

### 2.5 Routes added (all additive)
| Route | Auth | Request | Response |
| --- | --- | --- | --- |
| `POST /pair/code` | client headers only | `{ code: "123456", force?: bool }` (64 KiB limit; spaces and dashes are stripped) | 200 `{ ok, token, agentId, macName, previous, active: true }`. The errors are listed under "Pairing window" below. |
| `POST /pair` | token | `{ force? }` | As today, with a new meaning: "make this PC the active one". 409 `in-use` if another PC is connected and `force` isn't set. With `force`, the other PC's `/session` and `/tunnel` get 4003. |
| `DELETE /pair` | token | | `{ ok: true }`. Removes this PC's record and closes its connections with 4001. |
| `POST /token/rotate` | token | | `{ token, agentId, macName, issuedAt }`. Through the shared token: the PC's first own token. Through its own token: a new one, and the old one stays valid for 7 days as `prev`. |
| `GET /tunnel/ports` | token | | `{ connected: bool, ports: [ { port, pcPort, macPort, listening, error?, connections } ] }` for this PC. |
| WS `/tunnel` | token | see 2.6 | |
| `GET /tunnel/data?id=` with `Upgrade: devbridge-tcp` | token, same PC as the tunnel | see 2.6 | 101, then raw bytes. 404 or 410 for an unknown or expired id. |

`GET /info` adds:
- `agentId`, `macName`
- `pcs`: the number of paired PCs
- `wake`: `{ mac, interface, address, netmask }` for the interface the request came in on (`req.socket.localAddress` matched against `os.networkInterfaces()`), else null
- `tunnel`: `{ connected, ports }`
- `bonjour`: `{ state: "registered|failed|off", name }`

**Admin API** (Mac-local, documented but not part of the client protocol):
- `POST /admin/pairing` `{ seconds?: 120 }` gives `{ code, expiresAt, attemptsLeft: 3 }`. It replaces any window that is open.
- `GET /admin/pairing` gives `{ open, expiresAt, attemptsLeft, closedBecause: "paired|expired|locked|cancelled"|null, pairedPC: {id,name}|null }`.
- `DELETE /admin/pairing` closes the window.
- `GET /admin/pcs` lists the PCs, each with `active` and `connected`.
- `DELETE /admin/pcs/:id` unpairs one PC: 4001 to its connections, its sockets destroyed, its tunnel listeners closed.
- `POST /admin/token/revoke` deletes the shared token. PCs still on it then get 401, or 4001 on their open sessions.

**Pairing window** (`src/agent/pairing.js`, in memory):
- **The code:** `crypto.randomInt(0, 1e6)`, zero-padded, compared in constant time.
- **A wrong code:** 403 `{ code: "wrong-code", attemptsLeft }`. The third wrong code closes the window: 403 `{ code: "pairing-locked" }`.
- **No window open:** 403 `{ code: "pairing-closed", error: "Pairing isn't open on the Mac. Run devbridge-agent pair on the Mac." }`.
- **A right code while the Mac is in use:**
  - another PC is connected and `force` isn't set: 409 `{ code: "in-use", by }`
  - the code is *not* used up and no try is counted, so the PC can resend with `force`
- **On success:** the code is used up and the window closes. The PC record is created or updated with a new token (`via: "code"`) and becomes the active PC.
- **Races:** two PCs sending the same code at once: the first wins and the second gets `pairing-closed`.

### 2.6 The tunnel
**Why a raw upgrade per connection, rather than multiplexing inside one WebSocket:**
- One TCP connection on the Mac is one TCP connection from the PC, so TCP itself gives backpressure, half-close and reset.
- There is no per-stream credit window to write, and no head-of-line blocking: a 10 MB bundle download can't stall HMR messages.
- The cost is one extra handshake per new connection, about 1–2 ms on a LAN. Metro opens few connections: the bundle, assets, `/hot`, `/message` and the inspector.

**Control WebSocket `/tunnel`:**
- **Ownership:** one per PC; a new one closes the old with 4009. The heartbeat is the same as `/session` (1 s ping, 3 s timeout).
- **Counts as connected:** it counts as "connected" for the in-use rule. It takes the awake hold `tunnel` only while at least one data stream is open.
- **Agent to PC:**
  - `{ t: "hello", version, protocol }` first.
  - `{ t: "ports", ports: [ { port, pcPort, macPort, listening: true } | { port, pcPort, macPort, listening: false, error } ] }` after every change. The errors are "Port 3000 is in use on the Mac." and "Ports below 1024 can't be used on the Mac."
  - `{ t: "open", id, port: macPort, pcPort }`, where `id` is 16 random bytes in base64url.
  - `{ t: "error", msg }` for a bad message.
- **PC to agent:**
  - `{ t: "ports", ports: [ { port, pcPort, name: "metro"|"reverse" } ] }`: the whole wanted set, sent after the hello and on every change. The agent reconciles: it opens new ports and closes removed ones, and connections already open on a removed port keep going.
  - `{ t: "refused", id, msg }` when the PC's local port doesn't answer.
- **Limits:** at most 16 ports; 1024–65535 only; never the agent's own port. `macPort = port + DEVBRIDGE_TUNNEL_PORT_OFFSET`; the offset is test-only and 0 in real use.
- **Mac listeners:** `net.createServer({ pauseOnConnect: true, allowHalfOpen: true })` on `127.0.0.1:macPort` and on `[::1]:macPort`.
  - If `::1` fails with EADDRNOTAVAIL, that's ignored; any other `::1` failure counts like a 127.0.0.1 failure.
  - `localhost` may resolve to `::1` first for the dev client and for the agent's own `kit.metroRunning` fetch, which is why both are needed.
  - At most 256 connections waiting or open per PC; beyond that the connection is destroyed.
- **An accepted connection:**
  - It goes into `pending[id]` (paused) and the agent sends `open`.
  - If no data upgrade arrives within 5 s, or the PC sends `refused`, the Mac-side socket is reset (`resetAndDestroy`) and the agent logs "PC's port 8081 didn't answer".
- **Losing the control connection:** listeners stay up for a **10 s grace**. Connections that arrive during it wait, paused, for the tunnel to come back, up to 5 s each. After the grace, the listeners close and all of the PC's data sockets are destroyed (`clients.dropAll` already does this for PC loss). On 4003, 4001 or 4009, everything closes at once.

**Data stream:** the PC opens a new TCP connection to the agent and sends:
```
GET /tunnel/data?id=<id> HTTP/1.1
Host: <mac>:<port>
Connection: Upgrade
Upgrade: devbridge-tcp
authorization / x-devbridge-client / x-devbridge-client-name / x-devbridge-protocol
```
- **Handshake:** the agent answers `HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: devbridge-tcp\r\n\r\n`. It then writes `head` to the Mac socket, pipes both ways, and resumes the Mac socket.
- **Bytes:** raw, in both directions.
- **Backpressure:** `pipe()` on the agent, and `copy_bidirectional` on the PC.
- **Close semantics:**
  | Event | Propagated as |
  | --- | --- |
  | FIN on either side | `end()` / `shutdown()` on the other side (half-close kept) |
  | Error or reset on either side | Reset on the other (`resetAndDestroy` on the agent; linger 0 and drop on the PC) |
  | The control connection is lost and the grace ends | All of the PC's data streams destroyed |
- **The PC's side:**
  - It reads the response into a buffer until `\r\n\r\n` (8 KiB cap). Bytes after the header are written to the local socket first, so none are lost.
  - It connects only to `127.0.0.1:pcPort`, then `[::1]:pcPort` (2 s timeout), and only for ports in its own allowlist (`tunnel.json`). An agent can't make the PC connect anywhere else.
  - It does the local connect and the upgrade at the same time; if either fails, it cleans up both.

**`/run` in tunnel mode:**
- `devServerUrl` is `http://localhost:<macPort>`.
- The recipe gets `ctx.tunnel = { listening(port) }` from `tunnel.js`.
- `expo.js` `launch` words its Metro warning in three ways:
  - **Tunnel up:** "Metro on the PC didn't answer through the tunnel (<error>). Is \"npx expo start\" running on the PC?"
  - **A localhost URL with no tunnel:** "No tunnel from the PC for port <p>. Run devbridge run ios again, or devbridge tunnel to check it."
  - **Direct mode:** the current text.

### 2.7 Bonjour
- **The command:** `src/agent/bonjour.js` starts `dns-sd -R "<macName>" _devbridge._tcp local <port> id=<agentId> name=<macName> proto=2 port=<port> ver=<VERSION>` through `spawnTool`, after `listen`.
- **Logging:** "Name Registered" and "Name Conflict" from its output are logged and written to the status file (`bonjour: {state, name}`).
- **Restarts:** if it exits, it is restarted with a backoff from 1 s up to 30 s. It is killed on SIGTERM, SIGINT and SIGHUP; launchd also kills the process group.
- **Off switch:** `agent.json` `bonjour: false` or `DEVBRIDGE_BONJOUR=0`.
- **Local Network:** whether `dns-sd -R`, started by node under launchd, needs Local Network permission is **unknown** and is a real-Mac item. If it does, it is the same "node" switch, `doctor` says so, and the fallback is `devbridge pair <ip>`.
- **Sleep proxy:** with a Bonjour Sleep Proxy on the network (an Apple TV, say), a registered service also lets a TCP SYN wake a sleeping Mac.

### 2.8 Discovery on the PC (`crates/core/src/discovery.rs`)
- **Not `mdns-sd`** (Q6). It binds UDP 5353 and needs inbound multicast, which gives a firewall prompt and is blocked on Public networks.
- **One-shot queries instead** (RFC 6762 §5.1 and §6.7):
  - a UDP socket on an ephemeral port for each up, non-loopback IPv4 interface (from `if-addrs`)
  - a PTR query for `_devbridge._tcp.local` sent to 224.0.0.251:5353, three times over the timeout (default 2 s)
  - Responders answer by unicast to the source port, and Windows lets these in through its "unicast response to multicast" setting. That setting is on by default for every profile and lasts 3 s.
- **Parsing:** `simple-dns` reads the PTR, SRV, TXT and A records, using the additional records. If SRV or TXT is missing, a follow-up legacy query asks for them.
- **The host:** the A record that is on the receiving interface's subnet, else the packet's source IP.
- **Results:** deduplicated by `id` from the TXT and sorted by name. Each candidate is checked with `GET /health` (1.5 s), which gives the real protocol and version.
- **Test seam:** `DEVBRIDGE_MDNS_TARGET=<ip:port>` sends the queries unicast there; `DEVBRIDGE_MDNS_TARGET=off` disables discovery. The e2e harness always sets it, so tests never find the maintainer's real Mac.

### 2.9 Wake-on-LAN (`crates/core/src/wake.rs`)
- **What's saved:** `wake` from `/info` is saved in config at pairing and refreshed by `doctor` and `ensure_ready`.
- **The packet:** 6×0xFF plus 16 copies of the MAC address. It goes to `255.255.255.255:9` and to the directed broadcast (`address | !netmask`) on ports 9 and 7, from each local IPv4 interface, three times 300 ms apart (`set_broadcast`).
- **Waiting:** `/health` is polled every second for up to 30 s.
- **Limits:** a Wi-Fi Mac usually can't wake from a magic packet; a sleep proxy may still wake it. "Wake for network access" must be on; `doctor` already checks it.

---

## 3. Core API (`crates/core/src`)

**Dependencies:** W0 adds them all to the workspace up front: `simple-dns`, `if-addrs` and `sha2` (only if the core hashes; it doesn't need to).

- **`version.rs`:** `PROTOCOL = 2`, `MIN_AGENT_PROTOCOL = 1`, the new `protocol_problem` rule (2.1), and `Features`.
- **`config.rs`:**
  - `Config` gains `agent_id`, `mac_name`, `token_kind: Option<TokenKind{Shared,Pc}>`, `token_issued_at` and `wake: Option<WakeInfo>`. All are `#[serde(default, skip_serializing_if = "Option::is_none")]` with camelCase names. `Config::new` keeps its signature.
  - `headers()` returns 4 headers, adding `x-devbridge-protocol`.
  - A file that has none of the new keys reads as `token_kind = None`, which means "maybe shared".
- **`types.rs`:**
  - `Health` adds `protocol_min`, `protocol_max`, `agent_id`, `mac_name` and `pairing`.
  - New types: `CodePairResponse`, `RotateResponse`, `TunnelPorts{connected, ports: Vec<PortStatus>}`, `WakeInfo{mac, interface, address, netmask}`.
  - `Info` adds `agent_id`, `mac_name`, `pcs`, `wake`, `tunnel` and `bonjour`.
- **`client.rs`:** `Client::probe_health(host, port, timeout)` (no auth, for discovery candidates), `pair_code(code, force)`, `rotate_token()`, `unpair_self()` and `tunnel_ports()`.
- **`error.rs`:**
  - `NotPaired` becomes "Not paired with a Mac yet. Run: devbridge pair".
  - `Error::Agent` already carries `code`, so the pairing codes are matched on it (`wrong-code` with `attemptsLeft`, which needs a `details: Value` field; `pairing-locked`, `pairing-closed`, `in-use` with `by`).
- **`discovery.rs`:** `FoundMac{agent_id, name, host: IpAddr, port, protocol, version}`, `browse(timeout) -> Result<Vec<FoundMac>>` and `find(agent_id, timeout) -> Result<Option<FoundMac>>`. The packet code is in a private `mdns` submodule.
- **`netif.rs`:** `ipv4_interfaces() -> Vec<Iface{name, addr, netmask}>`, `same_subnet`, `broadcast`.
- **`wake.rs`:** `magic_packet(mac) -> [u8;102]`, `send(&WakeInfo) -> Result<()>` and `wait_awake(&Config, Duration) -> bool`.
- **`pairing.rs`:**
  - `pair` (the shared-token path, unchanged in what it prints). Against a protocol-2 agent it then calls `rotate_token` and saves `tokenKind: pc`, `agentId`, `macName` and `wake`. Against a protocol-1 agent it saves as today.
  - `pair_with_code(store, CodePairRequest{host, port, code, force}) -> Result<PairOutcome>`. `PairOutcome` gains `mac_name` and `agent_id`. It keeps the client id as today.
  - `unpair(store) -> Result<String /* mac name */>`: calls `DELETE /pair`, then saves the config without host and token (keeping `clientId`). If the Mac can't be reached, it only forgets locally and says so.
  - `ensure_ready(store, on_note: impl FnMut(Note)) -> Result<Config>`, which every command now uses instead of `store.require()`:
    1. `require`.
    2. `/health` with a 1.5 s timeout.
    3. If unreachable and `agent_id` is set: `discovery::find` (2 s). If the Mac is at a new address, save the host (`Note::Moved{from,to}`) and retry.
    4. If still unreachable (timeout, EHOSTUNREACH or ENETUNREACH, not ECONNREFUSED) and `wake` is set: `Note::Waking`, `wake::send`, then `wait_awake` 30 s.
    5. When the agent's protocol is 2 or more: if `token_kind != Pc`, `rotate_token` (the shared-token swap, `Note::OwnToken`); or if `token_issued_at` is more than 30 days old, rotate (Q12).
    6. Return the config.

    The CLI prints the notes dim.
- **`session.rs`:** 4001 is handled like 4003 (`Refused`, reason or the default unpaired message). Nothing else changes.
- **`tunnel.rs`:**
  - `PortSpec{port, pc_port, name}`, `PortStatus`, and `TunnelState{Connecting, Online{ports}, Offline(String), Refused(String)}`.
  - `Tunnel::start(load_cfg: impl Fn() -> Result<Config> + Send + 'static, ports: watch::Receiver<Vec<PortSpec>>) -> Tunnel`, then `watch()` and `stop()`. The task reloads the config before each attempt, reconnects 1 s after a loss, and stops on `Refused` (401/403, 4001, 4003, 4009, or a protocol mismatch).
  - It uses `ws::connect_ws(cfg, "/tunnel")`, `check_hello` and `pump` with an `out` channel, and the clones of that channel's sender carry the `refused` messages.
  - `connect_data(cfg, id) -> io::Result<(TcpStream, Vec<u8>)>`.
  - `serve_one(open, allow) `: connects locally and with `connect_data` together, then `copy_bidirectional_with_sizes(64 KiB, 64 KiB)`, with nodelay on both sockets.
- **`tunnel_files.rs`:** the PC-side files, so the CLI and the helper share one definition.
  - `tunnel.json` belongs to the CLI: `{ agentId, ports: [PortSpec], stop?: bool }`.
  - `tunnel-state.json` belongs to the helper: `{ pid, startedAt, host, state, detail, ports: [PortStatus] }`.
  - `tunnel.lock` is created with `create_new`; a lock whose pid is dead counts as stale.
  - The files are `load`, `save` (atomic: tmp then rename), `add_port`, `remove_port`, and `reset_for(agent_id)`, which clears the ports when the Mac changes.
- **`metro.rs`:**
  - `tunnel_url(mac_port)` gives `http://localhost:<p>`.
  - `direct_host(client, cfg, port) -> DirectHost{ip, reachable: Option<bool>, problem: Option<String>}`. The candidates are `local_address_to` (the route the OS picks) and then the other local IPv4 addresses on the Mac's subnet. All are checked through `/probe?url=http://ip:port/status` at once (3 s), and the first that answers in candidate order wins. If none answers, the route address is used with a `problem`: the EHOSTUNREACH (Local Network) text or the firewall text from `doctor`.
- **`doctor.rs`:** new lines after the existing checks:
  - pairing: "✓ This PC has its own token" or "! This PC still uses the Mac's shared token (switched on the next command)"
  - discovery: "✓ Bonjour: found <macName> on this network" or "! Bonjour: <macName> isn't advertising on this network; pairing by address still works"
  - network mode, and for the tunnel the `GET /tunnel/ports` state plus a `/probe` of `http://localhost:<macPort>/status`
  - WoL: "✓ Wake-on-LAN: <mac>" or "! No Wake-on-LAN address saved"

  The direct-mode Metro check stays as it is.

---

## 4. Agent changes (`src/agent/`)

- **`state.js`:**
  - `loadAgentConfig` adds `agentId` and `adminToken` if missing, and stops creating `token` on a fresh install.
  - New: `macName()`, cached; `scutil --get ComputerName`, else the hostname.
  - `pairCommand` stays, for the shared-token line.
- **`clients.js`** (rewritten, same exports plus new ones):
  - `load`/`save` of `clients.json` with the migration and the `client.json` mirror.
  - `authenticate(req)`, `admit(client)`, `claim(client, {force})` (was `pair`), `issueToken(client, via)`, `rotate(client)`, `unpair(id, why)`, `list()`, `revokeShared()`.
  - Sessions and sockets are tracked per client id.
  - `isConnected(id)` counts `/session` and `/tunnel`.
  - `addSession` is unchanged apart from the per-id tracking; it closes with 4003 or 4001 as needed.
- **`pairing.js`:** the window `{codeHash, expiresAt, attemptsLeft, closedBecause, pairedPC}`, plus `open(seconds)`, `status()`, `cancel()` and `tryCode(client, code, force)`, which returns the outcome or throws an HttpError with a `code`.
- **`admin.js`:** the `/admin/*` handler (2.5), with the loopback and admin-token check.
- **`tunnel.js`:** `attachControl(ws, client)`, `handleData(req, socket, head, client)`, `portsFor(clientId)`, `listening(port)`, `closeFor(clientId, code, reason)` and `stopAll()` (2.6).
- **`bonjour.js`:** `start({port, agentId, macName})`, `stop()` and `status()` (2.7).
- **`macinfo.js`:** `wakeInfo(localAddress)` and `computerName()`.
- **`server.js`:**
  - the auth order from 2.3
  - the new routes
  - the `/health` fields and negotiation
  - `/info` additions
  - upgrade routing for `/tunnel` (into `wss`, then `tunnel.attachControl`) and `/tunnel/data` (raw, never into `wss`)
  - `bonjour.start` in the `listen` callback; `tunnel.stopAll()` and `bonjour.stop()` on signals
  - the start-up output: "Pair a PC: run devbridge-agent pair on this Mac, then devbridge pair on the PC.", plus the shared-token line only when one exists
- **`recipes/expo.js`:** the three Metro warnings (2.6). Launch-first and the 1.5 s wait stay.
- **`checks.js`:** a new `bonjour` check (warn only), from the status file. If Bonjour failed or never registered, it shows the Local Network hint.
- **`cli.js`:**
  - **`pair [--seconds N] [--json]`:**
    - Checks `/health`. If the running agent is older than 0.7, it says: "The running agent is <v>; restart it to pair with a code: brew services restart devbridge-agent".
    - Calls `POST /admin/pairing`, prints the code, then polls `GET /admin/pairing` every 500 ms.
    - On a TTY, Ctrl+C sends `DELETE` first. When the code expires: "Press Enter for a new code, or Ctrl+C to stop."
    - `--json` prints `{running, code, expiresAt, attemptsLeft, port, addresses, agentId, macName}` and exits 0 with the window left open (for scripts and e2e).
  - **`pcs [--json]`**, **`unpair <name|id-prefix>|--all [--json]`** (refuses an ambiguous prefix).
  - **`token`:**
    - It prints the shared token marked "for devbridge 0.6 PCs; removed in 0.8", or "No shared token: this Mac pairs with a code. Run devbridge-agent pair."
    - `token --revoke` removes the shared token.
  - **`status`:** "Active PC", "Paired PCs: n (devbridge-agent pcs)", "Bonjour", "Tunnel".
  - **Without a running agent:** `pcs` and `unpair` edit `clients.json` directly, which the agent loads at start. `pair` needs the agent.
- **Fakes:**
  - **`test/fakes/dns-sd.js`:**
    - It records the call and prints real-looking "Registering Service …" and "Name Registered" lines, then runs until killed.
    - With `DEVBRIDGE_FAKE_MDNS_PORT` set, it also answers legacy queries for its registration on `127.0.0.1:<port>`: PTR with SRV, TXT and A for 127.0.0.1 in the additional records.
  - **`test/fakes/scutil.js`:** `--get ComputerName` prints `Test Mac`.

---

## 5. CLI (`crates/cli`) commands and wording

Every command calls `pairing::ensure_ready` and prints its notes dim:
- "  The Mac moved to 192.168.1.40; saved."
- "  The Mac isn't answering; sending Wake-on-LAN…"
- "  This PC now has its own token for the Mac."

**`devbridge pair`**
- **No arguments:**
  - It prints "Looking for Macs on this network…".
  - **None found:** red "✗ No Mac found on this network." Then dim "  Check that the agent runs on the Mac (devbridge-agent status) and that both are on the same network." and "  Or pair by address: devbridge pair <mac-ip>". Exit 1.
  - **One found:** "Found <macName> (<ip>)."
  - **Several:** "  1) <macName>  <ip>  (paired)" and so on, then the prompt "Which Mac? [1-n]: ".
- **`pair <ip|host> [--port]`:** the same, without discovery. **`pair <ip> <token>`:** the shared-token path, with the same output as today; then the silent swap for an own token on protocol-2 agents.
- **The code prompt:** "On the Mac, run devbridge-agent pair and type the code it shows." then "Code: ". It accepts "482913", "482 913" or "482-913". Without a TTY, `--code <digits>` is required (`Error::Usage`).
- **Wrong, closed, locked or in use:**
  - **Wrong code:** red "✗ That code is wrong. {n} tries left." and the prompt again.
  - **Locked:** "✗ Too many wrong codes, so the Mac closed pairing. Run devbridge-agent pair on the Mac for a new code." Exit 1.
  - **Closed:** "✗ Pairing isn't open on the Mac (a code lasts 2 minutes). Run devbridge-agent pair on the Mac." Exit 1.
  - **In use:** "The Mac is in use by {by} right now. Take it over? [y/N] ". Without a TTY: an error that suggests `--force`.
- **Success:** green "Paired with {macName} at {host} (agent {v})." Then the existing "previous", "macOS …" and "Saved to …" lines.
- **Against a 0.6 agent:** "The Mac runs devbridge {v}, which pairs with a token. Update it on the Mac (brew upgrade devbridge-agent && brew services restart devbridge-agent), or pair with: devbridge pair <mac-ip> <token> (devbridge-agent token on the Mac prints it)."
- **`pair --force` with no address while already paired:** `POST /pair {force:true}` with this PC's own token, to take the Mac over. No code is needed.

**`devbridge unpair`:** "Unpaired from {macName}. Run devbridge pair to pair again." If the Mac can't be reached: "Forgot {macName} on this PC; the Mac still lists it (devbridge-agent unpair on the Mac removes it)."

**`devbridge run ios`:**
- **New flags:** `--direct`, and `DEVBRIDGE_NETWORK=direct|tunnel`. `--metro-host` implies direct.
- **Order:**
  1. `ensure_ready`.
  2. The Metro check.
  3. Pick the mode.
  4. **Tunnel:**
     - `tunnel_files::add_port(metro)`; start the helper if needed; wait up to 5 s for `GET /tunnel/ports` to show the port listening.
     - The info line "  Metro tunnel: localhost:{macPort} on the Mac → port {p} on this PC". The first time the helper starts, also "  (runs in the background; devbridge tunnel stop ends it)".
     - **Port busy on the Mac:** "✗ Port 8081 is in use on the Mac, so the tunnel can't use it. Stop what's using it on the Mac, or run with --direct." Exit 1.
     - **The helper doesn't come up:** yellow "! The tunnel didn't come up ({detail}); using the direct connection this time." Then direct mode.
  5. **Direct:** `metro::direct_host`; its `problem` is printed yellow before the build.
  6. `Session::hold`, then sync and run, as today.
- **Against an old agent:** dim "  The Mac runs devbridge {v}: direct connection (update it on the Mac for the tunnel)."

**`devbridge reverse`:**
- **`reverse <port>[:<pc-port>]`:** green "✓ localhost:{port} on the Mac now reaches localhost:{pc} on this PC."
- **`--list`:** one line per port: "  3000 → 3000  listening" or "  3000 → 3000  ✗ Port 3000 is in use on the Mac."
- **`--remove <port>`** and **`--remove-all`.**
- **Mac port and PC port:** `:<pc-port>` is accepted, but the Mac port must equal the PC port unless the test offset is set (Q11). This keeps the syntax open for later.
- **Old agent:** "✗ devbridge reverse needs devbridge-agent 0.7 on the Mac. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent".
- **Persistence:** ports are kept in `tunnel.json` until removed or until the Mac changes (Q10).

**`devbridge tunnel`:**
- **Status:** "Tunnel: online to {macName} ({host}), pid {pid}" and its ports; or "Tunnel: not running (devbridge run ios or devbridge reverse starts it)".
- **`tunnel stop`:** sets `stop: true`, waits 3 s for the helper to exit, then kills it with `platform::kill`. Prints "Stopped the tunnel."
- **`tunnel serve`** (hidden): the helper.
  - Single instance through `tunnel.lock`.
  - Logs to `<config dir>\tunnel.log`, truncated at 1 MB.
  - Reads `tunnel.json` every 500 ms and feeds the port watch.
  - Writes `tunnel-state.json` on each state change.
  - Exits on `Refused`, on `stop`, or when the config's `agentId` or host changes to another Mac.

**`devbridge wake`:**
- **No wake address saved:** "✗ No Wake-on-LAN address for the Mac yet. Run any devbridge command once while the Mac is awake."
- **Otherwise:** "Sent Wake-on-LAN to {macName} ({mac}). Waiting…", then "✓ The Mac is awake." or "✗ No answer after 30 s. Wake-on-LAN needs the Mac on Ethernet with \"Wake for network access\" on."

**Other files:**
- **`help.rs`:** the new lines are `pair` (no arguments; `pair <mac-ip>`; `--code`, `--force`), `unpair`, `reverse`, `tunnel`, `wake` and `run ios --direct`. The doc comment saying the help matches Node word for word becomes "Node's commands plus the M3 ones".
- **`platform.rs`:**
  - Unix versions of `spawn_detached` (`process_group(0)`, null stdio) and `pid_alive` (`/proc/<pid>`, else `kill -0`).
  - `kill(pid)` (TerminateProcess on Windows; SIGTERM on Unix).
  - Linux e2e needs these.
- **`out.rs`:** `prompt(question) -> Option<String>` (None when stdin isn't a TTY), shared with the `view` 1/2 prompt.

---

## 6. The window and the Node client

**Window (`desktop/src/net.rs` only):**
- **What already works:** the connection keeps working without changes, because:
  - the token stays in `config.json` `token`
  - the core adds the protocol header
  - `check_hello` accepts protocol 1 and 2
  - 4001 becomes `Refused`
- **The one change:** in `session_task`, the first `Offline(Unreachable)` with `cfg.wake` set calls `wake::send` once.
- **What doesn't change:** no signature changes, and no changes to `config.rs`, `viewer.rs`, `chrome.rs` or `app.rs`.
- **A moved Mac:** an open window isn't re-pointed (Q17). `devbridge view` calls `ensure_ready` before starting the window, so a newly opened window has the new address.
- **Check:** `cargo check -p devbridge-view` from PowerShell in the main checkout, with the maintainer's `viewer.rs`.

**Node client (deprecated, keeps working only):**
- **`src/client/http.js`:** `CLIENT_PROTOCOL = 1`, used for `protocolProblem` and in the doctor line in `src/cli.js`. No header is sent.
- **Tokens:** it sends whatever `token` `config.json` holds, so a Rust-issued own token works for it too.
- **`devbridge pair <ip> <token>`** works while the Mac has a shared token.
- **Deprecation text:** "removed in 0.7 (M4)" becomes "removed in 0.8 (M4)" (Q3).
- **Not added:** code pairing, the tunnel and reverse.

---

## 7. Tests

**Node (`npm test`, fake tools):**
- **`test/pairing.test.js`:**
  - window open/expire (`DEVBRIDGE_PAIRING_MS` seam for short windows)
  - 3 wrong codes close it; a code works once
  - in-use 409 doesn't use up the code; `force` then takes over and the old session gets 4003
  - two PCs racing for one code
  - the token is stored only as a hash
  - admin routes: refused from a non-loopback socket (test it with a fake `remoteAddress`, through a handler-level unit test) and without the admin token
- **`test/auth.test.js` updates:**
  - shared token still accepted; an own token works
  - another PC's token with the wrong client id gives 401
  - automatic switch to a paired PC when the active one isn't connected, and 403 `in-use` when it is
  - unpair gives 4001 and then 401
  - rotation grace (the prev token valid, then expired via a clock seam)
  - `token --revoke`
  - a header-less client gets `protocol: 1`; `x-devbridge-protocol: 2` gets 2; `9` gets 2
- **`test/migration.test.js`:** `client.json` becomes `clients.json`, the mirror is written, and an upgraded `agent.json` keeps its token while a fresh one has none.
- **`test/tunnel.test.js`:** a Node fake PC (a `ws` client plus a raw upgrade client) against the real agent:
  - open → data, both ways, and byte-exact for 20 MB (sha1)
  - half-close: the PC sends FIN, the Mac side still sends a reply
  - reset propagates
  - pending timeout
  - `refused`
  - port busy (pre-bind a port)
  - `::1` listener (skip if there's no IPv6 loopback)
  - grace on control loss
  - 4009 replacement
  - connection limit
  - an id belonging to another PC is refused
- **`test/bonjour.test.js`:** the fake `dns-sd` args and TXT; restart after the fake exits (`DEVBRIDGE_FAKE_FAIL=dns-sd`); stopped on shutdown; `bonjour: false`.
- **`test/agent-cli.test.js`:** `pair --json`, `pcs`, `unpair`, `token` in its two states, `status` rows.
- **Others:** `test/recipes.test.js` for the three Metro warnings; `test/protocol.test.js` and `test/version.test.js` for the new constants.

**Rust core:**
- **Unit tests:** mdns encode/decode (golden packets captured from real `dns-sd`, kept as bytes in the tests), magic packet, `netif` subnet math, `protocol_problem` table, config round-trip with the new keys and unknown keys kept, `tunnel_files` atomic save and stale lock.
- **`tests/discovery.rs`:** an in-test UDP responder, reached through `DEVBRIDGE_MDNS_TARGET`. Cases: answers with and without additional records, two agents, the same id twice, junk packets.
- **`tests/protocol.rs` (mock agent):**
  - `pair_with_code` happy path and every error code
  - `ensure_ready`: the shared-token swap, a moved Mac (the mock responder gives the new port), and wake (a mock UDP listener sees the magic packet)
  - a protocol-1 agent: features off, `reverse` error
  - protocol 0: `mac_too_old`
- **`tests/tunnel.rs` (mock agent with `/tunnel`):** the bytes after the 101 are kept; local refused gives the `refused` message; allowlist enforced; reconnect after loss and resend of ports; stop on 4001, 4003 and 4009; `copy_bidirectional` half-close.

**e2e (`crates/cli/tests/e2e.rs`):**
- **Harness:**
  - `World::command` sets `DEVBRIDGE_MDNS_TARGET=off` and `DEVBRIDGE_NETWORK=direct` for Rust, so the Node-vs-Rust twins (devices, sim, sync, run ios, doctor, refusal) stay comparable.
  - The new lines that are expected to differ are masked or listed. `doctor`'s new lines are Rust-only.
  - The not-paired message is allowed to differ.
  - Drop also runs `devbridge tunnel stop` for each PC home and kills any pid left in `tunnel-state.json`.
- **New Rust-only tests:**
  1. **Code pairing through discovery:** the agent gets `DEVBRIDGE_FAKE_MDNS_PORT`; the client gets `DEVBRIDGE_MDNS_TARGET=127.0.0.1:<that port>`; then `devbridge-agent pair --json`, then `devbridge pair --code <code>`. Check that the config has `tokenKind: pc` and `agentId`, and that `clients.json` has the hash.
  2. Wrong code three times, then locked.
  3. **Migration:** pair with Node (shared token); run a Rust command, which swaps to an own token; then Node `devices` still works with the new token.
  4. **Tunnel run:**
     - agent with `DEVBRIDGE_TUNNEL_PORT_OFFSET=20000`; `live_metro()` on P
     - `DEVBRIDGE_NETWORK=tunnel devbridge run ios --metro-port P`
     - The fake `xcrun` call log shows `openurl … localhost%3A{P+20000}`, there is no Metro warning (the agent's own probe went through the tunnel), and `devbridge tunnel` shows the port listening.
     - `tunnel stop` ends it.
  5. **`reverse`:** an echo server on Q, `reverse Q`, then a test TCP client to `127.0.0.1:Q+offset` echoes. Then `--list` and `--remove`.
  6. **Unpair from the Mac:** `devbridge-agent unpair` stops a running `logs` with "This PC was unpaired…" and stops the helper.
  7. Two PCs: the switch to a paired PC when the first is idle; `in-use` while the first holds `logs`; `pair --force`.
  8. `pair` against an agent started with `DEVBRIDGE_FAKE_PROTOCOL=1`: "pairs with a token".
- **Agent seams:**
  - `DEVBRIDGE_FAKE_PROTOCOL` (test-only) makes the agent report protocol 1 only, so the "0.6 agent" path is covered.
  - The real 0.6.2 agent isn't run in CI: the repo is private and the release assets need a token.

**What needs a real Mac and PC (maintainer checklist, section 10):** Local Network and Bonjour under launchd; Windows unicast responses on Private *and* Public networks; the Expo manifest host through the tunnel; HMR and Fast Refresh over the tunnel; `::1` versus `127.0.0.1` in the dev client; WoL from sleep; migration of a real 0.6.2 pairing; no firewall rule on a fresh Windows.

---

## 8. Docs

- **`docs/protocol.md`:**
  - **Changed sections:** version 2 in the header; Transport (discovery, no longer "no discovery"); Authentication (own tokens, the shared token, negotiation, the new 2.3 order and close codes); Versioning (the range rule).
  - **New sections:** "Pairing by code"; "Tunnel" (control messages, the data upgrade, the close-semantics table, grace, limits); "Bonjour" (TXT keys); "Mac-local admin API" (marked as not part of the client protocol).
  - **The deprecation timeline:** the shared token and protocol 1 go in 0.8.
- **README** (stage only these hunks; the maintainer's own README edits stay unstaged):
  - **Setup:** "3. Pair from Windows" becomes `devbridge-agent pair` plus `devbridge pair` with the code. "4. Allow Metro through Windows Firewall" goes, replaced by a short "Direct mode (optional)" note with the old rule. The diagram's `http://<pc-ip>:8081` becomes `localhost:8081`, through the tunnel.
  - **"Your backend":** `devbridge reverse 3000` instead of a firewall rule.
  - **"Keeping the Mac reachable":** Wake-on-LAN (Ethernet only).
  - **Troubleshooting:** the Mac isn't found (Bonjour; corporate Wi-Fi blocks multicast, so pair by address); Local Network only for direct mode or Bonjour; port busy on the Mac; tunnel status; `npx expo start --localhost` if the manifest points at the LAN IP.
  - **Mac commands table:** `pair`, `pcs`, `unpair`, `token`.
- **CONTRIBUTING:** the fakes `dns-sd` and `scutil`; the seams `DEVBRIDGE_MDNS_TARGET`, `DEVBRIDGE_FAKE_MDNS_PORT`, `DEVBRIDGE_TUNNEL_PORT_OFFSET`, `DEVBRIDGE_FAKE_PROTOCOL`, `DEVBRIDGE_PAIRING_MS` and `DEVBRIDGE_NETWORK`; "e2e never browses the real network".
- **SECURITY.md:** the code's guessing odds (3 in 10⁶ per window); tokens stored hashed; plaintext on the LAN until M9; the tunnel only on the Mac's loopback, which other local users of the Mac can reach; the PC's helper allowlist.
- **`packaging/windows/README.txt`:** no firewall step.
- **TODO, PROGRESS**, and this plan's decisions.

---

## 9. Waves (file ownership is exclusive)

Every brief starts with these rules:
- `git reset --hard <latest WIP on m3 branch>` (agent worktrees start from `main`), then `npm ci`.
- Never touch `desktop/src/viewer.rs` or `chrome.rs`, and never `cargo fmt` the desktop crate.
- Run `npm test`, `cargo test -p devbridge-core -p devbridge-cli`, and `cargo check -p devbridge-view` (from PowerShell).

The work happens on a new branch, `m3-connect`, cut from `m2-rust-core`'s tip.

**Wave 0. W0, contracts and skeleton (one agent):**
- **Owns:**
  - workspace `Cargo.toml` (deps: simple-dns, if-addrs) and `Cargo.lock`
  - version 0.7.0 in `package.json`, `common.js` and the Cargo workspace
  - `PROTOCOL = 2` and `MIN_*` in both copies; the `protocol_problem` rule; `Features`
  - `Config` new fields and the 4 headers
  - the new type structs in `types.rs`
  - skeletons with `todo!()`: `discovery.rs`, `netif.rs`, `wake.rs`, `tunnel.rs`, `tunnel_files.rs`, and the new `pairing.rs` and `client.rs` signatures; `lib.rs` exports
  - CLI dispatch stubs for `unpair`, `reverse`, `tunnel` and `wake`
  - agent stubs exporting every function in section 4: `pairing.js`, `admin.js`, `tunnel.js`, `bonjour.js`, `macinfo.wakeInfo`
  - `server.js` wired to the stubs: the upgrade routing, the `/tunnel/ports` route, and the `bonjour.start`/`stop` and `tunnel.stopAll` calls. Only the hooks; W1 owns the rest of `server.js` afterwards.
  - Node `CLIENT_PROTOCOL` in `src/client/http.js` and `src/cli.js`, and the deprecation text
  - `test/protocol.test.js`, `test/version.test.js`
  - a first draft of the protocol.md sections in section 2 (the contract every workstream reads)
- **Done when:** `cargo check --workspace` and `npm test` pass; e2e still passes (no behaviour change yet beyond the version numbers).

**Wave 1, in parallel:**
- **W1, agent pairing and clients.**
  - **Owns:** `src/agent/{clients,pairing,admin,state,server,cli}.js`; `test/{pairing,auth,migration,agent-cli}.test.js`; `test/helpers/agent.js`.
  - **Done when:** sections 2.3–2.5 and the agent CLI of section 4 work; the Node client and the existing e2e (shared token) still pass.
- **W2, agent tunnel and Bonjour.**
  - **Owns:** `src/agent/{tunnel,bonjour,macinfo,checks}.js`, `src/agent/recipes/expo.js`, `test/fakes/{dns-sd,scutil}.js`, `test/{tunnel,bonjour,recipes}.test.js`.
  - **Uses:** `clients.track`, `isConnected` and `admit` through the W0 stub signatures; it must not edit `clients.js` (coordinate through the stubs).
  - **Done when:** `tunnel.test.js` passes on Windows and Linux, including 20 MB and half-close.
- **W3, core discovery, network and wake.**
  - **Owns:** `crates/core/src/{discovery,netif,wake}.rs`, `crates/core/tests/discovery.rs`.
  - **Done when:** the discovery tests pass against the in-test responder and against `test/fakes/dns-sd.js` (it checks that the fake exists once W2 lands; until then it skips).
- **W4, core pairing, tunnel client and session.**
  - **Owns:** `crates/core/src/{pairing,client,types,error,session,version,tunnel,tunnel_files,metro}.rs`, `crates/core/tests/{protocol,tunnel}.rs`, `crates/core/tests/support/**`.
  - **Done when:** section 3 is real except discovery, netif and wake, which it calls through W0's signatures.

**Wave 2, in parallel:**
- **W5, the CLI.**
  - **Owns:** `crates/cli/src/**` and core `doctor.rs`.
  - **Done when:** every command in section 5 works by hand against the real agent with fakes (a smoke script in the report), and the CLI unit tests pass.
- **W6, the window and Node compatibility.**
  - **Owns:** `desktop/src/net.rs` (the WoL call only), and fixes in `src/client/**` and `src/cli.js` if W1 broke the Node client.
  - **Done when:** `cargo check -p devbridge-view` passes from PowerShell with the maintainer's `viewer.rs`, and a Node-client smoke test (pair, devices, run ios) passes against the 0.7 agent.

**Wave 3, in parallel:**
- **W7, e2e and fixes.** Owns `crates/cli/tests/**`; may fix the core, the CLI, the agent and the fakes. **Done when:** the old twins plus tests 1–8 pass 3 runs in a row on Windows, and on Linux in CI.
- **W8, docs** (section 8).

**Wave 4:** `/code-review` on the M3 diff, and fix what holds up. Then the maintainer:
- runs CI on the branch
- releases 0.7.0 by hand: the tgz with `brew --cache` on the Mac, and the zip with `DEVBRIDGE_ZIP_URL=file://` on the PC
- runs the checklist

---

## 10. Maintainer checklist (real Mac and Windows PC)

1. **Upgrade from 0.6.2 with the PC still on 0.6.2:**
   - Upgrade the Mac agent to 0.7.0 and restart it; leave the PC on 0.6.2.
   - The 0.6.2 `devbridge doctor`, `run ios` and the window still work, and `devbridge-agent pcs` shows the PC as "shared token".
2. **Upgrade the PC:** install 0.7.0 on the PC. The first `devbridge devices` prints "This PC now has its own token". After that, the window, the Node CLI and `devbridge` all work, and `devbridge-agent pcs` shows "own token".
3. **Discovery:** on a second PC (or after `devbridge unpair`), `devbridge pair` finds the Mac. Do this once on a network set to Private and once on Public. The code pairs it, and no firewall prompt appears.
4. **Local Network, part 1:** turn "node" *off* under Local Network, reboot, and run step 3 again. Write down whether Bonjour still advertises.
5. **Local Network, part 2:** with "node" still off, `run ios` in tunnel mode works.
6. **No firewall rule:**
   - Delete the Metro 8081 firewall rule and set the network to Public.
   - `run ios`: the app loads through `localhost:8081`. Fast Refresh works.
   - Reload with Cmd+R in the window: the bundle comes through the tunnel.
   - The Expo manifest's `launchAsset` points at localhost; check this in `devbridge logs` or Metro's request log.
7. **Backend:** `devbridge reverse 3000` with a local backend; the app's `fetch('http://localhost:3000')` works.
8. **The tunnel survives:**
   - Close the terminal; the app keeps reloading (the helper runs).
   - `devbridge tunnel` shows it.
   - Cut the PC's network for 5 s: it recovers.
   - `devbridge tunnel stop`: the app reports that Metro is unreachable.
9. **`--direct`** still works (with the old rule), and picks the right NIC with Hyper-V or WSL adapters present.
10. **Wrong codes:** three wrong codes lock the window, and Ctrl+C on `devbridge-agent pair` closes it.
11. **Unpair:** `devbridge-agent unpair <pc>` stops the window and the `logs` with the unpaired message.
12. **Two PCs:** the Mac switches when the first PC is idle; the second gets "in use" while the first has the window open; `pair --force` takes it over.
13. **Wake-on-LAN:** with the Mac asleep and on Ethernet, `devbridge wake` (and any command) wakes it.
14. **Shared token:** `devbridge-agent token --revoke`, then the Node `pair <ip> <token>` is refused with the code-pairing message.

---

## 11. Risks and cuts

**Risks:**
- **Bonjour under launchd may need Local Network permission** (step 4 checks). If so, `doctor`'s check points to the switch, and pairing by address always works.
- **Windows unicast responses:** the firewall's unicast-response setting can be turned off by group policy on corporate PCs, and some Wi-Fi networks drop multicast.
  - With no answer, the manual address path works.
  - If real tests show problems on Public networks, add a `cfg(windows)` backend on `DnsServiceBrowse` (the system mDNS, already allowed by the firewall) behind the same `discovery` API.
- **Expo's manifest host:** if Expo builds manifest URLs from the PC's LAN IP rather than the request's Host header, bundles bypass the tunnel. In that case:
  - Detect it: on the Mac, the agent sees `/status` through the tunnel but the app fails.
  - Recommend `npx expo start --dev-client --localhost`, in the Metro warning and the README.
- **IPv6 localhost:** the `::1` listener covers it on the Mac. On the PC, the helper tries `127.0.0.1` then `::1`.
- **The background helper:**
  - A process users can't see: it is visible in `devbridge tunnel`, ended by `tunnel stop`, and exits on a refusal or a change of Mac.
  - Antivirus may flag detached processes; the direct fallback covers that.
- **Half-open sockets through Node's http `upgrade` socket:** covered by `tunnel.test.js`. If `allowHalfOpen` can't be set on upgraded sockets, a FIN becomes a full close after the other side has finished writing. This is acceptable for HTTP and WebSocket traffic.
- **The automatic switch** changes the 403 behaviour. It is only allowed when the active PC has no session or tunnel open.
- **Token rotation races** between the CLI, the window and the helper: the 7-day grace, and the helper reloads the config before each connect.
- **Negotiation mistakes would lock out 0.6 PCs:** the Node client (protocol 1, no header) runs in e2e as the stand-in, and checklist step 1 covers the real 0.6.2.
- **One-machine e2e port collisions:** the `DEVBRIDGE_TUNNEL_PORT_OFFSET` seam. Detached helpers left running in tests: teardown, plus helpers started with null stdio so they hold no pipes (the earlier Linux hang).
- **DoS on the pairing window:** anyone on the LAN can burn the 3 tries. That only closes the window, and the user reopens it. This is documented.

**Cut order, if time runs short:**
1. Automatic 30-day token rotation (keep `POST /token/rotate` for the shared-token swap).
2. The listener grace and the parked connections.
3. The automatic WoL in `ensure_ready` and in the window (keep `devbridge wake`).
4. Candidate probing in `direct_host` (keep the route address plus a warning).
5. `reverse` with a remapped PC port.
6. The `tunnel.lock` single-instance check (rely on the pid check).

---

## Open questions (defaults in brackets)

1. **Bump PROTOCOL to 2 with negotiation on each request through `x-devbridge-protocol`**, rather than not bumping (M3 alone is additive)? [Bump, with negotiation; protocol 1 dropped in 0.8.]
2. **Drop protocol-0 agents (0.4.0 and older)?** [Yes: "update the Mac".]
3. **Version 0.7.0 for M3**, with the Node CLI deprecation notice changed to "removed in 0.8 (M4)"? [Yes.]
4. **The shared token:** kept on upgraded Macs through 0.7.x, never created on fresh installs, and revocable with `devbridge-agent token --revoke`? [Yes.]
5. **The Node client keeps working only**, with no code pairing, tunnel or reverse? [Yes.]
6. **Discovery with our own one-shot legacy-unicast querier (`simple-dns`)**, instead of `mdns-sd` as TODO.md says, so no UDP 5353 rule or firewall prompt is needed? [Yes; `DnsServiceBrowse` only if the real tests need it.]
7. **Switch automatically to a paired PC when the active one has no session or tunnel open?** [Yes; `--force` otherwise.]
8. **Tunnel by default when the agent supports it**, with `--direct` and `DEVBRIDGE_NETWORK` to opt out (no saved setting)? [Yes.]
9. **A background helper (`devbridge tunnel serve`)**, rather than keeping `run ios` in the foreground? [Helper.]
10. **`reverse` ports kept for each Mac until removed?** [Yes.]
11. **The Mac port always equals the PC port** (except the test offset); a busy port is an error? [Yes.]
12. **Automatic token rotation every 30 days with a 7-day grace?** [Yes, and the first thing to cut.]
13. **The pairing window:** 2 minutes, 3 tries, Enter for a new code on a TTY? [Yes.]
14. **Pairing started from the PC**, with the code shown in a macOS notification? [No; M4 with the GUI.]
15. **The name of the list command:** `devbridge-agent pcs` or `pair --list`? [`pcs`.]
16. **At most 16 paired PCs?** [Yes; refuse beyond that.]
17. **Re-point an already-open window when the Mac's address changes?** [No in M3; `devbridge view` updates it before starting the window.]
18. **Automatic Wake-on-LAN in every CLI command** (30 s, only when a wake address is saved)? [Yes.]
19. **The admin API over loopback HTTP with an admin token**, rather than a Unix socket? [Loopback HTTP; it also works in the Windows-run tests.]
20. **A `ver` key in the TXT record** besides id, name, proto and port? [Yes.]


## Decisions (maintainer, 2026-10-21)
- **All 20 open questions: the defaults in brackets.** In particular:
  - protocol 2 with negotiation through `x-devbridge-protocol`; protocol 0 agents dropped; protocol 1 goes in 0.8
  - version 0.7.0; the Node CLI keeps working only, and its removal moves to 0.8 (M4)
  - the shared token is kept on upgraded Macs through 0.7.x, never created on fresh installs, and revocable
  - discovery with our own one-shot querier (`simple-dns`), not `mdns-sd`
  - tunnel by default, with a background helper; `--direct` and `DEVBRIDGE_NETWORK` opt out
  - automatic switch to a paired PC when the active one is idle; 30-day token rotation (the first thing to cut); automatic Wake-on-LAN; at most 16 PCs; a 2-minute, 3-try pairing window
- **Branch:** `m3-connect`, cut from `m2-rust-core` at `6c7506d` (v0.6.2).
