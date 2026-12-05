// The PCs this Mac knows (docs/protocol.md, "Authentication and the paired PCs").
//
// ~/.iosway/clients.json (0600):
//   { version: 1,
//     pcs: [ { id, name, via: "code", tokenHash, prevTokenHash, prevValidUntil,
//              tokenIssuedAt, pairedAt, lastSeenAt } ] }
// - Up to 16 PCs. Only SHA-256 hashes (base64url) of their tokens are stored.
// - Any paired PC works with the Mac, several at once.
//
// "Connected": a PC is connected while it has a /session open (tracked here)
// or a /tunnel control connection up. For the tunnel this module asks
// tunnel.portsFor(id).connected, so tunnel.js needs no hook into this module;
// it only calls track(socket, id) for its sockets. tunnel.js may call
// reportConnected() when its control connection comes or goes, to refresh the
// status file's `connected` at once (otherwise it is refreshed on the next
// session change).
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { HEARTBEAT_TIMEOUT_MS, PROTOCOL, VERSION, heartbeat } from '../common.js';
import * as awake from './awake.js';
import { writeStatus } from './runtime.js';
import { agentHome, newToken } from './state.js';
import * as tunnel from './tunnel.js';

export const MAX_PCS = 16;
export const GRACE_MS = 7 * 24 * 60 * 60 * 1000; // a rotated token stays valid this long
export const TOUCH_MS = 60 * 1000; // lastSeenAt and name changes are written at most this often

const FILE = path.join(agentHome, 'clients.json');
const log = (msg) => console.log(`[${new Date().toISOString()}] clients: ${msg}`);

export const UNPAIRED_REASON = 'This PC was unpaired on the Mac. Pair again: iosway pair';
const NOT_PAIRED = 'This PC isn\'t paired with this Mac. Pair again: iosway pair';
const OTHER_PCS_TOKEN = 'This token belongs to another PC. Pair again: iosway pair';
const OLD_PC = 'This PC runs an older iosway. Update iosway on this PC and run "iosway pair" again.';

// An error with an HTTP status, and extra JSON fields for the body (`code`, ...).
// The server sends { error: message, ...body }; upgrades send the message in
// x-iosway-error.
export class HttpError extends Error {
  constructor(status, message, body = {}) {
    super(message);
    this.status = status;
    this.body = body;
    if (body.code) this.code = body.code;
  }
}

// ---- time (a seam for the rotation grace in tests) ---------------------------

let clock = () => Date.now();
export function setClock(fn) { clock = fn || (() => Date.now()); }
const now = () => clock();
const iso = (ms = now()) => new Date(ms).toISOString();

// ---- storage -----------------------------------------------------------------

export const hashToken = (token) => crypto.createHash('sha256').update(String(token)).digest('base64url');

function readJson(file) {
  try { return JSON.parse(fs.readFileSync(file, 'utf8')); } catch { return null; }
}

function cleanRecord(pc) {
  return {
    id: String(pc.id),
    name: String(pc.name || 'another PC'),
    via: 'code', // ponytail: the only way to pair since 0.8
    tokenHash: pc.tokenHash || null,
    prevTokenHash: pc.prevTokenHash || null,
    prevValidUntil: pc.prevValidUntil || null,
    tokenIssuedAt: pc.tokenIssuedAt || null,
    pairedAt: pc.pairedAt || null,
    lastSeenAt: pc.lastSeenAt || null,
  };
}

// clients.json as it is on disk: { db }, `db` being { version, pcs }.
export function readDb() {
  const raw = readJson(FILE);
  if (raw && Array.isArray(raw.pcs)) {
    const pcs = raw.pcs.filter((pc) => pc && typeof pc.id === 'string').map(cleanRecord).slice(0, MAX_PCS);
    return { db: { version: 1, pcs } };
  }
  return { db: { version: 1, pcs: [] } };
}

