import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LiveSession } from '../src/agent/live.js';

// The app pauses /live for a session in a background tab and resumes it when the
// tab is shown again, without reconnecting.

function viewer() {
  const sent = [];
  return { sent, ws: { readyState: 1, bufferedAmount: 0, send: (m) => sent.push(m) }, needsKey: false };
}
const frame = (key, byte) => Buffer.from([key ? 1 : 0, byte]);

test('a paused viewer gets no frames; the other still does', () => {
  const s = new LiveSession('UDID-1', 'iPhone 17');
  const a = viewer(); const b = viewer();
  s.viewers.add(a); s.viewers.add(b);
  s.handleInput(a, { t: 'pause' });
  s.onFrame(Buffer.from([0xaa]), true);
  s.onFrame(Buffer.from([0xbb]), false);
  assert.equal(a.sent.length, 0);
  assert.equal(b.sent.length, 2);
  assert.equal(s.viewers.size, 2); // still watching: no idle shutdown
});

test('a paused viewer still gets text messages', () => {
  const s = new LiveSession('UDID-1', 'iPhone 17');
  const a = viewer();
  s.viewers.add(a);
  s.handleInput(a, { t: 'pause' });
  s.broadcast({ t: 'warn', msg: 'hi' });
  assert.deepEqual(a.sent, [JSON.stringify({ t: 'warn', msg: 'hi' })]);
});

test('resume replays the GOP from the last keyframe at once, then live frames', () => {
  const s = new LiveSession('UDID-1', 'iPhone 17');
  const a = viewer();
  s.viewers.add(a);
  s.handleInput(a, { t: 'pause' });
  s.onFrame(Buffer.from([0xaa]), true);
  s.onFrame(Buffer.from([0xbb]), false);
  assert.equal(a.sent.length, 0);
  s.handleInput(a, { t: 'resume' });
  assert.deepEqual(a.sent, [frame(true, 0xaa), frame(false, 0xbb)]);
  s.onFrame(Buffer.from([0xcc]), false);
  assert.equal(a.sent.length, 3);
  assert.deepEqual(a.sent[2], frame(false, 0xcc));
});

test('resume before any keyframe waits for the next keyframe', () => {
  const s = new LiveSession('UDID-1', 'iPhone 17');
  const a = viewer();
  s.viewers.add(a);
  s.handleInput(a, { t: 'pause' });
  s.handleInput(a, { t: 'resume' });
  assert.equal(a.needsKey, true);
  s.onFrame(Buffer.from([0xbb]), false);
  assert.equal(a.sent.length, 0);
  s.onFrame(Buffer.from([0xaa]), true);
  assert.deepEqual(a.sent, [frame(true, 0xaa)]);
});

test('pause and resume are known messages (no "Unknown message")', () => {
  const s = new LiveSession('UDID-1', 'iPhone 17');
  const a = viewer();
  s.viewers.add(a);
  assert.doesNotThrow(() => s.handleInput(a, { t: 'pause' }));
  assert.doesNotThrow(() => s.handleInput(a, { t: 'resume' }));
});
