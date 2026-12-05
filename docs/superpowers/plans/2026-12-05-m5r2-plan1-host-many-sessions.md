# M5 round 2, plan 1: the host serves many sessions — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One iosway-host serves several sessions at once, from one PC or several: no "one PC at a time" rule, builds queue one at a time, each session's Metro gets its own Mac port, and the host has a fixed 9-digit ID.

**Architecture:** Host-only changes in `src/agent/` (Node, ES modules), plus the client's protocol constant, its `in-use` handling and `iosway macs`' ID display in Rust. This is phase 3 of the spec, done first because the multi-session app (plan 2) needs a host that streams and builds for several sessions. Plans 2 (the app), 3 (agents attach) and 4 (optional extras) are written after this one lands.

**Tech Stack:** Node ≥ 20 (`node:test`, fake Mac tools in `test/fakes/`), Rust (`crates/core`, `crates/cli`).

**Spec:** `docs/superpowers/specs/2026-12-05-m5-round2-one-app-many-sessions-design.md` (goals 8 and 9).

## Global Constraints

- Tests never touch the real host or config: port 7878, `~/.iosway`, `~/.config/iosway`, `~/Library/LaunchAgents`, `~/.local/bin`. Use `startTestAgent()` (temp homes) and test hosts on 7979/7980.
- No back-compat shims: delete the active-PC rule, `force` and `in-use` outright, on both sides.
- No new npm packages or crates.
- `PROTOCOL` goes 4 → 5 in both `src/common.js` and `crates/core/src/version.rs`. `MIN_CLIENT_PROTOCOL` and `MIN_AGENT_PROTOCOL` go to 5 (no users; a 0.14 PC pairs again after updating).
- Stay out of `desktop/` font code. `desktop/src/gpu/home.rs` is touched only to delete the take-over button (Task 2).
- Commit after each task; messages end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. No push, no tag.
- Run `npm test` and `cargo test -p iosway-core -p iosway-cli` before each commit; `cargo check` in `desktop/` when Task 2 touches it.

## Review Focus

1. **Two PCs pair and connect at the same time:** neither gets disconnected (no 4003 close), and both can stream video and run apps. Test in Task 2.
2. **A run waiting for another project's build** shows the waiting step and starts by itself when the first build ends, even when the first build fails. Test in Task 3.
3. **A simulator one session still uses** is not shut down when another session's window stops watching it. Test in Task 3.
4. **A Metro port 18081 already taken** on the Mac (by another program) is skipped, and the next free port is used. Test in Task 4.
5. **`ioreg` fails or gives no UUID** (e.g. a broken fake or a VM): the host refuses to start with a clear error, it doesn't fall back to a random ID. Test in Task 1.

---

### Task 1: A fixed, readable host ID

**Files:**
- Create: `test/fakes/ioreg.js`
- Modify: `src/agent/state.js` (drop `agentId` from `loadAgentConfig`, add `hostId()`), `src/agent/server.js` (every `cfg.agentId` → the computed ID), `src/agent/cli.js` (`status` shows it grouped), `crates/core/src/macs.rs` or `crates/cli/src/cmd/macs.rs` (show it grouped)
- Test: `test/foundations.test.js` (or a new `test/host-id.test.js`), `crates/cli/src/cmd/macs.rs` tests

**Interfaces:**
- Produces: `hostIdFrom(uuid: string): string` (pure, 9 digits, no spaces) and `hostId(): Promise<string>` (cached per process) in `src/agent/state.js`; `formatHostId(id: string): string` → `"740 078 558"` in `src/agent/state.js`; `format_host_id(id: &str) -> String` in `crates/core/src/macs.rs`.

- [ ] **Step 1: Write the fake.** `test/fakes/ioreg.js` answers `ioreg -rd1 -c IOPlatformExpertDevice` with a block containing `"IOPlatformUUID" = "<state.platformUUID ?? '00000000-1111-2222-3333-444444444444'>"`; `state.platformUUID === null` prints the block without that line. Follow `scutil.js`'s pattern.
- [ ] **Step 2: Write the failing tests.**

