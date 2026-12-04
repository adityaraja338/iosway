import grpc from '@grpc/grpc-js';
import { HttpError } from './clients.js';
import * as live from './live.js';
import * as screen from './screen.js';
import * as sim from './sim.js';

// The screen as text, and acting on it by label, for agents (POST /ui/describe,
// /ui/action, /ui/idle; protocol 3). Reads go through idb_companion's
// accessibility_info; what an older companion lacks is done here instead (the
// M5 spike, docs/superpowers/plans/2026-12-04-m5-agent-mcp.md, "Spike results").
//
// Element = { role, label, value, id, frame: { x, y, width, height }, enabled }, in points.
//
// `device` is what these need from a simulator; liveDevice() makes the real one,
// tests pass a fake: { accessibilityInfo(req), accessibilityAction(req),
// quiescence(req, ms) -> quiet?, sendInput(ev), points(), enableAccessibility() }.

const log = (msg) => console.log(`[${new Date().toISOString()}] ui: ${msg}`);
const UNIMPLEMENTED = grpc.status.UNIMPLEMENTED;
const POLL_MS = 250;
const NOT_READY = 'The app was started before accessibility was on; relaunch it (run_app or reload_app).';

// What an agent can act on. GenericElement: React Native pressables without a role.
const INTERACTIVE = new Set([
  'Button', 'Link', 'TextField', 'SecureTextField', 'SearchField', 'TextView', 'Switch', 'Toggle',
  'Slider', 'RadioButton', 'CheckBox', 'Cell', 'Tab', 'SegmentedControl', 'PickerWheel', 'Stepper',
  'Key', 'MenuItem', 'GenericElement',
]);
export const isInteractable = (e) => INTERACTIVE.has(e.role);

// ---- normalise --------------------------------------------------------------------

const round = (v) => Math.round(Number(v) * 100) / 100;

// The top-level elements of any format: COMPLETE is { elements, screen, ... },
// LEGACY and NESTED are arrays (an older companion answers a COMPLETE request so).
const rootsOf = (json) => {
  const doc = typeof json === 'string' ? JSON.parse(json) : json;
  return Array.isArray(doc) ? doc : doc?.elements || [];
};
const flatten = (list, out = []) => {
  for (const e of list) {
    out.push(e);
    if (Array.isArray(e.children)) flatten(e.children, out);
  }
  return out;
};

function frameOf(e) {
  let f = e.frame;
  if (!f && typeof e.AXFrame === 'string') { // LEGACY "{{x, y}, {w, h}}"
    const [x, y, width, height] = (e.AXFrame.match(/-?[\d.]+(?:e-?\d+)?/g) || []).map(Number);
    f = { x, y, width, height };
  }
  return { x: round(f?.x ?? 0), y: round(f?.y ?? 0), width: round(f?.width ?? 0), height: round(f?.height ?? 0) };
}

function toElement(e) {
  return {
    role: e.type ?? e.role?.replace(/^AX/, '') ?? null,
    label: e.label ?? e.AXLabel ?? null,
    value: e.value ?? e.AXValue ?? null,
    id: e.identifier ?? e.AXUniqueId ?? null,
    frame: frameOf(e),
    enabled: e.enabled !== false,
  };
}

// Any format's tree -> a flat Element[]: interactable elements only unless `all`,
// never empty containers, and each element once (the XCTEST client repeats some).
export function normalise(json, { all = false } = {}) {
  const seen = new Set();
  const out = [];
  for (const raw of flatten(rootsOf(json))) {
    const e = toElement(raw);
    if (e.label == null && e.id == null && e.value == null) continue;
    if (!all && !isInteractable(e)) continue;
    const key = JSON.stringify([e.role, e.label, e.frame]);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(e);
  }
  return out;
}

// ---- find ----------------------------------------------------------------------------

const has = (v, q) => v != null && String(v).toLowerCase().includes(q);

// Elements matching { label | id | text }: an id exactly; a label exactly, else
// as a case-insensitive part of one; text the same over labels and values.
function matching(elements, { label, id, text }) {
  if (id != null) return elements.filter((e) => e.id === id);
  const want = label ?? text;
  const exact = elements.filter((e) => e.label === want);
  if (exact.length) return exact;
  const q = String(want).toLowerCase();
  return elements.filter((e) => has(e.label, q) || (label == null && has(e.value, q)));
}

const describeOne = (e, withFrame) => {
  const f = e.frame;
  return `'${e.label ?? e.id ?? e.value}' (${String(e.role).toLowerCase()}${withFrame ? ` at ${f.x},${f.y} ${f.width}x${f.height}` : ''})`;
};
const listOf = (els, withFrame = false) => {
  const shown = els.slice(0, 30).map((e) => describeOne(e, withFrame)).join(', ');
  return els.length > 30 ? `${shown}, …` : shown || 'none';
};

