import { spawn } from 'node:child_process';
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

export function run(cmd, args, { cwd, env, onLine, capture = false } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(cmd, args, { cwd, env: env || agentEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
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
