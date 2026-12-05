import crypto from 'node:crypto';
import fs from 'node:fs';

export const VERSION = '0.14.0';
// The agent's protocol range: it serves clients of protocol MIN_CLIENT_PROTOCOL
// to PROTOCOL, and reports the one it agrees on with each client (see
// negotiateProtocol). PROTOCOL must match the Rust core's (crates/core/src/version.rs,
// which also has MIN_AGENT_PROTOCOL, the client's half of the rule).
// test/version.test.js checks both. See "Versioning" in docs/protocol.md.
export const PROTOCOL = 5; // 3: the /ui routes (M5); 4: longpress, grant, /crashes, the caller header; 5: several PCs at once
export const MIN_CLIENT_PROTOCOL = 5;
// Clients send their protocol with every request and upgrade.
export const PROTOCOL_HEADER = 'x-iosway-protocol';

// The protocol the agent reports to a client (`protocol` in /health and the
// hellos): min(header, max), where a missing or malformed header means 1 (a
// client too old to send it). Below `min` the agent reports `max`, so the
// client says "update this PC".
export function negotiateProtocol(header, { min = MIN_CLIENT_PROTOCOL, max = PROTOCOL } = {}) {
  const raw = Array.isArray(header) ? header[0] : header;
  const n = typeof raw === 'string' && /^\s*\d+\s*$/.test(raw) ? Number(raw) : 1;
  const p = Math.min(n, max);
  return p < min ? max : p;
}
export const DEFAULT_PORT = 7878;
export const DEFAULT_METRO_PORT = 8081;

// Never synced, at any depth.
export const IGNORE_ANYWHERE = new Set([
  'node_modules', '.git', '.expo', '.iosway', '.turbo', '.next',
  'coverage', 'Pods', '.DS_Store', 'Thumbs.db', '.gradle', '.idea',
]);
// Never synced when they sit at the project root. ("ios" is added in prebuild mode.)
export const IGNORE_AT_ROOT = new Set(['android', 'dist', 'web-build']);

export const LOCKFILES = [
  ['bun.lock', ['bun', 'install', '--frozen-lockfile']],
  ['bun.lockb', ['bun', 'install', '--frozen-lockfile']],
  ['pnpm-lock.yaml', ['pnpm', 'install', '--frozen-lockfile']],
  ['yarn.lock', ['yarn', 'install', '--frozen-lockfile']],
  ['package-lock.json', ['npm', 'ci']],
];

export function sha1(data) {
  return crypto.createHash('sha1').update(data).digest('hex');
}

export function sha1File(file) {
  return new Promise((resolve, reject) => {
    const hash = crypto.createHash('sha1');
    fs.createReadStream(file)
      .on('data', (chunk) => hash.update(chunk))
      .on('end', () => resolve(hash.digest('hex')))
      .on('error', reject);
  });
}

export function globToRegExp(glob) {
  const body = glob
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replace(/\*\*/g, '\u0000')
    .replace(/\*/g, '[^/]*')
    .replace(/\?/g, '[^/]')
    .replace(/\u0000/g, '.*');
  return new RegExp(`^${body}$`);
}

export function isValidProjectId(id) {
  return typeof id === 'string' && /^[A-Za-z0-9._-]{1,120}$/.test(id) && id !== '.' && id !== '..';
}

// Relative POSIX path that cannot escape the project folder.
export function isSafeRelPath(p) {
  if (typeof p !== 'string' || !p || p.includes('\0') || p.includes('\\')) return false;
  if (p.startsWith('/') || /^[A-Za-z]:/.test(p)) return false;
  return !p.split('/').some((seg) => seg === '..' || seg === '' || seg === '.');
}

const useColor = process.stdout.isTTY && !process.env.NO_COLOR;
const paint = (code) => (s) => (useColor ? `\x1b[${code}m${s}\x1b[0m` : String(s));
export const color = {
  bold: paint('1'), dim: paint('2'), red: paint('31'),
  green: paint('32'), yellow: paint('33'), cyan: paint('36'),
};

// Pings a WebSocket and ends it when the other side stops answering, so a pulled
// cable, a dropped Wi-Fi link or a sleeping machine is noticed in seconds rather
// than when TCP gives up minutes later. Any incoming data also counts as a sign of life.
// The timeout is long (20 s) because a Mac short on memory can freeze for seconds
// while it swaps. IOSWAY_HEARTBEAT_TIMEOUT_MS overrides it, for tests only (the
// Rust client reads the same variable).
export const HEARTBEAT_MS = 1000;
export const HEARTBEAT_TIMEOUT_MS = Number(process.env.IOSWAY_HEARTBEAT_TIMEOUT_MS) > 0
  ? Number(process.env.IOSWAY_HEARTBEAT_TIMEOUT_MS) : 20000;
export function heartbeat(ws, { onDead } = {}) {
  let lastSeen = Date.now();
  let lastTick = lastSeen;
  const alive = () => { lastSeen = Date.now(); };
  ws.on('pong', alive);
  ws.on('message', alive);
  const timer = setInterval(() => {
    const now = Date.now();
    // Fired late: this process was the one frozen, and the other side's pongs may
    // still be unread. Give it a fresh window instead of judging it on this tick.
    if (now - lastTick > 2 * HEARTBEAT_MS) lastSeen = now;
    lastTick = now;
    if (ws.readyState !== 1) return;
    if (Date.now() - lastSeen > HEARTBEAT_TIMEOUT_MS) {
      clearInterval(timer);
      onDead?.();
      ws.terminate();
      return;
    }
    try { ws.ping(); } catch { /* closing */ }
  }, HEARTBEAT_MS);
  ws.on('close', () => clearInterval(timer));
  return { lastSeen: () => lastSeen };
}

export async function mapLimit(items, limit, fn) {
  let i = 0;
  const workers = Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (i < items.length) {
      const idx = i++;
      await fn(items[idx], idx);
    }
  });
  await Promise.all(workers);
}
