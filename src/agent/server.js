import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import * as tar from 'tar';
import { WebSocketServer } from 'ws';
import { MIN_CLIENT_PROTOCOL, PROTOCOL, PROTOCOL_HEADER, VERSION, color, heartbeat, isSafeRelPath, isValidProjectId, negotiateProtocol, sha1File } from '../common.js';
import * as admin from './admin.js';
import * as awake from './awake.js';
import * as bonjour from './bonjour.js';
import * as build from './build.js';
import { publicResult, runChecks } from './checks.js';
import * as clients from './clients.js';
import { HttpError } from './clients.js';
import { spawnTool } from './exec.js';
import * as live from './live.js';
import { buildSlot, projectLock, useDevice } from './locks.js';
import { developerDir as findDeveloperDir, freeDiskGB, macosVersion, probe, wakeInfo, xcodeVersion } from './macinfo.js';
import * as pairing from './pairing.js';
import { pickRecipe } from './recipes/index.js';
import * as kit from './recipes/kit.js';
import * as record from './record.js';
import { agentHealth, isAgentHealth } from './runtime.js';
import * as screen from './screen.js';
import * as sim from './sim.js';
import { watchStalls } from './stalls.js';
import * as tunnel from './tunnel.js';
import * as ui from './ui.js';
import { agentHome, hostId, loadAgentConfig, loadState, macName, macNameNow, projectPaths, saveState } from './state.js';

let runStep = null; // the run's current step, for the stall log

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

function requireProject(id) {
  if (!isValidProjectId(id)) throw new HttpError(400, 'Invalid project id');
  return projectPaths(id);
}

// What a project's locks are held as, in waiting steps and the status file's `busy`.
const lockLabel = (project, client) => `${project} from ${client.name}`;

// GET /info. `req` and `client` give the M3 fields that depend on the caller.
async function info(req, client, agentId) {
  const developerDir = await findDeveloperDir();
  const local = String(req.socket.localAddress || '').replace(/^::ffff:/, '');
  let wake = null;
  try { wake = (await wakeInfo(local)) || null; } catch { /* unknown interface */ }
  return {
    version: VERSION,
    macos: await macosVersion(),
    xcode: await xcodeVersion(),
    developerDir,
    deviceHub: developerDir ? fs.existsSync(path.join(developerDir, '..', 'Applications', 'DeviceHub.app')) : false,
    cocoapods: (await probe('pod', ['--version']))?.split('\n').pop() || null,
    idbCompanion: (await live.findCompanion()) || null,
    hostApp: await live.hostAppRunning(),
    live: live.liveStatus(),
    connectedPcs: clients.connectedNames(),
    node: process.version,
    arch: process.arch,
    memoryGB: Math.round(os.totalmem() / 1e9),
    freeMemoryGB: Number((os.freemem() / 1e9).toFixed(1)),
    freeDiskGB: await freeDiskGB(),
    awake: awake.awakeStatus(),
    agentId,
    macName: macNameNow(),
    pcs: clients.list().length,
    wake,
    tunnel: tunnel.portsFor(client.id),
    bonjour: bonjour.status(),
  };
}

// ---- sync ----------------------------------------------------------------

async function syncManifest(body, client) {
  const { project, files } = body;
  const p = requireProject(project);
  if (!files || typeof files !== 'object') throw new HttpError(400, 'Missing files');
  const release = await projectLock(project, lockLabel(project, client));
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
    release();
  }
}

async function syncUpload(req, project, client) {
  const p = requireProject(project);
  const release = await projectLock(project, lockLabel(project, client));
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
    release();
  }
}

// ---- run -----------------------------------------------------------------

async function runIos(req, res, body, client) {
  const { project, device, rebuild = false, clean = false, cng = true, showUI = false, devServerUrl } = body;
  const p = requireProject(project);
  if (!fs.existsSync(p.src)) throw new HttpError(400, 'Project has not been synced yet');
  let recipe;
  try {
    recipe = pickRecipe(p.src, body.recipe);
  } catch (err) {
    throw new HttpError(400, err.message);
  }
  await runLocked(res, { project, device, rebuild, clean, cng, showUI, devServerUrl, p, recipe, label: lockLabel(project, client) });
}

