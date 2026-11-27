// devbridge-host run as a child process: paths and agentHome are read at import,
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
const bin = path.join(testDir, '..', 'bin', 'devbridge-host.js');
const temps = [];
const children = new Set();

after(() => {
  for (const c of children) c.kill();
  for (const t of temps) fs.rmSync(t, { recursive: true, force: true, maxRetries: 5 });
});

function sandbox() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-host-cli-'));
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

function get(port, pathname) {
  return request(port, 'GET', pathname);
}

function request(port, method, pathname, { headers = {}, json } = {}) {
  return new Promise((resolve, reject) => {
    const req = http.request({ host: '127.0.0.1', port, method, path: pathname, headers: { ...headers, ...(json ? { 'content-type': 'application/json' } : {}) } }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve({ status: res.statusCode, body: Buffer.concat(chunks).toString() }));
    });
    req.on('error', reject);
    req.end(json ? JSON.stringify(json) : undefined);
  });
}

// POST /pair/code as a protocol-2 PC.
function sendCode(port, code, { id = 'pc-code-0001', name = 'CODE-PC', force } = {}) {
  return request(port, 'POST', '/pair/code', {
    headers: { 'x-devbridge-client': id, 'x-devbridge-client-name': name, 'x-devbridge-protocol': '2' },
    json: { code, ...(force === undefined ? {} : { force }) },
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
async function serving(extraEnv = {}, agentBin = bin) {
  const box = sandbox();
  Object.assign(box.env, extraEnv);
  const port = await freePort();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), JSON.stringify({ token: 'test-token-123', port }));
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'client.json'), JSON.stringify({ id: 'pc-test-0001', name: 'TEST-PC', pairedAt: '2026-10-01T00:00:00.000Z' }));
  const child = spawn(process.execPath, [agentBin, 'serve'], { env: box.env, stdio: ['ignore', 'pipe', 'pipe'] });
  children.add(child);
  let output = '';
  child.stdout.on('data', (d) => { output += d; });
  child.stderr.on('data', (d) => { output += d; });
  const exited = once(child, 'exit');
  await waitFor(async () => {
    if (child.exitCode !== null) throw new Error(`serve exited early:\n${output}`);
    if (!(await health(port)) || !fs.existsSync(box.statusFile)) return false;
    // Bonjour rewrites the status file once dns-sd registers; wait for it so
    // tests that snapshot the file don't race that write.
    try { return ['registered', 'off', 'failed'].includes(JSON.parse(fs.readFileSync(box.statusFile, 'utf8')).bonjour?.state); } catch { return false; }
  });
  return {
    ...box,
    port,
    child,
    exited,
    output: () => output,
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
  for (const cmd of ['setup', 'pair', 'status', 'doctor', 'serve', 'install', 'uninstall', 'logs', 'clean', 'pcs', 'unpair', 'token']) {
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

test('token: the shared token on an upgraded Mac, none on a fresh one, and --revoke without an agent', async () => {
  // Fresh: no agent.json at all. token creates nothing.
  const fresh = sandbox();
  let r = fresh.run('token', '--json');
  assert.equal(r.status, 0, r.stderr);
  let out = JSON.parse(r.stdout);
  assert.equal(out.token, null);
  assert.equal(out.shared, false);
  assert.ok(Array.isArray(out.addresses));
  assert.equal(out.pairedPC, null);
  assert.equal(fs.existsSync(path.join(fresh.env.DEVBRIDGE_HOME, 'agent.json')), false, 'token must not create agent.json');
  r = fresh.run('token');
  assert.match(r.stdout, /No shared token: this Mac pairs with a code. Run devbridge-host pair./);

  // Upgraded from 0.6: the token is shown, marked for 0.6 PCs.
  const box = sandbox();
  const port = await freePort();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  const agentJson = path.join(box.env.DEVBRIDGE_HOME, 'agent.json');
  fs.writeFileSync(agentJson, JSON.stringify({ token: 'old-shared-token', port }));
  out = JSON.parse(box.run('token', '--json').stdout);
  assert.equal(out.token, 'old-shared-token');
  assert.equal(out.shared, true);
  assert.equal(out.port, port);
  r = box.run('token');
  assert.match(r.stdout, /Shared token \(for devbridge 0\.6 PCs; removed in 0\.8\): old-shared-token/);
  assert.match(r.stdout, new RegExp(`devbridge pair \\S+ old-shared-token --port ${port}`));

  // --revoke with no agent running edits agent.json, and keeps the other keys.
  r = box.run('token', '--revoke');
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Revoked the shared token/);
  const cfg = JSON.parse(fs.readFileSync(agentJson, 'utf8'));
  assert.equal(cfg.token, undefined);
  assert.equal(cfg.port, port);
  r = box.run('token', '--revoke', '--json');
  assert.deepEqual(JSON.parse(r.stdout), { revoked: false, live: false });
});

test('pcs and unpair without a running agent edit clients.json (migrated from client.json)', async () => {
  const box = sandbox();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), JSON.stringify({ token: 't', port: await freePort() }));
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'client.json'), JSON.stringify({ id: 'pc-old-00001', name: 'OLD-PC', pairedAt: '2026-10-01T00:00:00.000Z' }));
  let r = box.run('pcs', '--json');
  assert.equal(r.status, 0, r.stderr);
  let out = JSON.parse(r.stdout);
  assert.equal(out.live, false);
  assert.equal(out.pcs.length, 1);
  assert.equal(out.pcs[0].name, 'OLD-PC');
  assert.equal(out.pcs[0].via, 'shared');
  assert.equal(out.pcs[0].active, true);
  assert.equal(out.pcs[0].ownToken, false);
  r = box.run('pcs');
  assert.match(r.stdout, /Paired PCs \(1\):\n {2}\* OLD-PC {2}shared token/);

  assert.equal(box.run('unpair').status, 64, 'no name and no --all');
  r = box.run('unpair', 'nobody');
  assert.equal(r.status, 1);
  assert.match(r.stderr, /No paired PC matches "nobody"/);
  r = box.run('unpair', 'old-pc');
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Unpaired OLD-PC\./);
  const db = JSON.parse(fs.readFileSync(path.join(box.env.DEVBRIDGE_HOME, 'clients.json'), 'utf8'));
  assert.deepEqual(db.pcs, []);
  assert.equal(db.active, null);
  assert.equal(fs.existsSync(path.join(box.env.DEVBRIDGE_HOME, 'client.json')), false, 'no active PC: no 0.6 mirror');
  assert.equal(fs.existsSync(box.statusFile), false, 'only the agent writes the status file');
  assert.match(box.run('pcs').stdout, /No PC is paired yet/);
});

