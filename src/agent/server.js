import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import * as tar from 'tar';
import { WebSocketServer } from 'ws';
import { MIN_CLIENT_PROTOCOL, PROTOCOL, PROTOCOL_HEADER, VERSION, color, heartbeat, isSafeRelPath, isValidProjectId, negotiateProtocol, sha1File } from '../common.js';
import * as awake from './awake.js';
import * as bonjour from './bonjour.js';
import * as build from './build.js';
import * as clients from './clients.js';
import { spawnTool } from './exec.js';
import * as live from './live.js';
import { developerDir as findDeveloperDir, freeDiskGB, macosVersion, probe, xcodeVersion } from './macinfo.js';
import { pickRecipe } from './recipes/index.js';
import * as kit from './recipes/kit.js';
import * as record from './record.js';
import { agentHealth, isAgentHealth, writeStatus } from './runtime.js';
import * as screen from './screen.js';
import { retireLegacyJob } from './service.js';
import * as sim from './sim.js';
import * as tunnel from './tunnel.js';
import { agentHome, loadAgentConfig, loadState, pairCommand, projectPaths, saveState } from './state.js';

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

// Marks the Mac busy and keeps it awake until the returned release() is called
// (calling it again does nothing).
function claim(label) {
  if (busy) throw new HttpError(409, `The Mac is busy (${busy}). Try again when it finishes.`);
  busy = label;
  writeStatus({ busy }, { now: true }); // not debounced: `clean` checks it before deleting builds
  const unhold = awake.hold(label);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    busy = null;
    writeStatus({ busy });
    unhold();
  };
}

async function info() {
  const developerDir = await findDeveloperDir();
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
    pairedWith: clients.pairedClient()?.name || null,
    node: process.version,
    arch: process.arch,
    memoryGB: Math.round(os.totalmem() / 1e9),
    freeMemoryGB: Number((os.freemem() / 1e9).toFixed(1)),
    freeDiskGB: await freeDiskGB(),
    awake: awake.awakeStatus(),
  };
}

// ---- sync ----------------------------------------------------------------

