// devbridge-agent install / uninstall: the com.devbridge.agent LaunchAgent, with
// the fake launchctl (test/fakes/launchctl.js) and a temp HOME.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const testDir = path.dirname(fileURLToPath(import.meta.url));
const root = path.join(testDir, '..');
const bin = path.join(root, 'bin', 'devbridge-agent.js');
const temps = [];
after(() => {
  for (const t of temps) fs.rmSync(t, { recursive: true, force: true, maxRetries: 5 });
});

function sandbox(extraEnv = {}) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-service-'));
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
    DEVBRIDGE_LOG_FILE: path.join(tmp, 'logs', 'agent.log'),
    DEVBRIDGE_FAKE_TOOLS: path.join(testDir, 'fakes'),
    DEVBRIDGE_FAKE_STATE: path.join(tmp, 'fake-state.json'),
    DEVBRIDGE_FAKE_LOG: path.join(tmp, 'fake-calls.jsonl'),
    ...extraEnv,
  });
  const launchAgents = path.join(home, 'Library', 'LaunchAgents');
  return {
    env,
    plist: path.join(launchAgents, 'com.devbridge.agent.plist'),
    brewPlist: path.join(launchAgents, 'homebrew.mxcl.devbridge-agent.plist'),
    run: (...args) => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', env, timeout: 30000 }),
    calls: () => {
      try {
        return fs.readFileSync(env.DEVBRIDGE_FAKE_LOG, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l))
          .filter((c) => c.cmd === 'launchctl').map((c) => c.args);
      } catch {
        return [];
      }
    },
    loaded: () => {
      try {
        return JSON.parse(fs.readFileSync(env.DEVBRIDGE_FAKE_STATE, 'utf8')).launchctl || {};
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
  assert.match(xml, /<key>Label<\/key><string>com\.devbridge\.agent<\/string>/);
  assert.deepEqual(programArguments(xml), [process.execPath, path.resolve(bin), 'serve', '--port', '7999']);
  assert.match(xml, /<key>KeepAlive<\/key>\s*<dict>\s*<key>SuccessfulExit<\/key><false\/>\s*<\/dict>/);
  assert.match(xml, /<key>RunAtLoad<\/key><true\/>/);
  assert.match(xml, /<key>ProcessType<\/key><string>Interactive<\/string>/);
  const log = box.env.DEVBRIDGE_LOG_FILE;
  assert.ok(xml.includes(`<key>StandardOutPath</key><string>${log}</string>`), 'stdout log');
  assert.ok(xml.includes(`<key>StandardErrorPath</key><string>${log}</string>`), 'stderr log');
  assert.equal(envVars(xml).LANG, 'en_US.UTF-8');

  const uid = process.getuid?.() ?? 501;
  assert.deepEqual(box.calls().find((a) => a[0] === 'bootstrap'), ['bootstrap', `gui/${uid}`, box.plist]);
  assert.ok(box.loaded()['com.devbridge.agent'], 'loaded in the fake launchd');
  assert.match(r.stdout, new RegExp(log.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
  assert.match(r.stdout, /devbridge-agent pair/);
});

test('install twice boots the old job out first', () => {
  const box = sandbox();
  assert.equal(box.run('install').status, 0);
  const r = box.run('install');
  assert.equal(r.status, 0, r.stderr + r.stdout);
  const subs = box.calls().map((a) => a[0]);
  assert.deepEqual(subs, ['bootout', 'bootstrap', 'bootout', 'bootstrap']);
  assert.deepEqual(programArguments(fs.readFileSync(box.plist, 'utf8')).slice(2), ['serve']);
  assert.ok(box.loaded()['com.devbridge.agent']);
});

test('install refuses when Homebrew manages the agent', () => {
  const box = sandbox();
  fs.mkdirSync(path.dirname(box.brewPlist), { recursive: true });
  fs.writeFileSync(box.brewPlist, '<plist/>');
  const r = box.run('install');
  assert.equal(r.status, 1);
  assert.match(r.stderr, /brew services start devbridge-agent/);
  assert.equal(fs.existsSync(box.plist), false);
  assert.deepEqual(box.calls(), []);
});

test('uninstall boots the job out and removes the plist', () => {
  const box = sandbox();
  assert.equal(box.run('install').status, 0);
  const r = box.run('uninstall');
  assert.equal(r.status, 0, r.stderr + r.stdout);
  assert.equal(fs.existsSync(box.plist), false);
  assert.deepEqual(box.calls().at(-1), ['bootout', `gui/${process.getuid?.() ?? 501}/com.devbridge.agent`]);
  assert.equal(box.loaded()['com.devbridge.agent'], undefined);
  // Nothing left to remove is still fine.
  assert.equal(box.run('uninstall').status, 0);
});

test('DEVBRIDGE_EXTRA_PATH from the calling shell carries into the plist', () => {
  const extra = ['/Users/adi/.rbenv/shims', '/opt/tools & more'].join(':');
  const box = sandbox({ DEVBRIDGE_EXTRA_PATH: extra });
  assert.equal(box.run('install').status, 0);
  const xml = fs.readFileSync(box.plist, 'utf8');
  assert.match(xml, /tools &amp; more/, 'escaped');
  assert.equal(envVars(xml).DEVBRIDGE_EXTRA_PATH, extra);
});

test('install rejects a port that is not a number', () => {
  const box = sandbox();
  assert.equal(box.run('install', '--port', 'abc').status, 64);
  assert.equal(fs.existsSync(box.plist), false);
});
