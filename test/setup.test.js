// devbridge-host setup and doctor (src/agent/setup.js, checks.js) against the
// fake Mac tools in test/fakes/. Each run is a child process (modules read
// DEVBRIDGE_HOME and HOME at import), with its own fake state and call log.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { VERSION } from '../src/common.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const runner = path.join(here, 'helpers', 'run-setup.mjs');
const fakesDir = path.join(here, 'fakes');
const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-setup-'));

const AGENT_JOB = { 'com.devbridge.agent': { domain: 'gui/501', plist: '~/Library/LaunchAgents/com.devbridge.agent.plist', pid: 41000 } };
const BREW_JOB = { 'sh.brew.devbridge-host': { domain: 'gui/501', plist: '~/Library/LaunchAgents/sh.brew.devbridge-host.plist', pid: 41000 } };
const FRESH = {
  xcodeSelected: false, license: false, firstLaunch: false, runtime: false,
  podInstalled: false, idbInstalled: false, devices: {}, womp: 0,
};

let agentPort; // a fake agent answering /health
let deadPort; // accepts and hangs up at once: "nothing answers"
const servers = [];

before(async () => {
  const agent = http.createServer((req, res) => {
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end(JSON.stringify({ ok: true, name: 'devbridge-host', version: VERSION, protocol: 1 }));
  });
  const dead = net.createServer((sock) => sock.destroy());
  for (const s of [agent, dead]) {
    s.listen(0, '127.0.0.1');
    await once(s, 'listening');
    servers.push(s);
  }
  agentPort = agent.address().port;
  deadPort = dead.address().port;
});

after(async () => {
  for (const s of servers) {
    s.closeAllConnections?.();
    await new Promise((resolve) => s.close(resolve));
  }
  fs.rmSync(tmpRoot, { recursive: true, force: true, maxRetries: 5 });
});

let n = 0;
// A fake Mac: fake state (merged over the fakes' fully set-up default), an
// agent.json with the port, and a home folder. agent: false = no agent running.
function mac(state = {}, { agent = true, agentJson = true } = {}) {
  const dir = path.join(tmpRoot, String(++n));
  const home = path.join(dir, 'home');
  const agentHome = path.join(dir, 'agent');
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(agentHome, { recursive: true });
  if (agentJson) fs.writeFileSync(path.join(agentHome, 'agent.json'), JSON.stringify({ token: 't', port: agent ? agentPort : deadPort }));
  const stateFile = path.join(dir, 'state.json');
  const logFile = path.join(dir, 'calls.jsonl');
  fs.writeFileSync(stateFile, JSON.stringify({ launchctl: agent ? AGENT_JOB : {}, ...state }));
  fs.writeFileSync(logFile, '');
  const env = { ...process.env };
  for (const k of ['DEVBRIDGE_FAKE_FAIL', 'DEVBRIDGE_ASSUME_TTY', 'DEVBRIDGE_TEST_UID', 'DEVBRIDGE_EXTRA_PATH', 'DEVBRIDGE_PORT']) delete env[k];
  Object.assign(env, {
    DEVBRIDGE_FAKE_TOOLS: fakesDir,
    DEVBRIDGE_FAKE_STATE: stateFile,
    DEVBRIDGE_FAKE_LOG: logFile,
    DEVBRIDGE_HOME: agentHome,
    DEVBRIDGE_LOG_FILE: path.join(dir, 'agent.log'),
    HOME: home,
    USERPROFILE: home,
    NO_COLOR: '1',
  });
  return {
    home,
    agentHome,
    state: () => JSON.parse(fs.readFileSync(stateFile, 'utf8')),
    calls: () => fs.readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)),
    clearCalls: () => fs.writeFileSync(logFile, ''),
    run: (cmd, args = [], { input = '', extraEnv = {} } = {}) => new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [runner, cmd, JSON.stringify(args)], { env: { ...env, ...extraEnv }, stdio: ['pipe', 'pipe', 'pipe'] });
      let stdout = '';
      let stderr = '';
      child.stdout.on('data', (d) => { stdout += d; });
      child.stderr.on('data', (d) => { stderr += d; });
      child.on('error', reject);
      child.on('close', (code) => resolve({ code, stdout, stderr }));
      child.stdin.end(input);
    }),
  };
}