// The run itself. It holds the project's lock throughout, so a sync of the
// project waits for it, and the build slot only around the native build.
async function runLocked(res, { project, device, rebuild, clean, cng, showUI, devServerUrl, p, recipe, label }) {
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
    runStep = msg;
    logStream.write(`\n=== ${msg} (${new Date().toISOString()})\n`);
    emit({ t: 'step', msg });
  };
  const releaseProject = await projectLock(project, label, (holder) => step(`Waiting for ${holder}`));
  let releaseDevice = () => {};
  const started = Date.now();
  const state = loadState(project);

  const ctx = {
    src: p.src,
    derived: p.derived,
    state,
    options: { cng, clean, devServerUrl },
    sim,
    tunnel: { listening: (port) => tunnel.listening(port) },
    onLine,
    step,
    info: (msg) => emit({ t: 'info', msg }),
    warn: (msg) => emit({ t: 'warn', msg }),
  };

  try {
    step('Preparing simulator');
    const dev = await sim.resolveDevice(device);
    releaseDevice = useDevice(dev.udid); // the idle shutdown leaves it running
    emit({ t: 'info', msg: `${dev.name} (${dev.runtime})` });
    if (dev.state !== 'Booted') await sim.boot(dev.udid);
    if (showUI) await sim.showUI();
    ctx.info(`${recipe.name} project`);

    if (recipe.deps) {
      step('Checking JS dependencies');
      const installed = await recipe.deps(ctx);
      saveState(project, state);
      emit({ t: 'info', msg: installed ? 'Dependencies installed' : 'Dependencies unchanged' });
    }

    step('Fingerprinting native code');
    const fp = await recipe.fingerprint(ctx);
    emit({ t: 'info', msg: `${fp.hash.slice(0, 12)} via ${fp.source}` });

    let appPath = build.cachedApp(p.builds, fp.hash);
    if (!appPath || rebuild || clean) {
      const releaseBuild = await buildSlot(label, (holder) => step(`Waiting for the build of ${holder}`));
      try {
        step('Building native iOS app (the slow part, only when native code changes)');
        const built = await recipe.build(ctx);
        appPath = build.cacheApp(built, p.builds, fp.hash);
      } finally {
        releaseBuild();
      }
    } else {
      emit({ t: 'info', msg: 'Native code unchanged, reusing the cached build' });
    }

    step('Installing app');
    const meta = await kit.readAppMeta(appPath);
    await sim.terminate(dev.udid, meta.bundleId);
    await sim.install(dev.udid, appPath);

    step('Launching');
    await recipe.launch(ctx, { udid: dev.udid, appPath, meta });

    state.lastRun = { udid: dev.udid, bundleId: meta.bundleId, executable: meta.executable, at: Date.now() };
    saveState(project, state);
    emit({ t: 'done', ok: true, ms: Date.now() - started, logFile });
  } catch (err) {
    logStream.write(`\nFAILED: ${err.message}\n`);
    emit({ t: 'done', ok: false, error: err.message, tail: err.tail || [], ms: Date.now() - started, logFile });
  } finally {
    releaseDevice();
    releaseProject();
    runStep = null;
    logStream.end();
    res.end();
  }
}

// ---- simulator actions ---------------------------------------------------

// One host-log line for each change an agent (iosway mcp, which sends
// x-iosway-caller: mcp) makes. Never typed text or a push payload.
function logAgent(req, what, target, device) {
  if (req.headers['x-iosway-caller'] !== 'mcp') return;
  console.log(`[${new Date().toISOString()}] ${what} '${target ?? ''}' on ${device} (agent)`);
}

// The app under test: `bundleId`, else the one the project's last run launched.
function appOf({ bundleId, project }) {
  const id = bundleId || (isValidProjectId(project) ? loadState(project).lastRun?.bundleId : null);
  if (!id) throw new HttpError(409, 'Run the app first, so iosway knows which app this is.', { code: 'no-app' });
  return id;
}

async function simAction(req, body) {
  const { action, device, value } = body;
  const dev = await sim.resolveDevice(device);
  if (action === 'grant' && !sim.PRIVACY_SERVICES.includes(value)) {
    throw new HttpError(400, `Unknown service "${value}". One of: ${sim.PRIVACY_SERVICES.join(', ')}`);
  }
  const app = ['push', 'grant'].includes(action) ? appOf(body) : null;
  logAgent(req, `/sim ${action}`, app ?? (['url', 'location'].includes(action) ? value : ''), dev.name);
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
    case 'push': await sim.push(dev.udid, app, value || { aps: { alert: 'Hello from iosway' } }); break;
    case 'grant': await sim.grant(dev.udid, value, app); break;
    default: throw new HttpError(400, `Unknown action "${action}"`);
  }
  return { ok: true, device: dev };
}

