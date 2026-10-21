import fs from 'node:fs';
import path from 'node:path';
import { HEARTBEAT_TIMEOUT_MS, PROTOCOL, VERSION, heartbeat } from '../common.js';
import * as awake from './awake.js';
import { writeStatus } from './runtime.js';
import { agentHome } from './state.js';

// The Mac works with one PC at a time: the one that paired last. Requests from
// any other PC are refused, even with the right token, until it pairs (which
// is refused while the current PC is connected, unless forced).

const FILE = path.join(agentHome, 'client.json');
const log = (msg) => console.log(`[${new Date().toISOString()}] clients: ${msg}`);

let bound = (() => {
  try { return JSON.parse(fs.readFileSync(FILE, 'utf8')); } catch { return null; }
})();
const sessions = new Set(); // { ws, hb, release } control connections from the paired PC
const sockets = new Set(); // every TCP connection the paired PC has open

export function clientOf(req) {
  const id = String(req.headers['x-devbridge-client'] || '');
  const name = String(req.headers['x-devbridge-client-name'] || '').replace(/[^\x20-\x7e]/g, '').slice(0, 80) || 'another PC';
  return /^[A-Za-z0-9_-]{8,64}$/.test(id) ? { id, name } : null;
}

export const pairedClient = () => bound;
// Whether a PC (the paired one when `id` is left out) has a control connection
// open. M3 (W1): counts /session and /tunnel (tunnel.portsFor(id).connected).
export const isConnected = (id) => sessions.size > 0 && (id === undefined || id === bound?.id);

// The status file's `connected`: the paired PC's name while it has a session open.
const reportConnected = () => writeStatus({ connected: sessions.size ? bound?.name || null : null });

// Returns null when the request may go ahead, otherwise the reason it can't.
export function rejectReason(client) {
  if (!client) return 'This PC runs an older devbridge. Update devbridge on this PC and run "devbridge pair" again.';
  if (!bound) {
    // First PC after upgrading from a version without pairing records.
    bind(client);
    return null;
  }
  if (bound.id === client.id) return null;
  return `This Mac is paired with ${bound.name}. Run "devbridge pair" on this PC to switch the Mac to it.`;
}

export function pair(client, { force = false } = {}) {
  if (bound && bound.id !== client.id && isConnected() && !force) {
    const err = new Error(`This Mac is in use by ${bound.name} right now. Pair again with --force to take it over.`);
    err.status = 409;
    throw err;
  }
  const previous = bound && bound.id !== client.id ? bound : null;
  bind(client);
  return { previous: previous?.name || null };
}

function bind(client) {
  const previous = bound;
  bound = { id: client.id, name: client.name, pairedAt: new Date().toISOString() };
  fs.mkdirSync(agentHome, { recursive: true });
  fs.writeFileSync(FILE, JSON.stringify(bound, null, 2), { mode: 0o600 });
  if (previous && previous.id !== client.id) {
    log(`paired with ${client.name}; disconnecting ${previous.name}`);
    // Only the old PC's connections; give its close message a moment to arrive.
    const old = [...sockets];
    sockets.clear();
    for (const s of sessions) s.ws.close(4003, `This Mac was paired with ${client.name}`.slice(0, 120));
    sessions.clear();
    reportConnected();
    setTimeout(() => { for (const socket of old) socket.destroy(); }, 300).unref();
  } else {
    log(`paired with ${client.name}`);
  }
}

// M3 (W1) rewrites this module: clients.json with a record and a token for each
// PC, and authenticate(req), admit(client), claim(client, { force }) (was pair),
// issueToken(client, via), rotate(client), unpair(id, why), list() and
// revokeShared(). Sockets and sessions are then tracked per client id.

// Lets `client` ({ id, name }) in, or throws an error with `status` and `code`.
// W0: today's rule (one paired PC, 403 other-client). M3 (W1): the active PC goes
// through; another paired PC becomes the active one if the active PC has no
// /session or /tunnel open; otherwise 403 in-use.
export function admit(client) {
  const reason = rejectReason(client);
  if (!reason) return;
  const err = new Error(reason);
  err.status = 403;
  err.code = 'other-client';
  throw err;
}

// Remember the connection so it can be cut when the PC disappears or is replaced.
// `clientId` is the PC it belongs to (W0: ignored; there is one paired PC).
export function track(socket, clientId) {
  void clientId;
  if (sockets.has(socket)) return;
  sockets.add(socket);
  socket.once('close', () => sockets.delete(socket));
}

function dropAll() {
  for (const socket of sockets) socket.destroy();
  sockets.clear();
}

// `protocol` is the one negotiated with this PC (negotiateProtocol in common.js),
// reported in the hello.
export function addSession(ws, client, { protocol = PROTOCOL } = {}) {
  // Keep the Mac awake while the PC is connected; released once, whichever way the session ends.
  const entry = { ws, hb: null, release: awake.hold('pc') };
  sessions.add(entry);
  reportConnected();
  log(`${client.name} connected`);
  const lost = (why) => {
    entry.release();
    if (!sessions.delete(entry)) return;
    reportConnected();
    // If no other control connection from the PC is still answering, the PC is
    // gone: end its streams, live views and log tails so nothing keeps running for it.
    const others = [...sessions].some((s) => Date.now() - s.hb.lastSeen() < HEARTBEAT_TIMEOUT_MS);
    log(`${client.name} ${why}${others ? '' : '; closing its connections'}`);
    if (!others) dropAll();
  };
  entry.hb = heartbeat(ws, { onDead: () => lost('stopped answering') });
  ws.on('close', (code) => {
    entry.release();
    // 1006: the connection ended without a close handshake (network loss, crash).
    if (code === 1006) lost('dropped the connection');
    else if (sessions.delete(entry)) {
      reportConnected();
      log(`${client.name} disconnected`);
    }
  });
  ws.send(JSON.stringify({ t: 'hello', version: VERSION, protocol }));
}
