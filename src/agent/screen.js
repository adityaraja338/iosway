import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { run } from './exec.js';
import * as live from './live.js';

// The fallback view (GET /stream, POST /input), for when the window can't use
// /live: simctl screenshots of the simulator's own display (not the Mac's
// screen), shared by every viewer of that device, at a few frames per second.
// Its input goes through idb_companion's HID service, as /live's does.

// ---- JPEG helpers ----------------------------------------------------------

// Finds where the JPEG starting at `start` ends, by walking its structure.
// A plain search for the first FF D9 marker isn't enough: frames can carry an
// embedded thumbnail (EXIF) with its own end marker.
// Returns the end offset, -1 if more data is needed, or -2 if it's not valid.
export function findJpegEnd(buf, start) {
  let i = start + 2;
  while (true) {
    if (i + 1 >= buf.length) return -1;
    if (buf[i] !== 0xff) return -2;
    let m = buf[i + 1];
    if (m === 0xff) { i++; continue; } // fill byte
    if (m === 0xd9) return i + 2; // end of image
    if ((m >= 0xd0 && m <= 0xd7) || m === 0x01) { i += 2; continue; } // no length
    if (i + 3 >= buf.length) return -1;
    const len = (buf[i + 2] << 8) | buf[i + 3];
    if (len < 2) return -2;
    if (m !== 0xda) { i += 2 + len; continue; } // skip the whole segment, thumbnails included
    // Start of scan: compressed data runs until the next real marker.
    let j = i + 2 + len;
    while (true) {
      j = buf.indexOf(0xff, j);
      if (j < 0 || j + 1 >= buf.length) return -1;
      m = buf[j + 1];
      if (m === 0x00 || (m >= 0xd0 && m <= 0xd7)) { j += 2; continue; } // stuffed byte or restart
      if (m === 0xff) { j++; continue; }
      break;
    }
    i = j; // EOI, or another segment in progressive JPEGs
  }
}

const SOI = Buffer.from([0xff, 0xd8, 0xff]);

// Splits a byte stream (raw JPEGs or an MJPEG/multipart stream) into whole images.
export class JpegSplitter {
  constructor(onFrame) {
    this.onFrame = onFrame;
    this.buf = Buffer.alloc(0);
  }

  push(chunk) {
    this.buf = this.buf.length ? Buffer.concat([this.buf, chunk]) : chunk;
    while (true) {
      const start = this.buf.indexOf(SOI);
      if (start < 0) {
        this.buf = this.buf.subarray(Math.max(0, this.buf.length - 2));
        return;
      }
      const end = findJpegEnd(this.buf, start);
      if (end === -1) {
        if (start > 0) this.buf = this.buf.subarray(start);
        if (this.buf.length > 32 * 1024 * 1024) this.buf = Buffer.alloc(0); // corrupt stream guard
        return;
      }
      if (end === -2) { // not a real image start; look further on
        this.buf = this.buf.subarray(start + 2);
        continue;
      }
      this.onFrame(Buffer.from(this.buf.subarray(start, end)));
      this.buf = this.buf.subarray(end);
    }
  }
}

export function jpegSize(buf) {
  let i = 2;
  while (i + 9 < buf.length) {
    if (buf[i] !== 0xff) { i++; continue; }
    const marker = buf[i + 1];
    const len = buf.readUInt16BE(i + 2);
    if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
      return { height: buf.readUInt16BE(i + 5), width: buf.readUInt16BE(i + 7) };
    }
    i += 2 + len;
  }
  return null;
}

const log = (msg) => console.log(`[${new Date().toISOString()}] ${msg}`);

// ---- frame hub -------------------------------------------------------------

const hubs = new Map(); // udid -> hub