// What `log stream` prints before the app's own lines: simctl spawn's
// "getpwuid_r did not find a match for uid 501" and the "Filtering the log
// data using ..." header.
export const logNoise = (line) => /^getpwuid_r did not find a match for uid \d+/.test(line) || /^Filtering the log data using /.test(line);

async function streamLogs(req, res, query) {
  const project = query.get('project');
  const state = isValidProjectId(project) ? loadState(project) : {};
  const udid = query.get('device') ? (await sim.resolveDevice(query.get('device'))).udid : state.lastRun?.udid;
  if (!udid) throw new HttpError(400, 'No device. Run the app once first, or pass --device.');
  const args = ['simctl', 'spawn', udid, 'log', 'stream', '--style', 'compact'];
  if (!query.get('all') && state.lastRun?.executable) args.push('--predicate', `process == "${state.lastRun.executable.replace(/"/g, '')}"`);
  res.writeHead(200, { 'content-type': 'text/plain; charset=utf-8' });
  const child = spawnTool('xcrun', args);
  for (const stream of [child.stdout, child.stderr]) {
    readline.createInterface({ input: stream }).on('line', (line) => {
      if (!logNoise(line) && !res.destroyed) res.write(`${line}\n`);
    });
  }
  child.on('error', () => res.end());
  child.on('close', () => res.end());
  req.on('close', () => child.kill());
}

// ---- live screen ---------------------------------------------------------

async function streamScreen(req, res, query, client) {
  const dev = await sim.resolveDevice(query.get('device'));
  const other = live.inUseBy(dev.udid, client.id);
  if (other) throw new HttpError(409, `${dev.name} is in use by ${other}.`);
  if (dev.state !== 'Booted') await sim.boot(dev.udid);
  const fps = Math.min(30, Math.max(1, Number(query.get('fps')) || 30));
  const boundary = 'ioswayframe';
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
  try { points = screen.screenPoints(dev.udid); } catch { /* no frame yet */ }
  return { device: dev, points, stream: screen.hubInfo(dev.udid) };
}

// ---- server --------------------------------------------------------------

// The protocol this request's client and the agent agree on (plan 2.1).
const protocolOf = (req) => negotiateProtocol(req.headers[PROTOCOL_HEADER]);

