// Smoke tests for the fake Mac tools in test/fakes/: output, state changes and
// exit codes. Each test gets its own state file and call log.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const fakesDir = path.join(path.dirname(fileURLToPath(import.meta.url)), 'fakes');

function sandbox(initial) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-fakes-'));
  const stateFile = path.join(dir, 'state.json');
  const log = path.join(dir, 'calls.jsonl');
  if (initial) fs.writeFileSync(stateFile, JSON.stringify(initial));
  const env = { ...process.env, DEVBRIDGE_FAKE_STATE: stateFile, DEVBRIDGE_FAKE_LOG: log };
  delete env.DEVBRIDGE_FAKE_FAIL;
  delete env.DEVBRIDGE_FAKE_ROOT;
  return {
    dir,
    env,
    run(cmd, args = [], extraEnv = {}) {
      const r = spawnSync(process.execPath, [path.join(fakesDir, `${cmd}.js`), ...args], { env: { ...env, ...extraEnv }, encoding: 'utf8' });
      return { code: r.status, out: r.stdout, err: r.stderr };
    },
    spawn(cmd, args = []) {
      return spawn(process.execPath, [path.join(fakesDir, `${cmd}.js`), ...args], { env, stdio: 'ignore' });
    },
    state: () => (fs.existsSync(stateFile) ? JSON.parse(fs.readFileSync(stateFile, 'utf8')) : {}),
    calls: () => (fs.existsSync(log) ? fs.readFileSync(log, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)) : []),
    cleanup: () => fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5 }),
  };
}

// Runs fn with a fresh sandbox, cleaning up after.
const withBox = (initial, fn) => async () => {
  const box = sandbox(initial);
  try {
    await fn(box);
  } finally {
    box.cleanup();
  }
};

async function until(cond, ms = 5000) {
  const end = Date.now() + ms;
  while (!(await cond())) {
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 50));
  }
}

test('defaults describe a set-up Mac when there is no state file', withBox(null, (box) => {
  assert.equal(box.run('xcode-select', ['-p']).out.trim(), '/Applications/Xcode.app/Contents/Developer');
  assert.equal(box.run('xcodebuild', ['-license', 'check']).code, 0);
  assert.equal(box.run('xcodebuild', ['-checkFirstLaunchStatus']).code, 0);
  assert.equal(box.run('pod', ['--version']).out.trim(), '1.16.2');
  assert.equal(box.run('fdesetup', ['status']).out.trim(), 'FileVault is Off.');
  assert.equal(box.run('defaults', ['read', '/Library/Preferences/com.apple.loginwindow', 'autoLoginUser']).out.trim(), 'adi');
  assert.match(box.run('pmset', ['-g']).out, /^ womp\s+1$/m);
  assert.deepEqual(box.state(), {}, 'reads never create the state file');
}));

test('sudo logs itself and the inner call, and runs it as root', withBox({ license: false }, (box) => {
  assert.equal(box.run('xcodebuild', ['-license', 'accept']).code, 69, 'needs root');
  assert.equal(box.state().license, false);
  assert.equal(box.run('xcodebuild', ['-license', 'check']).code, 1);
  const r = box.run('sudo', ['xcodebuild', '-license', 'accept']);
  assert.equal(r.code, 0, r.err);
  assert.equal(box.state().license, true);
  assert.equal(box.run('xcodebuild', ['-license', 'check']).code, 0);
  const calls = box.calls().map((c) => [c.cmd, ...c.args].join(' '));
  assert.deepEqual(calls.slice(-3, -1), ['sudo xcodebuild -license accept', 'xcodebuild -license accept']);
}));

test('sudo -v succeeds, a refused password fails, unknown commands are not run', withBox(null, (box) => {
  assert.equal(box.run('sudo', ['-v']).code, 0);
  assert.equal(box.run('sudo', ['-v'], { DEVBRIDGE_FAKE_FAIL: 'sudo' }).code, 1);
  const r = box.run('sudo', ['rm', '-rf', '/']);
  assert.equal(r.code, 1);
  assert.match(r.err, /command not found/);
  assert.equal(box.run('sudo', ['-n', '/usr/bin/true']).code, 0);
  assert.equal(box.run('sudo', ['xcodebuild', '-license', 'check'], { DEVBRIDGE_FAKE_FAIL: 'xcodebuild' }).code, 1, 'passes the inner exit code');
}));