const json = (res) => {
  try {
    return JSON.parse(res.stdout);
  } catch {
    throw new Error(`not JSON (exit ${res.code}):\n${res.stdout}\n${res.stderr}`);
  }
};
const byId = (report) => Object.fromEntries(report.checks.map((c) => [c.id, c]));
const show = (res) => `exit ${res.code}\n${res.stdout}\n${res.stderr}`;

// Calls that change the Mac (the fixes), as "cmd args...". Under sudo the
// inner fake logs its own call too, so each fix appears once here.
const MUTATING = [
  /^xcode-select -s/, /^xcodebuild -license accept/, /^xcodebuild -runFirstLaunch/, /^xcodebuild -downloadPlatform/,
  /^brew (install|tap|trust --formula)/, /^brew services (start|restart)/, /^xcrun simctl create/, /^pmset -[abcu] /, /^launchctl (bootstrap|bootout)/,
];
const fixCalls = (calls) => calls.map((c) => [c.cmd, ...c.args].join(' ')).filter((l) => MUTATING.some((re) => re.test(l)));
const sudoCalls = (calls) => calls.filter((c) => c.cmd === 'sudo').map((c) => c.args.join(' '));

test('doctor on a set-up Mac: exit 0, every check ok or warn', async () => {
  const m = mac({ fileVault: 'Off', autoLogin: 'adi' });
  const res = await m.run('doctor', ['--json']);
  assert.equal(res.code, 0, show(res));
  const report = json(res);
  assert.equal(report.version, VERSION);
  const checks = byId(report);
  for (const c of report.checks) {
    assert.ok(['ok', 'warn'].includes(c.status), `${c.id} is ${c.status}: ${c.detail}`);
    assert.deepEqual(Object.keys(c).sort(), ['detail', 'fix', 'id', 'manual', 'status', 'title']);
  }
  for (const id of ['macos', 'node', 'xcode-app', 'xcode-select', 'xcode-license', 'xcode-first-launch', 'ios-runtime',
    'cocoapods', 'idb-companion', 'default-simulator', 'legacy-agent', 'service', 'agent-version', 'wake-for-network', 'disk']) {
    assert.equal(checks[id]?.status, 'ok', `${id}: ${checks[id]?.detail}`);
  }
  assert.equal(checks['reboot-login'].status, 'ok', 'FileVault off and auto-login set: no warning');
  assert.equal(checks.autorestart.status, 'warn'); // the fakes' default is autorestart 0
  assert.deepEqual(checks.autorestart.fix, { commands: [['pmset', '-a', 'autorestart', '1']], sudo: true, slow: false });
  assert.deepEqual(fixCalls(m.calls()), [], 'doctor changes nothing');
});

test('doctor prints a readable report', async () => {
  const res = await mac().run('doctor');
  assert.equal(res.code, 0, show(res));
  assert.match(res.stdout, /✓ macOS\s+macOS 26\.0/);
  assert.match(res.stdout, /! Restart after power failure.*\n\s+Fix: sudo pmset -a autorestart 1/);
  assert.match(res.stdout, /Working, with 1 warning/);
});

