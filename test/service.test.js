// simcast-host install / uninstall: the com.simcast.host LaunchAgent, with
// the fake launchctl (test/fakes/launchctl.js) and a temp HOME.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const testDir = path.dirname(fileURLToPath(import.meta.url));
// install writes node's Homebrew opt path when node lives in the Cellar.
const stableNode = process.execPath.replace(/\/Cellar\/([^/]+)\/[^/]+\//, '/opt/$1/');
const root = path.join(testDir, '..');
const bin = path.join(root, 'bin', 'simcast-host.js');
const temps = [];
after(() => {
  for (const t of temps) fs.rmSync(t, { recursive: true, force: true, maxRetries: 5 });
});

function sandbox(extraEnv = {}) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'simcast-service-'));
  temps.push(tmp);
  const home = path.join(tmp, 'home');
  fs.mkdirSync(home, { recursive: true });
  const env = { ...process.env };
  for (const k of ['SIMCAST_PORT', 'SIMCAST_FAKE_FAIL', 'XPC_SERVICE_NAME', 'SIMCAST_EXTRA_PATH']) delete env[k];
  Object.assign(env, {
    NO_COLOR: '1',
    HOME: home,
    USERPROFILE: home,
    SIMCAST_HOME: path.join(tmp, 'agent'),
    SIMCAST_LOG_FILE: path.join(tmp, 'logs', 'agent.log'),
    SIMCAST_FAKE_TOOLS: path.join(testDir, 'fakes'),
    SIMCAST_FAKE_STATE: path.join(tmp, 'fake-state.json'),
    SIMCAST_FAKE_LOG: path.join(tmp, 'fake-calls.jsonl'),
    ...extraEnv,
  });
  const launchAgents = path.join(home, 'Library', 'LaunchAgents');
  return {
    env,
    plist: path.join(launchAgents, 'com.simcast.host.plist'),
    run: (...args) => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', env, timeout: 30000 }),
    calls: () => {
      try {
        return fs.readFileSync(env.SIMCAST_FAKE_LOG, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l))
          .filter((c) => c.cmd === 'launchctl').map((c) => c.args);
      } catch {
        return [];
      }
    },
    loaded: () => {
      try {
        return JSON.parse(fs.readFileSync(env.SIMCAST_FAKE_STATE, 'utf8')).launchctl || {};
      } catch {
        return {};
      }
    },
  };
}

const strings = (xml) => [...xml.matchAll(/<string>([^<]*)<\/string>/g)].map((m) => m[1]);
const unxml = (s) => s.replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');

function programArguments(xml) {
  const block = /<key>ProgramArguments<\/key>\s*<array>([\s\S]*?)<\/array>/.exec(xml);
  assert.ok(block, 'ProgramArguments');
  return strings(block[1]).map(unxml);
}

function envVars(xml) {
  const block = /<key>EnvironmentVariables<\/key>\s*<dict>([\s\S]*?)<\/dict>/.exec(xml);
  assert.ok(block, 'EnvironmentVariables');
  return Object.fromEntries([...block[1].matchAll(/<key>([^<]*)<\/key><string>([^<]*)<\/string>/g)].map((m) => [m[1], unxml(m[2])]));
}