function startProducer(hub) {
  const { udid } = hub;
  const emit = (frame) => {
    hub.last = frame;
    hub.size = jpegSize(frame) || hub.size;
    hub.frames++;
    for (const client of hub.clients) client(frame);
  };

  log(`stream ${udid}: using simctl screenshots`);

  // simctl screenshots in a loop.
  const file = path.join(os.tmpdir(), `devbridge-live-${udid}.jpg`);
  const loop = async () => {
    hub.child = { kill() {} }; // placeholder so subscribe() doesn't start a second loop
    while (hub.clients.size && !hub.stopped) {
      const t0 = Date.now();
      const r = await run('xcrun', ['simctl', 'io', udid, 'screenshot', '--type=jpeg', file]).catch(() => ({ code: 1 }));
      if (r.code === 0) {
        try { emit(fs.readFileSync(file)); } catch { /* ignore */ }
        const wait = 150 - (Date.now() - t0); // at most ~6 fps; screenshots are expensive
        if (wait > 0) await new Promise((res) => setTimeout(res, wait));
      } else {
        hub.lastError = `simctl screenshot failed: ${(r.tail || []).slice(-2).join(' ')}`;
        await new Promise((res) => setTimeout(res, 1000));
      }
    }
    fs.rmSync(file, { force: true });
    hub.child = null;
  };
  loop();
}

export async function subscribe(udid, fps, onFrame) {
  let hub = hubs.get(udid);
  if (!hub) {
    hub = {
      udid, fps, clients: new Set(), last: null, size: null, frames: 0,
      child: null, stopped: false, lastError: null, mode: 'screenshot',
    };
    hubs.set(udid, hub);
  }
  clearTimeout(hub.idleTimer);
  hub.clients.add(onFrame);
  if (hub.last) onFrame(hub.last); // show something immediately
  if (!hub.child && hub.clients.size === 1) {
    hub.stopped = false;
    startProducer(hub);
  }
  return () => {
    hub.clients.delete(onFrame);
    if (hub.clients.size) return;
    // Keep the producer briefly so switching windows doesn't restart it.
    hub.idleTimer = setTimeout(() => {
      if (hub.clients.size) return;
      hub.stopped = true; // ends the screenshot loop
      hubs.delete(udid);
    }, 5000);
  };
}

// How many fallback (JPEG) viewers are watching, over every device.
export const fallbackViewers = () => [...hubs.values()].reduce((n, hub) => n + hub.clients.size, 0);

export function hubInfo(udid) {
  const hub = hubs.get(udid);
  return hub ? { mode: hub.mode, size: hub.size, frames: hub.frames, viewers: hub.clients.size, lastError: hub.lastError } : null;
}

// ---- coordinates -----------------------------------------------------------

// Screen size in points, which is what touch coordinates use: idb_companion's,
// else worked out from the last frame's pixels. Follows the frame's orientation.
export function screenPoints(udid) {
  const px = hubs.get(udid)?.size;
  let pts = live.companionPoints(udid);
  if (!pts && px) {
    // Modern iPhones are 3x, iPads and older iPhones 2x.
    const scale = Math.min(px.width, px.height) >= 1080 && Math.min(px.width, px.height) < 1500 ? 3 : 2;
    pts = { width: Math.round(px.width / scale), height: Math.round(px.height / scale) };
  }
  if (!pts) throw new Error('The screen size is unknown until the first frame arrives.');
  // The companion reports portrait; match the frame's orientation.
  if (px && (px.width > px.height) !== (pts.width > pts.height)) pts = { width: pts.height, height: pts.width };
  return { ...pts, at: Date.now() };
}

// ---- input -----------------------------------------------------------------

const queues = new Map(); // udid -> promise chain, so events stay in order

// POST /input button names -> the companion's.
const BUTTONS = { home: 'HOME', lock: 'LOCK', 'side-button': 'SIDE_BUTTON', siri: 'SIRI', 'apple-pay': 'APPLE_PAY' };
const clamp01 = (v) => Math.min(1, Math.max(0, Number(v) || 0));
const secs = (ms, min, max) => Math.min(max, Math.max(min, Number(ms) / 1000));
const SWIPE_STEPS = 10;