test('setup --check on a fresh Mac: exit 2, lists the fixes with sudo flags', async () => {
  const m = mac(FRESH);
  const res = await m.run('setup', ['--check', '--json']);
  assert.equal(res.code, 2, show(res));
  const report = json(res);
  assert.equal(report.ok, false);
  const c = byId(report);
  assert.equal(c['xcode-select'].status, 'fail');
  assert.deepEqual(c['xcode-select'].fix, { commands: [['xcode-select', '-s', '/Applications/Xcode.app']], sudo: true, slow: false });
  for (const id of ['xcode-license', 'xcode-first-launch', 'ios-runtime', 'default-simulator']) {
    assert.equal(c[id].status, 'skipped', id);
    assert.ok(c[id].fix, `${id} still shows its fix`);
  }
  assert.match(c['xcode-license'].detail, /Waiting for: Xcode selected/);
  assert.deepEqual(c['xcode-license'].fix, { commands: [['xcodebuild', '-license', 'accept']], sudo: true, slow: false });
  assert.deepEqual(c['xcode-first-launch'].fix, { commands: [['xcodebuild', '-runFirstLaunch']], sudo: true, slow: false });
  assert.deepEqual(c['ios-runtime'].fix, { commands: [['xcodebuild', '-downloadPlatform', 'iOS']], sudo: false, slow: true });
  assert.equal(c['default-simulator'].fix.sudo, false);
  assert.deepEqual(c.cocoapods.fix, { commands: [['brew', 'install', 'cocoapods']], sudo: false, slow: false });
  assert.equal(c['idb-companion'].status, 'warn');
  assert.deepEqual(c['idb-companion'].fix, {
    commands: [['brew', 'tap', 'facebook/fb'], ['brew', 'trust', '--formula', 'facebook/fb/idb-companion'], ['brew', 'install', 'facebook/fb/idb-companion']],
    sudo: false,
    slow: false,
  });
  assert.deepEqual(c['wake-for-network'].fix, { commands: [['pmset', '-a', 'womp', '1']], sudo: true, slow: false });
  assert.equal(c.service.status, 'ok');
  assert.equal(c['agent-version'], undefined, 'doctor-only checks are not in setup');
  assert.deepEqual(fixCalls(m.calls()), []);
  assert.deepEqual(sudoCalls(m.calls()), []);
});

test('a Homebrew from before `brew trust` installs idb_companion without the trust step', async () => {
  const res = await mac({ ...FRESH, brewTrust: false }).run('setup', ['--check', '--json']);
  assert.equal(res.code, 2, show(res));
  assert.deepEqual(byId(json(res))['idb-companion'].fix.commands, [['brew', 'tap', 'facebook/fb'], ['brew', 'install', 'facebook/fb/idb-companion']]);
});

test('setup --check prints the fixes, marking sudo and slow ones', async () => {
  const res = await mac(FRESH).run('setup', ['--check']);
  assert.equal(res.code, 2, show(res));
  assert.match(res.stdout, /✗ Xcode selected/);
  assert.match(res.stdout, /- Xcode license\s+Waiting for: Xcode selected/);
  assert.match(res.stdout, /Select Xcode for command-line builds \(admin password\)\n\s+sudo xcode-select -s \/Applications\/Xcode\.app/);
  assert.match(res.stdout, /Download the iOS Simulator runtime, about 8 GB \(slow\)/);
});

test('setup --yes --download fixes a fresh Mac in order, then a second run does nothing', async () => {
  const m = mac(FRESH);
  const res = await m.run('setup', ['--yes', '--download']);
  assert.equal(res.code, 0, show(res));
  const calls = m.calls();
  const fixes = fixCalls(calls);
  assert.deepEqual(fixes.slice(0, 8), [
    'xcode-select -s /Applications/Xcode.app',
    'xcodebuild -license accept',
    'xcodebuild -runFirstLaunch',
    'xcodebuild -downloadPlatform iOS',
    'brew install cocoapods',
    'brew tap facebook/fb',
    'brew trust --formula facebook/fb/idb-companion',
    'brew install facebook/fb/idb-companion',
  ]);
  assert.match(fixes[8], /^xcrun simctl create iPhone 17 com\.apple\.CoreSimulator\.SimDeviceType\.iPhone-17 com\.apple\.CoreSimulator\.SimRuntime\.iOS-26-0$/);
  assert.equal(fixes[9], 'pmset -a womp 1');
  assert.equal(fixes.length, 10, fixes.join('\n'));
  // One sudo -v up front, sudo only for the root fixes, never for brew.
  assert.deepEqual(sudoCalls(calls), [
    '-v',
    'xcode-select -s /Applications/Xcode.app',
    'xcodebuild -license accept',
    'xcodebuild -runFirstLaunch',
    'pmset -a womp 1',
  ]);
  const s = m.state();
  assert.equal(s.xcodeSelected && s.license && s.firstLaunch && s.runtime && s.podInstalled && s.idbInstalled, true);
  assert.match(res.stdout, /All set/);

  m.clearCalls();
  const again = await m.run('setup', ['--yes', '--download']);
  assert.equal(again.code, 0, show(again));
  assert.deepEqual(fixCalls(m.calls()), []);
  assert.deepEqual(sudoCalls(m.calls()), []);
});

