// The tunnel (docs/protocol.md, "Tunnel"): each PC holds one /tunnel control
// WebSocket; the agent listens on the Mac's 127.0.0.1 and ::1 for the PC's
// ports, and every accepted TCP connection becomes one PC-opened
// GET /tunnel/data?id= upgraded to a raw TCP stream (Upgrade: iosway-tcp).
// The agent never opens a connection to the PC.
//
// State, per PC (by client id):
//   control   the live /tunnel WebSocket, or null (lost: the grace runs)
//   ports     port -> { port, pcPort, macPort, name, servers, listening, error, connections }
//             (a Metro's macPort is picked from METRO_BASE up; 0 while it has none)
//   pending   accepted Mac-side sockets, paused, waiting for their data stream
//   streams   joined pairs { mac, pc } (the Mac-side socket and the upgraded one)
// A PC's entry lives while it has a control connection or is in its grace.
import crypto from 'node:crypto';
import net from 'node:net';
import { PROTOCOL, VERSION, heartbeat } from '../common.js';
import * as awake from './awake.js';

// Limits (plan 2.6).
export const MAX_PORTS = 16;
export const MAX_CONNECTIONS = 256; // waiting or open, per PC
export const PENDING_MS = 5000; // an accepted connection waits this long for its data stream
export const GRACE_MS = 10000; // listeners stay up this long after the control connection is lost
// Test-only: a reverse port's macPort = port + offset (0 in real use).
export const portOffset = () => Number(process.env.IOSWAY_TUNNEL_PORT_OFFSET) || 0;
// Each Metro gets its own Mac port, the first free one from here up (100 of
// them), so sessions never collide, whatever port Metro uses on its PC.
export const METRO_BASE = 18081;
const METRO_PORTS = 100;
// Test-only: IOSWAY_TUNNEL_METRO_BASE moves the range.
const metroBase = () => Number(process.env.IOSWAY_TUNNEL_METRO_BASE) || METRO_BASE;
// Test-only: shorter timers (IOSWAY_TUNNEL_PENDING_MS, IOSWAY_TUNNEL_GRACE_MS).
const msFromEnv = (name, fallback) => {
  const ms = Number(process.env[name]);
  return Number.isFinite(ms) && ms > 0 ? ms : fallback;
};
const pendingMs = () => msFromEnv('IOSWAY_TUNNEL_PENDING_MS', PENDING_MS);
const graceMs = () => msFromEnv('IOSWAY_TUNNEL_GRACE_MS', GRACE_MS);

const UPGRADE = 'iosway-tcp';
const EXPIRED_KEEP_MS = 60_000; // an expired id answers 410 (not 404) this long
const EXPIRED_MAX = 4096;

const log = (msg) => console.log(`[${new Date().toISOString()}] tunnel: ${msg}`);

const pcs = new Map(); // client id -> PC state
const pendingById = new Map(); // id -> pending entry (of any PC)
const expired = new Map(); // id -> { clientId, at }
let agentPort = null; // learnt from the control connection's socket

function pcFor(client) {
  let pc = pcs.get(client.id);
  if (!pc) {
    pc = { id: client.id, name: client.name, control: null, ports: new Map(), pending: new Set(), streams: new Set(), graceTimer: null, queue: Promise.resolve(), closed: false, limitLogged: false };
    pcs.set(client.id, pc);
  }
  pc.name = client.name || pc.name;
  return pc;
}

function send(ctl, msg) {
  if (!ctl || ctl.ws.readyState !== 1) return;
  try { ctl.ws.send(JSON.stringify(msg)); } catch { /* closing */ }
}

// A reset (RST) when the socket still has a connection, else a plain destroy.
function reset(socket) {
  if (!socket || socket.destroyed) return;
  try {
    socket.resetAndDestroy();
  } catch {
    socket.destroy();
  }
}

function remember(id, clientId) {
  const now = Date.now();
  expired.set(id, { clientId, at: now });
  if (expired.size > EXPIRED_MAX) {
    for (const [key, v] of expired) {
      if (expired.size <= EXPIRED_MAX / 2 && now - v.at < EXPIRED_KEEP_MS) break;
      expired.delete(key);
    }
  }
}

// ---- the control connection ------------------------------------------------

