import assert from 'node:assert/strict';
import fs from 'node:fs';
import { test } from 'node:test';
import { inputEvents } from '../src/agent/screen.js';
import { act, describe, find, idle, isErrorScreen, normalise } from '../src/agent/ui.js';

// The /ui routes' logic against captured idb_companion trees (test/fixtures/ax,
// from the M5 spike) and a fake device.

const fixture = (name) => fs.readFileSync(new URL(`./fixtures/ax/${name}.json`, import.meta.url), 'utf8');
const grpcError = (code, message) => Object.assign(new Error(message), { code, details: message });
const UNIMPLEMENTED = 12;

// A fake device: `json` is one tree, or a list read in turn (the last one repeats).
function fakeDevice({ json = fixture('settings-complete'), action, quiescence } = {}) {
  const calls = { info: [], action: [], input: [], accessibility: 0 };
  const reads = Array.isArray(json) ? [...json] : null;
  return {
    calls,
    async accessibilityInfo(req) {
      calls.info.push(req);
      return { json: reads ? (reads.length > 1 ? reads.shift() : reads[0]) : json };
    },
    async accessibilityAction(req) {
      calls.action.push(req);
      if (action) return action(req);
      throw grpcError(UNIMPLEMENTED, 'Method not found');
    },
    async quiescence(req, ms) {
      if (quiescence) return quiescence(req, ms);
      throw grpcError(UNIMPLEMENTED, 'Method not found');
    },
    async sendInput(ev) { calls.input.push(ev); },
    points: () => ({ width: 402, height: 874 }),
    async enableAccessibility() { calls.accessibility++; },
  };
}

const labels = (els) => els.map((e) => e.label);
const SETTINGS_BUTTONS = [
  'Apple Account, Sign in to access your iCloud data, the App Store, Apple services and more.',
  'General', 'Accessibility', 'Action Button', 'Apple Intelligence & Siri', 'Camera',
  'Home Screen & App Library', 'Search', 'StandBy', 'Screen Time',
];

// ---- normalise ----------------------------------------------------------------

test('LEGACY, NESTED and COMPLETE trees become the same flat list', () => {
  const complete = normalise(fixture('settings-complete'), { all: true });
  assert.deepEqual(normalise(fixture('settings-legacy'), { all: true }), complete);
  assert.deepEqual(normalise(fixture('settings-nested'), { all: true }), complete);
  assert.deepEqual(complete.find((e) => e.label === 'General'), {
    role: 'Button', label: 'General', value: null, id: 'com.apple.settings.general',
    frame: { x: 16, y: 304, width: 370, height: 56 }, enabled: true,
  });
});

test('only interactable elements unless all; never empty containers', () => {
  assert.deepEqual(labels(normalise(fixture('settings-legacy'))), SETTINGS_BUTTONS);
  const all = labels(normalise(fixture('settings-nested'), { all: true }));
  assert.ok(all.includes('Settings') && all.includes('Toolbar'), 'the heading and the toolbar are in "all"');
  assert.ok(!all.includes(null), 'no unlabelled containers');
  assert.equal(normalise(fixture('not-ready-complete'), { all: true }).length, 0);
});

test('XCTEST duplicates are dropped, and its native controls are kept', () => {
  const red = normalise(fixture('redbox-xctest-complete'), { all: true });
  assert.equal(red.filter((e) => e.label === 'Render Error').length, 1);
  assert.equal(red.filter((e) => e.label === 'Dismiss').length, 1);
  const launcher = normalise(fixture('dev-launcher-xctest-complete'));
  for (const l of ['Account', 'Home', 'Updates', 'Settings']) assert.ok(labels(launcher).includes(l), l);
  assert.equal(launcher.filter((e) => e.role === 'Slider').length, 1);
});

// ---- find -----------------------------------------------------------------------

test('find: exact label first, then a case-insensitive part of it; or by id', () => {
  const els = normalise(fixture('settings-complete'));
  assert.equal(find(els, { label: 'Search' }).label, 'Search');
  assert.equal(find(els, { label: 'home screen' }).label, 'Home Screen & App Library');
  assert.equal(find(els, { text: 'camera' }).label, 'Camera');
  assert.equal(find(els, { id: 'com.apple.settings.standBy' }).label, 'StandBy');
});

test('find prefers the interactable one when a text and a button share a label', () => {
  const els = normalise(fixture('dev-launcher-xctest-complete'), { all: true });
  assert.equal(find(els, { label: 'Enter URL manually' }).role, 'Button');
  assert.equal(find(els, { label: 'Account' }).role, 'Button');
});

