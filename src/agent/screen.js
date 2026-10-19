import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { agentEnv, run } from './exec.js';

// Live view of a simulator's own display (not the Mac's screen), shared by
// every viewer of that device. Uses AXe (brew install cameroncooke/axe/axe),
// which supports Xcode 27's Device Hub. Without AXe it falls back to simctl
// screenshots, which are slower and view-only.

let axeChecked = null;
export async function axeVersion() {
  if (axeChecked !== null) return axeChecked;
  try {
    const r = await run('axe', ['--version'], { capture: true });
    axeChecked = r.code === 0 ? (r.stdout.toString().trim() || 'installed') : false;
  } catch {
    axeChecked = false;
  }
  return axeChecked;
}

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

const WATCHDOG_MS = Number(process.env.DEVBRIDGE_STREAM_WATCHDOG_MS || 8000);
function killHard(child) {
  child.kill('SIGTERM');
  setTimeout(() => { if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL'); }, 1500).unref();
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

  if (hub.mode === 'axe') {
    const args = ['stream-video', '--udid', udid, '--fps', String(hub.fps), '--format', 'mjpeg'];
    log(`stream ${udid}: starting axe ${args.join(' ')}`);
    const child = spawn('axe', args, { env: agentEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
    const framesAtStart = hub.frames;
    let bytes = 0;
    const splitter = new JpegSplitter(emit);
    child.stdout.on('data', (d) => { bytes += d.length; splitter.push(d); });
    child.stderr.on('data', (d) => {
      const text = d.toString().trim();
      if (!text) return;
      hub.lastError = text.slice(-300);
      log(`stream ${udid}: axe says: ${text.slice(-300)}`);
    });
    child.on('error', (err) => { hub.lastError = err.message; log(`stream ${udid}: ${err.message}`); });
    // If AXe gives us no picture, fall back to screenshots so you see something.
    const watchdog = setTimeout(() => {
      if (hub.frames > framesAtStart || hub.stopped) return;
      hub.axeFailures = (hub.axeFailures || 0) + 1;
      hub.lastError = `AXe sent ${bytes} bytes but no frames in ${WATCHDOG_MS / 1000}s; using simctl screenshots instead. ${hub.lastError || ''}`.trim();
      log(`stream ${udid}: ${hub.lastError}`);
      hub.mode = 'screenshot';
      child.removeAllListeners('close');
      killHard(child);
      hub.child = null;
      if (hub.clients.size) startProducer(hub);
    }, WATCHDOG_MS);
    child.on('close', (code) => {
      clearTimeout(watchdog);
      hub.child = null;
      log(`stream ${udid}: axe exited (code ${code})`);
      // Restart while someone is watching (the simulator may have rebooted).
      if (hub.clients.size && !hub.stopped) hub.restartTimer = setTimeout(() => startProducer(hub), 1000);
    });
    hub.child = child;
    return;
  }
  log(`stream ${udid}: using simctl screenshots`);

  // Fallback: simctl screenshots in a loop.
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
      child: null, stopped: false, lastError: null,
      mode: (await axeVersion()) ? 'axe' : 'screenshot',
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
      hub.stopped = true;
      clearTimeout(hub.restartTimer);
      if (hub.child?.pid) killHard(hub.child);
      hubs.delete(udid);
    }, 5000);
  };
}

export function hubInfo(udid) {
  const hub = hubs.get(udid);
  return hub ? { mode: hub.mode, size: hub.size, frames: hub.frames, viewers: hub.clients.size, lastError: hub.lastError, axeFailures: hub.axeFailures || 0 } : null;
}

// ---- coordinates -----------------------------------------------------------

const pointCache = new Map(); // udid -> { width, height, at }

function largestFrame(node, best = null) {
  if (Array.isArray(node)) {
    for (const n of node) best = largestFrame(n, best);
  } else if (node && typeof node === 'object') {
    const f = node.frame;
    if (f && typeof f.width === 'number' && typeof f.height === 'number') {
      if (!best || f.width * f.height > best.width * best.height) best = { width: f.width, height: f.height };
    }
    for (const v of Object.values(node)) if (v && typeof v === 'object') best = largestFrame(v, best);
  }
  return best;
}

// Screen size in points, which is what touch coordinates use.
export async function screenPoints(udid) {
  const hub = hubs.get(udid);
  const px = hub?.size;
  const cached = pointCache.get(udid);
  if (cached && Date.now() - cached.at < 60000 && (!px || Math.abs(cached.width / cached.height - px.width / px.height) < 0.02)) {
    return cached;
  }
  let pts = null;
  if (await axeVersion()) {
    try {
      const r = await run('axe', ['describe-ui', '--udid', udid], { capture: true });
      if (r.code === 0) pts = largestFrame(JSON.parse(r.stdout.toString()));
    } catch { /* fall back below */ }
  }
  if (!pts && px) {
    // Modern iPhones are 3x, iPads and older iPhones 2x.
    const scale = Math.min(px.width, px.height) >= 1080 && Math.min(px.width, px.height) < 1500 ? 3 : 2;
    pts = { width: Math.round(px.width / scale), height: Math.round(px.height / scale) };
  }
  if (!pts) throw new Error('The screen size is unknown until the first frame arrives.');
  // describe-ui reports portrait; match the frame's orientation.
  if (px && (px.width > px.height) !== (pts.width > pts.height)) pts = { width: pts.height, height: pts.width };
  const result = { ...pts, at: Date.now() };
  pointCache.set(udid, result);
  return result;
}

// ---- input -----------------------------------------------------------------

const queues = new Map(); // udid -> promise chain, so events stay in order

const BUTTONS = new Set(['home', 'lock', 'side-button', 'siri', 'apple-pay']);
const clamp01 = (v) => Math.min(1, Math.max(0, Number(v)));
const secs = (ms, min, max) => (Math.min(max, Math.max(min, Number(ms) / 1000))).toFixed(2);

export async function buildInputArgs(udid, ev) {
  const needsPoints = ['tap', 'longpress', 'swipe'].includes(ev.kind);
  const pts = needsPoints ? await screenPoints(udid) : null;
  const X = (n) => String(Math.round(clamp01(n) * pts.width));
  const Y = (n) => String(Math.round(clamp01(n) * pts.height));
  switch (ev.kind) {
    case 'tap': return ['tap', '-x', X(ev.nx), '-y', Y(ev.ny)];
    case 'longpress': return ['touch', '-x', X(ev.nx), '-y', Y(ev.ny), '--down', '--up', '--delay', secs(ev.ms ?? 800, 0.3, 5)];
    case 'swipe': return ['swipe', '--start-x', X(ev.nx), '--start-y', Y(ev.ny), '--end-x', X(ev.nx2), '--end-y', Y(ev.ny2), '--duration', secs(ev.ms ?? 300, 0.05, 2)];
    case 'button':
      if (!BUTTONS.has(ev.button)) throw new Error(`Unknown button "${ev.button}"`);
      return ['button', ev.button];
    case 'text':
      if (typeof ev.text !== 'string' || !ev.text || ev.text.length > 2000) throw new Error('Text must be 1 to 2000 characters');
      return ['type', ev.text];
    case 'key':
      if (!Number.isInteger(ev.key) || ev.key < 0 || ev.key > 255) throw new Error('Key must be a HID keycode');
      return ['key', String(ev.key)];
    default: throw new Error(`Unknown input "${ev.kind}"`);
  }
}

export async function sendInput(udid, ev) {
  if (!(await axeVersion())) {
    throw new Error('Touch and typing need AXe on the Mac. Install it with: brew install cameroncooke/axe/axe');
  }
  const args = [...await buildInputArgs(udid, ev), '--udid', udid];
  const prev = queues.get(udid) || Promise.resolve();
  const next = prev.catch(() => {}).then(async () => {
    const r = await run('axe', args);
    if (r.code !== 0) {
      const err = new Error(`axe ${args[0]} failed`);
      err.tail = r.tail.slice(-5);
      throw err;
    }
  });
  queues.set(udid, next);
  return next;
}

// Stop every stream, e.g. when the agent shuts down, so no AXe process is
// left running in the background.
export function stopAll() {
  for (const hub of hubs.values()) {
    hub.stopped = true;
    clearTimeout(hub.restartTimer);
    clearTimeout(hub.idleTimer);
    if (hub.child?.pid) hub.child.kill('SIGKILL');
  }
  hubs.clear();
}