// A PC's /tunnel control WebSocket, after the upgrade passed the auth checks.
// `client` is { id, name }; `protocol` is the negotiated protocol for the hello.
// `agentPort` (optional) is the agent's own port, else taken from the socket.
// A newer /tunnel from the same PC closes this one with 4009 and takes over its
// listeners, pending connections and streams. Heartbeat as /session.
export function attachControl(ws, client, { protocol = PROTOCOL, agentPort: port } = {}) {
  agentPort = Number(port) || ws._socket?.localPort || agentPort;
  const pc = pcFor(client);
  pc.closed = false;
  const old = pc.control;
  const ctl = { ws };
  pc.control = ctl;
  if (pc.graceTimer) {
    clearTimeout(pc.graceTimer);
    pc.graceTimer = null;
    log(`${pc.name} is back`);
  } else if (old) {
    log(`${pc.name} opened a new tunnel; closing the old one`);
  } else {
    log(`${pc.name} connected`);
  }
  if (old) {
    try { old.ws.close(4009, 'Replaced by a newer tunnel from this PC'); } catch { /* gone */ }
  }

  heartbeat(ws);
  ws.on('error', () => {});
  ws.on('message', (data, isBinary) => onMessage(pc, ctl, data, isBinary));
  ws.on('close', () => {
    if (pc.control !== ctl) return; // replaced, or closed by closeFor
    pc.control = null;
    lost(pc);
  });

  send(ctl, { t: 'hello', version: VERSION, protocol });
  send(ctl, portsMessage(pc));
  // Connections that waited (during the grace, or announced to a replaced
  // control) are announced to this one.
  for (const entry of pc.pending) announce(entry);
}

function lost(pc) {
  const ms = graceMs();
  log(`${pc.name} lost its tunnel; keeping its ports for ${Math.round(ms / 1000)} s`);
  pc.graceTimer = setTimeout(() => {
    pc.graceTimer = null;
    if (pc.control) return;
    log(`${pc.name}'s tunnel didn't come back; closing its ports`);
    teardown(pc);
  }, ms);
  pc.graceTimer.unref();
}

function onMessage(pc, ctl, data, isBinary) {
  if (pc.control !== ctl) return;
  let msg;
  try {
    if (isBinary) throw new Error('binary');
    msg = JSON.parse(data.toString('utf8'));
  } catch {
    return send(ctl, { t: 'error', msg: 'Messages on /tunnel are JSON text.' });
  }
  if (!msg || typeof msg !== 'object' || typeof msg.t !== 'string') return send(ctl, { t: 'error', msg: 'A message needs a type in "t".' });
  if (msg.t === 'ports') {
    pc.queue = pc.queue.then(() => reconcile(pc, msg.ports)).catch((err) => log(`ports: ${err.message}`));
  } else if (msg.t === 'refused') {
    const entry = pendingById.get(String(msg.id));
    if (entry && entry.pc === pc) fail(entry, typeof msg.msg === 'string' ? msg.msg.slice(0, 200) : null);
  }
  // Unknown types are ignored (newer PCs).
}

// ---- ports -----------------------------------------------------------------

const validPort = (v) => Number.isInteger(v) && v >= 1 && v <= 65535;

function portsMessage(pc) {
  return {
    t: 'ports',
    ports: [...pc.ports.values()].map(({ port, pcPort, macPort, listening: up, error }) => (
      up ? { port, pcPort, macPort, listening: true } : { port, pcPort, macPort, listening: false, error })),
  };
}

