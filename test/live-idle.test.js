import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { startTestAgent } from './helpers/agent.js';

// A simulator the host booted for a window is shut down once no window has
// watched it for the idle delay; one that was already running is left alone.
// The fake idb_companion boots but can't serve the live view, so each window
// here gets its "fatal" and is closed by the host, as a PC window would close.

const IDLE_MS = 300;
const RT = 'com.apple.CoreSimulator.SimRuntime.iOS-26-0';
const udid = (n) => `AAAAAAAA-0000-4000-8000-00000000000${n}`;
const devices = [1, 2, 3, 4, 5].map((n) => ({ udid: udid(n), name: `iPhone T${n}`, state: n === 2 ? 'Booted' : 'Shutdown', isAvailable: true }));

let agent;
let live;
let locks;

before(async () => {
  const state = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'iosway-idle-')), 'fake-state.json');
  fs.writeFileSync(state, JSON.stringify({ devices: { [RT]: devices } }));
  agent = await startTestAgent({ env: { IOSWAY_LIVE_IDLE_MS: String(IDLE_MS), IOSWAY_FAKE_STATE: state } });
  live = await import('../src/agent/live.js');
  locks = await import('../src/agent/locks.js');
});
after(() => agent?.stop());

// A window's websocket. stays: the host's close() doesn't end it (a window that keeps watching).
function fakeWs({ stays = false } = {}) {
  const ws = new EventEmitter();
  ws.readyState = 1;
  ws.sent = [];
  ws.send = (text) => ws.sent.push(JSON.parse(text));
  ws.close = () => { if (!stays) ws.leave(); };
  ws.leave = () => {
    if (ws.readyState !== 1) return;
    ws.readyState = 3;
    ws.emit('close');
  };
  return ws;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const shutdowns = (n) => agent.fakeCalls().filter((c) => c.cmd === 'xcrun' && c.args[1] === 'shutdown' && c.args[2] === udid(n));
const boots = (n) => agent.fakeCalls().filter((c) => c.cmd === 'xcrun' && c.args[1] === 'boot' && c.args[2] === udid(n));

test('a simulator booted for a window is shut down once the last window is gone', async () => {
  await live.attachViewer(fakeWs(), { device: udid(1) });
  assert.equal(boots(1).length, 1);
  await sleep(IDLE_MS + 500);
  assert.equal(shutdowns(1).length, 1);
});

test('a simulator that was already running is left alone', async () => {
  await live.attachViewer(fakeWs(), { device: udid(2) });
  assert.equal(boots(2).length, 0);
  await sleep(IDLE_MS + 500);
  assert.equal(shutdowns(2).length, 0);
});

test('a window that joins within the delay keeps it up, and it still goes when that one leaves', async () => {
  await live.attachViewer(fakeWs(), { device: udid(3) });
  const second = fakeWs({ stays: true });
  await live.attachViewer(second, { device: udid(3) });
  await sleep(IDLE_MS + 500);
  assert.equal(shutdowns(3).length, 0);
  second.leave();
  await sleep(IDLE_MS + 500);
  assert.equal(shutdowns(3).length, 1);
});

test('a simulator a run uses is left running; another one still goes', async () => {
  const release = locks.useDevice(udid(4));
  try {
    await live.attachViewer(fakeWs(), { device: udid(4) });
    await live.attachViewer(fakeWs(), { device: udid(5) });
    await sleep(IDLE_MS + 500);
    assert.equal(shutdowns(4).length, 0, 'in use by a run');
    assert.equal(shutdowns(5).length, 1, 'a run on another simulator does not keep this one up');
  } finally {
    release();
  }
});