test('xcode-select: unset exits 2, sudo -s sets it', withBox({ xcodeSelected: false }, (box) => {
  const r = box.run('xcode-select', ['-p']);
  assert.equal(r.code, 2);
  assert.match(r.err, /unable to get active developer directory/);
  assert.equal(box.run('xcode-select', ['-s', '/Applications/Xcode-beta.app']).code, 1, 'needs root');
  assert.equal(box.run('sudo', ['xcode-select', '-s', '/Applications/Xcode-beta.app']).code, 0);
  assert.equal(box.run('xcode-select', ['-p']).out.trim(), '/Applications/Xcode-beta.app/Contents/Developer');
  assert.equal(box.run('xcode-select', ['--install']).code, 0);
}));

test('mdfind lists the Xcode apps', withBox({ xcodeApps: ['/Applications/Xcode.app', '/Applications/Xcode-26.1.app'] }, (box) => {
  assert.deepEqual(box.run('mdfind', ["kMDItemCFBundleIdentifier == 'com.apple.dt.Xcode'"]).out.trim().split('\n'), ['/Applications/Xcode.app', '/Applications/Xcode-26.1.app']);
  assert.equal(box.run('mdfind', ['kind:pdf']).out, '');
}));

test('xcodebuild: version, first launch, platform download, build unchanged', withBox({ firstLaunch: false, runtime: false }, (box) => {
  assert.equal(box.run('xcodebuild', ['-version']).out, 'Xcode 26.0\nBuild version 17A324\n');
  assert.equal(box.run('xcodebuild', ['-checkFirstLaunchStatus']).code, 69);
  assert.equal(box.run('sudo', ['xcodebuild', '-runFirstLaunch']).code, 0);
  assert.equal(box.run('xcodebuild', ['-checkFirstLaunchStatus']).code, 0);

  assert.equal(JSON.parse(box.run('xcrun', ['simctl', 'list', 'runtimes', '-j']).out).runtimes.length, 0);
  const dl = box.run('xcodebuild', ['-downloadPlatform', 'iOS']);
  assert.equal(dl.code, 0);
  assert.match(dl.out, /Downloading iOS 26\.0 Simulator .*: 50\.0%/);
  assert.match(dl.out, /Done\.$/m);
  assert.equal(box.state().runtime, true);

  const derived = path.join(box.dir, 'dd');
  const b = box.run('xcodebuild', ['-workspace', 'x.xcworkspace', '-scheme', 'Demo', '-derivedDataPath', derived]);
  assert.match(b.out, /BUILD SUCCEEDED/);
  assert.ok(fs.existsSync(path.join(derived, 'Build', 'Products', 'Debug-iphonesimulator', 'Demo.app', 'Info.plist')));
}));

test('simctl: runtimes, device types, create, unavailable devices', withBox({ unavailableDevices: 2 }, (box) => {
  const simctl = (...a) => box.run('xcrun', ['simctl', ...a]);
  const rts = JSON.parse(simctl('list', 'runtimes', '-j').out).runtimes;
  assert.deepEqual(rts.map((r) => [r.identifier, r.isAvailable]), [['com.apple.CoreSimulator.SimRuntime.iOS-26-0', true], ['com.apple.CoreSimulator.SimRuntime.iOS-18-6', true]]);
  const types = JSON.parse(simctl('list', 'devicetypes', '-j').out).devicetypes.map((t) => t.name);
  for (const n of ['iPhone 17', 'iPhone 17 Pro', 'iPhone 17 Pro Max', 'iPad Air 13-inch (M3)']) assert.ok(types.includes(n), n);

  // The default list is simulators.json, all available.
  const available = JSON.parse(simctl('list', 'devices', 'available', '-j').out).devices;
  assert.equal(Object.values(available).flat().length, 4);
  const unavailable = JSON.parse(simctl('list', 'devices', 'unavailable', '-j').out).devices;
  assert.equal(Object.values(unavailable).flat().length, 2);
  assert.equal(simctl('delete', 'unavailable').code, 0);
  assert.equal(Object.values(JSON.parse(simctl('list', 'devices', 'unavailable', '-j').out).devices).flat().length, 0);

  const c = simctl('create', 'iPhone 17', 'com.apple.CoreSimulator.SimDeviceType.iPhone-17', 'com.apple.CoreSimulator.SimRuntime.iOS-26-0');
  assert.equal(c.code, 0, c.err);
  const udid = c.out.trim();
  assert.match(udid, /^[0-9A-F-]{36}$/);
  const ios26 = JSON.parse(simctl('list', 'devices', '-j').out).devices['com.apple.CoreSimulator.SimRuntime.iOS-26-0'];
  assert.ok(ios26.some((d) => d.udid === udid && d.name === 'iPhone 17' && d.isAvailable));
  assert.equal(ios26.length, 3, 'kept the existing devices');

  assert.equal(simctl('create', 'X', 'com.apple.CoreSimulator.SimDeviceType.iPhone-99', 'com.apple.CoreSimulator.SimRuntime.iOS-26-0').code, 1);
}));

