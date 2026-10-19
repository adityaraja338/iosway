import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import * as tar from 'tar';
import { WebSocketServer } from 'ws';
import { VERSION, color, heartbeat, isSafeRelPath, isValidProjectId, sha1File } from '../common.js';
import * as build from './build.js';
import * as clients from './clients.js';
import { agentEnv, run } from './exec.js';
import * as live from './live.js';
import * as record from './record.js';
import * as screen from './screen.js';
import * as sim from './sim.js';
import { agentHome, loadAgentConfig, loadState, projectPaths, saveState } from './state.js';

let busy = null; // one sync or build at a time; the Mac mini has enough to do

class HttpError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

function sendJson(res, status, body) {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
}

async function readJson(req, limit = 64 * 1024 * 1024) {
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > limit) throw new HttpError(413, 'Request body too large');
    chunks.push(chunk);
  }
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
  } catch {
    throw new HttpError(400, 'Invalid JSON body');
  }
}

function checkAuth(req, token) {
  const given = Buffer.from(req.headers.authorization || '');
  const expected = Buffer.from(`Bearer ${token}`);
  return given.length === expected.length && crypto.timingSafeEqual(given, expected);
}

function requireProject(id) {
  if (!isValidProjectId(id)) throw new HttpError(400, 'Invalid project id');
  return projectPaths(id);
}

function claim(label) {
  if (busy) throw new HttpError(409, `The Mac is busy (${busy}). Try again when it finishes.`);
  busy = label;
}

async function probe(url, timeoutMs = 3000) {
  try {
    const res = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
    const text = await res.text();
    return { ok: res.ok, status: res.status, body: text.slice(0, 200) };
  } catch (err) {
    return { ok: false, error: err.cause?.code || err.message };
  }
}

async function info() {
  const out = async (cmd, args) => {
    try {
      const r = await run(cmd, args, { capture: true });
      return r.code === 0 ? r.stdout.toString().trim() : null;
    } catch {
      return null;
    }
  };
  const developerDir = await out('xcode-select', ['-p']);
  const df = await out('df', ['-k', os.homedir()]);
  const availKb = df ? Number(df.split('\n')[1]?.trim().split(/\s+/)[3]) : NaN;
  return {
    version: VERSION,
    macos: await out('sw_vers', ['-productVersion']),
    xcode: (await out('xcodebuild', ['-version']))?.split('\n')[0] || null,
    developerDir,
    deviceHub: developerDir ? fs.existsSync(path.join(developerDir, '..', 'Applications', 'DeviceHub.app')) : false,
    cocoapods: (await out('pod', ['--version']))?.split('\n').pop() || null,
    axe: (await screen.axeVersion()) || null,
    idbCompanion: (await live.findCompanion()) || null,
    hostApp: await live.hostAppRunning(),
    live: live.liveStatus(),
    pairedWith: clients.pairedClient()?.name || null,
    node: process.version,
    arch: process.arch,
    memoryGB: Math.round(os.totalmem() / 1e9),
    freeMemoryGB: Number((os.freemem() / 1e9).toFixed(1)),
    freeDiskGB: Number.isFinite(availKb) ? Math.round(availKb / 1e6) : null,
  };
}

// ---- sync ----------------------------------------------------------------

async function syncManifest(body) {
  const { project, files } = body;
  const p = requireProject(project);
  if (!files || typeof files !== 'object') throw new HttpError(400, 'Missing files');
  claim('sync');
  try {
    fs.mkdirSync(p.src, { recursive: true });
    const state = loadState(project);
    const need = [];
    for (const [rel, hash] of Object.entries(files)) {
      if (!isSafeRelPath(rel)) throw new HttpError(400, `Unsafe path: ${rel}`);
      const prev = state.manifest[rel];
      if (!prev || prev.sha1 !== hash) {
        need.push(rel);
        continue;
      }
      // Re-send if something on the Mac (like prebuild) touched the file.
      try {
        const st = fs.statSync(path.join(p.src, rel));
        if (st.mtimeMs !== prev.mtimeMs || st.size !== prev.size) need.push(rel);
      } catch {
        need.push(rel);
      }
    }
    let deleted = 0;
    for (const rel of Object.keys(state.manifest)) {
      if (rel in files) continue;
      fs.rmSync(path.join(p.src, rel), { force: true });
      delete state.manifest[rel];
      deleted++;
    }
    state.pending = need;
    saveState(project, state);
    return { need, deleted };
  } finally {
    busy = null;
  }
}

