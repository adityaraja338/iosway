// agent-status.json: what the running agent tells `devbridge-agent status`,
// `serve` and the checks (pid, port, version, busy, ...). Only the agent writes it.
import fs from 'node:fs';
import path from 'node:path';
import { STATUS_FILE } from './paths.js';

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
// process, so `serve` should clearStatus() before its first write).
export function writeStatus(patch = {}) {
  if (!current) current = readStatus() || {};
  Object.assign(current, patch);
  if (!exitHooked) {
    exitHooked = true;
    process.once('exit', flushStatus);
  }
  if (!timer) {
    timer = setTimeout(flushStatus, STATUS_DEBOUNCE_MS);
    timer.unref();
  }
}

// Writes any pending patch now. Synchronous, so it is safe in an exit handler.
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
  } catch (err) {
    console.error(`Could not write ${STATUS_FILE}: ${err.message}`);
  }
}

// Drops pending writes and deletes the file (agent shutdown, or a fresh start).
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
