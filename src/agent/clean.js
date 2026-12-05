// `iosway-host clean`: frees disk space the agent's caches use.
// planClean() lists what could go, applyClean() deletes it, cleanCmd() is the
// command (prints the plan, asks, refuses while the agent is busy).
//
// Only paths under <agentHome>/projects/ and ~/Library/Developer/Xcode/DerivedData
// are ever deleted (assertSafePath runs before each rm), and symlinks are never
// followed: sizes use lstat, and a symlinked folder on the way to a target is refused.
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { run, runOk } from './exec.js';
import { freeDiskGB } from './macinfo.js';
import { uid } from './paths.js';
import { pidAlive, readStatus } from './runtime.js';
import { agentHome, loadState, projectPaths } from './state.js';

export const DEFAULTS = { keepBuilds: 1, idleDays: 14 };
const DAY_MS = 24 * 60 * 60 * 1000;
const WALK_CONCURRENCY = 32;

const projectsRoot = () => path.join(agentHome, 'projects');
export const xcodeDerivedDataDir = () => path.join(os.homedir(), 'Library', 'Developer', 'Xcode', 'DerivedData');
export const allowedRoots = () => [projectsRoot(), xcodeDerivedDataDir()];

// Throws unless `target` is strictly inside one of `roots` and no folder between
// that root and the target is a symlink (which could point anywhere). The target
// itself may be a symlink: rm removes the link, not what it points to.
export function assertSafePath(target, roots = allowedRoots()) {
  if (typeof target !== 'string' || !target) throw new Error('Refusing to delete an empty path');
  const abs = path.resolve(target);
  for (const root of roots.map((r) => path.resolve(r))) {
    const rel = path.relative(root, abs);
    if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) continue;
    const parts = rel.split(path.sep);
    let dir = root;
    for (const part of parts.slice(0, -1)) {
      dir = path.join(dir, part);
      let st;
      try {
        st = fs.lstatSync(dir);
      } catch {
        return abs; // a missing parent: nothing there to delete
      }
      if (st.isSymbolicLink()) throw new Error(`Refusing to delete ${abs}: ${dir} is a symlink`);
    }
    return abs;
  }
  throw new Error(`Refusing to delete ${abs}: it is not under ${roots.join(' or ')}`);
}

// Bytes used by a file or folder tree (lstat sizes; symlinks count as themselves).
// Walks folders with a bounded number of readdirs in flight.
export async function dirSize(root) {
  let st;
  try {
    st = await fsp.lstat(root);
  } catch {
    return 0;
  }
  if (!st.isDirectory()) return st.size;
  let total = st.size;
  const queue = [root];
  let active = 0;
  const walk = async (dir) => {
    let entries;
    try {
      entries = await fsp.readdir(dir, { withFileTypes: true });
    } catch {
      return;
    }
    await Promise.all(entries.map(async (e) => {
      const full = path.join(dir, e.name);
      if (e.isDirectory()) queue.push(full);
      try {
        const s = await fsp.lstat(full);
        total += s.size;
      } catch {
        // gone while walking
      }
    }));
  };
  await new Promise((resolve, reject) => {
    const pump = () => {
      if (!queue.length && !active) return resolve();
      while (active < WALK_CONCURRENCY && queue.length) {
        active++;
        walk(queue.pop()).then(() => {
          active--;
          pump();
        }, reject);
      }
    };
    pump();
  });
  return total;
}

function lstatOrNull(p) {
  try {
    return fs.lstatSync(p);
  } catch {
    return null;
  }
}