async function syncUpload(req, project) {
  const p = requireProject(project);
  claim('sync');
  try {
    fs.mkdirSync(p.src, { recursive: true });
    await new Promise((resolve, reject) => {
      const extract = tar.x({ cwd: p.src, strict: true });
      extract.on('error', reject);
      extract.on('close', resolve);
      req.on('error', reject);
      req.pipe(extract);
    });
    const state = loadState(project);
    for (const rel of state.pending || []) {
      const abs = path.join(p.src, rel);
      if (!fs.existsSync(abs)) continue;
      const st = fs.statSync(abs);
      state.manifest[rel] = { sha1: await sha1File(abs), mtimeMs: st.mtimeMs, size: st.size };
    }
    const count = (state.pending || []).length;
    state.pending = [];
    saveState(project, state);
    return { ok: true, files: count };
  } finally {
    busy = null;
  }
}

// ---- run -----------------------------------------------------------------

async function runIos(req, res, body) {
  const { project, device, metroUrl, rebuild = false, clean = false, cng = true, showUI = false } = body;
  const p = requireProject(project);
  if (!fs.existsSync(path.join(p.src, 'package.json'))) throw new HttpError(400, 'Project has not been synced yet');
  claim('build');

  res.writeHead(200, { 'content-type': 'application/x-ndjson', 'cache-control': 'no-cache' });
  const emit = (event) => {
    if (!res.destroyed) res.write(`${JSON.stringify(event)}\n`);
  };
  fs.mkdirSync(p.logs, { recursive: true });
  const logFile = path.join(p.logs, `run-${new Date().toISOString().replace(/[:.]/g, '-')}.log`);
  const logStream = fs.createWriteStream(logFile);
  const onLine = (line, stream) => {
    logStream.write(`${line}\n`);
    emit({ t: 'log', line, stream });
  };
  const step = (msg) => {
    logStream.write(`\n=== ${msg}\n`);
    emit({ t: 'step', msg });
  };
  const started = Date.now();
  const state = loadState(project);

  try {
    step('Preparing simulator');
    const dev = await sim.resolveDevice(device);
    emit({ t: 'info', msg: `${dev.name} (${dev.runtime})` });
    if (dev.state !== 'Booted') await sim.boot(dev.udid);
    if (showUI) await sim.showUI();

    step('Checking JS dependencies');
    const installed = await build.ensureDeps(p.src, state, { onLine });
    saveState(project, state);
    emit({ t: 'info', msg: installed ? 'Dependencies installed' : 'Dependencies unchanged' });

    step('Fingerprinting native code');
    const fp = await build.fingerprint(p.src, { cng });
    emit({ t: 'info', msg: `${fp.hash.slice(0, 12)} via ${fp.source}` });

    let appPath = build.cachedApp(p.builds, fp.hash);
    if (!appPath || rebuild || clean) {
      step('Building native iOS app (the slow part, only when native code changes)');
      const built = await build.buildIos({ src: p.src, derived: p.derived, cng, clean, onLine, onStep: step });
      appPath = build.cacheApp(built, p.builds, fp.hash);
    } else {
      emit({ t: 'info', msg: 'Native code unchanged, reusing the cached build' });
    }

    step('Installing app');
    const meta = await build.readAppMeta(appPath);
    await sim.terminate(dev.udid, meta.bundleId);
    await sim.install(dev.udid, appPath);

    step('Launching');
    if (metroUrl) {
      const status = await probe(`${metroUrl}/status`);
      if (!status.ok || !status.body.includes('running')) {
        emit({ t: 'warn', msg: `The Mac can't reach Metro at ${metroUrl} (${status.error || status.status}). Is "npx expo start" running, and is port allowed in Windows Firewall?` });
      }
    }
    if (meta.devClientScheme && metroUrl) {
      const url = `${meta.devClientScheme}://expo-development-client/?url=${encodeURIComponent(metroUrl)}`;
      await sim.openUrl(dev.udid, url);
      emit({ t: 'info', msg: `Opened ${url}` });
    } else {
      await sim.launch(dev.udid, meta.bundleId);
      if (!meta.devClientScheme) emit({ t: 'warn', msg: 'expo-dev-client was not detected, so the app was launched without a Metro URL.' });
    }

    state.lastRun = { udid: dev.udid, bundleId: meta.bundleId, executable: meta.executable, at: Date.now() };
    saveState(project, state);
    emit({ t: 'done', ok: true, ms: Date.now() - started, logFile });
  } catch (err) {
    logStream.write(`\nFAILED: ${err.message}\n`);
    emit({ t: 'done', ok: false, error: err.message, tail: err.tail || [], ms: Date.now() - started, logFile });
  } finally {
    busy = null;
    logStream.end();
    res.end();
  }
}