// The PC's whole wanted set: opens new ports, closes removed ones (their open
// connections keep going), retries ports that failed, then reports.
async function reconcile(pc, list) {
  if (pc.closed) return;
  const errors = [];
  const wanted = new Map();
  if (!Array.isArray(list)) {
    errors.push('"ports" must be a list.');
  } else {
    for (const item of list) {
      const port = Number(item?.port);
      const pcPort = item?.pcPort === undefined ? port : Number(item.pcPort);
      if (!validPort(port) || !validPort(pcPort)) {
        errors.push(`Not a port: ${JSON.stringify(item?.port ?? item)}.`);
        continue;
      }
      if (wanted.has(port)) continue;
      if (wanted.size >= MAX_PORTS) {
        errors.push(`At most ${MAX_PORTS} ports can be tunnelled; port ${port} was left out.`);
        continue;
      }
      wanted.set(port, { port, pcPort, name: typeof item.name === 'string' ? item.name.slice(0, 20) : 'reverse' });
    }
  }
  for (const msg of errors) send(pc.control, { t: 'error', msg });
  if (!Array.isArray(list)) return;

  for (const [port, p] of pc.ports) {
    if (wanted.get(port)?.name === p.name) continue; // a name change reopens (Metro and reverse pick macPort differently)
    pc.ports.delete(port);
    closePort(p);
    log(`${pc.name}: closed port ${p.macPort}`);
  }
  const opening = [];
  for (const want of wanted.values()) {
    const p = pc.ports.get(want.port);
    if (p) {
      p.pcPort = want.pcPort;
      if (!p.listening) opening.push(openPort(pc, p));
    } else {
      const fresh = { ...want, macPort: want.name === 'metro' ? 0 : want.port + portOffset(), servers: [], listening: false, error: null, connections: 0, closed: false };
      pc.ports.set(want.port, fresh);
      opening.push(openPort(pc, fresh));
    }
  }
  await Promise.all(opening);
  if (!pc.closed) send(pc.control, portsMessage(pc));
}

function closePort(p) {
  p.closed = true;
  p.listening = false;
  for (const s of p.servers) s.close();
  p.servers = [];
}

function listen(server, host, port) {
  return new Promise((resolve, reject) => {
    const onError = (err) => reject(err);
    server.once('error', onError);
    server.listen({ host, port, exclusive: true }, () => {
      server.off('error', onError);
      server.on('error', (err) => log(`listener ${host}:${port}: ${err.message}`));
      resolve();
    });
  });
}

// macOS lets a socket bind 127.0.0.1:<p> while another program listens on
// *:<p> (Node sets SO_REUSEADDR), so EADDRINUSE alone misses a Metro already
// running on the Mac. A quick connect finds it. Not on other systems: there the
// bind fails as it should, and Windows takes about a second to refuse.
function answers(port) {
  if (process.platform !== 'darwin') return Promise.resolve(false);
  return new Promise((resolve) => {
    const s = net.connect({ host: '127.0.0.1', port });
    const done = (yes) => { s.destroy(); resolve(yes); };
    s.setTimeout(300, () => done(false));
    s.once('connect', () => done(true));
    s.once('error', () => done(false));
  });
}

const errorText = (macPort, err) => (
  err.code === 'EADDRINUSE' ? `Port ${macPort} is in use on the Mac.`
    : err.code === 'EACCES' ? 'Ports below 1024 can\'t be used on the Mac.'
      : `Port ${macPort} can't be used on the Mac (${err.code || err.message}).`);

// Whether another port entry (any PC's) holds Mac port `n`: listening, or a
// Metro trying it right now.
function held(self, n) {
  for (const pc of pcs.values()) {
    for (const q of pc.ports.values()) {
      if (q !== self && !q.closed && q.macPort === n && (q.listening || (q.name === 'metro' && !q.error))) return true;
    }
  }
  return false;
}

async function openPort(pc, p) {
  if (p.name !== 'metro') return bind(pc, p);
  // The lowest Mac port in the range that nobody holds and that binds. A
  // candidate is claimed (p.macPort) before the await, so ports opening at the
  // same time never pick the same one.
  const base = metroBase();
  const last = base + METRO_PORTS - 1;
  if (p.port < 1024) return bind(pc, p);
  for (let n = base; n <= Math.min(last, 65535); n++) {
    if (n === agentPort || held(p, n)) continue;
    p.macPort = n;
    const inUse = await bind(pc, p);
    if (p.listening || !inUse || p.closed || pc.closed) return;
  }
  p.macPort = 0;
  p.error = `No free port for Metro on the Mac (${base}–${last}).`;
  log(`${pc.name}: Metro on port ${p.pcPort}: ${p.error}`);
}