```js
test('hostIdFrom: sha256("iosway-host-id:" + uuid), first 8 bytes big-endian mod 1e9, 9 digits', () => {
  const uuid = '00000000-1111-2222-3333-444444444444';
  const h = crypto.createHash('sha256').update(`iosway-host-id:${uuid}`).digest();
  assert.equal(hostIdFrom(uuid), (h.readBigUInt64BE(0) % 1_000_000_000n).toString().padStart(9, '0'));
  assert.match(hostIdFrom(uuid), /^\d{9}$/);
});
test('formatHostId groups by three', () => assert.equal(formatHostId('740078558'), '740 078 558'));
test('/health and /pair report the same agentId across a deleted IOSWAY_HOME', async () => { /* start agent, read /health agentId, rm -rf agent home, restart: equal, /^\d{9}$/ */ });
test('no IOPlatformUUID: serve exits with "Can\'t read this Mac\'s hardware ID (ioreg)"', ...);
```

Rust: `format_host_id("740078558") == "740 078 558"`; `iosway macs` lines include the grouped ID after the Mac's name.

- [ ] **Step 3: Run them; they fail** (`npm test`, `cargo test -p iosway-cli macs`).
- [ ] **Step 4: Implement.** `hostId()` reads the UUID through `macinfo.probe('ioreg', [...])` (so fakes apply) and throws the error above when it's missing; `serve` awaits it before listening, as it does `macName()`. Remove `agentId` from `agent.json` handling and its doc comment. `iwh status` prints `ID: 740 078 558`.
- [ ] **Step 5: Run `npm test` and `cargo test`; all pass.**
- [ ] **Step 6: Commit** `host: a fixed 9-digit host ID from the Mac's hardware UUID`.

### Task 2: Several PCs at once