test('setup --yes without --download leaves the runtime and exits 2', async () => {
  const m = mac(FRESH);
  const res = await m.run('setup', ['--yes']);
  assert.equal(res.code, 2, show(res));
  const fixes = fixCalls(m.calls());
  assert.ok(!fixes.some((f) => f.includes('downloadPlatform')), fixes.join('\n'));
  assert.ok(!fixes.some((f) => f.includes('simctl create')), 'the simulator waits for the runtime');
  assert.ok(fixes.includes('brew install cocoapods'));
  assert.ok(fixes.includes('xcodebuild -runFirstLaunch'));
  assert.match(res.stdout, /Still to do:[\s\S]*iOS Simulator runtime/);
  assert.match(res.stdout, /setup --yes --download/);
  const check = json(await m.run('setup', ['--check', '--json']));
  assert.equal(byId(check)['ios-runtime'].status, 'fail');
});

test('setup with no terminal and no --yes only checks', async () => {
  const m = mac(FRESH);
  const res = await m.run('setup');
  assert.equal(res.code, 2, show(res));
  assert.match(res.stdout, /No terminal to ask in/);
  assert.deepEqual(fixCalls(m.calls()), []);
  assert.deepEqual(sudoCalls(m.calls()), []);
});

test('setup in a terminal asks separately before wake for network access', async () => {
  const m = mac({ womp: 0 });
  const res = await m.run('setup', [], { input: 'n\n', extraEnv: { DEVBRIDGE_ASSUME_TTY: '1' } });
  assert.equal(res.code, 2, show(res));
  assert.match(res.stdout, /Turn on wake for network access\? \[Y\/n\]/);
  assert.deepEqual(fixCalls(m.calls()), []);
  assert.equal(m.state().womp, 0);

  const yes = await m.run('setup', [], { input: 'y\n', extraEnv: { DEVBRIDGE_ASSUME_TTY: '1' } });
  assert.equal(yes.code, 0, show(yes));
  assert.deepEqual(fixCalls(m.calls()), ['pmset -a womp 1']);
});

test('setup in a terminal asks once for the ordinary fixes and separately for the download', async () => {
  const m = mac({ podInstalled: false, runtime: false, devices: {} });
  const res = await m.run('setup', [], { input: 'y\nn\n', extraEnv: { DEVBRIDGE_ASSUME_TTY: '1' } });
  assert.equal(res.code, 2, show(res));
  assert.match(res.stdout, /Apply the other fixes .*\? \[Y\/n\]/);
  assert.match(res.stdout, /Download the iOS Simulator runtime, about 8 GB\? It can take a while\. \[y\/N\]/);
  assert.deepEqual(fixCalls(m.calls()), ['brew install cocoapods']);
});

test('needs: with xcode-select failing, the license and first-launch checks are skipped', async () => {
  const m = mac({ xcodeSelected: false, license: false, firstLaunch: false });
  const report = json(await m.run('setup', ['--check', '--json']));
  const c = byId(report);
  assert.equal(c['xcode-select'].status, 'fail');
  assert.equal(c['xcode-license'].status, 'skipped');
  assert.equal(c['xcode-first-launch'].status, 'skipped');
  assert.match(c['xcode-first-launch'].detail, /Xcode license/);
  assert.ok(!m.calls().some((call) => call.cmd === 'xcodebuild' && call.args[0] === '-license'), 'a skipped check does not probe');
});