// Listens on p.macPort. On failure sets p.error and returns true when the port
// was in use (the Metro range then tries the next one).
async function bind(pc, p) {
  const { port, macPort } = p;
  p.error = null;
  if (port < 1024 || macPort < 1024) p.error = 'Ports below 1024 can\'t be used on the Mac.';
  else if (macPort > 65535) p.error = `Port ${macPort} can't be used on the Mac.`;
  else if (macPort === agentPort) p.error = `Port ${macPort} is the iosway host's own port.`;
  else if (await answers(macPort)) {
    p.error = `Port ${macPort} is in use on the Mac.`;
    log(`${pc.name}: port ${macPort}: ${p.error}`);
    return true;
  }
  if (p.error) {
    log(`${pc.name}: port ${macPort}: ${p.error}`);
    return false;
  }
  const make = () => net.createServer({ pauseOnConnect: true, allowHalfOpen: true }, (sock) => accept(pc, p, sock));
  const v4 = make();
  try {
    await listen(v4, '127.0.0.1', macPort);
  } catch (err) {
    p.error = errorText(macPort, err);
    log(`${pc.name}: port ${macPort}: ${p.error}`);
    return err.code === 'EADDRINUSE';
  }
  const servers = [v4];
  const v6 = make();
  try {
    await listen(v6, '::1', macPort);
    servers.push(v6);
  } catch (err) {
    // No IPv6 loopback on this Mac (EADDRNOTAVAIL; EAFNOSUPPORT without IPv6 at all).
    if (err.code !== 'EADDRNOTAVAIL' && err.code !== 'EAFNOSUPPORT') {
      v4.close();
      p.error = errorText(macPort, err);
      log(`${pc.name}: port ${macPort} on ::1: ${p.error}`);
      return err.code === 'EADDRINUSE';
    }
  }
  if (p.closed || pc.closed) { // removed or torn down while listening
    for (const s of servers) s.close();
    return false;
  }
  p.servers = servers;
  p.listening = true;
  log(`${pc.name}: localhost:${macPort} on the Mac -> port ${p.pcPort} on the PC`);
  return false;
}

// ---- connections -----------------------------------------------------------

function accept(pc, p, sock) {
  sock.on('error', () => {}); // handled by the stream or the pending entry
  if (pc.closed || pc.pending.size + pc.streams.size >= MAX_CONNECTIONS) {
    if (!pc.limitLogged) log(`${pc.name}: ${MAX_CONNECTIONS} tunnel connections already; refusing more`);
    pc.limitLogged = true;
    sock.destroy();
    return;
  }
  pc.limitLogged = false;
  const entry = { id: crypto.randomBytes(16).toString('base64url'), pc, port: p, sock, timer: null, announcedTo: null };
  pc.pending.add(entry);
  pendingById.set(entry.id, entry);
  p.connections++;
  entry.timer = setTimeout(() => fail(entry, null), pendingMs());
  entry.timer.unref();
  // The Mac-side program gave up before the PC answered.
  sock.once('close', () => { if (pendingById.get(entry.id) === entry) drop(entry); });
  if (pc.control) announce(entry);
}

function announce(entry) {
  const ctl = entry.pc.control;
  if (!ctl || entry.announcedTo === ctl) return;
  entry.announcedTo = ctl;
  send(ctl, { t: 'open', id: entry.id, port: entry.port.macPort, pcPort: entry.port.pcPort });
}

// Takes a pending entry out (the id then answers 410).
function drop(entry) {
  clearTimeout(entry.timer);
  pendingById.delete(entry.id);
  entry.pc.pending.delete(entry);
  entry.port.connections--;
  remember(entry.id, entry.pc.id);
}

// No data stream in time, or the PC said its port didn't answer.
function fail(entry, msg) {
  if (pendingById.get(entry.id) !== entry) return;
  drop(entry);
  reset(entry.sock);
  log(`PC's port ${entry.port.pcPort} didn't answer${msg ? ` (${msg})` : ''}`);
}

function refuse(socket, status, msg) {
  socket.write(`HTTP/1.1 ${status}\r\nx-iosway-error: ${encodeURIComponent(msg)}\r\nConnection: close\r\n\r\n`);
  socket.destroy();
}