test('pair exits 2 and says how to start the agent when it is not running', async () => {
  const box = sandbox();
  fs.mkdirSync(box.env.DEVBRIDGE_HOME, { recursive: true });
  fs.writeFileSync(path.join(box.env.DEVBRIDGE_HOME, 'agent.json'), JSON.stringify({ token: 't', port: await freePort() }));
  const r = box.run('pair');
  assert.equal(r.status, 2);
  assert.match(r.stderr, /devbridge-host setup/);
  assert.match(r.stderr, /devbridge-host serve/);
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

  // pair --json opens a window and leaves it open.
  const r = agent.run('pair', '--json');
  assert.equal(r.status, 0, r.stderr);
  const pairJson = JSON.parse(r.stdout);
  assert.equal(pairJson.running, true);
  assert.match(pairJson.code, /^\d{6}$/);
  assert.equal(pairJson.attemptsLeft, 3);
  assert.equal(pairJson.port, agent.port);
  assert.ok(Array.isArray(pairJson.addresses));
  const cfg = JSON.parse(fs.readFileSync(path.join(agent.env.DEVBRIDGE_HOME, 'agent.json'), 'utf8'));
  assert.equal(pairJson.agentId, cfg.agentId);
  assert.ok(pairJson.macName);
  assert.ok(Math.abs(Date.parse(pairJson.expiresAt) - Date.now() - 120000) < 10000, 'about 2 minutes');
  assert.equal(JSON.parse((await get(agent.port, '/health')).body).pairing, true);
  assert.equal(agent.run('pair', '--seconds', '5').status, 64);

  const st = agent.run('status', '--json');
  assert.equal(st.status, 0, st.stderr);
  const out = JSON.parse(st.stdout);
  assert.equal(out.running, true);
  assert.equal(out.pid, agent.child.pid);
  assert.equal(out.port, agent.port);
  assert.equal(out.manager, 'foreground');
  assert.equal(out.version.running, VERSION);
  assert.equal(out.pairedPC.name, 'TEST-PC', 'migrated from client.json');
  assert.equal(out.pcs, 1);
  const text = agent.run('status');
  assert.equal(text.status, 0);
  assert.match(text.stdout, /Active PC: {5}TEST-PC\n/);
  assert.match(text.stdout, /Paired PCs: {4}1 \(devbridge-host pcs\)/);
  assert.match(text.stdout, /Bonjour: {7}\S/);
  assert.match(text.stdout, /Tunnel: {8}not connected/);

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

test('the com.devbridge.agent job steps aside but never retires itself, even next to a brew plist', async (t) => {
  const agent = await serving();
  t.after(() => agent.stop());
  const launchAgents = path.join(agent.env.HOME, 'Library', 'LaunchAgents');
  const ours = path.join(launchAgents, 'com.devbridge.agent.plist');
  fs.mkdirSync(launchAgents, { recursive: true });
  fs.writeFileSync(ours, '<plist/>');
  fs.writeFileSync(path.join(launchAgents, 'sh.brew.devbridge-host.plist'), '<plist/>');
  const r = spawnSync(process.execPath, [bin, 'serve'], { encoding: 'utf8', env: { ...agent.env, XPC_SERVICE_NAME: 'com.devbridge.agent' }, timeout: 30000 });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Another devbridge agent is already running/);
  assert.equal(fs.readFileSync(ours, 'utf8'), '<plist/>', 'our LaunchAgent stays');
  let calls = [];
  try { calls = fs.readFileSync(agent.env.DEVBRIDGE_FAKE_LOG, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)); } catch { /* none */ }
  assert.equal(calls.filter((c) => c.cmd === 'launchctl' && c.args[0] === 'bootout').length, 0);
});