test('simctl: devices in state replace simulators.json; create fails without a runtime', withBox({ runtime: false, devices: {} }, (box) => {
  assert.deepEqual(JSON.parse(box.run('xcrun', ['simctl', 'list', 'devices', '-j']).out), { devices: {} });
  const r = box.run('xcrun', ['simctl', 'create', 'iPhone 17', 'iPhone 17', 'iOS 26.0']);
  assert.equal(r.code, 1);
  assert.match(r.err, /Invalid runtime/);
  const all = JSON.parse(box.run('xcrun', ['simctl', 'list', '-j']).out);
  assert.deepEqual(Object.keys(all), ['devicetypes', 'runtimes', 'devices', 'pairs']);
}));

test('pmset: womp and autorestart need root and update -g', withBox({ womp: 0 }, (box) => {
  assert.match(box.run('pmset', ['-g']).out, /^ womp\s+0$/m);
  assert.equal(box.run('pmset', ['-a', 'womp', '1']).code, 1);
  assert.equal(box.run('sudo', ['pmset', '-a', 'womp', '1', 'autorestart', '1']).code, 0);
  const out = box.run('pmset', ['-g']).out;
  assert.match(out, /^ womp\s+1$/m);
  assert.match(out, /^ autorestart\s+1$/m);
}));

test('caffeinate holds an assertion while alive and exits when the -w pid dies', withBox(null, async (box) => {
  fs.writeFileSync(box.env.DEVBRIDGE_FAKE_STATE, '{}');
  const asserted = () => /PreventUserIdleSystemSleep\s+1/.test(box.run('pmset', ['-g', 'assertions']).out);
  assert.equal(asserted(), false);

  const watched = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 800)'], { stdio: 'ignore' });
  const caf = box.spawn('caffeinate', ['-i', '-w', String(watched.pid)]);
  const exited = once(caf, 'exit');
  await until(() => box.state().caffeinate?.length === 1);
  assert.equal(asserted(), true);
  assert.match(box.run('pmset', ['-g', 'assertions']).out, new RegExp(`on behalf of PID ${watched.pid}`));

  const [code] = await exited;
  assert.equal(code, 0);
  assert.deepEqual(box.state().caffeinate, []);
  assert.equal(asserted(), false);
  assert.deepEqual(box.calls()[1].args, ['-i', '-w', String(watched.pid)]);
}));

test('caffeinate exits on SIGTERM; pmset ignores a killed one', withBox({}, async (box) => {
  const caf = box.spawn('caffeinate', ['-i']);
  const exited = once(caf, 'exit');
  await until(() => box.state().caffeinate?.length === 1);
  caf.kill('SIGTERM');
  await exited;
  // On Windows the kill can't be caught, so the entry may remain; pmset must skip it.
  assert.doesNotMatch(box.run('pmset', ['-g', 'assertions']).out, /PreventUserIdleSystemSleep\s+1/);
}));

test('caffeinate stops after the safety timeout', withBox({}, async (box) => {
  const caf = spawn(process.execPath, [path.join(fakesDir, 'caffeinate.js')], { env: { ...box.env, DEVBRIDGE_FAKE_CAFFEINATE_MAX_MS: '300' }, stdio: 'ignore' });
  const [code] = await once(caf, 'exit');
  assert.equal(code, 0);
}));

test('fdesetup and defaults follow state', withBox({ fileVault: 'On', autoLogin: null }, (box) => {
  assert.equal(box.run('fdesetup', ['status']).out, 'FileVault is On.\n');
  const r = box.run('defaults', ['read', '/Library/Preferences/com.apple.loginwindow', 'autoLoginUser']);
  assert.equal(r.code, 1);
  assert.match(r.err, /does not exist/);
  assert.equal(box.run('defaults', ['write', 'com.example', 'k', '-string', 'v']).code, 0);
  assert.equal(box.run('defaults', ['read', 'com.example', 'k']).out.trim(), 'v');
  assert.equal(box.run('defaults', ['read', 'com.example', 'other']).code, 1);
}));

test('sw_vers and df', withBox({ diskFreeKB: 12345678 }, (box) => {
  assert.equal(box.run('sw_vers', ['-productVersion']).out, '26.0\n');
  assert.match(box.run('sw_vers').out, /^ProductVersion:\t\t26\.0$/m);
  const lines = box.run('df', ['-k', '/Users/adi/.devbridge']).out.trim().split('\n');
  assert.match(lines[0], /^Filesystem\s+1024-blocks\s+Used\s+Available\s+Capacity/);
  assert.equal(lines[1].split(/\s+/)[3], '12345678');
  assert.equal(box.run('df', ['/']).out.trim().split('\n')[1].split(/\s+/)[3], String(12345678 * 2));
}));

