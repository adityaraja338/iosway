import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import grpc from '@grpc/grpc-js';
import protoLoader from '@grpc/proto-loader';
import { agentEnv, run, spawnTool, which } from './exec.js';
import { discardAllRecordings, discardRecording } from './record.js';
import { inUse } from './locks.js';
import * as sim from './sim.js';

// Real-time simulator streaming through Meta's idb_companion
// (iosway-host setup installs it from the facebook/fb tap):
//   video: hardware H.264 from the simulator's own framebuffer, sent only when the screen changes
//   input: touches streamed live over the companion's HID service, which uses Indigo on
//          Xcode 26 and dtuhidd on Xcode 27, so iosway needs no per-version code.

const log = (msg) => console.log(`[${new Date().toISOString()}] live: ${msg}`);
const PROTO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'proto', 'idb.proto');

let Companion = null;
function companionClientClass() {
  if (!Companion) {
    const def = protoLoader.loadSync(PROTO, { keepCase: true, longs: Number, enums: String, defaults: true, oneofs: true });
    Companion = grpc.loadPackageDefinition(def).idb.CompanionService;
  }
  return Companion;
}

let companionPath = null;
// Only a hit is remembered, so installing idb_companion later works without a restart.
export async function findCompanion() {
  if (companionPath) return companionPath;
  companionPath = which('idb_companion');
  return companionPath;
}

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });
}

