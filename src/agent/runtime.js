// agent-status.json: what the running agent tells `devbridge-host status`,
// `serve` and the checks (pid, port, version, busy, ...). Only the agent writes it.
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { DEFAULT_PORT, VERSION } from '../common.js';
import { HOST_NAMES, STATUS_FILE } from './paths.js';
import { readAgentConfigSafe } from './state.js';

// Writes are batched: the first writeStatus() after a flush schedules one write
// this many ms later, and later patches join it (so a busy agent writes at most
// ~5 times a second, and a patch is on disk within this delay).
export const STATUS_DEBOUNCE_MS = 200;

let current = null; // what this process last wrote or will write; null = not loaded yet
let timer = null;
let exitHooked = false;

export function readStatus() {
  try {
    const s = JSON.parse(fs.readFileSync(STATUS_FILE, 'utf8'));
    return s && typeof s === 'object' ? s : null;
  } catch {
    return null;
  }
}

// Shallow merge into the status (the file's contents on first use in this
// process, so `serve` starts with { replace: true }).
// { now: true } writes at once, for changes a reader must not miss (busy, which
// `clean` checks before deleting builds). { replace: true } drops what was there
// (a fresh `serve` replacing a dead agent's file without deleting it first).
export function writeStatus(patch = {}, { now = false, replace = false } = {}) {
  if (replace) current = {};
  else if (!current) current = readStatus() || {};
  Object.assign(current, patch);
  if (!exitHooked) {
    exitHooked = true;
    process.once('exit', flushStatus);
  }
  if (!timer) {
    timer = setTimeout(flushStatus, STATUS_DEBOUNCE_MS);
    timer.unref();
  }
  if (now) flushStatus();
}

// Writes any pending patch now. Synchronous, so it is safe in an exit handler.
// A failed write is retried (Windows refuses the rename while another process
// has the file open for reading), so a status change is never lost; the error is
// logged once a write has failed STATUS_RETRIES times in a row.
const STATUS_RETRIES = 20;
const STATUS_RETRY_MS = 50;
let failures = 0;
export function flushStatus() {
  if (!timer) return;
  clearTimeout(timer);
  timer = null;
  try {
    fs.mkdirSync(path.dirname(STATUS_FILE), { recursive: true });
    // Readers never see half a file: write a temp file, then rename over.
    const tmp = `${STATUS_FILE}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(current, null, 2));
    fs.renameSync(tmp, STATUS_FILE);
    failures = 0;
  } catch (err) {
    failures += 1;
    if (failures === STATUS_RETRIES) console.error(`Could not write ${STATUS_FILE}: ${err.message}`);
    if (failures < STATUS_RETRIES * 10) {
      timer = setTimeout(flushStatus, STATUS_RETRY_MS);
      timer.unref();
    }
  }
}

// Drops pending writes and deletes the file (agent shutdown).
export function clearStatus() {
  if (timer) clearTimeout(timer);
  timer = null;
  current = {};
  fs.rmSync(STATUS_FILE, { force: true });
}

// Signal 0 only checks the pid. EPERM means it exists but belongs to someone else.
export function pidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === 'EPERM';
  }
}

const validPort = (value) => {
  if (value === null || value === undefined || value === '') return null;
  const port = Number(value);
  return Number.isInteger(port) && port > 0 && port < 65536 ? port : null;
};

// The port the agent listens on: the running agent's (live pid), then a valid
// DEVBRIDGE_PORT, then agent.json's, then the default. Invalid values are skipped.
export function agentPort(status = readStatus()) {
  const candidates = [status && pidAlive(status.pid) ? status.port : null, process.env.DEVBRIDGE_PORT, readAgentConfigSafe().port];
  for (const value of candidates) {
    const port = validPort(value);
    if (port) return port;
  }
  return DEFAULT_PORT;
}

// GET /health on this Mac. Resolves { ...body, status } for any HTTP answer (no
// body fields when it isn't JSON), or null when nothing answers in time.
// isAgentHealth() tells a devbridge agent from another program on the port.
export function agentHealth(port = agentPort(), timeoutMs = 1500) {
  return new Promise((resolve) => {
    const req = http.get({ host: '127.0.0.1', port, path: '/health', timeout: timeoutMs }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        let body = {};
        try {
          const parsed = JSON.parse(Buffer.concat(chunks).toString());
          if (parsed && typeof parsed === 'object') body = parsed;
        } catch { /* not JSON, so not our agent */ }
        resolve({ ...body, status: res.statusCode });
      });
      res.on('error', () => resolve(null));
    });
    req.on('timeout', () => req.destroy());
    req.on('error', () => resolve(null));
  });
}

export const isAgentHealth = (h) => h?.status === 200 && HOST_NAMES.includes(h.name);

// The version installed on disk now: package.json next to the running bin
// (process.argv[1], as launchd gave it, so a Homebrew opt link follows upgrades),
// else next to this module. Read each call; null when unreadable.
export function installedVersion() {
  const fromBin = process.argv[1] && /bin[\\/]devbridge-(host|agent)\.js$/.test(process.argv[1]) ? path.resolve(path.dirname(process.argv[1]), '..') : null;
  const root = fromBin || path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
  try {
    return JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version || null;
  } catch {
    return null; // mid-upgrade: try again next time
  }
}

// After `npm i -g devbridge-host@latest` (or a brew upgrade) the running agent is
// old. Every intervalMs, once the installed version differs and the agent is
// idle, it logs and exits 0; the LaunchAgent (KeepAlive) starts the new one.
export function watchForUpgrade({ isBusy, exit, intervalMs = 60000 }) {
  // What was installed at start, so a package.json that disagrees with VERSION
  // can't restart the agent every minute.
  const started = installedVersion() || VERSION;
  const timer = setInterval(() => {
    const v = installedVersion();
    if (!v || v === started || isBusy()) return;
    clearInterval(timer);
    console.log(`upgraded to ${v}, restarting`);
    exit(0);
  }, intervalMs);
  timer.unref();
  return () => clearInterval(timer);
}