// Resolves once the server is created (listening follows); rejects when the
// host ID can't be read.
export async function startAgent({ port } = {}) {
  const cfg = loadAgentConfig();
  const agentId = await hostId();
  clients.startServing();
  macName(); // asked once at start, so /health soon has it
  const listenPort = Number(port || process.env.IOSWAY_PORT || cfg.port);

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://agent');
    const route = `${req.method} ${url.pathname}`;
    try {
      // The order of checks: docs/protocol.md, "Order of checks".
      // 1. /health: no checks.
      if (route === 'GET /health') {
        return sendJson(res, 200, {
          ok: true, name: 'iosway-host', version: VERSION, protocol: protocolOf(req),
          protocolMin: MIN_CLIENT_PROTOCOL, protocolMax: PROTOCOL, agentId, macName: macNameNow(),
          pairing: pairing.status().open, platform: process.platform, features: ['doctor'],
        });
      }
      // 2. The Mac-local admin API (loopback and the admin token).
      if (url.pathname === '/admin' || url.pathname.startsWith('/admin/')) {
        return await admin.handle(req, res, { url, adminToken: cfg.adminToken });
      }
      // 3. Pairing with a code: no bearer token, a valid client id.
      if (route === 'POST /pair/code') {
        const client = clients.clientOf(req);
        if (!client) throw new HttpError(400, 'This PC runs an older iosway. Update iosway on this PC and run "iosway pair" again.');
        const body = await readJson(req, 64 * 1024);
        const paired = pairing.tryCode(client, body.code);
        return sendJson(res, 200, { ok: true, token: paired.token, agentId, macName: macNameNow() });
      }
      // 4-6. The bearer token and the client id.
      const { client, via } = clients.authenticate(req);
      // 7. The pairing routes.
      if (route === 'DELETE /pair') {
        clients.unpair(client.id, 'unpaired itself');
        return sendJson(res, 200, { ok: true });
      }
      if (route === 'POST /token/rotate') {
        const { token, issuedAt } = clients.rotate(client);
        return sendJson(res, 200, { token, agentId, macName: macNameNow(), issuedAt });
      }
      // 8. The route; the socket is remembered so it can be cut.
      clients.track(req.socket, client.id, via);

      switch (route) {
        case 'GET /info': return sendJson(res, 200, await info(req, client, agentId));
        case 'GET /doctor': return sendJson(res, 200, { checks: (await runChecks({ scope: 'doctor' })).map(publicResult) });
        case 'GET /devices': {
          const devices = await sim.listDevices({ all: url.searchParams.has('all') });
          for (const d of devices) {
            const by = live.inUseBy(d.udid, client.id);
            if (by) d.inUseBy = by;
          }
          return sendJson(res, 200, { devices });
        }
        case 'GET /probe': {
          const target = url.searchParams.get('url') || '';
          if (!/^https?:\/\//.test(target)) throw new HttpError(400, 'Only http(s) URLs can be probed');
          return sendJson(res, 200, await kit.probe(target));
        }
        case 'POST /sync/manifest': return sendJson(res, 200, await syncManifest(await readJson(req), client));
        case 'POST /sync/upload': return sendJson(res, 200, await syncUpload(req, url.searchParams.get('project'), client));
        case 'POST /run': {
          const body = await readJson(req);
          logAgent(req, '/run run', body.project, body.device || 'the default simulator');
          return await runIos(req, res, body, client);
        }
        case 'POST /sim': return sendJson(res, 200, await simAction(req, await readJson(req)));
        case 'GET /crashes': {
          const q = url.searchParams;
          const since = q.get('since') ? new Date(q.get('since')) : null;
          if (since && Number.isNaN(since.getTime())) throw new HttpError(400, 'since must be an ISO 8601 date and time');
          const bundleId = appOf({ bundleId: q.get('bundleId'), project: q.get('project') });
          return sendJson(res, 200, { crashes: sim.listCrashes(bundleId, { since, max: 5 }) });
        }
        case 'GET /screenshot': {
          const dev = await sim.resolveDevice(url.searchParams.get('device'));
          const width = url.searchParams.get('width');
          if (width !== null && !/^\d+$/.test(width)) throw new HttpError(400, 'width must be a whole number of pixels');
          const png = await sim.screenshot(dev.udid, width === null ? null : Math.min(4000, Math.max(16, Number(width))));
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
          logAgent(req, `/record ${body.action}`, '', dev.name);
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
        case 'GET /stream': return await streamScreen(req, res, url.searchParams, client);
        case 'GET /screen': return sendJson(res, 200, await screenStatus(url.searchParams));
        case 'GET /tunnel/ports': return sendJson(res, 200, tunnel.portsFor(client.id));
        case 'POST /input': {
          const ev = await readJson(req, 64 * 1024);
          try { screen.checkInput(ev); } catch (err) { throw new HttpError(400, err.message); }
          const dev = await sim.resolveDevice(ev.device);
          // Never what is typed.
          logAgent(req, `/input ${ev.kind}`, ev.button ?? ev.key ?? (ev.nx != null ? `${ev.nx},${ev.ny}` : ''), dev.name);
          await screen.sendInput(dev.udid, ev);
          return sendJson(res, 200, { ok: true });
        }
        case 'POST /ui/describe': {
          const body = await readJson(req, 64 * 1024);
          const dev = await sim.resolveDevice(body.device);
          return sendJson(res, 200, { device: dev.name, ...(await ui.describe(dev.udid, { all: body.all === true, match: body.match })) });
        }
        case 'POST /ui/action': {
          const body = await readJson(req, 64 * 1024);
          const dev = await sim.resolveDevice(body.device);
          // Never what is typed: it may be a password.
          const at = body.label ?? body.id ?? (body.x != null ? `${body.x},${body.y}`
            : body.action === 'type' ? 'focused field' : body.text ?? body.direction);
          console.log(`[${new Date().toISOString()}] ui ${body.action} '${at}' on ${dev.name} (agent)`);
          return sendJson(res, 200, await ui.act(dev.udid, body));
        }
        case 'POST /ui/idle': {
          const body = await readJson(req, 64 * 1024);
          const dev = await sim.resolveDevice(body.device);
          return sendJson(res, 200, await ui.idle(dev.udid, body));
        }
        default: return sendJson(res, 404, { error: `No route ${route}` });
      }
    } catch (err) {
      if (res.headersSent) return res.end();
      sendJson(res, err.status || 500, { error: err.message, ...(err.body || {}), tail: err.tail });
    }
  });

  server.requestTimeout = 0; // builds can take a long time
  for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP']) {
    process.on(sig, () => {
      clients.stopAll();
      tunnel.stopAll();
      bonjour.stop();
      screen.stopAll();
      live.stopAllCompanions();
      process.exit(0);
    });
  }

  // WebSockets: /session is the PC's control connection (heartbeats, so either side
  // notices a lost connection within seconds); /live carries H.264 frames out and input in;
  // /tunnel is the PC's tunnel control connection. /tunnel/data is a raw TCP
  // stream (Upgrade: iosway-tcp) and never goes through the WebSocket server.
  const wss = new WebSocketServer({ noServer: true, perMessageDeflate: false, maxPayload: 1024 * 1024 });
  server.on('upgrade', (req, socket, head) => {
    const url = new URL(req.url, 'http://agent');
    const refuse = (status, msg) => {
      socket.write(`HTTP/1.1 ${status}\r\nx-iosway-error: ${encodeURIComponent(msg)}\r\nConnection: close\r\n\r\n`);
      socket.destroy();
    };
    if (!['/live', '/session', '/tunnel', '/tunnel/data'].includes(url.pathname)) return refuse('404 Not Found', `No route ${url.pathname}`);
    // The same checks as for requests (steps 4-6), refused as bare responses.
    let client;
    let via;
    try {
      ({ client, via } = clients.authenticate(req));
    } catch (err) {
      const status = err.status || 500;
      return refuse(`${status} ${http.STATUS_CODES[status] || 'Error'}`, err.message);
    }
    clients.track(socket, client.id, via);
    socket.setNoDelay(true);
    if (url.pathname === '/tunnel/data') return tunnel.handleData(req, socket, head, client);
    const protocol = protocolOf(req);
    wss.handleUpgrade(req, socket, head, (ws) => {
      if (url.pathname === '/session') return clients.addSession(ws, client, { protocol, via });
      if (url.pathname === '/tunnel') return tunnel.attachControl(ws, client, { protocol });
      heartbeat(ws); // a silent drop closes the viewer, which lifts a finger still held down
      live.attachViewer(ws, { device: url.searchParams.get('device'), quality: url.searchParams.get('quality'), client })
        .catch((err) => { try { ws.close(1011, err.message.slice(0, 120)); } catch { /* ignore */ } });
    });
  });
  server.on('error', async (err) => {
    if (err.code !== 'EADDRINUSE') {
      console.error(color.red(`The host could not listen on port ${listenPort}: ${err.message}`));
      process.exit(1);
    }
    // Only one agent at a time: a second one (the LaunchAgent plus a manual
    // `serve`, say) leaves quietly; anything else on the port is an error.
    if (isAgentHealth(await agentHealth(listenPort, 2000))) {
      console.log(`Another iosway-host is already running on port ${listenPort}.`);
      console.log('  Use the running one, or stop it first: iosway-host uninstall. If another program uses the port, give the host another with --port.');
      process.exit(0);
    }
    console.error(color.red(`Port ${listenPort} is used by another program. Stop it, or start the host with --port.`));
    process.exit(1);
  });
  server.listen(listenPort, '0.0.0.0', () => {
    const boundPort = server.address().port; // differs from listenPort when 0 was asked for
    console.log(color.bold(`iosway host ${VERSION} listening on port ${boundPort}`));
    console.log(`Data folder: ${agentHome}`);
    if (process.platform !== 'darwin') console.log(color.yellow('Warning: not running on macOS, so builds and simulators will fail.'));
    console.log(`\nPair a PC: run ${color.cyan('iosway-host pair')} on this Mac, then ${color.cyan('iosway pair')} on the PC.`);
    macName().then((name) => bonjour.start({ port: boundPort, agentId, macName: name }));
  });
  const stopWatching = watchStalls({ during: () => (runStep ? `run step "${runStep}"` : '') });
  server.on('close', stopWatching);
  return server;
}
