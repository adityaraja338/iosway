import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

// LaunchAgents start with a bare PATH and no locale; CocoaPods needs UTF-8.
export function agentEnv(extra = {}) {
  const extraPaths = [
    // Optional: put a custom toolchain first (rbenv/asdf Ruby for CocoaPods, etc.).
    ...(process.env.DEVBRIDGE_EXTRA_PATH ? process.env.DEVBRIDGE_EXTRA_PATH.split(':') : []),
    '/opt/homebrew/bin', '/usr/local/bin', path.dirname(process.execPath),
  ];
  return {
    ...process.env,
    PATH: [...extraPaths, process.env.PATH || '/usr/bin:/bin:/usr/sbin:/sbin'].join(':'),
    LANG: 'en_US.UTF-8',
    LC_ALL: 'en_US.UTF-8',
    ...extra,
  };
}

// Test hook: with DEVBRIDGE_FAKE_TOOLS set to a folder, a command that has a
// <folder>/<cmd>.js script runs that script with Node instead (see test/fakes/).
// Unset, nothing changes.
function fakeTool(cmd, args) {
  const dir = process.env.DEVBRIDGE_FAKE_TOOLS;
  if (!dir) return [cmd, args];
  const script = path.join(dir, `${path.basename(cmd)}.js`);
  return fs.existsSync(script) ? [process.execPath, [script, ...args]] : [cmd, args];
}

export function run(cmd, args, { cwd, env, onLine, capture = false } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(...fakeTool(cmd, args), { cwd, env: env || agentEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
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
