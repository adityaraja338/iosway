import assert from 'node:assert/strict';
import { test } from 'node:test';
import { checkInput, inputEvents } from '../src/agent/screen.js';

// POST /input events become idb_companion HID events (as /live sends them).
const pts = { width: 400, height: 800 };
const touch = (e) => e.press?.action?.touch && [e.press.action.touch.point.x, e.press.action.touch.point.y, e.press.direction];
const key = (e) => e.press?.action?.key && [e.press.action.key.keycode, e.press.direction];

test('a tap is a touch down and up at the point', () => {
  const ev = { kind: 'tap', nx: 0.5, ny: 0.25 };
  checkInput(ev);
  assert.deepEqual(inputEvents(ev, pts).map(touch), [[200, 200, 'DOWN'], [200, 200, 'UP']]);
});

test('a long press holds for its time, clamped to 0.3 to 5 s', () => {
  const [, hold] = inputEvents({ kind: 'longpress', nx: 0, ny: 1, ms: 50 }, pts);
  assert.deepEqual(hold, { delay: { duration: 0.3 } });
  assert.deepEqual(inputEvents({ kind: 'longpress', nx: 0, ny: 1 }, pts)[1], { delay: { duration: 0.8 } });
});

test('a swipe moves in steps from start to end within its duration', () => {
  const events = inputEvents({ kind: 'swipe', nx: 0, ny: 0, nx2: 1, ny2: 0.5, ms: 500 }, pts);
  const touches = events.map(touch).filter(Boolean);
  assert.deepEqual(touches[0], [0, 0, 'DOWN']);
  assert.deepEqual(touches.at(-1), [400, 400, 'UP']);
  assert.equal(touches.length, 12);
  const total = events.filter((e) => e.delay).reduce((s, e) => s + e.delay.duration, 0);
  assert.ok(Math.abs(total - 0.5) < 1e-9, `swipe takes ${total}s`);
});

test('points are clamped to the screen', () => {
  assert.deepEqual(inputEvents({ kind: 'tap', nx: -1, ny: 2 }, pts).map(touch)[0], [0, 800, 'DOWN']);
});

test('buttons map to the companion names', () => {
  const [down, up] = inputEvents({ kind: 'button', button: 'side-button' }, pts);
  assert.deepEqual(down, { press: { action: { button: { button: 'SIDE_BUTTON' } }, direction: 'DOWN' } });
  assert.equal(up.press.direction, 'UP');
  assert.throws(() => checkInput({ kind: 'button', button: 'volume' }), /Unknown button "volume"/);
});

test('text is typed as US key presses, with shift for capitals', () => {
  const ev = { kind: 'text', text: 'Hi\r\n' };
  checkInput(ev);
  assert.deepEqual(inputEvents(ev, pts).map(key), [
    [225, 'DOWN'], [11, 'DOWN'], [11, 'UP'], [225, 'UP'], // H
    [12, 'DOWN'], [12, 'UP'], // i
    [40, 'DOWN'], [40, 'UP'], // \r\n as one Return
  ]);
});

test('bad input is refused before anything is sent', () => {
  assert.throws(() => checkInput({ kind: 'text', text: '' }), /1 to 2000 characters/);
  assert.throws(() => checkInput({ kind: 'text', text: 'café' }), /"é" can't be typed on a US keyboard/);
  assert.throws(() => checkInput({ kind: 'key', key: 300 }), /HID keycode/);
  assert.throws(() => checkInput({ kind: 'wave' }), /Unknown input "wave"/);
  checkInput({ kind: 'key', key: 41 });
  assert.deepEqual(inputEvents({ kind: 'key', key: 41 }, pts).map(key), [[41, 'DOWN'], [41, 'UP']]);
});