// ---- simulator actions ---------------------------------------------------

async function simAction(body) {
  const { action, device, value, project } = body;
  const dev = await sim.resolveDevice(device);
  const lastBundle = isValidProjectId(project) ? loadState(project).lastRun?.bundleId : null;
  switch (action) {
    case 'boot': await sim.boot(dev.udid); break;
    case 'shutdown': await sim.shutdown(dev.udid); break;
    case 'erase': await sim.erase(dev.udid); break;
    case 'show': await sim.showUI(); break;
    case 'dark':
    case 'light': await sim.appearance(dev.udid, action); break;
    case 'rotate-left':
    case 'rotate-right': return { ok: true, device: dev, rotation: await live.rotate(dev.udid, action.slice('rotate-'.length)) };
    case 'url':
      if (!value) throw new HttpError(400, 'Missing URL');
      await sim.openUrl(dev.udid, value);
      break;
    case 'location':
      if (value === 'clear') await sim.clearLocation(dev.udid);
      else if (/^-?\d+(\.\d+)?,-?\d+(\.\d+)?$/.test(value || '')) await sim.setLocation(dev.udid, value);
      else throw new HttpError(400, 'Location must be "lat,lon" or "clear"');
      break;
    case 'push': {
      const bundleId = body.bundleId || lastBundle;
      if (!bundleId) throw new HttpError(400, 'No bundle id. Run the app once first, or pass --bundle.');
      await sim.push(dev.udid, bundleId, value || { aps: { alert: 'Hello from devbridge' } });
      break;
    }
    default: throw new HttpError(400, `Unknown action "${action}"`);
  }
  return { ok: true, device: dev };
}

async function streamLogs(req, res, query) {
  const project = query.get('project');
  const state = isValidProjectId(project) ? loadState(project) : {};
  const udid = query.get('device') ? (await sim.resolveDevice(query.get('device'))).udid : state.lastRun?.udid;
  if (!udid) throw new HttpError(400, 'No device. Run the app once first, or pass --device.');
  const args = ['simctl', 'spawn', udid, 'log', 'stream', '--style', 'compact'];
  if (!query.get('all') && state.lastRun?.executable) args.push('--predicate', `process == "${state.lastRun.executable.replace(/"/g, '')}"`);
  res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8' });
  const child = spawn('xcrun', args, { env: agentEnv() });
  child.stdout.pipe(res);
  child.stderr.pipe(res);
  child.on('close', () => res.end());
  req.on('close', () => child.kill());
}

// ---- live screen ---------------------------------------------------------