// The one element a request means, or an HttpError: 400 without a target,
// 404 not found (with the visible interactable elements), 409 ambiguous.
export function find(elements, { label, id, text, index } = {}) {
  if ((label ?? id ?? text ?? '') === '') throw new HttpError(400, 'Give a label, id or text');
  const what = id != null ? `with id '${id}'` : `labelled '${label ?? text}'`;
  let matches = matching(elements, { label, id, text });
  const usable = matches.filter(isInteractable);
  if (usable.length) matches = usable; // a button over the text inside it
  const visible = elements.filter(isInteractable);
  const notFound = (msg) => new HttpError(404, `${msg}. Interactable elements now: ${listOf(visible)}`, { code: 'not-found', visible });
  if (index != null) {
    const el = matches[Number(index)];
    if (!el) throw notFound(`No element ${what} at index ${index} (${matches.length} found)`);
    return el;
  }
  if (matches.length === 1) return matches[0];
  if (!matches.length) throw notFound(`No element ${what}`);
  throw new HttpError(409, `${matches.length} elements ${what}: ${listOf(matches, true)}. Pass index (0-${matches.length - 1}) to pick one.`, { code: 'ambiguous', matches });
}

// ---- the red screen -----------------------------------------------------------------

// Expo's red error screen: a "Log N of M" text and a Dismiss button; its title
// and message are the two texts after "Log N of M".
export function isErrorScreen(elements) {
  const at = elements.findIndex((e) => /^Log \d+ of \d+$/.test(e.label ?? ''));
  if (at < 0 || !elements.some((e) => e.label === 'Dismiss')) return null;
  const [title = null, message = null] = elements.slice(at + 1).filter((e) => e.role === 'StaticText' && e.label).map((e) => e.label);
  return { title, message };
}

// ---- the device -----------------------------------------------------------------------

export async function liveDevice(udid) {
  if (!(await live.findCompanion())) {
    throw new HttpError(503, 'idb_companion isn\'t installed on the Mac: run "iwh setup --only idb-companion" on the Mac', { code: 'no-idb-companion' });
  }
  const { client } = await live.companionFor(udid);
  const call = (method, req, ms = 15000) => new Promise((resolve, reject) => {
    client[method](req, { deadline: Date.now() + ms }, (err, res) => (err ? reject(err) : resolve(res)));
  });
  return {
    accessibilityInfo: (req) => call('accessibility_info', req),
    accessibilityAction: (req) => call('accessibility_action', req),
    // A stream of states (SETTLING, QUIET, ...): read until QUIET or the time is up.
    quiescence: (req, ms) => new Promise((resolve, reject) => {
      const stream = client.accessibility_quiescence(req);
      let settled = false;
      const finish = (fn, v) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        fn(v);
        stream.cancel(); // its CANCELLED error lands after `settled`
      };
      const timer = setTimeout(() => finish(resolve, false), ms);
      stream.on('data', (r) => {
        if (r.state?.state === 'QUIET') finish(resolve, true);
        else if (r.target_exited) finish(resolve, false);
      });
      stream.on('error', (err) => finish(reject, err));
      stream.on('end', () => finish(resolve, false));
    }),
    sendInput: (ev) => screen.sendInput(udid, ev),
    points: () => screen.screenPoints(udid),
    enableAccessibility: () => sim.enableAccessibility(udid),
  };
}

// One read of the whole screen. A root-only tree means the app's accessibility
// isn't on (or the app is still starting).
async function read(device) {
  const res = await device.accessibilityInfo({ format: 'COMPLETE', client_type: 'CLIENT_TYPE_XCTEST' });
  const rootOnly = flatten(rootsOf(res.json)).length <= 1;
  return { full: normalise(res.json, { all: true }), rootOnly };
}

// ---- describe -------------------------------------------------------------------------

export async function describe(udid, { all = false, match } = {}, device = null) {
  device ??= await liveDevice(udid);
  const { full, rootOnly } = await read(device);
  if (rootOnly) {
    await device.enableAccessibility();
    return { elements: [], errorScreen: null, notReady: NOT_READY };
  }
  let elements = all ? full : full.filter(isInteractable);
  if (match) {
    const q = String(match).toLowerCase();
    elements = elements.filter((e) => has(e.label, q) || has(e.value, q) || has(e.id, q));
  }
  return { elements, errorScreen: isErrorScreen(full) };
}

// ---- act --------------------------------------------------------------------------------

async function send(device, ev) {
  try { screen.checkInput(ev); } catch (err) { throw new HttpError(400, err.message); }
  await device.sendInput(ev);
}

// The companion taps the first element whose label contains the marker, so it's
// used only when that can only be this element; else the tap is at its centre.
async function markerTap(device, el, full) {
  if (!el.label || full.filter((e) => e.label?.includes(el.label)).length !== 1) return false;
  try {
    await device.accessibilityAction({ marker: el.label, match_key: 'LABEL', depth: 50, tap: {} });
    return true;
  } catch (err) {
    if (err.code !== UNIMPLEMENTED) log(`tap by label '${el.label}' failed (${err.details || err.message}); tapping its centre`);
    return false;
  }
}