function realDirs(dir) {
  try {
    return fs.readdirSync(dir, { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name);
  } catch {
    return [];
  }
}

// When a project was last used: state.lastRun.at, else its folder's mtime.
function lastUsed(id) {
  const at = loadState(id).lastRun?.at;
  const t = typeof at === 'number' ? at : Date.parse(at);
  if (Number.isFinite(t)) return t;
  return lstatOrNull(projectPaths(id).base)?.mtimeMs ?? 0;
}

const daysAgo = (t, now) => Math.floor((now - t) / DAY_MS);

async function unavailableSimulators() {
  try {
    const r = await run('xcrun', ['simctl', 'list', 'devices', 'unavailable', '-j'], { capture: true });
    if (r.code !== 0) return 0;
    const { devices = {} } = JSON.parse(r.stdout.toString());
    return Object.values(devices).flat().filter((d) => d && d.isAvailable === false).length;
  } catch {
    return 0;
  }
}

// [{ kind, path?, command?, bytes, reason, project?, count? }]
export async function planClean(opts = {}) {
  const keepBuilds = opts.keepBuilds ?? DEFAULTS.keepBuilds;
  const idleDays = opts.idleDays ?? DEFAULTS.idleDays;
  const now = opts.now ?? Date.now();
  const items = [];
  const add = async (item) => items.push({ ...item, bytes: await dirSize(item.path) });

  for (const id of realDirs(projectsRoot()).sort()) {
    const p = projectPaths(id);
    const used = lastUsed(id);
    const idle = now - used > idleDays * DAY_MS;
    const since = `last used ${daysAgo(used, now)} days ago`;
    if (idle && opts.projects) {
      await add({ kind: 'project', project: id, path: p.base, reason: `idle project, ${since}` });
      continue;
    }
    const builds = lstatOrNull(p.builds)?.isDirectory()
      ? fs.readdirSync(p.builds)
        .map((name) => ({ name, st: lstatOrNull(path.join(p.builds, name)) }))
        .filter((b) => b.st)
        .sort((a, b) => b.st.mtimeMs - a.st.mtimeMs)
      : [];
    for (const b of builds.slice(keepBuilds)) {
      await add({ kind: 'old-build', project: id, path: path.join(p.builds, b.name), reason: `older than the newest ${keepBuilds} build${keepBuilds === 1 ? '' : 's'}` });
    }
    if (idle && lstatOrNull(p.derived)?.isDirectory()) {
      await add({ kind: 'derived-data', project: id, path: p.derived, reason: `project idle over ${idleDays} days, ${since}` });
    }
  }

  if (opts.xcodeDerivedData) {
    const dir = xcodeDerivedDataDir();
    let names = [];
    try {
      names = fs.readdirSync(dir).sort();
    } catch {
      // no Xcode DerivedData
    }
    for (const name of names) {
      await add({ kind: 'xcode-derived-data', path: path.join(dir, name), reason: "Xcode's global DerivedData" });
    }
  }

  const count = await unavailableSimulators();
  if (count > 0) {
    items.push({
      kind: 'unavailable-simulators',
      command: ['xcrun', 'simctl', 'delete', 'unavailable'],
      count,
      bytes: 0,
      reason: `${count} simulator${count === 1 ? '' : 's'} on runtimes that are no longer installed`,
    });
  }
  return items;
}

// Deletes each item in order. Returns { freedBytes, errors: [{ item, message }], stopped }.
// shouldStop() is asked before each item; true ends the run there (stopped: true).
export async function applyClean(items, { onItem, shouldStop } = {}) {
  let freedBytes = 0;
  const errors = [];
  for (const item of items) {
    if (shouldStop?.()) return { freedBytes, errors, stopped: true };
    try {
      if (item.path) {
        const safe = assertSafePath(item.path);
        await fsp.rm(safe, { recursive: true, force: true, maxRetries: 3 });
      } else if (item.command) {
        const [cmd, ...args] = item.command;
        await runOk(cmd, args);
      }
      freedBytes += item.bytes || 0;
      onItem?.(item, null);
    } catch (err) {
      errors.push({ item, message: err.message });
      onItem?.(item, err);
    }
  }
  return { freedBytes, errors, stopped: false };
}

export function formatBytes(n) {
  if (!n) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  let v = n;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1000;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(1)} ${units[i]}`;
}

const GROUPS = [
  ['old-build', (o) => `Old builds (keeping the newest ${o.keepBuilds} per project)`],
  ['derived-data', (o) => `DerivedData of projects idle over ${o.idleDays} days`],
  ['project', (o) => `Projects idle over ${o.idleDays} days (--projects)`],
  ['xcode-derived-data', () => "Xcode's DerivedData (--xcode-derived-data)"],
  ['unavailable-simulators', () => 'Unavailable simulators'],
];
const SHOW_PER_GROUP = 20;

// `idWidth` lines up the project column within a group.
function itemLabel(item, idWidth = 0) {
  if (item.kind === 'unavailable-simulators') return `${item.count} device${item.count === 1 ? '' : 's'} (xcrun simctl delete unavailable)`;
  if (item.kind === 'xcode-derived-data') return path.basename(item.path);
  const rel = path.relative(projectPaths(item.project).base, item.path).split(path.sep).join('/');
  return rel ? `${item.project.padEnd(idWidth)}  ${rel}` : item.project;
}

function printPlan(items, opts) {
  for (const [kind, title] of GROUPS) {
    const group = items.filter((i) => i.kind === kind);
    if (!group.length) continue;
    console.log(`${title(opts)}:`);
    const idWidth = Math.max(0, ...group.map((i) => i.project?.length || 0));
    const labels = group.map((i) => itemLabel(i, idWidth));
    const width = Math.max(...labels.map((l) => l.length));
    group.slice(0, SHOW_PER_GROUP).forEach((item, i) => {
      const size = kind === 'unavailable-simulators' ? '' : `  ${formatBytes(item.bytes).padStart(8)}`;
      console.log(`  ${labels[i].padEnd(kind === 'unavailable-simulators' ? 0 : width)}${size}`);
    });
    if (group.length > SHOW_PER_GROUP) {
      const rest = group.slice(SHOW_PER_GROUP);
      console.log(`  ... and ${rest.length} more (${formatBytes(rest.reduce((s, i) => s + i.bytes, 0))})`);
    }
    console.log('');
  }
  console.log(`Total: ${formatBytes(items.reduce((s, i) => s + i.bytes, 0))}`);
}

const USAGE = `Usage: iosway-host clean [--yes] [--dry-run] [--keep-builds N] [--idle-days N]
                             [--projects] [--xcode-derived-data] [--force] [--json]

Frees disk space: old builds (keeps the newest ${DEFAULTS.keepBuilds} per project), DerivedData of
projects idle over ${DEFAULTS.idleDays} days, and unavailable simulators.
  --projects            also delete whole idle projects (the next run syncs and builds again)
  --xcode-derived-data  also empty ~/Library/Developer/Xcode/DerivedData
  --force               clean even while the host is busy
  --yes                 don't ask; without a terminal, clean only runs with --yes
`;

// Returns the options, or a usage error message.
export function parseCleanArgs(args) {
  const opts = { ...DEFAULTS, yes: false, dryRun: false, projects: false, xcodeDerivedData: false, force: false, json: false, help: false };
  const bool = { '--yes': 'yes', '-y': 'yes', '--dry-run': 'dryRun', '--projects': 'projects', '--xcode-derived-data': 'xcodeDerivedData', '--force': 'force', '--json': 'json', '--help': 'help', '-h': 'help' };
  const num = { '--keep-builds': 'keepBuilds', '--idle-days': 'idleDays' };
  for (let i = 0; i < args.length; i++) {
    let arg = args[i];
    let value;
    const eq = arg.indexOf('=');
    if (arg.startsWith('--') && eq > 0) {
      value = arg.slice(eq + 1);
      arg = arg.slice(0, eq);
    }
    if (bool[arg] && value === undefined) {
      opts[bool[arg]] = true;
    } else if (num[arg]) {
      if (value === undefined) value = args[++i];
      if (value === undefined || !/^\d+$/.test(value)) return `${arg} needs a whole number (got ${value ?? 'nothing'})`;
      opts[num[arg]] = Number(value);
    } else {
      return `Unknown option: ${args[i]}`;
    }
  }
  return opts;
}

function ask(question) {
  return new Promise((resolve) => {
    const rl = readline.createInterface({ input: process.stdin, output: process.stdout });
    let answered = false;
    rl.question(question, (answer) => {
      answered = true;
      rl.close();
      resolve(/^y(es)?$/i.test(answer.trim()));
    });
    rl.on('close', () => {
      if (!answered) resolve(false);
    });
  });
}

const isTTY = () => process.env.IOSWAY_ASSUME_TTY === '1' || Boolean(process.stdin.isTTY && process.stdout.isTTY);

// What the running agent is busy with (the syncs and runs holding its locks,
// e.g. "app-a from PC-A, app-b from PC-B"), or null. A busy flag left by a dead
// agent doesn't count.
function agentBusy() {
  const status = readStatus();
  return status?.busy && pidAlive(status.pid) ? status.busy : null;
}

// hooks (tests only): afterPlan() runs once the plan is made, afterItem() after
// each deleted item, so a test can make the agent "busy" at those points.
export async function cleanCmd(args = [], hooks = {}) {
  const opts = parseCleanArgs(args);
  if (typeof opts === 'string') {
    console.error(`${opts}\n\n${USAGE}`);
    return 64;
  }
  if (opts.help) {
    process.stdout.write(USAGE);
    return 0;
  }
  if (uid() === 0) {
    console.error("Don't run iosway-host clean as root (sudo). Run it as your own user.");
    return 1;
  }
  const busyAtStart = agentBusy();
  if (busyAtStart && !opts.force) {
    console.error(`The host is busy (${busyAtStart}). Try again when it finishes, or use --force.`);
    return 1;
  }

  const log = opts.json ? () => {} : (...a) => console.log(...a);
  const freeBefore = await freeDiskGB();
  let items;
  try {
    items = await planClean(opts);
  } catch (err) {
    console.error(`Could not plan the clean: ${err.message}`);
    return 1;
  }
  await hooks.afterPlan?.();

  // --dry-run always just prints; without a terminal, --yes is needed to delete.
  const dryRun = opts.dryRun || (!opts.yes && (opts.json || !isTTY()));
  if (!opts.json) {
    if (freeBefore != null) log(`Free disk: ${freeBefore} GB\n`);
    if (!items.length) {
      log('Nothing to clean.');
      return 0;
    }
    printPlan(items, opts);
    log('');
  }
  if (!items.length) {
    console.log(JSON.stringify({ items, freedBytes: 0, dryRun, errors: [], freeGBBefore: freeBefore, freeGBAfter: freeBefore }, null, 2));
    return 0;
  }
  if (!dryRun && !opts.yes) {
    if (!(await ask('Delete these? [y/N] '))) {
      log('Nothing was deleted.');
      return 0;
    }
  }
  if (dryRun) {
    if (opts.json) {
      console.log(JSON.stringify({ items, freedBytes: 0, dryRun: true, errors: [], freeGBBefore: freeBefore, freeGBAfter: freeBefore }, null, 2));
    } else {
      log(opts.dryRun ? 'Dry run: nothing was deleted.' : 'Dry run: nothing was deleted. Run with --yes to delete.');
    }
    return 0;
  }

  // The agent may have started a build while we planned or asked (and the busy
  // flag is on disk at once, see locks.js), so look again before and between items.
  const busyNow = () => !opts.force && Boolean(agentBusy());
  if (busyNow()) {
    console.error('The host became busy, stopped; run clean again later.');
    return 1;
  }
  const { freedBytes, errors, stopped } = await applyClean(items, {
    onItem: (item, err) => {
      if (err) console.error(`Could not delete ${item.path || item.command.join(' ')}: ${err.message}`);
      hooks.afterItem?.(item);
    },
    shouldStop: busyNow,
  });
  if (stopped) {
    console.error(`The host became busy, stopped; run clean again later.${freedBytes ? ` Freed ${formatBytes(freedBytes)} so far.` : ''}`);
    return 1;
  }
  const freeAfter = await freeDiskGB();
  if (opts.json) {
    console.log(JSON.stringify({ items, freedBytes, dryRun: false, errors: errors.map((e) => ({ kind: e.item.kind, path: e.item.path, message: e.message })), freeGBBefore: freeBefore, freeGBAfter: freeAfter }, null, 2));
  } else {
    log(`Freed ${formatBytes(freedBytes)}.`);
    if (freeAfter != null) log(`Free disk: ${freeAfter} GB${freeBefore != null ? ` (was ${freeBefore} GB)` : ''}`);
  }
  return errors.length ? 1 : 0;
}