test('find: two matches need an index; none lists what is there', () => {
  const del = (y) => ({ role: 'Button', label: 'Delete', value: null, id: null, frame: { x: 0, y, width: 100, height: 40 }, enabled: true });
  const els = [del(100), del(200), { ...del(300), label: 'Edit' }];
  assert.throws(() => find(els, { label: 'Delete' }), (err) => {
    assert.equal(err.status, 409);
    assert.equal(err.body.code, 'ambiguous');
    assert.deepEqual(err.body.matches.map((e) => e.frame.y), [100, 200]);
    assert.match(err.message, /2 elements labelled 'Delete'.*index/);
    return true;
  });
  assert.equal(find(els, { label: 'Delete', index: 1 }).frame.y, 200);
  assert.throws(() => find(els, { label: 'Sign in' }), (err) => {
    assert.equal(err.status, 404);
    assert.equal(err.body.code, 'not-found');
    assert.deepEqual(labels(err.body.visible), ['Delete', 'Delete', 'Edit']);
    assert.match(err.message, /No element labelled 'Sign in'\. Interactable elements now: 'Delete' \(button\)/);
    return true;
  });
});

// ---- the red screen ---------------------------------------------------------------

test('the Expo red screen is recognised, by either client', () => {
  const want = { title: 'Render Error', message: "Property 'undefinedThing' doesn't exist" };
  assert.deepEqual(isErrorScreen(normalise(fixture('redbox-default-complete'), { all: true })), want);
  assert.deepEqual(isErrorScreen(normalise(fixture('redbox-xctest-complete'), { all: true })), want);
  assert.equal(isErrorScreen(normalise(fixture('settings-complete'), { all: true })), null);
  assert.equal(isErrorScreen(normalise(fixture('dev-launcher-xctest-complete'), { all: true })), null);
});

// ---- describe ---------------------------------------------------------------------

test('describe asks for COMPLETE as XCTEST, and filters by match', async () => {
  const dev = fakeDevice();
  const res = await describe('UDID', {}, dev);
  assert.deepEqual(labels(res.elements), SETTINGS_BUTTONS);
  assert.equal(res.errorScreen, null);
  assert.equal(dev.calls.info[0].format, 'COMPLETE');
  assert.equal(dev.calls.info[0].client_type, 'CLIENT_TYPE_XCTEST');
  assert.deepEqual(labels((await describe('UDID', { match: 'scr' }, dev)).elements), ['Home Screen & App Library', 'Screen Time']);
  assert.ok(labels((await describe('UDID', { all: true }, dev)).elements).includes('Settings'));
});

test('describe falls back to a LEGACY answer from an older companion', async () => {
  const res = await describe('UDID', {}, fakeDevice({ json: fixture('settings-legacy') }));
  assert.deepEqual(labels(res.elements), SETTINGS_BUTTONS);
});

test('describe flags the red screen', async () => {
  const res = await describe('UDID', {}, fakeDevice({ json: fixture('redbox-xctest-complete') }));
  assert.deepEqual(res.errorScreen, { title: 'Render Error', message: "Property 'undefinedThing' doesn't exist" });
  assert.ok(labels(res.elements).includes('Dismiss'));
});

test('a root-only tree turns accessibility on and says to relaunch', async () => {
  const dev = fakeDevice({ json: fixture('not-ready-complete') });
  const res = await describe('UDID', {}, dev);
  assert.deepEqual(res.elements, []);
  assert.match(res.notReady, /relaunch it/);
  assert.equal(dev.calls.accessibility, 1);
  assert.equal((await describe('UDID', {}, fakeDevice())).notReady, undefined);
});

// ---- act --------------------------------------------------------------------------

test('tap by label uses the companion: a marker with depth 50', async () => {
  const dev = fakeDevice({ action: async () => ({}) });
  const res = await act('UDID', { action: 'tap', label: 'General' }, dev);
  assert.equal(res.ok, true);
  assert.equal(res.element.label, 'General');
  assert.deepEqual(dev.calls.action, [{ marker: 'General', match_key: 'LABEL', depth: 50, tap: {} }]);
  assert.deepEqual(dev.calls.input, []);
});

test('tap falls back to the frame centre when the companion cannot act', async () => {
  const dev = fakeDevice();
  await act('UDID', { action: 'tap', label: 'General' }, dev);
  assert.deepEqual(dev.calls.input, [{ kind: 'tap', nx: (16 + 185) / 402, ny: (304 + 28) / 874 }]);
});

test('a label the marker could also find elsewhere is tapped by its frame', async () => {
  // The dev launcher's "Account" is on a group and on the button inside it.
  const dev = fakeDevice({ json: fixture('dev-launcher-xctest-complete'), action: async () => ({}) });
  await act('UDID', { action: 'tap', label: 'Account' }, dev);
  assert.deepEqual(dev.calls.action, []);
  assert.deepEqual(dev.calls.input, [{ kind: 'tap', nx: (349 + 15) / 402, ny: (66 + 18) / 874 }]);
});

