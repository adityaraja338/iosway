// The PCs this Mac knows (docs/protocol.md, "Authentication and the paired PC").
//
// ~/.devbridge/clients.json (0600):
//   { version: 1, active: "<clientId>" | null,
//     pcs: [ { id, name, via: "code" | "shared", tokenHash, prevTokenHash, prevValidUntil,
//              tokenIssuedAt, pairedAt, lastSeenAt } ] }
// - Up to 16 PCs. Only SHA-256 hashes (base64url) of their tokens are stored.
// - The Mac works with one PC at a time, the active one. Another paired PC
//   becomes the active one by itself when the active PC isn't connected;
//   otherwise it gets 403 in-use (or takes over with POST /pair { force }).
// - Migration: an existing client.json { id, name, pairedAt } (0.6) becomes one
//   PC, via "shared", active. Throughout 0.7.x client.json is also written
//   (the active PC), so an agent downgraded to 0.6 still knows its PC.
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
import { HEARTBEAT_TIMEOUT_MS, PROTOCOL, PROTOCOL_HEADER, VERSION, heartbeat } from '../common.js';
import * as awake from './awake.js';
import { writeStatus } from './runtime.js';
import { agentHome, newToken, removeSharedToken } from './state.js';
import * as tunnel from './tunnel.js';

export const MAX_PCS = 16;
export const GRACE_MS = 7 * 24 * 60 * 60 * 1000; // a rotated token stays valid this long
export const TOUCH_MS = 60 * 1000; // lastSeenAt and name changes are written at most this often

const FILE = path.join(agentHome, 'clients.json');
const LEGACY_FILE = path.join(agentHome, 'client.json');
const log = (msg) => console.log(`[${new Date().toISOString()}] clients: ${msg}`);

export const UNPAIRED_REASON = 'This PC was unpaired on the Mac. Pair again: devbridge pair';
const NOT_PAIRED = 'This PC isn\'t paired with this Mac. Pair again: devbridge pair';
const PAIRS_WITH_CODE = 'This Mac pairs with a code now. Install devbridge 0.7 on this PC and run devbridge pair.';
const OTHER_PCS_TOKEN = 'This token belongs to another PC. Pair again: devbridge pair';
const OLD_PC = 'This PC runs an older devbridge. Update devbridge on this PC and run "devbridge pair" again.';

// An error with an HTTP status, and extra JSON fields for the body (`code`, ...).
// The server sends { error: message, ...body }; upgrades send the message in
// x-devbridge-error.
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
    via: pc.via === 'code' ? 'code' : 'shared',
    tokenHash: pc.tokenHash || null,
    prevTokenHash: pc.prevTokenHash || null,
    prevValidUntil: pc.prevValidUntil || null,
    tokenIssuedAt: pc.tokenIssuedAt || null,
    pairedAt: pc.pairedAt || null,
    lastSeenAt: pc.lastSeenAt || null,
  };
}

// clients.json as it is on disk, migrated from client.json if there is none.
// { db, migrated }; `db` is { version, active, pcs }.
export function readDb() {
  const raw = readJson(FILE);
  if (raw && Array.isArray(raw.pcs)) {
    const pcs = raw.pcs.filter((pc) => pc && typeof pc.id === 'string').map(cleanRecord).slice(0, MAX_PCS);
    const active = pcs.some((pc) => pc.id === raw.active) ? raw.active : null;
    return { db: { version: 1, active, pcs }, migrated: false };
  }
  const legacy = readJson(LEGACY_FILE);
  if (legacy && typeof legacy.id === 'string') {
    const pc = cleanRecord({ id: legacy.id, name: legacy.name, via: 'shared', pairedAt: legacy.pairedAt });
    return { db: { version: 1, active: pc.id, pcs: [pc] }, migrated: true };
  }
  return { db: { version: 1, active: null, pcs: [] }, migrated: false };
}