function writeFileAtomic(file, text) {
  const tmp = `${file}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, text, { mode: 0o600 });
  try { fs.chmodSync(tmp, 0o600); } catch { /* not on Windows */ }
  fs.renameSync(tmp, file);
}

export function writeDb(d) {
  fs.mkdirSync(agentHome, { recursive: true });
  writeFileAtomic(FILE, JSON.stringify(d, null, 2));
}

let { db } = readDb();

let dirty = false;
let lastWrite = 0;
let touchTimer = null;

// A failed write (Windows refuses the rename while another process has the file
// open) is retried, so a pairing or a new token is never lost on disk; the error
// is logged once it has failed SAVE_RETRIES times in a row.
const SAVE_RETRIES = 20;
const SAVE_RETRY_MS = 50;
let saveFailures = 0;
let retryTimer = null;
function save() {
  dirty = false;
  lastWrite = now();
  if (touchTimer) { clearTimeout(touchTimer); touchTimer = null; }
  if (retryTimer) { clearTimeout(retryTimer); retryTimer = null; }
  try {
    writeDb(db);
    saveFailures = 0;
  } catch (err) {
    saveFailures += 1;
    if (saveFailures === SAVE_RETRIES) console.error(`Could not write ${FILE}: ${err.message}`);
    dirty = true; // the exit hook tries once more
    if (saveFailures < SAVE_RETRIES * 10) {
      retryTimer = setTimeout(() => { retryTimer = null; save(); }, SAVE_RETRY_MS);
      retryTimer.unref();
    }
  }
}

// lastSeenAt and name changes: kept in memory, written at most once a minute.
function saveSoon() {
  dirty = true;
  if (touchTimer) return;
  const wait = Math.max(0, lastWrite + TOUCH_MS - now());
  if (wait === 0) return save();
  touchTimer = setTimeout(() => { touchTimer = null; if (dirty) save(); }, wait);
  touchTimer.unref();
}
process.once('exit', () => { if (dirty) save(); });

const find = (id) => db.pcs.find((pc) => pc.id === id) || null;

// Set by the server at start: only the agent writes the status file (a
// iosway-host command that edits clients.json must not).
let serving = false;
export function startServing() {
  serving = true;
}

// ---- connections, per PC -----------------------------------------------------

// id -> { sessions: Set<{ ws, hb, release, via }>, sockets: Map<socket, via> }
const conns = new Map();
function connsOf(id) {
  let c = conns.get(id);
  if (!c) conns.set(id, c = { sessions: new Set(), sockets: new Map() });
  return c;
}

// Whether a PC is connected: a /session open here, or its /tunnel control
// connection up (tunnel.portsFor).
export function isConnected(id) {
  if (conns.get(id)?.sessions.size) return true;
  try { return Boolean(tunnel.portsFor(id)?.connected); } catch { return false; }
}

// The names of the connected PCs, in pairing order.
export const connectedNames = () => db.pcs.filter((pc) => isConnected(pc.id)).map((pc) => pc.name);

// The status file's `connected`: the connected PCs' names.
export function reportConnected() {
  if (!serving) return;
  writeStatus({ connected: connectedNames() });
}

// Closes a PC's /session and /tunnel with `code`, and destroys its other
// sockets a moment later (so the close message arrives first).
function disconnect(id, code, reason) {
  const c = conns.get(id);
  const sessions = c ? [...c.sessions] : [];
  const sockets = c ? [...c.sockets.keys()] : [];
  if (c) {
    for (const s of sessions) c.sessions.delete(s);
    for (const s of sockets) { c.sockets.delete(s); owner.delete(s); }
  }
  for (const s of sessions) {
    try { s.ws.close(code, reason.slice(0, 120)); } catch { /* closing */ }
  }
  try { tunnel.closeFor(id, code, reason.slice(0, 120)); } catch { /* no tunnel */ }
  // A socket another PC used in the meantime (a keep-alive connection) is now its.
  if (sockets.length) setTimeout(() => { for (const socket of sockets) if (!owner.has(socket)) socket.destroy(); }, 300).unref();
  reportConnected();
  return sessions.length + sockets.length;
}

// Remember a connection, so it can be cut when its PC goes away or is
// unpaired. `clientId` is the PC; `via` is how it authenticated (always "pc"
// since 0.8). A keep-alive socket belongs to the PC whose request came on it last.
const owner = new WeakMap(); // socket -> clientId
export function track(socket, clientId, via = 'pc') {
  const prev = owner.get(socket);
  if (prev !== undefined && prev !== clientId) conns.get(prev)?.sockets.delete(socket);
  const c = connsOf(clientId);
  c.sockets.set(socket, via);
  if (prev === undefined && !socket.destroyed) {
    socket.once('close', () => {
      conns.get(owner.get(socket))?.sockets.delete(socket);
      owner.delete(socket);
    });
  }
  owner.set(socket, clientId);
}

// Destroys every socket of one PC (its session is gone).
function dropAll(id) {
  const c = conns.get(id);
  if (!c) return;
  for (const socket of c.sockets.keys()) { owner.delete(socket); socket.destroy(); }
  c.sockets.clear();
}

// `protocol` is the one negotiated with this PC (negotiateProtocol in common.js),
// reported in the hello. `via` is how it authenticated.
export function addSession(ws, client, { protocol = PROTOCOL, via = client.via || 'pc' } = {}) {
  const c = connsOf(client.id);
  // Keep the Mac awake while the PC is connected; released once, whichever way the session ends.
  const entry = { ws, hb: null, release: awake.hold('pc'), via };
  c.sessions.add(entry);
  reportConnected();
  log(`${client.name} connected`);
  const lost = (why) => {
    entry.release();
    if (!c.sessions.delete(entry)) return;
    reportConnected();
    // If no other control connection from the PC is still answering (another
    // session, or its tunnel), the PC is gone: end its streams, live views and
    // log tails so nothing keeps running for it.
    const others = [...c.sessions].some((s) => Date.now() - s.hb.lastSeen() < HEARTBEAT_TIMEOUT_MS)
      || isConnected(client.id);
    log(`${client.name} ${why}${others ? '' : '; closing its connections'}`);
    if (!others) dropAll(client.id);
  };
  entry.hb = heartbeat(ws, { onDead: () => lost('stopped answering') });
  ws.on('close', (code) => {
    entry.release();
    // 1006: the connection ended without a close handshake (network loss, crash).
    if (code === 1006) lost('dropped the connection');
    else if (c.sessions.delete(entry)) {
      reportConnected();
      log(`${client.name} disconnected`);
    }
  });
  ws.send(JSON.stringify({ t: 'hello', version: VERSION, protocol }));
}

// Agent shutdown: 1001 to every session.
export function stopAll() {
  for (const c of conns.values()) {
    for (const s of c.sessions) {
      try { s.ws.close(1001, 'The host is stopping'); } catch { /* closing */ }
    }
  }
}

// ---- identity and authentication ----------------------------------------------

// { id, name } from the x-iosway-client headers, or null when the id is missing or malformed.
export function clientOf(req) {
  const id = String(req.headers['x-iosway-client'] || '');
  const name = String(req.headers['x-iosway-client-name'] || '').replace(/[^\x20-\x7e]/g, '').slice(0, 80) || 'another PC';
  return /^[A-Za-z0-9_-]{8,64}$/.test(id) ? { id, name } : null;
}

function bearer(req) {
  const m = /^Bearer (\S+)$/.exec(String(req.headers.authorization || ''));
  return m ? m[1] : null;
}

function sameHash(a, b) {
  if (!a || !b) return false;
  const x = Buffer.from(a);
  const y = Buffer.from(b);
  return x.length === y.length && crypto.timingSafeEqual(x, y);
}

// The record whose own token (or, during its grace, previous token) this is.
function recordForToken(token) {
  const h = hashToken(token);
  const t = now();
  let found = null;
  for (const pc of db.pcs) {
    // Every record is checked, so the time doesn't say which one matched.
    const cur = sameHash(pc.tokenHash, h);
    const prev = sameHash(pc.prevTokenHash, h) && pc.prevValidUntil && Date.parse(pc.prevValidUntil) > t;
    if ((cur || prev) && !found) found = pc;
  }
  return found;
}

// Steps 4 to 6 of the order of checks (docs/protocol.md): the bearer token,
// then the client id. Returns { client: { id, name, via }, record, via }, where
// `via` is "pc" (the PC's own token, the only kind).
// Throws an HttpError (401, or 403 other-client).
export function authenticate(req) {
  const token = bearer(req);
  const record = token ? recordForToken(token) : null;
  if (!record) throw new HttpError(401, NOT_PAIRED);
  const via = 'pc';
  const header = clientOf(req);
  if (!header) throw new HttpError(403, OLD_PC, { code: 'other-client' });
  if (header.id !== record.id) throw new HttpError(401, OTHER_PCS_TOKEN);
  touch(record, header.name);
  return { client: { ...header, via }, record, via };
}

function touch(record, name) {
  record.lastSeenAt = iso();
  if (name && name !== 'another PC' && name !== record.name) record.name = name;
  saveSoon();
}

// ---- records -------------------------------------------------------------------

function tooMany() {
  return new HttpError(403, `This Mac already has ${MAX_PCS} paired PCs. Unpair one on the Mac first: iosway-host pcs, then iosway-host unpair <name>.`, { code: 'too-many-pcs' });
}

// Whether `id` could get a record (it has one, or there is room).
export const canPair = (id) => Boolean(find(id)) || db.pcs.length < MAX_PCS;

function ensureRecord(client) {
  let rec = find(client.id);
  if (rec) {
    if (client.name && client.name !== 'another PC') rec.name = client.name;
    return rec;
  }
  if (db.pcs.length >= MAX_PCS) throw tooMany();
  rec = cleanRecord({ id: client.id, name: client.name, pairedAt: iso(), lastSeenAt: iso() });
  db.pcs.push(rec);
  return rec;
}

// A new own token for `client` (made the record's only token). Returns { token, issuedAt }.
export function issueToken(client) {
  const rec = ensureRecord(client);
  const token = newToken();
  rec.tokenHash = hashToken(token);
  rec.prevTokenHash = null;
  rec.prevValidUntil = null;
  rec.tokenIssuedAt = iso();
  save();
  return { token, issuedAt: rec.tokenIssuedAt };
}

// Code pairing, once the code was right: a new token. { token, issuedAt }.
export function pairWithCode(client) {
  if (!canPair(client.id)) throw tooMany();
  const rec = ensureRecord(client);
  rec.pairedAt = iso();
  log(`paired with ${rec.name}`);
  return issueToken(client);
}

// POST /token/rotate: a new token, and the old one stays valid for 7 days.
// Returns { token, issuedAt }.
export function rotate(client) {
  const rec = find(client.id);
  const token = newToken();
  rec.prevTokenHash = rec.tokenHash;
  rec.prevValidUntil = iso(now() + GRACE_MS);
  rec.tokenHash = hashToken(token);
  rec.tokenIssuedAt = iso();
  save();
  log(`${rec.name} rotated its token`);
  return { token, issuedAt: rec.tokenIssuedAt };
}

// Removes a PC: its record and token go, its connections get 4001. Returns the
// removed record, or null when there was none.
export function unpair(id, why = 'unpaired') {
  const rec = find(id);
  if (rec) {
    db.pcs = db.pcs.filter((pc) => pc.id !== id);
    save();
    log(`${rec.name} ${why}`);
  }
  disconnect(id, 4001, UNPAIRED_REASON);
  return rec;
}

// The paired PCs, without their hashes: [{ id, name, via, pairedAt, lastSeenAt,
// tokenIssuedAt, ownToken, connected }].
export function list() {
  return db.pcs.map((pc) => publicRecord(pc, { connected: isConnected(pc.id) }));
}

export function publicRecord(pc, extra = {}) {
  return {
    id: pc.id, name: pc.name, via: pc.via, pairedAt: pc.pairedAt, lastSeenAt: pc.lastSeenAt,
    tokenIssuedAt: pc.tokenIssuedAt, ownToken: Boolean(pc.tokenHash), ...extra,
  };
}