test('tap at a point, and ambiguous or missing labels are errors', async () => {
  const dev = fakeDevice();
  await act('UDID', { action: 'tap', x: 201, y: 437 }, dev);
  assert.deepEqual(dev.calls.input, [{ kind: 'tap', nx: 0.5, ny: 0.5 }]);
  await assert.rejects(act('UDID', { action: 'tap', label: 'Log out' }, dev), { status: 404 });
  await assert.rejects(act('UDID', { action: 'tap' }, dev), { status: 400 });
});

test('type taps the field first, then types', async () => {
  const dev = fakeDevice();
  await act('UDID', { action: 'type', label: 'Search', text: 'hi' }, dev);
  assert.deepEqual(dev.calls.input.map((e) => e.kind), ['tap', 'text']);
  assert.equal(dev.calls.input[1].text, 'hi');
});

test('scroll down swipes the finger up from the centre', async () => {
  const dev = fakeDevice();
  await act('UDID', { action: 'scroll', direction: 'down' }, dev);
  const [ev] = dev.calls.input;
  assert.equal(ev.kind, 'swipe');
  assert.deepEqual([ev.nx, ev.nx2], [0.5, 0.5]);
  assert.ok(ev.ny > ev.ny2, 'finger moves up');
});

test('longpress on a label presses its centre for 1 s', async () => {
  const dev = fakeDevice({ action: async () => ({}) });
  const res = await act('UDID', { action: 'longpress', label: 'General' }, dev);
  assert.equal(res.element.label, 'General');
  assert.deepEqual(dev.calls.action, [], 'never the companion\'s tap');
  const ev = { kind: 'longpress', nx: (16 + 185) / 402, ny: (304 + 28) / 874, ms: 1000 };
  assert.deepEqual(dev.calls.input, [ev]);
  // What the companion receives for it: down, a 1 s wait, up, at the centre.
  const [down, wait, up] = inputEvents(ev, { width: 402, height: 874 });
  assert.equal(down.press.action.touch.point.x, 201);
  assert.equal(down.press.action.touch.point.y, 332);
  assert.equal(down.press.direction, 'DOWN');
  assert.equal(wait.delay.duration, 1);
  assert.equal(up.press.direction, 'UP');
});

test('longpress seconds are clamped to 0.3-5', async () => {
  const dev = fakeDevice();
  await act('UDID', { action: 'longpress', x: 201, y: 437, seconds: 9 }, dev);
  await act('UDID', { action: 'longpress', x: 201, y: 437, seconds: 0.01 }, dev);
  assert.deepEqual(dev.calls.input.map((e) => e.ms), [5000, 300]);
});

test('longpress on a missing label is 404 not-found with the visible list', async () => {
  await assert.rejects(act('UDID', { action: 'longpress', label: 'Log out' }, fakeDevice()), (err) => {
    assert.equal(err.status, 404);
    assert.equal(err.body.code, 'not-found');
    assert.deepEqual(labels(err.body.visible), SETTINGS_BUTTONS);
    return true;
  });
  await assert.rejects(act('UDID', { action: 'longpress' }, fakeDevice()), { status: 400 });
});

// ---- idle -------------------------------------------------------------------------

test('idle without quiescence waits until two reads match', async () => {
  const dev = fakeDevice({ json: [fixture('not-ready-complete'), fixture('settings-complete'), fixture('settings-complete')] });
  const res = await idle('UDID', { timeoutMs: 5000 }, dev);
  assert.equal(res.ok, true);
  assert.deepEqual(labels(res.elements), SETTINGS_BUTTONS);
  assert.ok(dev.calls.info.length >= 3);
});

test('idle uses quiescence when the companion has it', async () => {
  let asked = null;
  const dev = fakeDevice({ quiescence: async (req, ms) => { asked = [req, ms]; return true; } });
  const res = await idle('UDID', { timeoutMs: 99999 }, dev);
  assert.equal(res.ok, true);
  assert.deepEqual(asked, [{ quiet_window_ms: 300 }, 30000]);
});

test('waiting for a label times out with what the screen showed', async () => {
  const res = await idle('UDID', { timeoutMs: 300, label: 'Log out' }, fakeDevice());
  assert.equal(res.ok, false);
  assert.ok(res.waitedMs >= 300);
  assert.deepEqual(labels(res.elements), SETTINGS_BUTTONS);
});

test('waiting for a label to appear or go', async () => {
  const dev = fakeDevice({ json: [fixture('settings-complete'), fixture('dev-launcher-xctest-complete')] });
  assert.equal((await idle('UDID', { timeoutMs: 3000, label: 'Updates' }, dev)).ok, true);
  assert.equal((await idle('UDID', { timeoutMs: 3000, label: 'Camera', gone: true }, dev)).ok, true);
});