test('launchctl: bootstrap, print, list, kickstart, bootout', withBox({}, (box) => {
  const plist = path.join(box.dir, 'com.devbridge.agent.plist');
  fs.writeFileSync(plist, '<plist><dict>\n  <key>Label</key>\n  <string>com.devbridge.agent</string>\n</dict></plist>\n');
  const target = 'gui/501/com.devbridge.agent';
  assert.equal(box.run('launchctl', ['print', target]).code, 113);
  assert.equal(box.run('launchctl', ['kickstart', '-k', target]).code, 113);
  assert.equal(box.run('launchctl', ['bootstrap', 'gui/501', plist]).code, 0);
  assert.equal(box.run('launchctl', ['bootstrap', 'gui/501', plist]).code, 5, 'already loaded');
  assert.equal(box.run('launchctl', ['bootstrap', 'gui/501', path.join(box.dir, 'nope.plist')]).code, 2);
  const p = box.run('launchctl', ['print', target]);
  assert.equal(p.code, 0);
  assert.match(p.out, /state = running/);
  assert.match(box.run('launchctl', ['list']).out, /\t0\tcom\.devbridge\.agent$/m);
  assert.equal(box.run('launchctl', ['kickstart', '-k', target]).code, 0);
  assert.equal(box.run('launchctl', ['bootout', target]).code, 0);
  assert.equal(box.run('launchctl', ['bootout', target]).code, 3, 'not loaded');
  assert.equal(box.run('launchctl', ['print', target]).code, 113);
  assert.deepEqual(box.state().launchctl, {});
}));

test('brew: install, services, prefix, and no root', withBox({ podInstalled: false, idbInstalled: false }, (box) => {
  const pod = box.run('pod', ['--version']);
  assert.equal(pod.code, 127);
  assert.match(pod.err, /command not found/);
  assert.equal(box.run('pod', ['install']).code, 127);
  assert.equal(box.run('idb_companion', ['--boot', 'X']).code, 127);
  assert.equal(box.run('brew', ['list', 'cocoapods']).code, 1);

  assert.equal(box.run('brew', ['install', 'cocoapods']).code, 0);
  // Like Homebrew since 2026-05: a tap formula needs trusting first.
  assert.match(box.run('brew', ['install', 'facebook/fb/idb-companion']).err, /untrusted tap facebook\/fb/);
  assert.equal(box.run('brew', ['trust', '--formula', 'facebook/fb/idb-companion']).code, 0);
  assert.equal(box.run('brew', ['install', 'facebook/fb/idb-companion']).code, 0);
  assert.deepEqual([box.state().podInstalled, box.state().idbInstalled], [true, true]);
  assert.equal(box.run('pod', ['--version']).out.trim(), '1.16.2');
  assert.equal(box.run('idb_companion', ['--boot', 'X']).code, 0);
  assert.match(box.run('brew', ['install', 'cocoapods']).err, /already installed/);

  assert.equal(box.run('brew', ['--prefix']).out.trim(), '/opt/homebrew');
  assert.equal(box.run('sudo', ['brew', 'services', 'start', 'devbridge-agent']).code, 1, 'brew refuses root');

  assert.match(box.run('brew', ['services', 'list']).out, /^devbridge-agent\s+none/m);
  assert.match(box.run('brew', ['services', 'start', 'devbridge-agent']).out, /Successfully started/);
  assert.equal(box.run('launchctl', ['print', 'gui/501/sh.brew.devbridge-agent']).code, 0);
  assert.match(box.run('brew', ['services', 'list']).out, /^devbridge-agent\s+started\s+adi/m);
  assert.equal(JSON.parse(box.run('brew', ['services', 'list', '--json']).out)[0].status, 'started');
  assert.equal(box.run('brew', ['services', 'restart', 'devbridge-agent']).code, 0);
  assert.equal(box.run('brew', ['services', 'stop', 'devbridge-agent']).code, 0);
  assert.equal(box.run('launchctl', ['print', 'gui/501/sh.brew.devbridge-agent']).code, 113);
}));

test('a fake in state.missing acts as not installed', withBox({ missing: ['brew'] }, (box) => {
  const r = box.run('brew', ['--version']);
  assert.equal(r.code, 127);
  assert.match(r.err, /command not found: brew/);
}));