test('install writes the LaunchAgent and bootstraps it in the GUI session', () => {
  const box = sandbox();
  const r = box.run('install', '--port', '7999');
  assert.equal(r.status, 0, r.stderr + r.stdout);
  const xml = fs.readFileSync(box.plist, 'utf8');
  assert.match(xml, /<key>Label<\/key><string>com\.simcast\.host<\/string>/);
  assert.deepEqual(programArguments(xml), [stableNode, path.resolve(bin), 'serve', '--port', '7999']);
  // Plain KeepAlive: the agent exits 0 to restart itself after an upgrade.
  assert.match(xml, /<key>KeepAlive<\/key><true\/>/);
  assert.match(xml, /<key>RunAtLoad<\/key><true\/>/);
  assert.match(xml, /<key>ProcessType<\/key><string>Interactive<\/string>/);
  const log = box.env.SIMCAST_LOG_FILE;
  assert.ok(xml.includes(`<key>StandardOutPath</key><string>${log}</string>`), 'stdout log');
  assert.ok(xml.includes(`<key>StandardErrorPath</key><string>${log}</string>`), 'stderr log');
  assert.equal(envVars(xml).LANG, 'en_US.UTF-8');

  const uid = process.getuid?.() ?? 501;
  assert.deepEqual(box.calls().find((a) => a[0] === 'bootstrap'), ['bootstrap', `gui/${uid}`, box.plist]);
  assert.ok(box.loaded()['com.simcast.host'], 'loaded in the fake launchd');
  assert.match(r.stdout, new RegExp(log.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
  assert.match(r.stdout, /simcast-host pair/);
});

test('install twice boots the old job out first', () => {
  const box = sandbox();
  assert.equal(box.run('install').status, 0);
  const r = box.run('install');
  assert.equal(r.status, 0, r.stderr + r.stdout);
  const subs = box.calls().map((a) => a[0]);
  assert.deepEqual(subs, ['bootout', 'bootstrap', 'bootout', 'bootstrap']);
  assert.deepEqual(programArguments(fs.readFileSync(box.plist, 'utf8')).slice(2), ['serve']);
  assert.ok(box.loaded()['com.simcast.host']);
});

test('stablePath: a Homebrew Cellar path becomes its opt link, so upgrades keep the plist valid', async () => {
  const { stablePath } = await import('../src/agent/service.js');
  assert.equal(stablePath('/opt/homebrew/Cellar/node/25.1.0/bin/node'), '/opt/homebrew/opt/node/bin/node');
  assert.equal(stablePath('/Users/adi/.nvm/versions/node/v22.1.0/bin/node'), '/Users/adi/.nvm/versions/node/v22.1.0/bin/node');
});

test('uninstall boots the job out and removes the plist', () => {
  const box = sandbox();
  assert.equal(box.run('install').status, 0);
  const r = box.run('uninstall');
  assert.equal(r.status, 0, r.stderr + r.stdout);
  assert.equal(fs.existsSync(box.plist), false);
  assert.deepEqual(box.calls().at(-1), ['bootout', `gui/${process.getuid?.() ?? 501}/com.simcast.host`]);
  assert.equal(box.loaded()['com.simcast.host'], undefined);
  // Nothing left to remove is still fine.
  assert.equal(box.run('uninstall').status, 0);
});

test('SIMCAST_EXTRA_PATH from the calling shell carries into the plist', () => {
  const extra = ['/Users/adi/.rbenv/shims', '/opt/tools & more'].join(':');
  const box = sandbox({ SIMCAST_EXTRA_PATH: extra });
  assert.equal(box.run('install').status, 0);
  const xml = fs.readFileSync(box.plist, 'utf8');
  assert.match(xml, /tools &amp; more/, 'escaped');
  assert.equal(envVars(xml).SIMCAST_EXTRA_PATH, extra);
});

test('install again keeps the plist\'s SIMCAST_TUNNEL_PORT_OFFSET and EXTRA_PATH unless the shell sets them', () => {
  const box = sandbox({ SIMCAST_TUNNEL_PORT_OFFSET: '10000', SIMCAST_EXTRA_PATH: '/a & b' });
  assert.equal(box.run('install').status, 0);
  delete box.env.SIMCAST_TUNNEL_PORT_OFFSET;
  box.env.SIMCAST_EXTRA_PATH = '/new';
  assert.equal(box.run('install').status, 0);
  const env = envVars(fs.readFileSync(box.plist, 'utf8'));
  assert.equal(env.SIMCAST_TUNNEL_PORT_OFFSET, '10000');
  assert.equal(env.SIMCAST_EXTRA_PATH, '/new');
});

test('install rejects a port that is not a number', () => {
  const box = sandbox();
  assert.equal(box.run('install', '--port', 'abc').status, 64);
  assert.equal(fs.existsSync(box.plist), false);
});