const STEP = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
const OPPOSITE = { up: 'down', down: 'up', left: 'right', right: 'left' };

// tap | longpress | type | scroll | swipe, at an element (label, id or text, +
// index) or a point (x, y, in points). longpress holds for `seconds` (default 1,
// 0.3 to 5). scroll's direction is where the content goes (down shows what's
// below); swipe's is where the finger goes. amount: a fraction of the screen.
export async function act(udid, req = {}, device = null) {
  const { action } = req;
  if (!['tap', 'longpress', 'type', 'scroll', 'swipe'].includes(action)) throw new HttpError(400, 'action must be tap, longpress, type, scroll or swipe');
  device ??= await liveDevice(udid);
  // For type, text is what to type, not a target.
  const target = { label: req.label, id: req.id, text: action === 'type' ? undefined : req.text, index: req.index };
  let element = null;
  let full = null;
  if (target.label != null || target.id != null || target.text != null) {
    full = (await read(device)).full;
    element = find(full, target);
  }
  const pts = device.points();
  const f = element?.frame;
  const centre = f ? [f.x + f.width / 2, f.y + f.height / 2]
    : req.x != null && req.y != null ? [Number(req.x), Number(req.y)] : null;
  const tapCentre = async () => {
    if (!(element && await markerTap(device, element, full))) {
      await send(device, { kind: 'tap', nx: centre[0] / pts.width, ny: centre[1] / pts.height });
    }
  };
  switch (action) {
    case 'tap':
      if (!centre) throw new HttpError(400, 'tap needs a label, id or text, or x and y');
      await tapCentre();
      break;
    case 'longpress': {
      if (!centre) throw new HttpError(400, 'longpress needs a label, id or text, or x and y');
      const ms = Math.round(Math.min(5, Math.max(0.3, Number(req.seconds ?? 1) || 1)) * 1000);
      await send(device, { kind: 'longpress', nx: centre[0] / pts.width, ny: centre[1] / pts.height, ms });
      break;
    }
    case 'type':
      if (typeof req.text !== 'string' || !req.text) throw new HttpError(400, 'type needs text');
      if (centre) await tapCentre();
      await send(device, { kind: 'text', text: req.text });
      break;
    default: { // scroll, swipe
      if (!STEP[req.direction]) throw new HttpError(400, 'direction must be up, down, left or right');
      const [dx, dy] = STEP[action === 'swipe' ? req.direction : OPPOSITE[req.direction]];
      const amount = Math.min(0.9, Math.max(0.1, Number(req.amount) || 0.5));
      const [x, y] = centre || [pts.width / 2, pts.height / 2];
      const hx = (dx * amount * pts.width) / 2;
      const hy = (dy * amount * pts.height) / 2;
      await send(device, {
        kind: 'swipe', nx: (x - hx) / pts.width, ny: (y - hy) / pts.height, nx2: (x + hx) / pts.width, ny2: (y + hy) / pts.height,
      });
    }
  }
  return element ? { ok: true, element } : { ok: true };
}

// ---- idle -------------------------------------------------------------------------------

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Waits until an element with `label`/`text` is there (or `gone`), or, with
// neither, until the app is quiet: quiescence where the companion has it, else
// until two reads in a row match. Returns what the screen showed last.
export async function idle(udid, { timeoutMs, label, text, gone = false } = {}, device = null) {
  device ??= await liveDevice(udid);
  const limit = Math.min(30000, Math.max(0, Number(timeoutMs ?? 5000) || 0));
  const start = Date.now();
  const done = (ok, full) => ({ ok, waitedMs: Date.now() - start, elements: full.filter(isInteractable) });

  if (label == null && text == null) {
    let quiet = null;
    try {
      quiet = await device.quiescence({ quiet_window_ms: 300 }, limit);
    } catch (err) {
      if (err.code !== UNIMPLEMENTED) log(`quiescence failed (${err.details || err.message}); comparing reads instead`);
    }
    if (quiet !== null) return done(quiet, (await read(device)).full);
    let prev = null;
    while (true) {
      const { full } = await read(device);
      const key = JSON.stringify(full);
      if (key === prev) return done(true, full);
      prev = key;
      if (Date.now() - start >= limit) return done(false, full);
      await sleep(Math.min(POLL_MS, limit - (Date.now() - start)));
    }
  }

  while (true) {
    const { full } = await read(device);
    if (!!matching(full, { label, text }).length !== !!gone) return done(true, full);
    if (Date.now() - start >= limit) return done(false, full);
    await sleep(Math.min(POLL_MS, limit - (Date.now() - start)));
  }
}