function writeFileAtomic(file, text) {
  const tmp = `${file}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, text, { mode: 0o600 });
  try { fs.chmodSync(tmp, 0o600); } catch { /* not on Windows */ }
  fs.renameSync(tmp, file);
}

// Writes clients.json and the 0.6 mirror, client.json (the active PC's
// { id, name, pairedAt }, or no file when there is no active PC).
export function writeDb(d) {
  fs.mkdirSync(agentHome, { recursive: true });
  writeFileAtomic(FILE, JSON.stringify(d, null, 2));
  const active = d.pcs.find((pc) => pc.id === d.active);
  if (active) writeFileAtomic(LEGACY_FILE, JSON.stringify({ id: active.id, name: active.name, pairedAt: active.pairedAt }, null, 2));
  else fs.rmSync(LEGACY_FILE, { force: true });
}

let db;
let migrationNote = null; // logged by the agent at start (a devbridge-agent command stays quiet)
{
  const { db: loaded, migrated } = readDb();
  db = loaded;
  if (migrated) {
    try {
      writeDb(db);
      migrationNote = `moved the paired PC (${db.pcs[0].name}) from client.json to clients.json`;
    } catch (err) {
      console.error(`Could not write ${FILE}: ${err.message}`);
    }
  }
}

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
const activeRecord = () => find(db.active);

// The shared token (agent.json `token`); the server sets it at start.
let sharedToken = null;
export function setSharedToken(token) { sharedToken = token || null; }

// Set by the server at start: only the agent writes the status file (a
// devbridge-agent command that edits clients.json must not).
let serving = false;
export function startServing({ sharedToken: token } = {}) {
  serving = true;
  setSharedToken(token);
  if (migrationNote) log(migrationNote);
  migrationNote = null;
}
export const hasSharedToken = () => Boolean(sharedToken);

// ---- connections, per PC -----------------------------------------------------

// id -> { sessions: Set<{ ws, hb, release, via }>, sockets: Map<socket, via> }
const conns = new Map();
function connsOf(id) {
  let c = conns.get(id);
  if (!c) conns.set(id, c = { sessions: new Set(), sockets: new Map() });
  return c;
}

// Whether a PC (the active one when `id` is left out) is connected: a /session
// open here, or its /tunnel control connection up (tunnel.portsFor).
export function isConnected(id = db.active) {
  if (!id) return false;
  if (conns.get(id)?.sessions.size) return true;
  try { return Boolean(tunnel.portsFor(id)?.connected); } catch { return false; }
}

// The status file's `connected`: the active PC's name while it is connected.
export function reportConnected() {
  if (!serving) return;
  writeStatus({ connected: isConnected() ? activeRecord()?.name || null : null });
}

// Closes a PC's /session and /tunnel with `code`, and destroys its other
// sockets a moment later (so the close message arrives first). With `via`,
// only the connections that authenticated that way.
function disconnect(id, code, reason, { via } = {}) {
  const c = conns.get(id);
  const sessions = c ? [...c.sessions].filter((s) => !via || s.via === via) : [];
  const sockets = c ? [...c.sockets].filter(([, v]) => !via || v === via).map(([s]) => s) : [];
  if (c) {
    for (const s of sessions) c.sessions.delete(s);
    for (const s of sockets) { c.sockets.delete(s); owner.delete(s); }
  }
  for (const s of sessions) {
    try { s.ws.close(code, reason.slice(0, 120)); } catch { /* closing */ }
  }
  if (!via || sockets.length || sessions.length) {
    try { tunnel.closeFor(id, code, reason.slice(0, 120)); } catch { /* no tunnel */ }
  }
  // A socket another PC used in the meantime (a keep-alive connection) is now its.
  if (sockets.length) setTimeout(() => { for (const socket of sockets) if (!owner.has(socket)) socket.destroy(); }, 300).unref();
  reportConnected();
  return sessions.length + sockets.length;
}

// Remember a connection, so it can be cut when its PC goes away, is replaced
// or is unpaired. `clientId` is the PC (the active one when left out); `via`
// is how it authenticated ("pc" or "shared"), for revokeShared(). A
// keep-alive socket belongs to the PC whose request came on it last.
const owner = new WeakMap(); // socket -> clientId
export function track(socket, clientId = db.active, via = 'pc') {
  if (!clientId) return;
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
      try { s.ws.close(1001, 'The agent is stopping'); } catch { /* closing */ }
    }
  }
}

// ---- identity and authentication ----------------------------------------------

// { id, name } from the x-devbridge-client headers, or null when the id is missing or malformed.
export function clientOf(req) {
  const id = String(req.headers['x-devbridge-client'] || '');
  const name = String(req.headers['x-devbridge-client-name'] || '').replace(/[^\x20-\x7e]/g, '').slice(0, 80) || 'another PC';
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

function sameToken(given, expected) {
  if (!given || !expected) return false;
  // Hash both, so the comparison is constant time whatever the lengths.
  return crypto.timingSafeEqual(crypto.createHash('sha256').update(given).digest(), crypto.createHash('sha256').update(expected).digest());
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
// `via` is "pc" (the PC's own token) or "shared" (the shared token; `record`
// may then be null). Throws an HttpError (401, or 403 other-client).
export function authenticate(req) {
  const token = bearer(req);
  let via = null;
  let record = null;
  if (token) {
    record = recordForToken(token);
    if (record) via = 'pc';
    else if (sameToken(token, sharedToken)) via = 'shared';
  }
  if (!via) {
    const oldClient = req.headers[PROTOCOL_HEADER] === undefined && !sharedToken;
    throw new HttpError(401, oldClient ? PAIRS_WITH_CODE : NOT_PAIRED);
  }
  const header = clientOf(req);
  if (!header) throw new HttpError(403, OLD_PC, { code: 'other-client' });
  if (via === 'pc' && header.id !== record.id) throw new HttpError(401, OTHER_PCS_TOKEN);
  if (via === 'shared') record = find(header.id);
  if (record) touch(record, header.name);
  return { client: { ...header, via }, record, via };
}

function touch(record, name) {
  record.lastSeenAt = iso();
  if (name && name !== 'another PC' && name !== record.name) record.name = name;
  saveSoon();
}

// ---- records -------------------------------------------------------------------

function tooMany() {
  return new HttpError(403, `This Mac already has ${MAX_PCS} paired PCs. Unpair one on the Mac first: devbridge-agent pcs, then devbridge-agent unpair <name>.`, { code: 'too-many-pcs' });
}

// Whether `id` could get a record (it has one, or there is room).
export const canPair = (id) => Boolean(find(id)) || db.pcs.length < MAX_PCS;

function ensureRecord(client, via) {
  let rec = find(client.id);
  if (rec) {
    if (client.name && client.name !== 'another PC') rec.name = client.name;
    return rec;
  }
  if (db.pcs.length >= MAX_PCS) throw tooMany();
  rec = cleanRecord({ id: client.id, name: client.name, via, pairedAt: iso(), lastSeenAt: iso() });
  db.pcs.push(rec);
  return rec;
}

// Makes `rec` the active PC. The PC it replaces gets 4003 on its /session and
// /tunnel and its other sockets are destroyed (when it was idle, that is only
// stray sockets: live views, streams).
function activate(rec, how) {
  const previous = activeRecord();
  db.active = rec.id;
  if (previous && previous.id !== rec.id) {
    log(`${how} ${rec.name}; disconnecting ${previous.name}`);
    disconnect(previous.id, 4003, `This Mac was paired with ${rec.name}`);
  } else if (!previous) {
    log(`${how} ${rec.name}`);
  }
  reportConnected();
  return previous && previous.id !== rec.id ? previous : null;
}

// The active PC: { id, name, pairedAt, ... } or null.
export const pairedClient = () => activeRecord();

// The name of the PC that keeps `id` from becoming the active one right now:
// the active PC, when it is another PC and connected. Else null.
export function inUseBy(id) {
  const active = activeRecord();
  return active && active.id !== id && isConnected(active.id) ? active.name : null;
}

function inUse(name) {
  return new HttpError(403, `This Mac is in use by ${name} right now. Run "devbridge pair --force" on this PC to take it over.`, { code: 'in-use', by: name });
}

// Step 8: lets `client` ({ id, name, via }) in, or throws an HttpError.
// - No active PC: the client becomes it (a record is made if needed).
// - The active PC goes through.
// - Another paired PC becomes the active one if the active PC isn't connected;
//   else 403 in-use.
// - A PC on the shared token without a record gets one (via "shared") and is
//   then admitted the same way (docs/plans/m3-connect.md 2.3, step 8): the
//   shared token already lets it take the Mac with POST /pair, so switching
//   to it while the active PC is idle gives it nothing new. 0.6 PCs and the
//   Node client thus follow the same rule as 0.7 PCs.
export function admit(client) {
  if (!client) throw new HttpError(403, OLD_PC, { code: 'other-client' });
  const active = activeRecord();
  if (!active) {
    activate(ensureRecord(client, client.via || 'shared'), 'paired with');
    save();
    return;
  }
  if (active.id === client.id) return;
  if (isConnected(active.id)) throw inUse(active.name);
  activate(ensureRecord(client, client.via || 'shared'), 'switched to');
  save();
}

// POST /pair: makes `client` the active PC. 409 in-use while another PC is
// connected, unless `force`. Returns { previous: name | null }.
export function claim(client, { force = false, via = client.via || 'shared' } = {}) {
  const by = inUseBy(client.id);
  if (by && !force) {
    throw new HttpError(409, `This Mac is in use by ${by} right now. Pair again with --force to take it over.`, { code: 'in-use', by });
  }
  const rec = ensureRecord(client, via);
  const previous = activate(rec, 'paired with');
  save();
  return { previous: previous?.name || null };
}

// A new own token for `client` (made the record's only token). `via` is
// recorded as how it paired when "code". Returns { token, issuedAt }.
export function issueToken(client, via = 'code') {
  const rec = ensureRecord(client, via);
  if (via === 'code') rec.via = 'code';
  const token = newToken();
  rec.tokenHash = hashToken(token);
  rec.prevTokenHash = null;
  rec.prevValidUntil = null;
  rec.tokenIssuedAt = iso();
  save();
  return { token, issuedAt: rec.tokenIssuedAt };
}

// Code pairing, once the code was right: a new token, and `client` becomes the
// active PC (the one it replaces gets 4003). { token, issuedAt, previous }.
export function pairWithCode(client) {
  if (!canPair(client.id)) throw tooMany();
  const rec = ensureRecord(client, 'code');
  rec.pairedAt = iso();
  const issued = issueToken(client, 'code');
  const previous = activate(rec, 'paired with');
  save();
  return { ...issued, previous: previous?.name || null };
}

// POST /token/rotate. Through the shared token: the PC's first own token.
// Through its own token: a new one, and the old one stays valid for 7 days.
// Returns { token, issuedAt }.
export function rotate(client, via = client.via) {
  if (via !== 'pc') {
    // The shared token doesn't say which PC is calling: anyone who has it can
    // claim any client id. So it only gets a PC its first own token; a PC that
    // already has one keeps it (else a second client could lock it out and take
    // its identity). A PC that went back to the shared token (re-paired by the
    // Node CLI, say) keeps working on it.
    if (find(client.id)?.tokenHash) {
      throw new HttpError(409, 'This PC already has its own token for the Mac. Pair again with a code to get a new one: devbridge pair', { code: 'has-own-token' });
    }
    return issueToken(client, 'shared');
  }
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
    if (db.active === id) db.active = null;
    save();
    log(`${rec.name} ${why}`);
  }
  disconnect(id, 4001, UNPAIRED_REASON);
  return rec;
}

// The paired PCs, without their hashes: [{ id, name, via, pairedAt, lastSeenAt,
// tokenIssuedAt, ownToken, active, connected }].
export function list() {
  return db.pcs.map((pc) => publicRecord(pc, { active: pc.id === db.active, connected: isConnected(pc.id) }));
}

export function publicRecord(pc, extra = {}) {
  return {
    id: pc.id, name: pc.name, via: pc.via, pairedAt: pc.pairedAt, lastSeenAt: pc.lastSeenAt,
    tokenIssuedAt: pc.tokenIssuedAt, ownToken: Boolean(pc.tokenHash), ...extra,
  };
}

// Deletes the shared token (agent.json and memory). PCs still on it get 401
// from now on, and 4001 on the connections they have open. True when there was one.
export function revokeShared() {
  const had = removeSharedToken() || Boolean(sharedToken);
  sharedToken = null;
  for (const id of conns.keys()) disconnect(id, 4001, UNPAIRED_REASON, { via: 'shared' });
  if (had) log('the shared token was revoked');
  return had;
}