async function syncManifest(body) {
  const { project, files } = body;
  const p = requireProject(project);
  if (!files || typeof files !== 'object') throw new HttpError(400, 'Missing files');
  const release = claim('sync');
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

async function syncUpload(req, project) {
  const p = requireProject(project);
  const release = claim('sync');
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

async function runIos(req, res, body) {
  const { project, device, rebuild = false, clean = false, cng = true, showUI = false } = body;
  const devServerUrl = body.devServerUrl || body.metroUrl;
  const p = requireProject(project);
  if (!fs.existsSync(p.src)) throw new HttpError(400, 'Project has not been synced yet');
  let recipe;
  try {
    recipe = pickRecipe(p.src, body.recipe);
  } catch (err) {
    throw new HttpError(400, err.message);
  }
  const release = claim('build');
  try {
    await runClaimed(res, { project, device, rebuild, clean, cng, showUI, devServerUrl, p, recipe });
  } finally {
    release();
  }
}

// The run itself, while claim('build') is held.
async function runClaimed(res, { project, device, rebuild, clean, cng, showUI, devServerUrl, p, recipe }) {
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

  const ctx = {
    src: p.src,
    derived: p.derived,
    state,
    options: { cng, clean, devServerUrl },
    sim,
    onLine,
    step,
    info: (msg) => emit({ t: 'info', msg }),
    warn: (msg) => emit({ t: 'warn', msg }),
  };

  try {
    step('Preparing simulator');
    const dev = await sim.resolveDevice(device);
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
      step('Building native iOS app (the slow part, only when native code changes)');
      const built = await recipe.build(ctx);
      appPath = build.cacheApp(built, p.builds, fp.hash);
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
  const child = spawnTool('xcrun', args);
  child.stdout.pipe(res);
  child.stderr.pipe(res);
  child.on('error', () => res.end());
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
  try { points = screen.screenPoints(dev.udid); } catch { /* no frame yet */ }
  return { device: dev, points, stream: screen.hubInfo(dev.udid) };
}

// ---- server --------------------------------------------------------------

// The agent's protocol range. DEVBRIDGE_FAKE_PROTOCOL (tests only) lowers the
// top, so the agent behaves as a protocol-1 (0.6) agent for the client.
function protocolRange() {
  const fake = Number(process.env.DEVBRIDGE_FAKE_PROTOCOL);
  const max = Number.isInteger(fake) && fake >= MIN_CLIENT_PROTOCOL && fake < PROTOCOL ? fake : PROTOCOL;
  return { min: MIN_CLIENT_PROTOCOL, max };
}

// The protocol this request's client and the agent agree on (plan 2.1).
const protocolOf = (req) => negotiateProtocol(req.headers[PROTOCOL_HEADER], protocolRange());

export function startAgent({ port } = {}) {
  const cfg = loadAgentConfig();
  const listenPort = Number(port || process.env.DEVBRIDGE_PORT || cfg.port);

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, 'http://agent');
    const route = `${req.method} ${url.pathname}`;
    try {
      if (route === 'GET /health') {
        const { min, max } = protocolRange();
        return sendJson(res, 200, {
          ok: true, name: 'devbridge-agent', version: VERSION, protocol: protocolOf(req),
          protocolMin: min, protocolMax: max, platform: process.platform,
        });
      }
      if (!checkAuth(req, cfg.token)) return sendJson(res, 401, { error: 'Bad or missing token. Pair again with "devbridge pair".' });
      const client = clients.clientOf(req);
      if (route === 'POST /pair') {
        if (!client) throw new HttpError(400, 'This PC runs an older devbridge. Update devbridge on this PC and run "devbridge pair" again.');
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
          return sendJson(res, 200, await kit.probe(target));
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
        case 'GET /tunnel/ports': return sendJson(res, 200, tunnel.portsFor(client.id));
        case 'POST /input': {
          const ev = await readJson(req, 64 * 1024);
          try { screen.checkInput(ev); } catch (err) { throw new HttpError(400, err.message); }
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
  // stream (Upgrade: devbridge-tcp) and never goes through the WebSocket server.
  const wss = new WebSocketServer({ noServer: true, perMessageDeflate: false, maxPayload: 1024 * 1024 });
  server.on('upgrade', (req, socket, head) => {
    const url = new URL(req.url, 'http://agent');
    const refuse = (status, msg) => {
      socket.write(`HTTP/1.1 ${status}\r\nx-devbridge-error: ${encodeURIComponent(msg)}\r\nConnection: close\r\n\r\n`);
      socket.destroy();
    };
    if (!['/live', '/session', '/tunnel', '/tunnel/data'].includes(url.pathname)) return refuse('404 Not Found', `No route ${url.pathname}`);
    if (!checkAuth(req, cfg.token)) return refuse('401 Unauthorized', 'The Mac rejected the token. Pair again.');
    const client = clients.clientOf(req);
    const rejected = clients.rejectReason(client);
    if (rejected) return refuse('403 Forbidden', rejected);
    clients.track(socket, client.id);
    socket.setNoDelay(true);
    if (url.pathname === '/tunnel/data') return tunnel.handleData(req, socket, head, client);
    const protocol = protocolOf(req);
    wss.handleUpgrade(req, socket, head, (ws) => {
      if (url.pathname === '/session') return clients.addSession(ws, client, { protocol });
      if (url.pathname === '/tunnel') return tunnel.attachControl(ws, client, { protocol });
      heartbeat(ws); // a silent drop closes the viewer, which lifts a finger still held down
      live.attachViewer(ws, { device: url.searchParams.get('device'), quality: url.searchParams.get('quality') })
        .catch((err) => { try { ws.close(1011, err.message.slice(0, 120)); } catch { /* ignore */ } });
    });
  });
  server.on('error', async (err) => {
    if (err.code !== 'EADDRINUSE') {
      console.error(color.red(`The agent could not listen on port ${listenPort}: ${err.message}`));
      process.exit(1);
    }
    // Only one agent at a time: a second one (brew service plus a manual
    // `serve`, say) leaves quietly; anything else on the port is an error.
    if (isAgentHealth(await agentHealth(listenPort, 2000))) {
      console.log(`Another devbridge agent is already running on port ${listenPort}.`);
      retireLegacyJob(); // the old KeepAlive LaunchAgent would otherwise restart us forever
      process.exit(0);
    }
    console.error(color.red(`Port ${listenPort} is used by another program. Stop it, or start the agent with --port.`));
    process.exit(1);
  });
  server.listen(listenPort, '0.0.0.0', () => {
    const boundPort = server.address().port; // differs from listenPort when 0 was asked for
    const addrs = Object.values(os.networkInterfaces()).flat()
      .filter((a) => a && a.family === 'IPv4' && !a.internal).map((a) => a.address);
    console.log(color.bold(`devbridge agent ${VERSION} listening on port ${boundPort}`));
    console.log(`Data folder: ${agentHome}`);
    if (process.platform !== 'darwin') console.log(color.yellow('Warning: not running on macOS, so builds and simulators will fail.'));
    console.log('\nPair from your Windows PC with:');
    for (const a of addrs.length ? addrs : ['<mac-ip>']) {
      console.log(color.cyan(`  ${pairCommand(a, cfg.token, boundPort)}`));
    }
    // W1 passes agent.json's agentId and state.macName() here.
    bonjour.start({ port: boundPort, agentId: cfg.agentId, macName: os.hostname().replace(/\.local$/i, '') });
  });
  return server;
}
