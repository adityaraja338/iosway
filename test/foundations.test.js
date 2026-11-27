// The shared agent seams: which/agentEnv/spawnTool/runInteractive (exec.js),
// paths.js, runtime.js (status file) and macinfo.js. Uses its own fakes in a
// temp folder, not test/fakes/.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-foundations-'));
const fakes = path.join(tmp, 'fakes');
const home = path.join(tmp, 'agent');
const bin = path.join(tmp, 'bin');
const out = path.join(tmp, 'fake-out.json');
const D = path.delimiter;

// Fake: records its argv and cwd, exits with $FAKE_EXIT (default 0).
const recorder = `import fs from 'node:fs';
fs.writeFileSync(${JSON.stringify(out)}, JSON.stringify({ args: process.argv.slice(2), cwd: process.cwd(), env: process.env.FOUNDATIONS_ENV || null }));
process.exit(Number(process.env.FAKE_EXIT || 0));
`;

let exec, paths, runtime, macinfo;

before(async () => {
  fs.mkdirSync(fakes, { recursive: true });
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(bin, { recursive: true });
  fs.writeFileSync(path.join(fakes, 'recorder.js'), recorder);
  fs.writeFileSync(path.join(fakes, 'xcodebuild.js'), "console.log('Xcode 26.0\\nBuild version 17A324');\n");
  fs.writeFileSync(path.join(fakes, 'broken.js'), 'process.exit(3);\n');
  // A real (non-fake) executable on PATH, for which()'s PATH scan.
  fs.writeFileSync(path.join(bin, 'plaintool'), '#!/bin/sh\nexit 0\n', { mode: 0o755 });
  fs.writeFileSync(path.join(home, 'agent.json'), JSON.stringify({ token: 't', port: 1, extraPath: ['/x/c', '/x/b'] }));
  // Modules read these once at import.
  Object.assign(process.env, {
    DEVBRIDGE_HOME: home,
    DEVBRIDGE_FAKE_TOOLS: fakes,
    DEVBRIDGE_LOG_FILE: path.join(tmp, 'agent.log'),
    DEVBRIDGE_EXTRA_PATH: ['/x/a', '/x/b', '', '/x/a'].join(D),
  });
  exec = await import('../src/agent/exec.js');
  paths = await import('../src/agent/paths.js');
  runtime = await import('../src/agent/runtime.js');
  macinfo = await import('../src/agent/macinfo.js');
});

after(() => fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5 }));

const writeConfig = (extraPath) => {
  fs.writeFileSync(path.join(home, 'agent.json'), JSON.stringify({ token: 't', port: 1, extraPath }));
};

test('agentEnv puts the extra folders first, in order, without duplicates', () => {
  const env = exec.agentEnv({ FOO: 'bar' });
  const dirs = env.PATH.split(D);
  const head = ['/x/a', '/x/b', '/x/c', '/opt/homebrew/bin', '/usr/local/bin', path.dirname(process.execPath)];
  assert.deepEqual(dirs.slice(0, head.length), head);
  const norm = dirs.map((d) => (process.platform === 'win32' ? d.toLowerCase() : d));
  assert.equal(new Set(norm).size, norm.length, 'no duplicate entries');
  assert.ok(!dirs.includes(''), 'no empty entries');
  assert.equal(env.LANG, 'en_US.UTF-8');
  assert.equal(env.LC_ALL, 'en_US.UTF-8');
  assert.equal(env.FOO, 'bar');
  // The inherited PATH comes after.
  const firstInherited = (process.env.PATH || '').split(D).find((d) => d && !head.includes(d));
  if (firstInherited) assert.ok(dirs.includes(firstInherited));
});

test('agentEnv reads extraPath as a delimited string, and survives a missing agent.json', () => {
  writeConfig(['/y/1', '/y/2'].join(D));
  assert.deepEqual(exec.agentEnv().PATH.split(D).slice(0, 4), ['/x/a', '/x/b', '/y/1', '/y/2']);
  fs.rmSync(path.join(home, 'agent.json'));
  assert.deepEqual(exec.agentEnv().PATH.split(D).slice(0, 3), ['/x/a', '/x/b', '/opt/homebrew/bin']);
  assert.ok(!fs.existsSync(path.join(home, 'agent.json')), 'agentEnv must not create agent.json');
  writeConfig(['/x/c', '/x/b']);
});