// A copy of the package (as npm i -g leaves it), so the test can upgrade its package.json.
function packageCopy() {
  const root = path.join(testDir, '..');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-pkg-'));
  temps.push(dir);
  for (const item of ['package.json', 'bin', 'src', 'proto']) fs.cpSync(path.join(root, item), path.join(dir, item), { recursive: true });
  fs.symlinkSync(path.join(root, 'node_modules'), path.join(dir, 'node_modules'), 'dir');
  return dir;
}

test('restarts when idle after upgrade', { timeout: 30000 }, async (t) => {
  const pkg = packageCopy();
  const agent = await serving({ DEVBRIDGE_UPGRADE_CHECK_MS: '50', XPC_SERVICE_NAME: 'com.devbridge.agent' }, path.join(pkg, 'bin', 'devbridge-host.js'));
  t.after(() => agent.child.kill());
  // A sync upload whose body hasn't ended holds the agent busy.
  const upload = http.request({
    host: '127.0.0.1', port: agent.port, method: 'POST', path: '/sync/upload?project=upgrade-test',
    headers: { authorization: 'Bearer test-token-123', 'x-devbridge-client': 'pc-test-0001', 'content-type': 'application/x-tar' },
  });
  upload.on('error', () => {});
  const answered = new Promise((resolve) => upload.on('response', (res) => { res.resume(); resolve(res.statusCode); }));
  upload.flushHeaders();
  await waitFor(() => JSON.parse(fs.readFileSync(agent.statusFile, 'utf8')).busy === 'sync', 5000);

  const file = path.join(pkg, 'package.json');
  fs.writeFileSync(file, JSON.stringify({ ...JSON.parse(fs.readFileSync(file, 'utf8')), version: '0.8.1' }));
  await new Promise((r) => setTimeout(r, 500));
  assert.equal(agent.child.exitCode, null, 'still running while busy');

  upload.end(); // the sync ends (its result doesn't matter here)
  await answered;
  const [code] = await agent.exited;
  assert.equal(code, 0, agent.output());
  assert.match(agent.output(), /upgraded to 0\.8\.1, restarting/);
});

