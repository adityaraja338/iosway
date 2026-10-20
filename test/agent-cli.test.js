// devbridge-agent run as a child process: paths and agentHome are read at import,
// so each test gets its own temp HOME, DEVBRIDGE_HOME and log through the env.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { VERSION } from '../src/common.js';

const testDir = path.dirname(fileURLToPath(import.meta.url));
const bin = path.join(testDir, '..', 'bin', 'devbridge-agent.js');
const temps = [];
const children = new Set();

after(() => {
  for (const c of children) c.kill();
  for (const t of temps) fs.rmSync(t, { recursive: true, force: true, maxRetries: 5 });
});

function sandbox() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-agent-cli-'));
  temps.push(tmp);
  const home = path.join(tmp, 'home');
  fs.mkdirSync(home, { recursive: true });
  const env = { ...process.env };
  for (const k of ['DEVBRIDGE_PORT', 'DEVBRIDGE_FAKE_FAIL', 'XPC_SERVICE_NAME', 'DEVBRIDGE_EXTRA_PATH']) delete env[k];
  Object.assign(env, {
    NO_COLOR: '1',
    HOME: home,
    USERPROFILE: home,
    DEVBRIDGE_HOME: path.join(tmp, 'agent'),
    DEVBRIDGE_LOG_FILE: path.join(tmp, 'agent.log'),
    DEVBRIDGE_FAKE_TOOLS: path.join(testDir, 'fakes'),
    DEVBRIDGE_FAKE_STATE: path.join(tmp, 'fake-state.json'),
    DEVBRIDGE_FAKE_LOG: path.join(tmp, 'fake-calls.jsonl'),
  });
  const run = (...args) => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', env, timeout: 30000 });
  const statusFile = path.join(env.DEVBRIDGE_HOME, 'agent-status.json');
  return { tmp, env, run, statusFile };
}

async function freePort() {
  const srv = net.createServer().listen(0, '127.0.0.1');
  await once(srv, 'listening');
  const { port } = srv.address();
  await new Promise((r) => srv.close(r));
  return port;
}

function health(port) {
  return new Promise((resolve) => {
    http.get({ host: '127.0.0.1', port, path: '/health', timeout: 1000 }, (res) => {
      res.resume();
      resolve(res.statusCode === 200);
    }).on('error', () => resolve(false)).on('timeout', function () { this.destroy(); });
  });
}

async function waitFor(fn, ms = 20000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await fn()) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error('timed out waiting');
}

// A sandbox with `serve` running on a free port (set in agent.json, as a user would).
async function serving() {
  const box = sandbox();
  const port = await freePort();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), JSON.stringify({ token: 'test-token-123', port }));
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'client.json'), JSON.stringify({ id: 'pc-test-0001', name: 'TEST-PC', pairedAt: '2026-10-01T00:00:00.000Z' }));
  const child = spawn(process.execPath, [bin, 'serve'], { env: box.env, stdio: ['ignore', 'pipe', 'pipe'] });
  children.add(child);
  let output = '';
  child.stdout.on('data', (d) => { output += d; });
  child.stderr.on('data', (d) => { output += d; });
  const exited = once(child, 'exit');
  await waitFor(async () => {
    if (child.exitCode !== null) throw new Error(`serve exited early:\n${output}`);
    return (await health(port)) && fs.existsSync(box.statusFile);
  });
  return {
    ...box,
    port,
    child,
    exited,
    async stop() {
      child.kill();
      await exited;
      children.delete(child);
    },
  };
}

test('--version prints only the version', () => {
  const r = sandbox().run('--version');
  assert.equal(r.status, 0);
  assert.equal(r.stdout, `${VERSION}\n`);
});

test('--help lists the commands', () => {
  const r = sandbox().run('--help');
  assert.equal(r.status, 0);
  for (const cmd of ['setup', 'pair', 'status', 'doctor', 'serve', 'install', 'uninstall', 'logs', 'clean', 'token']) {
    assert.match(r.stdout, new RegExp(`^  ${cmd}\\b`, 'm'), cmd);
  }
  assert.ok(r.stdout.indexOf('  setup') < r.stdout.indexOf('  serve'), 'setup comes first');
});

test('an unknown command or option is a usage error (64)', () => {
  const box = sandbox();
  const r = box.run('frobnicate');
  assert.equal(r.status, 64);
  assert.match(r.stderr, /Unknown command "frobnicate"/);
  assert.equal(box.run('token', '--bogus').status, 64);
});

test('commands refuse to run off macOS without the fakes', { skip: process.platform === 'darwin' && 'this is a Mac' }, () => {
  const box = sandbox();
  delete box.env.DEVBRIDGE_FAKE_TOOLS;
  const r = box.run('status');
  assert.equal(r.status, 1);
  assert.match(r.stderr, /runs on the Mac/);
});