async function streamScreen(req, res, query) {
  const dev = await sim.resolveDevice(query.get('device'));
  if (dev.state !== 'Booted') await sim.boot(dev.udid);
  const fps = Math.min(30, Math.max(1, Number(query.get('fps')) || 30));
  const boundary = 'devbridgeframe';
  res.writeHead(200, {
    'content-type': `multipart/x-mixed-replace; boundary=${boundary}`,
    'cache-control': 'no-cache, no-store',
    connection: 'keep-alive',
    'x-device-udid': dev.udid,
  });
  req.socket.setNoDelay(true);
  let waiting = false; // drop frames for slow viewers instead of lagging
  let pending = null;
  const write = (frame) => {
    if (res.destroyed) return;
    if (waiting) { pending = frame; return; }
    res.write(`--${boundary}\r\nContent-Type: image/jpeg\r\nContent-Length: ${frame.length}\r\n\r\n`);
    const ok = res.write(frame);
    res.write('\r\n');
    if (!ok) {
      waiting = true;
      res.once('drain', () => {
        waiting = false;
        if (pending) { const f = pending; pending = null; write(f); }
      });
    }
  };
  console.log(`[${new Date().toISOString()}] viewer connected to ${dev.name} (${dev.udid})`);
  const unsubscribe = await screen.subscribe(dev.udid, fps, write);
  res.on('close', () => {
    console.log(`[${new Date().toISOString()}] viewer left ${dev.name}`);
    unsubscribe();
  });
  // Send headers right away so the window knows the Mac answered.
  res.flushHeaders();
}

async function screenStatus(query) {
  const dev = await sim.resolveDevice(query.get('device'));
  let points = null;
  try { points = await screen.screenPoints(dev.udid); } catch { /* no frame yet */ }
  return { device: dev, points, stream: screen.hubInfo(dev.udid), axe: (await screen.axeVersion()) || null };
}

// ---- server --------------------------------------------------------------