test('setup --only and --skip pick checks; unknown ids are usage errors', async () => {
  const m = mac(FRESH);
  const only = json(await m.run('setup', ['--check', '--json', '--only', 'cocoapods,node']));
  assert.deepEqual(only.checks.map((c) => c.id), ['node', 'cocoapods']);
  const skip = json(await m.run('setup', ['--check', '--json', '--skip', 'wake-for-network']));
  assert.ok(!skip.checks.some((c) => c.id === 'wake-for-network'));
  assert.equal((await m.run('setup', ['--only', 'nope'])).code, 64);
  assert.equal((await m.run('setup', ['--json'])).code, 64, '--json needs --check');
  assert.equal((await m.run('setup', ['--bogus'])).code, 64);
  assert.equal((await m.run('doctor', ['--yes'])).code, 64);
});

test('doctor: FileVault on warns about logging in after a restart', async () => {
  const c = byId(json(await mac({ fileVault: 'On', autoLogin: 'adi' }).run('doctor', ['--json'])));
  assert.equal(c['reboot-login'].status, 'warn');
  assert.match(c['reboot-login'].detail, /FileVault is on/);
  assert.ok(c['reboot-login'].manual);
  assert.equal(c['reboot-login'].fix, null);
});

test('doctor: no automatic login warns', async () => {
  const c = byId(json(await mac({ fileVault: 'Off', autoLogin: null }).run('doctor', ['--json'])));
  assert.equal(c['reboot-login'].status, 'warn');
  assert.match(c['reboot-login'].detail, /Automatic login is off/);
});

test('doctor: under 25 GB free warns and points at clean', async () => {
  const res = await mac({ diskFreeKB: 10e6 }).run('doctor', ['--json']); // freeDiskGB counts 1e9 bytes
  assert.equal(res.code, 0, show(res));
  const c = byId(json(res));
  assert.equal(c.disk.status, 'warn');
  assert.match(c.disk.detail, /Only 10 GB free/);
  assert.match(c.disk.manual, /devbridge-host clean/);
});

test('doctor: no agent running is a service fail and exit 1', async () => {
  const res = await mac({}, { agent: false }).run('doctor', ['--json']);
  assert.equal(res.code, 1, show(res));
  const c = byId(json(res));
  assert.equal(c.service.status, 'fail');
  assert.match(c.service.detail, /not running/);
  // From a checkout (not the brew Cellar) the fix is devbridge-host install, by node's full path.
  assert.deepEqual(c.service.fix.commands, [[process.execPath, path.resolve(here, '..', 'bin', 'devbridge-host.js'), 'install']]);
  assert.equal(c['agent-version'].status, 'skipped');
});

test('doctor: a brew services agent is the legacy one now, with a fix that stops it', async () => {
  const m = mac({ launchctl: BREW_JOB });
  const c = byId(json(await m.run('doctor', ['--json'])));
  assert.equal(c['legacy-agent'].status, 'warn');
  assert.match(c['legacy-agent'].detail, /brew services/);
  assert.deepEqual(c['legacy-agent'].fix.commands, [['brew', 'services', 'stop', 'devbridge-host']]);
  assert.notEqual(c.service.status, 'ok', 'brew services no longer counts as the service');
  assert.deepEqual(c.service.fix.commands, [[process.execPath, path.resolve(here, '..', 'bin', 'devbridge-host.js'), 'install']]);
});

test('doctor: a brew plist left behind without brew is removed by hand', async () => {
  const m = mac({ missing: ['brew'] });
  const dir = path.join(m.home, 'Library', 'LaunchAgents');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'homebrew.mxcl.devbridge-agent.plist'), '<plist/>');
  const c = byId(json(await m.run('doctor', ['--json'])));
  assert.equal(c['legacy-agent'].status, 'warn');
  assert.deepEqual(c['legacy-agent'].fix.commands, [['rm', '-f', path.join(dir, 'homebrew.mxcl.devbridge-agent.plist')]]);
});