test('agentEnv parses agent.json again only when its mtime changes', () => {
  const file = path.join(home, 'agent.json');
  const old = new Date(Date.now() - 60_000);
  writeConfig(['/z/1']);
  fs.utimesSync(file, old, old);
  assert.equal(exec.agentEnv().PATH.split(D)[2], '/z/1');
  // Same size and mtime: the cached value is used, so the new folder isn't seen.
  writeConfig(['/z/2']);
  fs.utimesSync(file, old, old);
  assert.equal(exec.agentEnv().PATH.split(D)[2], '/z/1');
  const now = new Date();
  fs.utimesSync(file, now, now);
  assert.equal(exec.agentEnv().PATH.split(D)[2], '/z/2');
  writeConfig(['/x/c', '/x/b']);
});

test('which finds a fake, a real executable on PATH, and null for a missing tool', () => {
  assert.equal(exec.which('recorder'), path.join(fakes, 'recorder.js'));
  assert.equal(exec.which('/some/dir/recorder'), path.join(fakes, 'recorder.js'), 'fakes match on basename');
  assert.equal(exec.which('devbridge-no-such-tool'), null);
  assert.equal(exec.which(''), null);

  const saved = process.env.DEVBRIDGE_EXTRA_PATH;
  process.env.DEVBRIDGE_EXTRA_PATH = bin;
  try {
    assert.equal(exec.which('plaintool'), path.join(bin, 'plaintool'));
    assert.equal(exec.which(path.join(bin, 'plaintool')), path.join(bin, 'plaintool'));
    assert.equal(exec.which(path.join(bin, 'nothing-here')), null);
  } finally {
    process.env.DEVBRIDGE_EXTRA_PATH = saved;
  }
});

test('spawnTool runs the fake with agentEnv by default', async () => {
  const child = exec.spawnTool('recorder', ['one', 'two'], { cwd: tmp, stdio: 'ignore' });
  const [code] = await once(child, 'close');
  assert.equal(code, 0);
  const rec = JSON.parse(fs.readFileSync(out, 'utf8'));
  assert.deepEqual(rec.args, ['one', 'two']);
  assert.equal(fs.realpathSync(rec.cwd), fs.realpathSync(tmp));
});

test('runInteractive resolves with the exit code and passes env and cwd', async () => {
  const env = exec.agentEnv({ FOUNDATIONS_ENV: 'yes', FAKE_EXIT: '0' });
  assert.equal(await exec.runInteractive('recorder', ['--x'], { env, cwd: tmp }), 0);
  const rec = JSON.parse(fs.readFileSync(out, 'utf8'));
  assert.deepEqual(rec.args, ['--x']);
  assert.equal(rec.env, 'yes');
  assert.equal(await exec.runInteractive('broken', []), 3);
  await assert.rejects(exec.runInteractive('devbridge-no-such-tool', []), { code: 'ENOENT' });
});

test('run() still goes through the fakes', async () => {
  const res = await exec.run('xcodebuild', ['-version'], { capture: true });
  assert.equal(res.code, 0);
  assert.match(res.stdout.toString(), /^Xcode 26\.0/);
});

test('paths honour the env overrides', () => {
  assert.equal(paths.LOG_FILE, path.join(tmp, 'agent.log'));
  assert.equal(paths.STATUS_FILE, path.join(home, 'agent-status.json'));
  assert.equal(paths.LAUNCH_AGENTS_DIR, path.join(os.homedir(), 'Library', 'LaunchAgents'));
  assert.equal(paths.LEGACY_LABEL, 'com.devbridge.agent');
  assert.deepEqual(paths.BREW_LABELS, ['sh.brew.devbridge-host', 'homebrew.mxcl.devbridge-host', 'sh.brew.devbridge-agent', 'homebrew.mxcl.devbridge-agent']);
  assert.equal(typeof paths.uid(), 'number');
  if (!process.getuid) assert.equal(paths.uid(), 501);
  assert.equal(paths.isMac(), true, 'fakes on counts as macOS');
  assert.equal(paths.installedViaBrew(), false);
});