test('token --json has the token, port, addresses and paired PC', () => {
  const box = sandbox();
  const r = box.run('token', '--json');
  assert.equal(r.status, 0, r.stderr);
  const out = JSON.parse(r.stdout);
  const cfg = JSON.parse(fs.readFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), 'utf8'));
  assert.equal(out.token, cfg.token);
  assert.equal(out.port, cfg.port);
  assert.ok(Array.isArray(out.addresses));
  assert.equal(out.pairedPC, null);
});

test('pair exits 2 and says how to start the agent when it is not running', async () => {
  const box = sandbox();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), JSON.stringify({ token: 't', port: await freePort() }));
  const r = box.run('pair');
  assert.equal(r.status, 2);
  assert.match(r.stderr, /brew services start devbridge-agent/);
  assert.match(r.stderr, /devbridge-agent serve/);
});

test('status --json exits 3 when the agent is not running', async () => {
  const box = sandbox();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), JSON.stringify({ token: 't', port: await freePort() }));
  const r = box.run('status', '--json');
  assert.equal(r.status, 3, r.stderr);
  const out = JSON.parse(r.stdout);
  assert.equal(out.running, false);
  assert.equal(out.manager, 'none');
  assert.equal(out.version.installed, VERSION);
});

test('with serve running: pair, status, and a second serve', async (t) => {
  const agent = await serving();
  t.after(() => agent.stop());

  const status = JSON.parse(fs.readFileSync(agent.statusFile, 'utf8'));
  assert.equal(status.pid, agent.child.pid);
  assert.equal(status.port, agent.port);
  assert.equal(status.manager, 'foreground');
  assert.equal(status.version, VERSION);
  assert.equal(status.logFile, agent.env.DEVBRIDGE_LOG_FILE);

  const pair = agent.run('pair');
  assert.equal(pair.status, 0, pair.stderr);
  assert.match(pair.stdout, /On your Windows PC, run:/);
  assert.match(pair.stdout, new RegExp(`devbridge pair \\S+ test-token-123 --port ${agent.port}`));
  assert.match(pair.stdout, /Paired PC: TEST-PC .*Pairing another PC replaces it/);

  const pairJson = JSON.parse(agent.run('pair', '--json').stdout);
  assert.equal(pairJson.token, 'test-token-123');
  assert.equal(pairJson.port, agent.port);
  assert.equal(pairJson.pairedPC.name, 'TEST-PC');

  const st = agent.run('status', '--json');
  assert.equal(st.status, 0, st.stderr);
  const out = JSON.parse(st.stdout);
  assert.equal(out.running, true);
  assert.equal(out.pid, agent.child.pid);
  assert.equal(out.port, agent.port);
  assert.equal(out.manager, 'foreground');
  assert.equal(out.version.running, VERSION);
  assert.equal(agent.run('status').status, 0);

  const second = agent.run('serve');
  assert.equal(second.status, 0, second.stderr);
  assert.match(second.stdout, new RegExp(`Another devbridge agent is already running in a terminal \\(pid ${agent.child.pid}, port ${agent.port}\\)`));
  assert.ok(fs.existsSync(agent.statusFile), 'the second serve leaves the first one\'s status alone');
});

test('a second serve that loses the port leaves the running agent\'s status file alone', async (t) => {
  const agent = await serving();
  t.after(() => agent.stop());
  // Without a port in the file the step-aside check falls through, so the
  // second serve really tries to listen and hits EADDRINUSE.
  const { port: _port, ...noPort } = JSON.parse(fs.readFileSync(agent.statusFile, 'utf8'));
  fs.writeFileSync(agent.statusFile, JSON.stringify(noPort));
  const before = fs.readFileSync(agent.statusFile, 'utf8');
  const second = agent.run('serve');
  assert.equal(second.status, 0, second.stderr);
  assert.match(second.stdout, new RegExp(`Another devbridge agent is already running on port ${agent.port}`));
  assert.ok(fs.existsSync(agent.statusFile), 'the losing serve must not delete the status file');
  assert.equal(fs.readFileSync(agent.statusFile, 'utf8'), before);
  assert.equal(JSON.parse(before).pid, agent.child.pid);
});

