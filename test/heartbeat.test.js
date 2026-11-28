// heartbeat() in src/common.js with mocked timers: a silent peer is dropped after
// HEARTBEAT_TIMEOUT_MS, but not when the timer itself fired late (this process froze).
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { test } from 'node:test';
import { HEARTBEAT_MS, HEARTBEAT_TIMEOUT_MS, heartbeat } from '../src/common.js';

function fakeWs() {
  const ws = new EventEmitter();
  Object.assign(ws, { readyState: 1, pings: 0, terminated: false });
  ws.ping = () => { ws.pings++; };
  ws.terminate = () => { ws.terminated = true; ws.readyState = 3; ws.emit('close'); };
  return ws;
}

// One interval at a time: a single big tick() runs every due callback with the
// clock already at the end.
const advance = (t, ms) => { for (let i = 0; i < ms; i += HEARTBEAT_MS) t.mock.timers.tick(HEARTBEAT_MS); };

test('a peer silent past the timeout is dropped when the timer runs on time', (t) => {
  t.mock.timers.enable({ apis: ['setInterval', 'Date'] });
  const ws = fakeWs();
  let dead = 0;
  heartbeat(ws, { onDead: () => dead++ });
  advance(t, HEARTBEAT_TIMEOUT_MS);
  assert.equal(dead, 0);
  assert.ok(ws.pings > 0);
  advance(t, HEARTBEAT_MS);
  assert.equal(dead, 1);
  assert.ok(ws.terminated);
});

test('a late tick (this process froze) does not call the peer dead', (t) => {
  t.mock.timers.enable({ apis: ['setInterval', 'Date'] });
  const ws = fakeWs();
  let dead = 0;
  heartbeat(ws, { onDead: () => dead++ });
  // Frozen for longer than the timeout: the clock moves, the timer doesn't fire...
  t.mock.timers.setTime(Date.now() + HEARTBEAT_TIMEOUT_MS + 5000);
  // ...then it fires once, late.
  t.mock.timers.tick(HEARTBEAT_MS);
  assert.equal(dead, 0);
  assert.ok(!ws.terminated);
  // The peer's queued pong is read, and it stays alive from there.
  ws.emit('pong');
  advance(t, HEARTBEAT_TIMEOUT_MS - HEARTBEAT_MS);
  assert.equal(dead, 0);
  // Still silent a full timeout after waking: dropped.
  advance(t, 2 * HEARTBEAT_MS);
  assert.equal(dead, 1);
});