test('writeStatus merges, debounces and flushes; clearStatus removes the file', async () => {
  runtime.clearStatus();
  assert.equal(runtime.readStatus(), null);
  runtime.writeStatus({ pid: process.pid, port: 1 });
  runtime.writeStatus({ busy: 'sync' });
  assert.equal(runtime.readStatus(), null, 'nothing written before the debounce');
  runtime.flushStatus();
  assert.deepEqual(runtime.readStatus(), { pid: process.pid, port: 1, busy: 'sync' });

  runtime.writeStatus({ busy: null });
  await new Promise((r) => setTimeout(r, runtime.STATUS_DEBOUNCE_MS + 150));
  assert.deepEqual(runtime.readStatus(), { pid: process.pid, port: 1, busy: null });
  assert.deepEqual(fs.readdirSync(home).filter((f) => f.endsWith('.tmp')), [], 'no temp files left');

  runtime.writeStatus({ x: 1 });
  runtime.clearStatus();
  runtime.flushStatus();
  assert.equal(runtime.readStatus(), null, 'clearStatus drops a pending write');

  fs.writeFileSync(paths.STATUS_FILE, '{not json');
  assert.equal(runtime.readStatus(), null);
  runtime.clearStatus();
});

test('writeStatus { now } writes at once and { replace } drops the old fields', () => {
  fs.writeFileSync(paths.STATUS_FILE, JSON.stringify({ pid: 1, busy: 'old' }));
  runtime.writeStatus({ pid: process.pid }, { replace: true, now: true });
  assert.deepEqual(runtime.readStatus(), { pid: process.pid });
  runtime.writeStatus({ busy: 'build' }, { now: true });
  assert.deepEqual(runtime.readStatus(), { pid: process.pid, busy: 'build' });
  runtime.clearStatus();
});

test('agentPort: live status, then a valid DEVBRIDGE_PORT, then agent.json, then the default', () => {
  const saved = process.env.DEVBRIDGE_PORT;
  try {
    delete process.env.DEVBRIDGE_PORT;
    assert.equal(runtime.agentPort({ pid: process.pid, port: 4321 }), 4321);
    assert.equal(runtime.agentPort({ pid: process.pid, port: 'nope' }), 1, 'agent.json port 1');
    process.env.DEVBRIDGE_PORT = 'abc';
    assert.equal(runtime.agentPort(null), 1, 'an invalid DEVBRIDGE_PORT is skipped');
    process.env.DEVBRIDGE_PORT = '5555';
    assert.equal(runtime.agentPort({ pid: 0, port: 4321 }), 5555, 'a dead agent\'s port is skipped');
    delete process.env.DEVBRIDGE_PORT;
    fs.rmSync(path.join(home, 'agent.json'));
    assert.equal(runtime.agentPort(null), 7878);
  } finally {
    if (saved === undefined) delete process.env.DEVBRIDGE_PORT;
    else process.env.DEVBRIDGE_PORT = saved;
    writeConfig(['/x/c', '/x/b']);
  }
});

test('pidAlive: this process yes, an exited one and nonsense no', async () => {
  assert.equal(runtime.pidAlive(process.pid), true);
  const child = spawn(process.execPath, ['-e', '0'], { stdio: 'ignore' });
  await once(child, 'exit');
  assert.equal(runtime.pidAlive(child.pid), false);
  for (const bad of [0, -1, 1.5, 'abc', null, undefined]) assert.equal(runtime.pidAlive(bad), false);
});

test('macinfo probes return trimmed output or null', async () => {
  assert.equal(await macinfo.xcodeVersion(), 'Xcode 26.0');
  assert.equal(await macinfo.probe('xcodebuild', ['-version']), 'Xcode 26.0\nBuild version 17A324');
  assert.equal(await macinfo.probe('broken'), null);
  assert.equal(await macinfo.probe('devbridge-no-such-tool'), null);
  const gb = await macinfo.freeDiskGB();
  assert.ok(gb === null || Number.isInteger(gb));
});