test('the old com.devbridge.agent job retires itself when brew runs the agent', async (t) => {
  const agent = await serving();
  t.after(() => agent.stop());
  const launchAgents = path.join(agent.env.HOME, 'Library', 'LaunchAgents');
  const legacy = path.join(launchAgents, 'com.devbridge.agent.plist');
  const brewPlist = path.join(launchAgents, 'homebrew.mxcl.devbridge-agent.plist');
  fs.mkdirSync(launchAgents, { recursive: true });
  const legacyEnv = { ...agent.env, XPC_SERVICE_NAME: 'com.devbridge.agent' };
  const serveAsLegacy = () => spawnSync(process.execPath, [bin, 'serve'], { encoding: 'utf8', env: legacyEnv, timeout: 30000 });
  const bootouts = () => {
    let lines = [];
    try { lines = fs.readFileSync(agent.env.DEVBRIDGE_FAKE_LOG, 'utf8').split('\n').filter(Boolean); } catch { /* none yet */ }
    return lines.map((l) => JSON.parse(l)).filter((c) => c.cmd === 'launchctl' && c.args[0] === 'bootout');
  };
  const original = fs.readFileSync(agent.statusFile, 'utf8');

  // Not brew-managed: just step aside, as before.
  fs.writeFileSync(legacy, '<plist/>');
  let r = serveAsLegacy();
  assert.equal(r.status, 0, r.stderr);
  assert.doesNotMatch(r.stdout, /Removed the old/);
  assert.ok(fs.existsSync(legacy));
  assert.equal(bootouts().length, 0);

  // Brew-managed, found through the status file, then through EADDRINUSE.
  fs.writeFileSync(brewPlist, '<plist/>');
  for (const via of ['status', 'port']) {
    fs.rmSync(`${legacy}.disabled`, { force: true });
    fs.writeFileSync(legacy, '<plist/>');
    if (via === 'port') {
      const { port: _port, ...noPort } = JSON.parse(original);
      fs.writeFileSync(agent.statusFile, JSON.stringify(noPort));
    }
    const before = bootouts().length;
    r = serveAsLegacy();
    assert.equal(r.status, 0, `${via}: ${r.stderr}`);
    assert.match(r.stdout, /Removed the old com\.devbridge\.agent LaunchAgent; Homebrew runs the agent now\./, via);
    assert.ok(!fs.existsSync(legacy), `${via}: the plist is moved aside`);
    assert.equal(fs.readFileSync(`${legacy}.disabled`, 'utf8'), '<plist/>');
    await waitFor(() => bootouts().length > before, 5000);
    assert.match(bootouts().at(-1).args[1], /^gui\/\d+\/com\.devbridge\.agent$/);
  }
});

// Windows has no signals between processes: child.kill('SIGTERM') ends the
// child at once (TerminateProcess), so no handler can run there.
test('SIGTERM clears the status file', { skip: process.platform === 'win32' && 'Windows cannot deliver SIGTERM to a Node handler' }, async () => {
  const agent = await serving();
  agent.child.kill('SIGTERM');
  const [code] = await agent.exited;
  children.delete(agent.child);
  assert.equal(code, 0);
  assert.equal(fs.existsSync(agent.statusFile), false);
});

test('logs -n prints the last lines of the log', () => {
  const box = sandbox();
  fs.writeFileSync(box.env.DEVBRIDGE_LOG_FILE, 'one\ntwo\nthree\n');
  const r = box.run('logs', '-n', '2');
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout, 'two\nthree\n');
  assert.equal(box.run('logs', '-n', '0').stdout, '');
  assert.equal(box.run('logs', '-n', '9').stdout, 'one\ntwo\nthree\n');
});

test('logs reads the end of a big log, and the last line without a newline', () => {
  const box = sandbox();
  // ~300 KB, so the tail needs more than one 64 KB chunk for -n 3000.
  const lines = Array.from({ length: 5000 }, (_, i) => `line ${i} ${'x'.repeat(50)}`);
  fs.writeFileSync(box.env.DEVBRIDGE_LOG_FILE, `${lines.join('\n')}\nlast`);
  assert.equal(box.run('logs', '-n', '2').stdout, `${lines.at(-1)}\nlast\n`);
  const r = box.run('logs', '-n', '3000');
  assert.equal(r.stdout, `${[...lines.slice(-2999), 'last'].join('\n')}\n`);
});

test('logs -f prints new lines, and starts over after the log is truncated', async (t) => {
  const box = sandbox();
  const log = box.env.DEVBRIDGE_LOG_FILE;
  fs.writeFileSync(log, 'old\n');
  const child = spawn(process.execPath, [bin, 'logs', '-f', '-n', '1'], { env: box.env, stdio: ['ignore', 'pipe', 'pipe'] });
  children.add(child);
  t.after(() => { child.kill(); children.delete(child); });
  let out = '';
  child.stdout.on('data', (d) => { out += d; });
  await waitFor(() => out === 'old\n', 10000);
  fs.appendFileSync(log, 'new one\n');
  await waitFor(() => out === 'old\nnew one\n', 10000);
  fs.writeFileSync(log, 'after\n'); // rotated: copied aside and truncated, then written again
  await waitFor(() => out.endsWith('new one\nafter\n'), 10000);
});

test('setup, doctor and clean either run or say they are not in this build', () => {
  const box = sandbox();
  for (const cmd of ['setup', 'doctor', 'clean']) {
    const files = { setup: ['setup.js', 'checks.js'], doctor: ['setup.js', 'checks.js'], clean: ['clean.js'] }[cmd];
    if (files.some((f) => fs.existsSync(path.join(testDir, '..', 'src', 'agent', f)))) continue;
    const r = box.run(cmd);
    assert.equal(r.status, 70, cmd);
    assert.match(r.stderr, new RegExp(`${cmd} isn't available in this build`));
  }
});
