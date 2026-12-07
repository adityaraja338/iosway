import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import WebSocket from 'ws';
import { pcHeaders, startTestAgent } from './helpers/agent.js';

// One PC per simulator: while one PC's /live viewers watch a simulator, another
// PC's /live is closed with 4010, its /stream answers 409, and its /devices marks
// the simulator inUseBy. The fake idb_companion can't serve video, so a viewer
// that should stay is a fake websocket that ignores the host's close.

const RT = 'com.apple.CoreSimulator.SimRuntime.iOS-26-0';
const udid = (n) => `BBBBBBBB-0000-4000-8000-00000000000${n}`;
const devices = [1, 2, 3, 4].map((n) => ({ udid: udid(n), name: `iPhone O${n}`, state: 'Booted', isAvailable: true }));

let agent;
let live;
let a;
let b;

before(async () => {
  const state = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'iosway-owner-')), 'fake-state.json');
  fs.writeFileSync(state, JSON.stringify({ devices: { [RT]: devices } }));
  agent = await startTestAgent({ env: { IOSWAY_LIVE_IDLE_MS: '300', IOSWAY_FAKE_STATE: state } });
  live = await import('../src/agent/live.js');
  a = (await agent.pairWithCode({ name: 'OWNER-A' })).cfg;
  b = (await agent.pairWithCode({ name: 'OWNER-B' })).cfg;
});
after(() => agent?.stop());

const pc = (cfg) => ({ id: cfg.clientId, name: cfg.name });

// A window's websocket that stays open until leave(); records how the host closed it.
function fakeWs() {
  const ws = new EventEmitter();
  ws.readyState = 1;
  ws.sent = [];
  ws.send = (text) => ws.sent.push(JSON.parse(text));
  ws.close = (code, reason) => { ws.closedWith ??= { code, reason }; };
  ws.leave = () => {
    if (ws.readyState !== 1) return;
    ws.readyState = 3;
    ws.emit('close');
  };
  return ws;
}

const viewers = (n) => live.liveStatus().find((s) => s.udid === udid(n))?.viewers ?? 0;

test('a second PC is refused with 4010 and the reason; nothing is added', async () => {
  const first = fakeWs();
  await live.attachViewer(first, { device: udid(1), client: pc(a) });
  const second = fakeWs();
  await live.attachViewer(second, { device: udid(1), client: pc(b) });
  assert.deepEqual(second.closedWith, { code: 4010, reason: 'iPhone O1 is in use by OWNER-A.' });
  assert.deepEqual(second.sent, []);
  assert.equal(viewers(1), 1);
  first.leave();
});

test('the same PC twice (a tab and a pop-out) is allowed', async () => {
  const tab = fakeWs();
  const popOut = fakeWs();
  await live.attachViewer(tab, { device: udid(2), client: pc(a) });
  await live.attachViewer(popOut, { device: udid(2), client: pc(a) });
  assert.notEqual(popOut.closedWith?.code, 4010);
  assert.equal(viewers(2), 2);
  tab.leave();
  popOut.leave();
});

test('a paused viewer still holds it; once the first PC\'s viewers close, the second PC attaches', async () => {
  const first = fakeWs();
  await live.attachViewer(first, { device: udid(3), client: pc(a) });
  first.emit('message', Buffer.from(JSON.stringify({ t: 'pause' })), false);
  const refused = fakeWs();
  await live.attachViewer(refused, { device: udid(3), client: pc(b) });
  assert.equal(refused.closedWith?.code, 4010);
  first.leave();
  const second = fakeWs();
  await live.attachViewer(second, { device: udid(3), client: pc(b) });
  assert.notEqual(second.closedWith?.code, 4010);
  assert.equal(viewers(3), 1);
  second.leave();
});

test('/devices has inUseBy only for the other PC, and /stream refuses the other PC', async () => {
  const first = fakeWs();
  await live.attachViewer(first, { device: udid(4), client: pc(a) });
  const forA = (await agent.as(a, 'GET', '/devices')).body.devices.find((d) => d.udid === udid(4));
  const forB = (await agent.as(b, 'GET', '/devices')).body.devices.find((d) => d.udid === udid(4));
  assert.equal(forA.inUseBy, undefined);
  assert.equal(forB.inUseBy, 'OWNER-A');
  const others = (await agent.as(b, 'GET', '/devices')).body.devices.filter((d) => d.udid !== udid(4));
  assert.ok(others.every((d) => !('inUseBy' in d)));
  const stream = await agent.as(b, 'GET', `/stream?device=${udid(4)}`);
  assert.equal(stream.status, 409);
  assert.equal(stream.body.error, 'iPhone O4 is in use by OWNER-A.');
  first.leave();
});

test('over the wire: the second PC\'s /live closes with 4010 and the reason', async () => {
  const first = fakeWs();
  await live.attachViewer(first, { device: udid(1), client: pc(a) });
  const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/live?device=${udid(1)}`, { headers: pcHeaders(b, '5') });
  const [code, reason] = await new Promise((resolve) => ws.on('close', (c, r) => resolve([c, r.toString()])));
  assert.equal(code, 4010);
  assert.equal(reason, 'iPhone O1 is in use by OWNER-A.');
  first.leave();
});