test('only the LaunchAgent restarts itself: a serve in a terminal keeps running after an upgrade', { timeout: 30000 }, async (t) => {
  const pkg = packageCopy();
  const agent = await serving({ DEVBRIDGE_UPGRADE_CHECK_MS: '50' }, path.join(pkg, 'bin', 'devbridge-host.js'));
  t.after(() => agent.stop());
  const file = path.join(pkg, 'package.json');
  fs.writeFileSync(file, JSON.stringify({ ...JSON.parse(fs.readFileSync(file, 'utf8')), version: '0.8.1' }));
  await new Promise((r) => setTimeout(r, 600));
  assert.equal(agent.child.exitCode, null, agent.output());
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

// install.sh under CI or `curl | bash` without a terminal: stdin is a pipe that
// never ends, so waiting for Enter there would hang forever.
test('pair without a terminal shows the code and exits when it expires, without waiting for Enter', async (t) => {
  const agent = await serving({ DEVBRIDGE_PAIRING_MS: '1500' });
  t.after(() => agent.stop());

  const child = spawn(process.execPath, [bin, 'pair'], { env: agent.env, stdio: ['pipe', 'pipe', 'pipe'] });
  children.add(child);
  t.after(() => { child.kill(); children.delete(child); });
  let out = '';
  child.stdout.on('data', (d) => { out += d; });
  child.stderr.on('data', (d) => { out += d; });
  const timer = setTimeout(() => child.kill(), 15000);
  const [exitCode] = await once(child, 'exit');
  clearTimeout(timer);
  children.delete(child);
  assert.equal(exitCode, 1, `it should exit by itself:\n${out}`);
  assert.match(out, /Pairing code: \d{3} \d{3}/);
  assert.match(out, /Waiting for the PC until the code expires\./);
  assert.match(out, /The code expired\. Run devbridge-host pair for a new one\./);
  assert.doesNotMatch(out, /Press Enter/);
  assert.doesNotMatch(out, /Ctrl\+C/);
  assert.equal(JSON.parse((await get(agent.port, '/health')).body).pairing, false, 'no window left open');
});

test('pair shows a code, waits, and says which PC paired; pcs, unpair and token --revoke go through the agent', async (t) => {
  const agent = await serving();
  t.after(() => agent.stop());

  const child = spawn(process.execPath, [bin, 'pair'], { env: agent.env, stdio: ['ignore', 'pipe', 'pipe'] });
  children.add(child);
  t.after(() => { child.kill(); children.delete(child); });
  let out = '';
  child.stdout.on('data', (d) => { out += d; });
  child.stderr.on('data', (d) => { out += d; });
  const exited = once(child, 'exit');
  // The code and the instruction are two writes, which can arrive apart.
  await waitFor(() => /Pairing code: \d{3} \d{3}/.test(out) && /type this code\./.test(out), 15000);
  assert.match(out, /On your Windows PC, run devbridge pair and type this code\./);
  const code = /Pairing code: (\d{3}) (\d{3})/.exec(out).slice(1).join('');
  // Spaces and dashes are allowed in what the PC sends.
  const res = await sendCode(agent.port, `${code.slice(0, 3)}-${code.slice(3)}`);
  assert.equal(res.status, 200, res.body);
  const paired = JSON.parse(res.body);
  assert.equal(paired.ok, true);
  assert.equal(paired.active, true);
  assert.equal(paired.previous, 'TEST-PC');
  const [exitCode] = await exited;
  children.delete(child);
  assert.equal(exitCode, 0, out);
  assert.match(out, /✓ Paired with CODE-PC\./);

  // pcs through the running agent.
  let r = agent.run('pcs', '--json');
  assert.equal(r.status, 0, r.stderr);
  const list = JSON.parse(r.stdout);
  assert.equal(list.live, true);
  assert.deepEqual(list.pcs.map((pc) => [pc.name, pc.active, pc.ownToken, pc.via]).sort(), [['CODE-PC', true, true, 'code'], ['TEST-PC', false, false, 'shared']]);
  assert.ok(list.pcs.every((pc) => !('tokenHash' in pc)), 'no hashes in the list');
  r = agent.run('pcs');
  assert.match(r.stdout, /\* CODE-PC {2}own token {5}idle/);

  // An ambiguous id prefix is refused; a unique one works.
  r = agent.run('unpair', 'pc-');
  assert.equal(r.status, 1);
  assert.match(r.stderr, /matches 2 PCs/);
  r = agent.run('unpair', 'pc-code', '--json');
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(JSON.parse(r.stdout), { unpaired: [{ id: 'pc-code-0001', name: 'CODE-PC' }], live: true });
  const after = await request(agent.port, 'GET', '/devices', { headers: { authorization: `Bearer ${paired.token}`, 'x-devbridge-client': 'pc-code-0001', 'x-devbridge-protocol': '2' } });
  assert.equal(after.status, 401, 'its token is gone');

  // The shared token still works until it is revoked through the agent.
  const shared = { authorization: 'Bearer test-token-123', 'x-devbridge-client': 'pc-test-0001' };
  assert.equal((await request(agent.port, 'GET', '/devices', { headers: shared })).status, 200);
  r = agent.run('token', '--revoke', '--json');
  assert.deepEqual(JSON.parse(r.stdout), { revoked: true, live: true });
  const refused = await request(agent.port, 'GET', '/devices', { headers: shared });
  assert.equal(refused.status, 401);
  assert.match(JSON.parse(refused.body).error, /This Mac pairs with a code now/);
  assert.match(agent.run('token').stdout, /No shared token/);

  r = agent.run('unpair', '--all');
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /Unpaired TEST-PC\./);
  assert.equal(JSON.parse(agent.run('pcs', '--json').stdout).pcs.length, 0);
});

test('pair: three wrong codes close the window and pair says so', async (t) => {
  const agent = await serving();
  t.after(() => agent.stop());
  const child = spawn(process.execPath, [bin, 'pair'], { env: agent.env, stdio: ['ignore', 'pipe', 'pipe'] });
  children.add(child);
  t.after(() => { child.kill(); children.delete(child); });
  let out = '';
  child.stdout.on('data', (d) => { out += d; });
  child.stderr.on('data', (d) => { out += d; });
  const exited = once(child, 'exit');
  await waitFor(() => /Pairing code: \d{3} \d{3}/.test(out), 15000);
  const code = /Pairing code: (\d{3}) (\d{3})/.exec(out).slice(1).join('');
  const wrong = String((Number(code) + 1) % 1e6).padStart(6, '0');
  for (const left of [2, 1]) {
    const res = await sendCode(agent.port, wrong);
    assert.equal(res.status, 403);
    assert.deepEqual({ code: JSON.parse(res.body).code, attemptsLeft: JSON.parse(res.body).attemptsLeft }, { code: 'wrong-code', attemptsLeft: left });
  }
  const last = await sendCode(agent.port, wrong);
  assert.equal(JSON.parse(last.body).code, 'pairing-locked');
  const [exitCode] = await exited;
  children.delete(child);
  assert.equal(exitCode, 1, out);
  assert.match(out, /Three wrong codes, so pairing closed/);
  // The right code no longer works either.
  assert.equal(JSON.parse((await sendCode(agent.port, code)).body).code, 'pairing-closed');
});