export function startAgent({ port } = {}) {
  const cfg = loadAgentConfig();
  const listenPort = Number(port || process.env.DEVBRIDGE_PORT || cfg.port);

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://agent');
    const route = `${req.method} ${url.pathname}`;
    try {
      if (route === 'GET /health') return sendJson(res, 200, { ok: true, name: 'devbridge-agent', version: VERSION, platform: process.platform });
      if (!checkAuth(req, cfg.token)) return sendJson(res, 401, { error: 'Bad or missing token. Pair again with "devbridge pair".' });
      const client = clients.clientOf(req);
      if (route === 'POST /pair') {
        if (!client) throw new HttpError(400, 'This PC runs an older devbridge. Update it (npm install -g .) and pair again.');
        const body = await readJson(req, 64 * 1024);
        return sendJson(res, 200, { ok: true, ...clients.pair(client, { force: !!body.force }) });
      }
      const rejected = clients.rejectReason(client);
      if (rejected) return sendJson(res, 403, { error: rejected, code: 'other-client' });
      clients.track(req.socket);

      switch (route) {
        case 'GET /info': return sendJson(res, 200, await info());
        case 'GET /devices': return sendJson(res, 200, { devices: await sim.listDevices({ all: url.searchParams.has('all') }) });
        case 'GET /probe': {
          const target = url.searchParams.get('url') || '';
          if (!/^https?:\/\//.test(target)) throw new HttpError(400, 'Only http(s) URLs can be probed');
          return sendJson(res, 200, await probe(target));
        }
        case 'POST /sync/manifest': return sendJson(res, 200, await syncManifest(await readJson(req)));
        case 'POST /sync/upload': return sendJson(res, 200, await syncUpload(req, url.searchParams.get('project')));
        case 'POST /run': return await runIos(req, res, await readJson(req));
        case 'POST /sim': return sendJson(res, 200, await simAction(await readJson(req)));
        case 'GET /screenshot': {
          const dev = await sim.resolveDevice(url.searchParams.get('device'));
          const png = await sim.screenshot(dev.udid);
          res.writeHead(200, { 'content-type': 'image/png' });
          return res.end(png);
        }
        case 'GET /pasteboard': {
          const dev = await sim.resolveDevice(url.searchParams.get('device'));
          return sendJson(res, 200, { text: await sim.pasteboard(dev.udid) });
        }
        case 'POST /pasteboard': {
          const body = await readJson(req, 1024 * 1024);
          if (typeof body.text !== 'string') throw new HttpError(400, 'Missing text');
          const dev = await sim.resolveDevice(body.device);
          await sim.setPasteboard(dev.udid, body.text);
          return sendJson(res, 200, { ok: true });
        }
        case 'POST /record': {
          const body = await readJson(req);
          const dev = await sim.resolveDevice(body.device);
          if (body.action === 'start') {
            await record.startRecording(dev.udid);
            return sendJson(res, 200, { ok: true });
          }
          if (body.action !== 'stop') throw new HttpError(400, 'action must be "start" or "stop"');
          const mp4 = await record.stopRecording(dev.udid);
          res.writeHead(200, { 'content-type': 'video/mp4' });
          return res.end(mp4);
        }
        case 'GET /logs': return await streamLogs(req, res, url.searchParams);
        case 'GET /stream': return await streamScreen(req, res, url.searchParams);
        case 'GET /screen': return sendJson(res, 200, await screenStatus(url.searchParams));
        case 'POST /input': {
          const ev = await readJson(req, 64 * 1024);
          const dev = await sim.resolveDevice(ev.device);
          await screen.sendInput(dev.udid, ev);
          return sendJson(res, 200, { ok: true });
        }
        default: return sendJson(res, 404, { error: `No route ${route}` });
      }
    } catch (err) {
      if (res.headersSent) return res.end();
      sendJson(res, err.status || 500, { error: err.message, tail: err.tail });
    }
  });

  server.requestTimeout = 0; // builds can take a long time
  for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP']) {
    process.on(sig, () => {
      screen.stopAll();
      live.stopAllCompanions();
      process.exit(0);
    });
  }

  // WebSockets: /session is the PC's control connection (heartbeats, so either side
  // notices a lost connection within seconds); /live carries H.264 frames out and input in.
  const wss = new WebSocketServer({ noServer: true, perMessageDeflate: false, maxPayload: 1024 * 1024 });
  server.on('upgrade', (req, socket, head) => {
    const url = new URL(req.url, 'http://agent');
    const refuse = (status, msg) => {
      socket.write(`HTTP/1.1 ${status}\r\nx-devbridge-error: ${encodeURIComponent(msg)}\r\nConnection: close\r\n\r\n`);
      socket.destroy();
    };
    if (!['/live', '/session'].includes(url.pathname)) return refuse('404 Not Found', `No route ${url.pathname}`);
    if (!checkAuth(req, cfg.token)) return refuse('401 Unauthorized', 'The Mac rejected the token. Pair again.');
    const client = clients.clientOf(req);
    const rejected = clients.rejectReason(client);
    if (rejected) return refuse('403 Forbidden', rejected);
    clients.track(socket);
    socket.setNoDelay(true);
    wss.handleUpgrade(req, socket, head, (ws) => {
      if (url.pathname === '/session') return clients.addSession(ws, client);
      heartbeat(ws); // a silent drop closes the viewer, which lifts a finger still held down
      live.attachViewer(ws, { device: url.searchParams.get('device'), quality: url.searchParams.get('quality') })
        .catch((err) => { try { ws.close(1011, err.message.slice(0, 120)); } catch { /* ignore */ } });
    });
  });
  server.listen(listenPort, '0.0.0.0', () => {
    const addrs = Object.values(os.networkInterfaces()).flat()
      .filter((a) => a && a.family === 'IPv4' && !a.internal).map((a) => a.address);
    console.log(color.bold(`devbridge agent ${VERSION} listening on port ${listenPort}`));
    console.log(`Data folder: ${agentHome}`);
    if (process.platform !== 'darwin') console.log(color.yellow('Warning: not running on macOS, so builds and simulators will fail.'));
    console.log('\nPair from your Windows PC with:');
    for (const a of addrs.length ? addrs : ['<mac-ip>']) {
      console.log(color.cyan(`  devbridge pair ${a} ${cfg.token}${listenPort !== 7878 ? ` --port ${listenPort}` : ''}`));
    }
  });
  return server;
}