function runWithTimeout(cmd, args, ms) {
  return new Promise((resolve) => {
    const child = spawnTool(cmd, args, { env: agentEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    child.stdout.on('data', (d) => { out += d; });
    child.stderr.on('data', (d) => { out += d; });
    const timer = setTimeout(() => child.kill('SIGKILL'), ms);
    child.on('error', () => { clearTimeout(timer); resolve({ code: -1, out }); });
    child.on('close', (code) => { clearTimeout(timer); resolve({ code, out }); });
  });
}

const unary = (client, method, req, ms = 10000) => new Promise((resolve, reject) => {
  client[method](req, { deadline: Date.now() + ms }, (err, res) => (err ? reject(err) : resolve(res)));
});

// ---- host app check ------------------------------------------------------------

// A simulator shown in Device Hub or Simulator.app has its framebuffer taken by that
// app, so the companion gets no picture.
export async function hostAppRunning() {
  for (const name of ['DeviceHub', 'Simulator']) {
    const r = await run('pgrep', ['-x', name]).catch(() => ({ code: 1 }));
    if (r.code === 0) return name === 'DeviceHub' ? 'Device Hub' : 'Simulator';
  }
  return null;
}

// ---- companions ------------------------------------------------------------------

const companions = new Map(); // udid -> { proc, port, client, ready, description }
// Simulators the host booted for a window (not ones already running), shut down
// again once no window watches them (see shutDownIfOurs).
const bootedForWindow = new Set();

async function bootHeadless(dev) {
  if (dev.state === 'Booted') return 'already booted';
  log(`booting ${dev.name} headlessly through idb_companion`);
  const r = await runWithTimeout('idb_companion', ['--boot', dev.udid], 180000);
  const now = (await sim.listDevices()).find((d) => d.udid === dev.udid);
  if (now?.state === 'Booted') return 'idb_companion --boot';
  log(`idb_companion --boot didn't boot it (code ${r.code}): ${r.out.trim().slice(-300)}; using simctl`);
  await sim.boot(dev.udid);
  return 'simctl boot';
}

// forWindow: a /live viewer asked, so a simulator booted here is the window's to shut down.
export async function companionFor(udid, { forWindow = false } = {}) {
  const existing = companions.get(udid);
  if (existing) return existing.ready;

  const entry = { proc: null, port: null, client: null, ready: null, description: null };
  companions.set(udid, entry);
  entry.ready = (async () => {
    if (!(await findCompanion())) {
      throw new Error('idb_companion is not installed on the Mac. Install it with: iosway-host setup --only idb-companion');
    }
    const dev = (await sim.listDevices()).find((d) => d.udid === udid);
    if (!dev) throw new Error(`Simulator ${udid} not found`);
    if ((await bootHeadless(dev)) !== 'already booted' && forWindow) bootedForWindow.add(udid);

    entry.port = await freePort();
    log(`starting idb_companion for ${dev.name} on port ${entry.port}`);
    // spawnTool: under the test fakes this runs test/fakes/idb_companion.js, never the real one.
    const proc = spawnTool('idb_companion', ['--udid', udid, '--grpc-port', String(entry.port)], {
      env: agentEnv(), stdio: ['ignore', 'pipe', 'pipe'],
    });
    entry.proc = proc;
    let lastOutput = '';
    const capture = (d) => {
      lastOutput = (lastOutput + d.toString()).slice(-2000);
    };
    proc.stdout.on('data', capture);
    proc.stderr.on('data', capture);
    proc.on('close', (code) => {
      log(`idb_companion for ${dev.name} exited (code ${code}). ${lastOutput.trim().split('\n').slice(-3).join(' | ')}`);
      if (companions.get(udid) === entry) companions.delete(udid);
      entry.client?.close();
      for (const s of sessions.values()) if (s.udid === udid) s.companionGone(code, lastOutput);
    });

    const Client = companionClientClass();
    entry.client = new Client(`127.0.0.1:${entry.port}`, grpc.credentials.createInsecure(), {
      'grpc.max_receive_message_length': 64 * 1024 * 1024,
    });
    const deadline = Date.now() + 45000;
    let lastErr = null;
    while (Date.now() < deadline) {
      if (proc.exitCode !== null) throw new Error(`idb_companion exited during startup: ${lastOutput.trim().slice(-400)}`);
      try {
        const res = await unary(entry.client, 'describe', { fetch_diagnostics: false }, 3000);
        entry.description = res.target_description;
        log(`idb_companion ready for ${dev.name}: ${JSON.stringify(entry.description?.screen_dimensions || {})}`);
        return entry;
      } catch (err) {
        lastErr = err;
        await new Promise((r) => setTimeout(r, 500));
      }
    }
    proc.kill('SIGKILL');
    throw new Error(`idb_companion didn't respond in time (${lastErr?.details || lastErr?.message}). ${lastOutput.trim().slice(-300)}`);
  })();
  entry.ready.catch(() => {
    if (companions.get(udid) === entry) companions.delete(udid);
    entry.proc?.kill('SIGKILL');
  });
  return entry.ready;
}

// ---- rotation --------------------------------------------------------------------

// Each one a quarter turn to the left of the one before: turning the device
// left from portrait puts its bottom on the right, which iOS calls landscape left.
const ORIENTATIONS = ['PORTRAIT', 'LANDSCAPE_LEFT', 'PORTRAIT_UPSIDE_DOWN', 'LANDSCAPE_RIGHT'];
const lastOrientation = new Map(); // udid -> what we last set, for companions that can't report it

async function reportedOrientation(client) {
  try {
    const res = await unary(client, 'get_orientation', {}, 3000);
    return ORIENTATIONS.includes(res.orientation) ? res.orientation : null;
  } catch {
    return null; // older companion
  }
}

// Turns the simulated device a quarter turn, 'left' (like Simulator's Rotate
// Left) or 'right'. The picture follows by itself: the video stream changes shape.
// Returns what was asked and what the companion reports afterwards.
export async function rotate(udid, dir) {
  if (dir !== 'left' && dir !== 'right') throw new Error('Rotate "left" or "right"');
  const { client } = await companionFor(udid);
  const before = await reportedOrientation(client);
  const current = before || lastOrientation.get(udid) || 'PORTRAIT';
  const next = ORIENTATIONS[(ORIENTATIONS.indexOf(current) + (dir === 'left' ? 1 : 3)) % 4];
  // Two routes: the set_orientation RPC, and the older HID orientation event.
  // Some companions accept the RPC without turning the device, so both are sent;
  // each names the target orientation, so doing both is harmless.
  const via = [];
  const errors = [];
  try {
    await unary(client, 'set_orientation', { orientation: next }, 5000);
    via.push('set_orientation');
  } catch (err) {
    if (err.code !== grpc.status.UNIMPLEMENTED) errors.push(`set_orientation: ${err.details || err.message}`);
  }
  try {
    await new Promise((resolve, reject) => {
      const call = client.hid((e) => (e ? reject(e) : resolve()));
      call.write({ orientation: { orientation: next } });
      call.end();
    });
    via.push('hid');
  } catch (err) {
    errors.push(`hid: ${err.details || err.message}`);
  }
  if (!via.length) throw new Error(`Couldn't rotate (${errors.join('; ')})`);
  lastOrientation.set(udid, next);
  const after = await reportedOrientation(client);
  log(`rotate ${udid} ${dir}: ${before || '?'} -> ${next} via ${via.join('+')}; companion now reports ${after || '?'}${errors.length ? ` (${errors.join('; ')})` : ''}`);
  return { from: before, to: next, reported: after, via, errors };
}

export function stopAllCompanions() {
  discardAllRecordings();
  for (const s of sessions.values()) s.close('host stopping');
  for (const c of companions.values()) c.proc?.kill('SIGKILL');
  companions.clear();
}

// ---- H.264 Annex B -> access units -----------------------------------------------

const START4 = Buffer.from([0, 0, 0, 1]);
// 0 flushes at the end of every gRPC message, which saves the delay but is only
// safe if the companion never splits a frame across messages (unverified).
const FLUSH_MS = Number(process.env.IOSWAY_AU_FLUSH_MS ?? 4);

// Groups H.264 NAL units into whole frames ("access units") for the decoder.
export class AnnexBAssembler {
  constructor(onAccessUnit, { flushDelayMs = FLUSH_MS } = {}) {
    this.onAccessUnit = onAccessUnit;
    this.flushDelayMs = flushDelayMs;
    this.buf = Buffer.alloc(0);
    this.nals = [];
    this.hasVcl = false;
    this.isKey = false;
    this.timer = null;
  }

  push(chunk) {
    this.buf = this.buf.length ? Buffer.concat([this.buf, chunk]) : Buffer.from(chunk);
    this.extract(false);
    // VideoToolbox delivers whole frames; flushing shortly after the data stops
    // means a frame is shown right away instead of waiting for the next one.
    clearTimeout(this.timer);
    if (this.flushDelayMs <= 0) this.flush();
    else this.timer = setTimeout(() => this.flush(), this.flushDelayMs);
  }

  flush() {
    clearTimeout(this.timer);
    this.extract(true);
    this.emit();
  }

  extract(final) {
    const starts = [];
    let i = 0;
    while (true) {
      const j = this.buf.indexOf(0x01, i + 2);
      if (j < 0) break;
      if (this.buf[j - 1] === 0 && this.buf[j - 2] === 0) {
        const codeStart = j >= 3 && this.buf[j - 3] === 0 ? j - 3 : j - 2;
        starts.push({ codeStart, dataStart: j + 1 });
      }
      i = j - 1;
    }
    if (!starts.length) {
      if (final) this.buf = Buffer.alloc(0);
      return;
    }
    for (let k = 0; k < starts.length - 1; k++) {
      this.addNal(this.buf.subarray(starts[k].dataStart, starts[k + 1].codeStart));
    }
    const last = starts[starts.length - 1];
    if (final) {
      this.addNal(this.buf.subarray(last.dataStart));
      this.buf = Buffer.alloc(0);
    } else {
      this.buf = Buffer.from(this.buf.subarray(last.codeStart));
    }
  }

  addNal(nal) {
    if (!nal.length) return;
    const type = nal[0] & 0x1f;
    const vcl = type === 1 || type === 5;
    const startsNewFrame = this.hasVcl
      && (type === 9 || type === 7 || type === 8 || type === 6 || (vcl && (nal[1] & 0x80)));
    if (startsNewFrame) this.emit();
    this.nals.push(Buffer.from(nal));
    if (vcl) {
      this.hasVcl = true;
      if (type === 5) this.isKey = true;
    }
  }

  emit() {
    if (!this.hasVcl) return; // keep SPS/PPS for the frame they belong to
    const parts = [];
    for (const n of this.nals) parts.push(START4, n);
    const au = Buffer.concat(parts);
    const key = this.isKey;
    this.nals = [];
    this.hasVcl = false;
    this.isKey = false;
    this.onAccessUnit(au, key);
  }
}

// ---- keyboard ------------------------------------------------------------------

const SHIFT = 225;
const US_KEYS = (() => {
  const map = {};
  for (let c = 0; c < 26; c++) {
    map[String.fromCharCode(97 + c)] = [4 + c, false];
    map[String.fromCharCode(65 + c)] = [4 + c, true];
  }
  '1234567890'.split('').forEach((d, idx) => { map[d] = [30 + idx, false]; });
  '!@#$%^&*()'.split('').forEach((d, idx) => { map[d] = [30 + idx, true]; });
  Object.assign(map, {
    '\n': [40, false], '\t': [43, false], ' ': [44, false],
    '-': [45, false], _: [45, true], '=': [46, false], '+': [46, true],
    '[': [47, false], '{': [47, true], ']': [48, false], '}': [48, true],
    '\\': [49, false], '|': [49, true], ';': [51, false], ':': [51, true],
    "'": [52, false], '"': [52, true], '`': [53, false], '~': [53, true],
    ',': [54, false], '<': [54, true], '.': [55, false], '>': [55, true],
    '/': [56, false], '?': [56, true],
  });
  return map;
})();

const press = (action, direction) => ({ press: { action, direction } });
const keyPress = (code, dir) => press({ key: { keycode: code } }, dir);
const touchAt = (x, y, dir) => press({ touch: { point: { x, y } } }, dir);
const delay = (s) => ({ delay: { duration: s } });

// The HID event builders and the US keyboard map, for the fallback view's input
// (screen.js sendInput), which goes through the companion the same way.
export const hid = { press, keyPress, touchAt, delay, SHIFT, US_KEYS };

// Sends HID events to a companion as one stream; resolves when it has taken them.
export function sendHid(client, events) {
  return new Promise((resolve, reject) => {
    const call = client.hid((err) => {
      if (err && err.code !== grpc.status.CANCELLED) reject(new Error(err.details || err.message));
      else resolve();
    });
    for (const e of events) call.write(e);
    call.end();
  });
}

// The screen size in points (portrait) of a running companion's simulator, or null.
export function companionPoints(udid) {
  const d = companions.get(udid)?.description?.screen_dimensions;
  return d?.width_points && d?.height_points ? { width: d.width_points, height: d.height_points } : null;
}
const MODIFIERS = { shift: 225, ctrl: 224, alt: 226, meta: 227 };
const BUTTONS = new Set(['HOME', 'LOCK', 'SIDE_BUTTON', 'SIRI', 'VOLUME_UP', 'VOLUME_DOWN', 'APPLE_PAY']);

// ---- live sessions -------------------------------------------------------------

const QUALITY = {
  sharp: { scale_factor: 1, avg_bitrate: 14e6 },
  balanced: { scale_factor: 0.75, avg_bitrate: 8e6 },
  light: { scale_factor: 0.5, avg_bitrate: 4e6 },
};
const MAX_GOP_BYTES = 48 * 1024 * 1024;
// How much video may queue up for a viewer before it skips to the next keyframe:
// one keyframe plus about 250 ms of stream, so a slow link costs a short skip
// instead of seconds of lag.
const MAX_LAG_SECONDS = 0.25;
const MIN_BUFFERED = 256 * 1024;

const sessions = new Map(); // udid -> LiveSession

export class LiveSession {
  constructor(udid, name) {
    this.udid = udid;
    this.name = name;
    this.viewers = new Set();
    this.gop = [];
    this.gopBytes = 0;
    this.gopValid = false;
    this.video = null;
    this.quality = 'balanced';
    this.frames = 0;
    this.closed = false;
  }

  get companion() {
    return companions.get(this.udid);
  }

  info() {
    const d = this.companion?.description?.screen_dimensions || {};
    return {
      t: 'info', device: this.name, udid: this.udid, quality: this.quality,
      points: { w: d.width_points || 0, h: d.height_points || 0 },
      pixels: { w: d.width || 0, h: d.height || 0 }, density: d.density || 0,
    };
  }

  broadcast(obj) {
    const text = JSON.stringify(obj);
    for (const v of this.viewers) if (v.ws.readyState === 1) v.ws.send(text);
  }

  async startVideo() {
    const { client } = await companionFor(this.udid);
    if (this.closed) return;
    const q = QUALITY[this.quality] || QUALITY.balanced;
    log(`starting H.264 stream for ${this.name} (${this.quality})`);
    const call = client.video_stream();
    this.video = call;
    this.gop = [];
    this.gopBytes = 0;
    this.gopValid = false;
    const assembler = new AnnexBAssembler((au, key) => this.onFrame(au, key));
    let gotData = false;
    const noPicture = setTimeout(async () => {
      if (gotData || this.video !== call) return;
      const host = await hostAppRunning();
      const msg = host
        ? `No picture yet. ${host} is open on the Mac and holds the simulator's screen; quit it there.`
        : 'No picture yet from idb_companion.';
      log(msg);
      this.broadcast({ t: 'warn', msg });
    }, 6000);
    call.on('data', (res) => {
      if (res.payload?.data?.length) {
        gotData = true;
        assembler.push(res.payload.data);
      } else if (res.log_output?.length) {
        log(`companion: ${res.log_output.toString().trim().slice(0, 300)}`);
      }
    });
    const ended = (err) => {
      clearTimeout(noPicture);
      assembler.flush();
      if (this.video !== call) return;
      this.video = null;
      const why = err ? (err.details || err.message) : 'stream ended';
      log(`video stream for ${this.name} stopped: ${why}`);
      if (this.viewers.size && !this.closed) {
        this.broadcast({ t: 'warn', msg: `Video restarting (${why})` });
        this.restartTimer = setTimeout(() => this.startVideo().catch((e) => this.fail(e)), 1000);
      }
    };
    call.on('error', ended);
    call.on('end', () => ended(null));
    call.write({
      start: {
        file_path: '', fps: 0, format: 'H264', compression_quality: 0,
        scale_factor: q.scale_factor, avg_bitrate: q.avg_bitrate, key_frame_rate: 2,
      },
    });
  }

  stopVideo() {
    clearTimeout(this.restartTimer);
    const call = this.video;
    this.video = null;
    if (call) {
      try { call.write({ stop: {} }); call.end(); } catch { /* already closed */ }
      setTimeout(() => call.cancel(), 1000).unref();
    }
  }

  maxBuffered() {
    const { avg_bitrate } = QUALITY[this.quality] || QUALITY.balanced;
    return Math.max(MIN_BUFFERED, (this.lastKeyBytes || 0) + (avg_bitrate / 8) * MAX_LAG_SECONDS);
  }

  onFrame(au, key) {
    this.frames++;
    if (key) {
      this.lastKeyBytes = au.length;
      this.gop = [au];
      this.gopBytes = au.length;
      this.gopValid = true;
    } else if (this.gopValid) {
      this.gopBytes += au.length;
      if (this.gopBytes > MAX_GOP_BYTES) { this.gop = []; this.gopValid = false; } else this.gop.push(au);
    }
    const msg = Buffer.concat([Buffer.from([key ? 1 : 0]), au]);
    const maxBuffered = this.maxBuffered();
    for (const v of this.viewers) {
      if (v.ws.readyState !== 1) continue;
      if (v.paused) continue;
      if (v.needsKey) {
        if (!key) continue;
        v.needsKey = false;
      }
      // A slow connection skips ahead to the next keyframe instead of lagging behind.
      if (v.ws.bufferedAmount > maxBuffered) {
        v.needsKey = true;
        continue;
      }
      v.ws.send(msg);
    }
  }

  replayTo(viewer) {
    if (!this.gopValid || !this.gop.length) {
      viewer.needsKey = true;
      return;
    }
    for (const [i, au] of this.gop.entries()) viewer.ws.send(Buffer.concat([Buffer.from([i === 0 ? 1 : 0]), au]));
    viewer.needsKey = false;
  }

  fail(err) {
    log(`${this.name}: ${err.message}`);
    this.broadcast({ t: 'error', msg: err.message });
  }

  companionGone(code, output) {
    this.video = null;
    const tail = output.trim().split('\n').slice(-2).join(' ');
    this.broadcast({ t: 'warn', msg: `idb_companion stopped (code ${code}). Reconnecting… ${tail}` });
    if (this.viewers.size && !this.closed) {
      this.restartTimer = setTimeout(() => this.startVideo().catch((e) => this.fail(e)), 2000);
    }
  }

  close(reason) {
    this.closed = true;
    // Nobody is watching any more, so nobody will collect a recording.
    discardRecording(this.udid);
    this.stopVideo();
    for (const v of this.viewers) {
      try { v.ws.close(1001, reason); } catch { /* ignore */ }
    }
    sessions.delete(this.udid);
  }

  // ---- input ----

  points(nx, ny) {
    const { w, h } = this.info().points;
    if (!w || !h) throw new Error('Screen size unknown');
    const pix = this.lastFrameLandscape;
    // The companion reports portrait points; follow the picture's orientation.
    const [pw, ph] = pix !== undefined && pix !== (w > h) ? [h, w] : [w, h];
    const clamp = (v) => Math.min(1, Math.max(0, Number(v) || 0));
    return [Math.round(clamp(nx) * pw * 100) / 100, Math.round(clamp(ny) * ph * 100) / 100];
  }

  hidCall(viewer, label) {
    const { client } = this.companion || {};
    if (!client) throw new Error('idb_companion is not ready');
    return client.hid((err) => {
      if (err && err.code !== grpc.status.CANCELLED) {
        log(`${label} failed: ${err.details || err.message}`);
        if (viewer.ws.readyState === 1) viewer.ws.send(JSON.stringify({ t: 'error', msg: `${label} failed: ${err.details || err.message}` }));
      }
    });
  }

  sendEvents(viewer, label, events) {
    const call = this.hidCall(viewer, label);
    for (const e of events) call.write(e);
    call.end();
  }

  handleInput(viewer, m) {
    switch (m.t) {
      case 'touch': {
        const [x, y] = this.points(m.x, m.y);
        if (m.p === 'down') {
          viewer.gesture?.end();
          // One HID stream per gesture: moves are sent as they happen, so drags track
          // the pointer live; ending the stream also completes the gesture.
          viewer.gesture = this.hidCall(viewer, 'Touch');
          viewer.gesture.write(touchAt(x, y, 'DOWN'));
          viewer.lastTouch = [x, y];
        } else if (m.p === 'move' && viewer.gesture) {
          viewer.gesture.write(touchAt(x, y, 'DOWN'));
          viewer.lastTouch = [x, y];
        } else if (m.p === 'up' && viewer.gesture) {
          if (m.fling === false) viewer.gesture.write(touchAt(x, y, 'DOWN'));
          viewer.gesture.write(touchAt(x, y, 'UP'));
          viewer.gesture.end();
          viewer.gesture = null;
        }
        break;
      }
      case 'scroll': {
        const [x, y] = this.points(m.x, m.y);
        const { w, h } = this.info().points;
        const dx = Math.max(-w * 0.45, Math.min(w * 0.45, Number(m.dx) || 0));
        const dy = Math.max(-h * 0.45, Math.min(h * 0.45, Number(m.dy) || 0));
        const steps = 6;
        const events = [touchAt(x, y, 'DOWN')];
        for (let i = 1; i <= steps; i++) {
          events.push(delay(0.012), touchAt(x - (dx * i) / steps, y - (dy * i) / steps, 'DOWN'));
        }
        events.push(touchAt(x - dx, y - dy, 'UP'));
        this.sendEvents(viewer, 'Scroll', events);
        break;
      }
      case 'button': {
        if (!BUTTONS.has(m.name)) throw new Error(`Unknown button ${m.name}`);
        const btn = { button: { button: m.name } };
        this.sendEvents(viewer, 'Button', m.hold
          ? [press(btn, 'DOWN'), delay(Math.min(5, Number(m.hold) || 1)), press(btn, 'UP')]
          : [press(btn, 'DOWN'), press(btn, 'UP')]);
        break;
      }
      case 'key': {
        const code = Number(m.code);
        if (!Number.isInteger(code) || code < 4 || code > 231) throw new Error('Bad keycode');
        const mods = Object.entries(MODIFIERS).filter(([k]) => m[k]).map(([, v]) => v);
        this.sendEvents(viewer, 'Key', [
          ...mods.map((c) => keyPress(c, 'DOWN')),
          keyPress(code, 'DOWN'), keyPress(code, 'UP'),
          ...mods.reverse().map((c) => keyPress(c, 'UP')),
        ]);
        break;
      }
      case 'text': {
        const text = String(m.text || '').slice(0, 2000);
        const events = [];
        let skipped = 0;
        for (const ch of text.replace(/\r\n?/g, '\n')) {
          const k = US_KEYS[ch];
          if (!k) { skipped++; continue; }
          const [code, shift] = k;
          if (shift) events.push(keyPress(SHIFT, 'DOWN'));
          events.push(keyPress(code, 'DOWN'), keyPress(code, 'UP'));
          if (shift) events.push(keyPress(SHIFT, 'UP'));
        }
        if (events.length) this.sendEvents(viewer, 'Typing', events);
        if (skipped) viewer.ws.send(JSON.stringify({ t: 'warn', msg: `${skipped} characters can't be typed on a US keyboard and were skipped` }));
        break;
      }
      case 'orientation':
        this.lastFrameLandscape = !!m.landscape;
        break;
      // A tab in the background: no video, but the viewer stays, so the session
      // isn't idle and its simulator keeps running.
      case 'pause':
        viewer.paused = true;
        break;
      case 'resume':
        viewer.paused = false;
        this.replayTo(viewer);
        break;
      default:
        throw new Error(`Unknown message ${m.t}`);
    }
  }
}

// How long a session lives on after its last viewer leaves (a reconnect within it keeps everything).
const IDLE_MS = Number(process.env.IOSWAY_LIVE_IDLE_MS ?? 30000);

// Shuts down a simulator the host booted for a window, once no window watches it.
// One a run still uses is left running and forgotten.
// ponytail: MCP tool calls (describe_ui, tap) aren't counted; useDevice around them if that matters.
function shutDownIfOurs(dev) {
  if (!bootedForWindow.delete(dev.udid)) return;
  if (inUse(dev.udid)) {
    log(`left ${dev.name} running: no window watches it, but a run uses it`);
    return;
  }
  sim.shutdown(dev.udid)
    .then((r) => log(r.code === 0
      ? `shut down ${dev.name}: no window has watched it for ${Math.round(IDLE_MS / 1000)} s (iosway booted it)`
      : `${dev.name} was already shut down`))
    .catch((err) => log(`could not shut down ${dev.name}: ${err.message}`));
}

// One PC per simulator: the name of the other PC whose /live viewers (paused ones
// too: a background tab) hold this simulator, or null. clientId's own don't count.
export function inUseBy(udid, clientId) {
  for (const v of sessions.get(udid)?.viewers || []) {
    if (v.client && v.client.id !== clientId) return v.client.name;
  }
  return null;
}

// A close reason fits in a control frame (123 bytes); cut by bytes, not characters.
function closeReason(text) {
  let s = text;
  while (Buffer.byteLength(s) > 120) s = s.slice(0, -1);
  return s;
}

// client: the PC ({ id, name }) this viewer belongs to.
export async function attachViewer(ws, { device, quality, client = null }) {
  const dev = await sim.resolveDevice(device);
  const other = client && inUseBy(dev.udid, client.id);
  if (other) {
    log(`refused ${client.name} on ${dev.name}: ${other} is watching it`);
    ws.close(4010, closeReason(`${dev.name} is in use by ${other}.`));
    return;
  }
  let session = sessions.get(dev.udid);
  if (!session) {
    session = new LiveSession(dev.udid, dev.name);
    sessions.set(dev.udid, session);
  }
  clearTimeout(session.idleTimer);
  const viewer = { ws, client, needsKey: true, gesture: null };
  session.viewers.add(viewer);
  log(`viewer joined ${dev.name} (${session.viewers.size} watching)`);

  ws.on('message', (data, isBinary) => {
    if (isBinary) return;
    try {
      session.handleInput(viewer, JSON.parse(data.toString()));
    } catch (err) {
      if (ws.readyState === 1) ws.send(JSON.stringify({ t: 'error', msg: err.message }));
    }
  });
  ws.on('close', () => {
    session.viewers.delete(viewer);
    if (viewer.gesture) {
      // Lift a finger that was still down when the window closed.
      try {
        const [x, y] = viewer.lastTouch || [0, 0];
        viewer.gesture.write(touchAt(x, y, 'UP'));
        viewer.gesture.end();
      } catch { /* ignore */ }
    }
    log(`viewer left ${dev.name} (${session.viewers.size} watching)`);
    if (!session.viewers.size) {
      session.idleTimer = setTimeout(() => {
        if (session.viewers.size) return;
        session.close('idle');
        const c = companions.get(dev.udid);
        c?.proc?.kill('SIGTERM');
        companions.delete(dev.udid);
        shutDownIfOurs(dev);
      }, IDLE_MS);
    }
  });

  ws.send(JSON.stringify({ t: 'status', msg: `Starting idb_companion for ${dev.name}…` }));
  try {
    const wanted = QUALITY[quality] ? quality : session.quality;
    await companionFor(dev.udid, { forWindow: true });
    ws.send(JSON.stringify(session.info()));
    if (!session.video || wanted !== session.quality) {
      session.quality = wanted;
      session.stopVideo();
      await session.startVideo();
    } else {
      session.replayTo(viewer);
    }
    session.broadcast(session.info());
  } catch (err) {
    log(`could not start live view for ${dev.name}: ${err.message}`);
    if (ws.readyState === 1) {
      ws.send(JSON.stringify({ t: 'fatal', msg: err.message }));
      ws.close(1011, 'live view unavailable');
    }
  }
}

export function liveStatus() {
  return [...sessions.values()].map((s) => ({
    device: s.name, udid: s.udid, viewers: s.viewers.size, frames: s.frames,
    streaming: !!s.video, quality: s.quality,
  }));
}