**Files:**
- Modify: `src/agent/clients.js` (delete `active`, `claim`'s in-use/force path, `ensureActive`/`inUse`/`holderName`, 4003 replacement; `connected` in the status file becomes the list of connected PC names), `src/agent/pairing.js` and `src/agent/server.js` (`/pair` without `force`), `src/agent/live.js` (a viewer per PC, no single-PC assumption), `src/common.js` (`PROTOCOL = 5`, `MIN_CLIENT_PROTOCOL = 5`), `docs/protocol.md`
- Modify (client): `crates/core/src/version.rs` (`PROTOCOL = 5`, `MIN_AGENT_PROTOCOL = 5`), `crates/core/src/{error.rs,types.rs,pairing.rs,client.rs}` (delete the in-use error kind and `force`), `crates/cli/src/cmd/pair.rs` (delete `--force`), `desktop/src/gpu/home.rs` + `desktop/src/core/ui.rs` (delete the take-over button and its test `in_use_offers_take_over`)
- Test: `test/auth.test.js`, `test/pairing.test.js`, `crates/core/tests/protocol.rs`

**Interfaces:**
- Produces: `clients.connectedNames(): string[]`; `clients.authorize(client)` no longer throws in-use. `/info.pairedWith` is replaced by `connectedPcs: string[]`.

- [ ] **Step 1: Write the failing tests:** `two paired PCs hold /session and /live at once; neither is closed` (no 4003, both get frames from the fake idb); `the status file lists both PCs as connected`; `a second PC pairs with a code while the first is connected, and the first stays connected`. Delete the tests that assert 403/409 in-use and take-over.
- [ ] **Step 2: Run; they fail.**
- [ ] **Step 3: Implement** the deletions above. `track(socket, clientId)` keeps working per PC.
- [ ] **Step 4: Run `npm test`, `cargo test`, `cargo check` in `desktop/`; all pass.**
- [ ] **Step 5: Commit** `host: serve several PCs at once (protocol 5)`.

### Task 3: Per-project locks, one build at a time, per-simulator in use

**Files:**
- Modify: `src/agent/server.js` (replace `busy`/`claim(label)`), `src/agent/live.js` (idle shutdown asks `inUse(udid)` instead of the status file's `busy`), `src/agent/clean.js` (still refuses while anything runs)
- Create: `src/agent/locks.js`
- Test: `test/run.test.js`, `test/live-idle.test.js`, `test/clean.test.js`

**Interfaces:**
- Produces in `src/agent/locks.js`:
  - `projectLock(projectId: string, label: string): Promise<release>` — sync and run of one project take turns (waits, never 409).
  - `buildSlot(label: string, onWait: (holder: string) => void): Promise<release>` — one `recipe.build` at a time Mac-wide; `onWait` is called once if it has to wait.
  - `useDevice(udid: string): release` and `inUse(udid: string): boolean` — a count per simulator.
  - `activeLabels(): string[]` — written to the status file as `busy` (a string joined with ", ", or null), so `clean` and `doctor` keep working.
  - Every held lock keeps the Mac awake (`awake.hold`) as `claim` does today.

- [ ] **Step 1: Write the failing tests:**
  - `two runs of different projects: the second emits step "Waiting for the build of <project A> from <PC name>", then builds after A's build ends` (fake xcodebuild with a delay via fake state).
  - `the waiting run starts when the first build fails`.
  - `two syncs of different projects run at once; a sync of a project waits for that project's run` (no 409 anywhere).
  - `idle shutdown leaves a simulator running while a run uses it` (`useDevice` held during the run; replaces the host-wide busy check).
  - `clean refuses while a run is active` (status file `busy` non-empty).
- [ ] **Step 2: Run; they fail.**
- [ ] **Step 3: Implement `locks.js`** (promise chains per key; no polling), then use it: `syncManifest`/upload take `projectLock`; `/run` takes `projectLock` for the whole run, `useDevice(dev.udid)` once the device is resolved, and `buildSlot` only around `recipe.build(ctx)` with `onWait` → `step(\`Waiting for the build of ${holder}\`)`. Label: `"<project id> from <PC name>"`.
- [ ] **Step 4: Run `npm test`; all pass.**
- [ ] **Step 5: Commit** `host: per-project locks, one build at a time, simulators counted per use`.

### Task 4: Each session's Metro gets its own Mac port

**Files:**
- Modify: `src/agent/tunnel.js` (ports named `metro` get a Mac port from 18081 up), `crates/core/src/types.rs` (doc comment for `mac_port`), `docs/protocol.md` ("Tunnel")
- Test: `test/tunnel.test.js`, `crates/cli/tests/e2e.rs` only if a transcript changes

**Interfaces:**
- Consumes: the existing `ports` message (`{ port, pcPort, name: "metro" | "reverse" }`) and reply (`macPort`), which the client already uses for `devServerUrl` (`crates/cli/src/cmd/run.rs:299`).
- Produces: `METRO_BASE = 18081` exported from `tunnel.js`; for `name === 'metro'`, `macPort` = the lowest port ≥ `METRO_BASE` that no PC's port entry holds and that `listen` succeeds on (EADDRINUSE → try the next, up to `METRO_BASE + 99`, then the error "No free port for Metro on the Mac (18081–18180)."). A port keeps its `macPort` while it stays in the PC's wanted set. `reverse` ports are unchanged (`port + portOffset()`).

- [ ] **Step 1: Write the failing tests:** `two PCs each asking for metro 8081 get 18081 and 18082, and connections reach each PC's own server`; `18081 held by another program: metro gets 18082`; `a PC's second metro port (8082) gets the next free one`; `re-sending the same ports keeps the macPort`; `reverse 3000 still listens on 3000 (+offset)`.
- [ ] **Step 2: Run; they fail.**
- [ ] **Step 3: Implement** in `applyPorts`/`openPort`.
- [ ] **Step 4: Run `npm test` and `cargo test -p iosway-core tunnel`; all pass.** Check `crates/cli` run output still reads "Metro tunnel: localhost:18081 on the Mac → port 8081 on this PC".
- [ ] **Step 5: Commit** `host: a Mac port per Metro, so sessions never collide`.

### Task 5: Docs and the real-Mac check

**Files:**
- Modify: `docs/protocol.md` (protocol 5: no in-use, `connectedPcs`, Metro ports, the ID), `docs/guide/*` pages that mention "in use by", `--force` or one PC at a time, `TODO.md` (tick the M4 per-simulator item; note round 2 plan 1 done), `PROGRESS.md` (log entry at the top)

- [ ] **Step 1:** `grep -rn "in use by\|--force\|one PC at a time\|agentId" docs README.md` and update each hit that describes the old behaviour.
- [ ] **Step 2: Real-Mac check (maintainer present, not in CI):** this Mac runs the installed host on 7878; run the branch's host on 7979 with a temp `IOSWAY_HOME` and pair two client configs (two temp `IOSWAY_CLIENT_HOME`s) to it. Expected: both `iosway run ios` in two Expo apps on Metro 8081 and 8082 succeed at the same time, one shows "Waiting for the build of …" if both build, `iwh status` (pointed at 7979) shows the grouped ID and both PCs.
- [ ] **Step 3: Commit** `docs: protocol 5, several PCs per Mac`.
