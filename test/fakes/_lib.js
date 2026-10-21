// Shared by the fake Mac tools. Each fake records its call as one JSON line in
// $DEVBRIDGE_FAKE_LOG, and exits 1 when its name is listed in $DEVBRIDGE_FAKE_FAIL.
//
// Fake state: $DEVBRIDGE_FAKE_STATE names a JSON file the fakes read and write
// (readState / writeState). Missing keys, or no file at all, fall back to
// DEFAULT_STATE: a fully set-up Mac. A test writes an "unset-up" state, runs a
// fix (e.g. `sudo xcodebuild -license accept`), and the fake flips the key, so
// the re-check passes. Without $DEVBRIDGE_FAKE_STATE, writes are dropped.
// State delay: { <fake>: ms } makes that fake wait first (a slow build, say).
//
// Root: the fake sudo runs the inner fake with DEVBRIDGE_FAKE_ROOT=1. Commands
// that need root on a real Mac (xcode-select -s, xcodebuild -license accept and
// -runFirstLaunch, pmset -a) fail without it, and brew refuses to run with it.
//
// Missing tools: the agent's which() treats a fake as present when
// <DEVBRIDGE_FAKE_TOOLS>/<cmd>.js exists, so a fake can't vanish. A "not
// installed" tool instead exits 127 with "command not found" for every call:
// pod when podInstalled is false, idb_companion when idbInstalled is false, and
// any fake named in the state's `missing` list. Checks for tools that setup
// installs must therefore probe (`pod --version`), not rely on which() alone.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const fakesDir = path.dirname(fileURLToPath(import.meta.url));

export const DEFAULT_STATE = {
  xcodeSelected: true,
  developerDir: '/Applications/Xcode.app/Contents/Developer',
  xcodeApps: ['/Applications/Xcode.app'], // what `mdfind` finds
  license: true,
  firstLaunch: true,
  runtime: true, // the iOS simulator runtime is installed
  womp: 1,
  autorestart: 0,
  fileVault: 'Off',
  autoLogin: 'adi', // null: no autoLoginUser
  podInstalled: true,
  idbInstalled: true,
  brewLabelPrefix: 'sh.brew.', // brew services' launchd label prefix (homebrew.mxcl. in older Homebrew)
  diskFreeKB: 200 * 1024 * 1024, // 200 GB
  macosVersion: '26.0',
  macosBuild: '25A354',
  launchctl: {}, // loaded label -> { domain, plist, pid }
  devices: null, // null: simulators.json (or $DEVBRIDGE_FAKE_SIMULATORS)
  unavailableDevices: 0,
  caffeinate: [], // live fake caffeinates: [{ pid, args }]
  defaults: {}, // other `defaults write` values: { domain: { key: value } }
  missing: [], // fakes that act as not installed
  delay: {}, // fake name -> ms it waits before doing anything (a slow build, say)
  logStreamExits: false, // simctl spawn log stream: exit after its lines instead of running on
};

export function start(cmd) {
  const args = process.argv.slice(2);
  if (process.env.DEVBRIDGE_FAKE_LOG) {
    fs.appendFileSync(process.env.DEVBRIDGE_FAKE_LOG, `${JSON.stringify({ cmd, args, cwd: process.cwd(), at: Date.now() })}\n`);
  }
  const failing = (process.env.DEVBRIDGE_FAKE_FAIL || '').split(',').map((s) => s.trim());
  if (failing.includes(cmd)) {
    console.error(`error: fake ${cmd} was told to fail`);
    process.exit(1);
  }
  const state = readState();
  if (state.missing.includes(cmd)) notInstalled(cmd);
  if (state.delay?.[cmd]) sleep(state.delay[cmd]);
  return args;
}

// What a shell prints for a tool that isn't on PATH.
export function notInstalled(cmd) {
  console.error(`zsh: command not found: ${cmd}`);
  process.exit(127);
}

export const isRoot = () => process.env.DEVBRIDGE_FAKE_ROOT === '1';

export function flag(args, name) {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
}

// The project's app.json, read from the working directory (or its parent, for ios/).
export function appJson(dir = process.cwd()) {
  for (const d of [dir, path.dirname(dir)]) {
    const file = path.join(d, 'app.json');
    if (fs.existsSync(file)) return JSON.parse(fs.readFileSync(file, 'utf8')).expo || {};
  }
  return {};
}

export function fail(msg, code = 1) {
  console.error(`fake: ${msg}`);
  process.exit(code);
}

export function pidAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === 'EPERM';
  }
}

// --- state ---

const stateFile = () => process.env.DEVBRIDGE_FAKE_STATE;

function readRaw() {
  const file = stateFile();
  if (!file) return {};
  for (let i = 0; ; i++) {
    try {
      return JSON.parse(fs.readFileSync(file, 'utf8') || '{}');
    } catch (err) {
      if (err.code === 'ENOENT') return {};
      if (i >= 20) throw err;
      sleep(10); // caught a write half-way (Windows can't rename over an open file)
    }
  }
}

export function readState() {
  return { ...DEFAULT_STATE, ...readRaw() };
}

// Shallow-merges `patch` into the state file. `patch` may be a function of the
// current state (for read-modify-write). Returns the new full state.
export function writeState(patch) {
  const file = stateFile();
  if (!file) return { ...readState(), ...(typeof patch === 'function' ? patch(readState()) : patch) };
  return withLock(file, () => {
    const raw = readRaw();
    const next = { ...raw, ...(typeof patch === 'function' ? patch({ ...DEFAULT_STATE, ...raw }) : patch) };
    const tmp = `${file}.${process.pid}.tmp`;
    fs.writeFileSync(tmp, `${JSON.stringify(next, null, 2)}\n`);
    for (let i = 0; ; i++) {
      try {
        fs.renameSync(tmp, file);
        break;
      } catch (err) {
        if (i >= 50) throw err;
        sleep(10);
      }
    }
    return { ...DEFAULT_STATE, ...next };
  });
}

function withLock(file, fn) {
  const lock = `${file}.lock`;
  for (let waited = 0; ; waited += 10) {
    try {
      fs.closeSync(fs.openSync(lock, 'wx'));
      break;
    } catch (err) {
      if (err.code !== 'EEXIST') throw err;
      if (waited > 2000) fs.rmSync(lock, { force: true }); // stale: its owner died
      sleep(10);
    }
  }
  try {
    return fn();
  } finally {
    fs.rmSync(lock, { force: true });
  }
}

function sleep(ms) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

// Runs another fake in this process's stdio and returns its exit code (for sudo).
export function runFake(cmd, args, env = process.env) {
  const script = path.join(fakesDir, `${cmd}.js`);
  if (!fs.existsSync(script)) return null;
  const r = spawnSync(process.execPath, [script, ...args], { stdio: 'inherit', env });
  return r.status ?? 1;
}
