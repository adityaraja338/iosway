// What sessions on one host wait for, now that several PCs use it at once:
// - a project lock: a project's syncs and runs take turns (two PCs may share a project);
// - the build slot: one native build at a time Mac-wide (the Mac mini has enough to do);
// - a count per simulator, so the idle shutdown leaves one a run still uses.
// Nothing is refused: a caller waits its turn (promise chains, no polling).
// Every held lock keeps the Mac awake, and the status file's `busy` lists the
// holders' labels, which `clean` and `doctor` read.
import * as awake from './awake.js';
import { writeStatus } from './runtime.js';

const queues = new Map(); // key -> { labels: [holder, ...waiters], tail: Promise }
const held = []; // the labels of held locks (a run's label shows twice while it builds)

export const activeLabels = () => [...new Set(held)];

const report = (opts) => writeStatus({ busy: activeLabels().join(', ') || null }, opts);

// Waits for `key`, then holds it until the returned release() is called
// (calling it again does nothing). onWait(holder) is called once if it waits.
async function take(key, label, onWait) {
  let q = queues.get(key);
  if (!q) queues.set(key, q = { labels: [], tail: Promise.resolve() });
  q.labels.push(label);
  const prev = q.tail;
  let free;
  q.tail = new Promise((resolve) => { free = resolve; });
  if (q.labels.length > 1) onWait?.(q.labels[0]);
  await prev;
  held.push(label);
  report({ now: true }); // not debounced: `clean` checks it before deleting builds
  const unhold = awake.hold(label);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    held.splice(held.indexOf(label), 1);
    report();
    unhold();
    q.labels.shift(); // the holder is always first: waiters can't release before they hold
    if (!q.labels.length) queues.delete(key);
    free();
  };
}

export const projectLock = (projectId, label, onWait) => take(`project:${projectId}`, label, onWait);

export const buildSlot = (label, onWait) => take('build', label, onWait);

const devices = new Map(); // udid -> number of runs using it

export function useDevice(udid) {
  devices.set(udid, (devices.get(udid) ?? 0) + 1);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const n = devices.get(udid) - 1;
    if (n) devices.set(udid, n);
    else devices.delete(udid);
  };
}

export const inUse = (udid) => devices.has(udid);