// GET /tunnel/data?id=<id> with Upgrade: iosway-tcp, after the auth checks
// (`client` is the PC; the id must belong to a pending connection of that PC,
// else 404, or 410 once it expired). Answers 101 and joins `socket` (with
// `head` written first) to the waiting Mac-side connection. Never goes through
// the WebSocket server.
export function handleData(req, socket, head, client) {
  socket.on('error', () => {});
  const id = new URL(req.url, 'http://agent').searchParams.get('id') || '';
  const entry = pendingById.get(id);
  if (!entry || entry.pc.id !== client?.id) {
    // Another PC's id is unknown to this one: 404, the same as a made-up id.
    const gone = expired.get(id);
    if (client && gone?.clientId === client.id && Date.now() - gone.at < EXPIRED_KEEP_MS) return refuse(socket, '410 Gone', 'This tunnel connection has expired.');
    return refuse(socket, '404 Not Found', 'No such tunnel connection.');
  }
  if (String(req.headers.upgrade || '').toLowerCase() !== UPGRADE) {
    return refuse(socket, '400 Bad Request', `A tunnel data stream needs "Upgrade: ${UPGRADE}".`);
  }
  const { pc, port: p, sock: mac } = entry;
  clearTimeout(entry.timer);
  pendingById.delete(id);
  pc.pending.delete(entry);
  remember(id, pc.id); // a second upgrade for the same id gets 410

  socket.write(`HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: ${UPGRADE}\r\n\r\n`);
  socket.setNoDelay(true);
  mac.setNoDelay(true);
  const stream = { mac, pc: socket, release: awake.hold('tunnel') };
  pc.streams.add(stream);
  let open = 2;
  const closed = () => {
    if (--open) return;
    stream.release();
    pc.streams.delete(stream);
    p.connections--;
  };
  join(mac, socket, closed);
  if (head?.length) mac.write(head);
  mac.resume();
}

// Pipes both ways. A FIN becomes end() on the other side (pipe's default, with
// allowHalfOpen on both); an error, or a close before both directions ended
// cleanly, becomes a reset of the other side.
function join(a, b, onClose) {
  for (const [from, to] of [[a, b], [b, a]]) {
    from.pipe(to);
    from.on('error', () => reset(to));
    from.once('close', () => {
      if (!(from.readableEnded && from.writableFinished)) reset(to);
      onClose();
    });
  }
}

// ---- queries and shutdown --------------------------------------------------

// GET /tunnel/ports for one PC: { connected, ports: [{ port, pcPort, macPort,
// listening, error?, connections }] }.
export function portsFor(clientId) {
  const pc = pcs.get(clientId);
  if (!pc) return { connected: false, ports: [] };
  return {
    connected: !!pc.control,
    ports: [...pc.ports.values()].map(({ port, pcPort, macPort, listening: up, error, connections }) => (
      up ? { port, pcPort, macPort, listening: true, connections } : { port, pcPort, macPort, listening: false, error, connections })),
  };
}

// Whether a Mac port is listening for any PC's tunnel (the recipe's
// ctx.tunnel.listening(port), for the Metro warning).
export function listening(port) {
  const n = Number(port);
  for (const pc of pcs.values()) {
    for (const p of pc.ports.values()) if (p.listening && p.macPort === n) return true;
  }
  return false;
}

// Everything of one PC: listeners, pending connections (reset), streams.
function teardown(pc) {
  pc.closed = true;
  if (pc.graceTimer) clearTimeout(pc.graceTimer);
  pc.graceTimer = null;
  for (const p of pc.ports.values()) closePort(p);
  pc.ports.clear();
  for (const entry of [...pc.pending]) {
    drop(entry);
    reset(entry.sock);
  }
  for (const s of [...pc.streams]) {
    reset(s.mac);
    reset(s.pc);
  }
  if (pcs.get(pc.id) === pc) pcs.delete(pc.id);
}

// Closes one PC's tunnel at once: the control WebSocket with `code` and
// `reason` (4001 unpaired, 4003 taken over), its listeners, its pending and
// open data streams.
export function closeFor(clientId, code, reason) {
  const pc = pcs.get(clientId);
  if (!pc) return;
  const ctl = pc.control;
  pc.control = null;
  if (ctl) {
    try { ctl.ws.close(code, String(reason || '').slice(0, 120)); } catch { /* gone */ }
  }
  log(`${pc.name}: tunnel closed (${code})`);
  teardown(pc);
}

// Agent shutdown: closes every listener and stream (1001 to the control sockets).
export function stopAll() {
  for (const id of [...pcs.keys()]) closeFor(id, 1001, 'host stopping');
}