const launchCalls = (calls) => calls.filter((c) => (c.cmd === 'launchctl' && c.args[0] === 'bootstrap') || (c.cmd === 'brew' && c.args[0] === 'services'))
  .map((c) => [c.cmd, ...c.args.slice(0, 3)].join(' '));

test('setup installs the LaunchAgent when nothing runs it', async () => {
  const m = mac({ launchctl: {} });
  const res = await m.run('setup', ['--yes', '--only', 'legacy-agent,service']);
  assert.equal(res.code, 0, show(res));
  const plist = path.join(m.home, 'Library', 'LaunchAgents', 'com.devbridge.agent.plist');
  const xml = fs.readFileSync(plist, 'utf8');
  const args = [.../<key>ProgramArguments<\/key>\s*<array>([\s\S]*?)<\/array>/.exec(xml)[1].matchAll(/<string>([^<]*)<\/string>/g)].map((x) => x[1]);
  assert.deepEqual(args, [process.execPath.replace(/\/Cellar\/([^/]+)\/[^/]+\//, '/opt/$1/'), path.resolve(here, '..', 'bin', 'devbridge-host.js'), 'serve']);
  const uid = process.getuid?.() ?? 501;
  assert.deepEqual(launchCalls(m.calls()), [`launchctl bootstrap gui/${uid} ${plist}`]);
  assert.ok(m.state().launchctl['com.devbridge.agent']);
});

test('setup moves a brew services agent', async () => {
  const old = { 'homebrew.mxcl.devbridge-agent': { domain: 'gui/501', plist: '~/Library/LaunchAgents/homebrew.mxcl.devbridge-agent.plist', pid: 41000 } };
  const m = mac({ launchctl: old, brewLabelPrefix: 'homebrew.mxcl.' });
  const res = await m.run('setup', ['--yes', '--only', 'legacy-agent,service']);
  assert.equal(res.code, 0, show(res));
  const uid = process.getuid?.() ?? 501;
  const plist = path.join(m.home, 'Library', 'LaunchAgents', 'com.devbridge.agent.plist');
  assert.deepEqual(launchCalls(m.calls()), ['brew services stop devbridge-agent', `launchctl bootstrap gui/${uid} ${plist}`]);
  assert.deepEqual(Object.keys(m.state().launchctl), ['com.devbridge.agent'], 'only one agent left');
});

test('setup refuses to run as root', async () => {
  const res = await mac().run('setup', ['--check'], { extraEnv: { DEVBRIDGE_TEST_UID: '0' } });
  assert.equal(res.code, 1, show(res));
  assert.match(res.stderr, /Don't run setup with sudo; it asks when it needs to\./);
});

// ---- without Homebrew (0.8) ----------------------------------------------------

const IDB_URL = 'https://github.com/facebook/idb/releases/download/v1.7.8/idb-companion.macos-arm64.tar.gz';
const NO_BREW = { missing: ['brew'] };
const extraPath = (m) => JSON.parse(fs.readFileSync(path.join(m.agentHome, 'agent.json'), 'utf8')).extraPath || [];
const curlUrls = (calls) => calls.filter((c) => c.cmd === 'curl').map((c) => c.args.at(-1));

test('idb_companion from GitHub when brew is missing', async () => {
  const m = mac({ ...NO_BREW, idbInstalled: false });
  const res = await m.run('setup', ['--yes', '--only', 'idb-companion']);
  assert.equal(res.code, 0, show(res));
  assert.deepEqual(curlUrls(m.calls()), [IDB_URL, `${IDB_URL}.sha256`]);
  const bin = path.join(m.agentHome, 'bin');
  assert.ok(fs.existsSync(path.join(bin, 'idb_companion')), 'unpacked into ~/.devbridge/bin');
  assert.ok(extraPath(m).includes(bin), 'that folder is on the agent\'s PATH');
  const c = byId(json(await m.run('setup', ['--check', '--json', '--only', 'idb-companion'])));
  assert.equal(c['idb-companion'].status, 'ok', c['idb-companion'].detail);
});

test('idb_companion download with a wrong checksum is refused', async () => {
  const m = mac({ ...NO_BREW, idbInstalled: false, curlBadChecksum: true });
  const res = await m.run('setup', ['--yes', '--only', 'idb-companion']);
  assert.equal(res.code, 1, show(res));
  assert.match(res.stdout, /checksum/);
  const bin = path.join(m.agentHome, 'bin');
  assert.deepEqual(fs.existsSync(bin) ? fs.readdirSync(bin) : [], [], 'nothing left in ~/.devbridge/bin');
  assert.equal(byId(json(await m.run('setup', ['--check', '--json', '--only', 'idb-companion'])))['idb-companion'].status, 'warn');
});

test('Intel Mac without brew: idb_companion is a manual step', async () => {
  const c = byId(json(await mac({ ...NO_BREW, idbInstalled: false, arch: 'x86_64' }).run('setup', ['--check', '--json'])));
  assert.equal(c['idb-companion'].fix, null);
  assert.match(c['idb-companion'].manual, /Install Homebrew, then run devbridge-host setup again/);
});

test('cocoapods with gem --user-install when brew is missing', async () => {
  const m = mac({ ...NO_BREW, podInstalled: false, gemUserDir: '/Users/adi/.gem/ruby/2.6.0' });
  const res = await m.run('setup', ['--yes', '--only', 'cocoapods']);
  assert.equal(res.code, 0, show(res));
  const calls = m.calls();
  assert.ok(calls.some((c) => c.cmd === 'gem' && c.args.join(' ') === 'install --user-install cocoapods'), calls.map((c) => c.cmd).join(' '));
  assert.deepEqual(sudoCalls(calls), [], 'no admin password');
  assert.ok(extraPath(m).includes('/Users/adi/.gem/ruby/2.6.0/bin'), 'the gem bin folder is on the agent\'s PATH');
});

test('setup on a fresh Mac (no agent.json yet) leaves agent.json with a port', async () => {
  const m = mac({ ...NO_BREW, podInstalled: false }, { agentJson: false });
  const res = await m.run('setup', ['--yes', '--only', 'cocoapods']);
  assert.equal(res.code, 0, show(res));
  const cfg = JSON.parse(fs.readFileSync(path.join(m.agentHome, 'agent.json'), 'utf8'));
  assert.ok(Number.isInteger(cfg.port), JSON.stringify(cfg));
  assert.ok(cfg.extraPath.length);
});

// ---- install-host.sh ------------------------------------------------------------

test('install.sh equals install-host.sh (old links keep working)', () => {
  const root = path.resolve(here, '..');
  assert.ok(fs.readFileSync(path.join(root, 'install.sh')).equals(fs.readFileSync(path.join(root, 'install-host.sh'))));
});

test('install-host.sh --dry-run with no node: Node, npm, setup, pair, in order', { skip: process.platform !== 'darwin' && 'macOS script' }, () => {
  const r = spawnSync('/bin/bash', [path.resolve(here, '..', 'install-host.sh'), '--dry-run'], {
    encoding: 'utf8', env: { PATH: '/usr/bin:/bin', HOME: tmpRoot, NO_COLOR: '1', DEVBRIDGE_NO_BREW: '1' },
  });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  const want = ['Installing Node.js', 'npm i -g devbridge-host', 'devbridge-host setup', 'devbridge-host pair'];
  const at = want.map((s) => r.stdout.indexOf(s));
  assert.ok(at.every((i) => i >= 0), r.stdout);
  assert.deepEqual([...at].sort((a, b) => a - b), at, r.stdout);
});