// Checks a POST /input event; throws the message for a bad one.
export function checkInput(ev) {
  switch (ev.kind) {
    case 'tap': case 'longpress': case 'swipe': return;
    case 'button':
      if (!Object.hasOwn(BUTTONS, ev.button)) throw new Error(`Unknown button "${ev.button}"`);
      return;
    case 'text': {
      if (typeof ev.text !== 'string' || !ev.text || ev.text.length > 2000) throw new Error('Text must be 1 to 2000 characters');
      const bad = [...ev.text.replace(/\r\n?/g, '\n')].find((ch) => !live.hid.US_KEYS[ch]);
      if (bad) throw new Error(`"${bad}" can't be typed on a US keyboard; paste it instead`);
      return;
    }
    case 'key':
      if (!Number.isInteger(ev.key) || ev.key < 0 || ev.key > 255) throw new Error('Key must be a HID keycode');
      return;
    default: throw new Error(`Unknown input "${ev.kind}"`);
  }
}

// The HID events for a checked POST /input event. `pts` is the screen size in
// points, needed for tap, longpress and swipe.
export function inputEvents(ev, pts) {
  const { press, keyPress, touchAt, delay, SHIFT, US_KEYS } = live.hid;
  const at = (nx, ny) => [Math.round(clamp01(nx) * pts.width * 100) / 100, Math.round(clamp01(ny) * pts.height * 100) / 100];
  switch (ev.kind) {
    case 'tap': {
      const [x, y] = at(ev.nx, ev.ny);
      return [touchAt(x, y, 'DOWN'), touchAt(x, y, 'UP')];
    }
    case 'longpress': {
      const [x, y] = at(ev.nx, ev.ny);
      return [touchAt(x, y, 'DOWN'), delay(secs(ev.ms ?? 800, 0.3, 5)), touchAt(x, y, 'UP')];
    }
    case 'swipe': {
      const [x1, y1] = at(ev.nx, ev.ny);
      const [x2, y2] = at(ev.nx2, ev.ny2);
      const step = secs(ev.ms ?? 300, 0.05, 2) / SWIPE_STEPS;
      const events = [touchAt(x1, y1, 'DOWN')];
      for (let i = 1; i <= SWIPE_STEPS; i++) {
        const f = i / SWIPE_STEPS;
        events.push(delay(step), touchAt(x1 + (x2 - x1) * f, y1 + (y2 - y1) * f, 'DOWN'));
      }
      events.push(touchAt(x2, y2, 'UP'));
      return events;
    }
    case 'button': {
      const btn = { button: { button: BUTTONS[ev.button] } };
      return [press(btn, 'DOWN'), press(btn, 'UP')];
    }
    case 'text': {
      const events = [];
      for (const ch of ev.text.replace(/\r\n?/g, '\n')) {
        const [code, shift] = US_KEYS[ch];
        if (shift) events.push(keyPress(SHIFT, 'DOWN'));
        events.push(keyPress(code, 'DOWN'), keyPress(code, 'UP'));
        if (shift) events.push(keyPress(SHIFT, 'UP'));
      }
      return events;
    }
    case 'key':
      return [keyPress(ev.key, 'DOWN'), keyPress(ev.key, 'UP')];
    default: throw new Error(`Unknown input "${ev.kind}"`);
  }
}

// Sends a POST /input event through idb_companion (started if needed).
export async function sendInput(udid, ev) {
  checkInput(ev);
  const prev = queues.get(udid) || Promise.resolve();
  const next = prev.catch(() => {}).then(async () => {
    const { client } = await live.companionFor(udid);
    const pts = ['tap', 'longpress', 'swipe'].includes(ev.kind) ? screenPoints(udid) : null;
    try {
      await live.sendHid(client, inputEvents(ev, pts));
    } catch (err) {
      throw new Error(`${ev.kind} failed: ${err.message}`);
    }
  });
  queues.set(udid, next);
  return next;
}

// Stop every stream, e.g. when the agent shuts down.
export function stopAll() {
  for (const hub of hubs.values()) {
    hub.stopped = true;
    clearTimeout(hub.idleTimer);
  }
  hubs.clear();
}
