import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { agentConfigFile, readAgentConfigSafe } from './state.js';

// ':' on the Mac. Using the platform's delimiter keeps Windows drive letters
// ("C:\...") intact when the tests run there.
const SEP = path.delimiter;
const isWin = process.platform === 'win32';

function splitPath(value) {
  if (Array.isArray(value)) return value.map(String);
  return typeof value === 'string' ? value.split(SEP) : [];
}

// agent.json's extraPath, parsed again only when the file changes: agentEnv()
// runs for every tool the agent spawns, so a stat per call, not a parse.
let extraCache = { key: null, value: [] };
function configExtraPath() {
  let key;
  try {
    const st = fs.statSync(agentConfigFile);
    key = `${st.mtimeMs}:${st.size}`;
  } catch {
    key = 'missing';
  }
  if (key !== extraCache.key) extraCache = { key, value: key === 'missing' ? [] : splitPath(readAgentConfigSafe().extraPath) };
  return extraCache.value;
}

// LaunchAgents start with a bare PATH and no locale; CocoaPods needs UTF-8.
// Order: DEVBRIDGE_EXTRA_PATH, agent.json extraPath (custom toolchains such as
// rbenv/asdf Ruby for CocoaPods), Homebrew, this Node, then the inherited PATH.
export function agentEnv(extra = {}) {
  const env = { ...process.env };
  // Windows env keys are case-insensitive; drop "Path" so only PATH is passed on.
  let inherited = process.env.PATH;
  if (isWin) {
    for (const key of Object.keys(env)) {
      if (key.toUpperCase() === 'PATH') {
        inherited ??= env[key];
        delete env[key];
      }
    }
  }
  const entries = [
    ...splitPath(process.env.DEVBRIDGE_EXTRA_PATH),
    ...configExtraPath(),
    '/opt/homebrew/bin', '/usr/local/bin', path.dirname(process.execPath),
    ...splitPath(inherited || '/usr/bin:/bin:/usr/sbin:/sbin'),
  ];
  const seen = new Set();
  const dirs = [];
  for (const dir of entries) {
    const key = isWin ? dir.toLowerCase() : dir;
    if (!dir || seen.has(key)) continue;
    seen.add(key);
    dirs.push(dir);
  }
  return {
    ...env,
    PATH: dirs.join(SEP),
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    ...extra,
  };
}

// Test hook: with DEVBRIDGE_FAKE_TOOLS set to a folder, a command that has a
// <folder>/<cmd>.js script runs that script with Node instead (see test/fakes/).
// Unset, nothing changes.
function fakeScript(cmd) {
  const dir = process.env.DEVBRIDGE_FAKE_TOOLS;
  if (!dir) return null;
  const script = path.join(dir, `${path.basename(cmd)}.js`);
  return fs.existsSync(script) ? script : null;
}

function fakeTool(cmd, args) {
  const script = fakeScript(cmd);
  return script ? [process.execPath, [script, ...args]] : [cmd, args];
}

// child_process.spawn with the fake-tools hook and agentEnv() as the default env.
export function spawnTool(cmd, args = [], opts = {}) {
  return spawn(...fakeTool(cmd, args), { ...opts, env: opts.env || agentEnv() });
}

// For fixes that may prompt (sudo, xcodebuild -license): the terminal is the
// child's. Resolves with the exit code (128 + signal number when killed).
export function runInteractive(cmd, args = [], { env, cwd } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawnTool(cmd, args, { env, cwd, stdio: 'inherit' });
    child.on('error', reject);
    child.on('close', (code, signal) => {
      resolve(code ?? 128 + (os.constants.signals[signal] || 0));
    });
  });
}

function isExecutable(file) {
  try {
    if (!fs.statSync(file).isFile()) return false;
    if (!isWin) fs.accessSync(file, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

// Like `command -v`, without a shell: the fake script when one exists, else the
// first executable match on agentEnv().PATH. On Windows the bare name is tried
// before each PATHEXT extension.
export function which(cmd) {
  if (!cmd) return null;
  const fake = fakeScript(cmd);
  if (fake) return path.resolve(fake);
  const exts = isWin ? ['', ...(process.env.PATHEXT || '.COM;.EXE;.BAT;.CMD').split(';').filter(Boolean)] : [''];
  if (cmd.includes('/') || (isWin && cmd.includes('\\'))) {
    for (const ext of exts) if (isExecutable(cmd + ext)) return path.resolve(cmd + ext);
    return null;
  }
  for (const dir of agentEnv().PATH.split(SEP)) {
    if (!dir) continue;
    for (const ext of exts) {
      const file = path.resolve(dir, cmd + ext);
      if (isExecutable(file)) return file;
    }
  }
  return null;
}

export function run(cmd, args, { cwd, env, onLine, capture = false } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawnTool(cmd, args, { cwd, env, stdio: ['ignore', 'pipe', 'pipe'] });
    const out = [];
    const tail = [];
    const lines = (stream, name) => {
      readline.createInterface({ input: stream }).on('line', (line) => {
        tail.push(line);
        if (tail.length > 60) tail.shift();
        onLine?.(line, name);
      });
    };
    if (capture) child.stdout.on('data', (d) => out.push(d));
    else lines(child.stdout, 'stdout');
    lines(child.stderr, 'stderr');
    child.on('error', reject);
    child.on('close', (code) => resolve({ code, stdout: Buffer.concat(out), tail }));
  });
}

export async function runOk(cmd, args, opts = {}) {
  const res = await run(cmd, args, opts);
  if (res.code !== 0) {
    const err = new Error(`${[cmd, ...args.slice(0, 2)].join(' ')} failed with exit code ${res.code}`);
    err.tail = res.tail.slice(-30);
    throw err;
  }
  return res;
}
