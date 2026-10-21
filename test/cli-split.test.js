import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { DEPRECATION, NO_BROWSER, NO_VIEWER, viewerCandidates } from '../src/cli.js';
import { macTooOld } from '../src/client/http.js';

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const bin = path.join(root, 'bin', 'devbridge.js');
const run = (args, env = {}) => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', env: { ...process.env, NO_COLOR: '1', ...env } });

test('macTooOld tells you to upgrade the Homebrew agent', () => {
  assert.match(macTooOld({ version: '0.4.0', protocol: 1 }), /brew upgrade devbridge-agent/);
});

test('"devbridge agent" and friends exit 1 and say they run on the Mac, on every platform', () => {
  for (const cmd of ['agent', 'install-agent', 'uninstall-agent', 'token']) {
    const r = run([cmd, 'serve']);
    assert.equal(r.status, 1, cmd);
    assert.match(r.stderr, new RegExp(`"devbridge ${cmd}" runs on the Mac`), cmd);
    assert.match(r.stderr, /brew install adityaraja338\/devbridge\/devbridge-agent/, cmd);
    assert.doesNotMatch(r.stdout + r.stderr, /deprecated/, cmd);
  }
});

test('--help points at devbridge-agent and has no browser window', () => {
  const r = run(['--help']);
  assert.equal(r.status, 0);
  assert.doesNotMatch(r.stdout, /install-agent/);
  assert.match(r.stdout, /devbridge-agent/);
  assert.doesNotMatch(r.stdout, /--browser|--no-open/);
});

test('the deprecation notice is on --help and doctor on Windows only', () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-dep-'));
  try {
    const env = { DEVBRIDGE_CLIENT_HOME: home };
    const shown = process.platform === 'win32';
    for (const args of [['--help'], ['doctor']]) {
      const r = run(args, env);
      assert.equal(r.status, 0, args[0]);
      assert.equal(r.stderr.includes(DEPRECATION), shown, args[0]);
      assert.doesNotMatch(r.stdout, /deprecated/, args[0]);
    }
    for (const args of [[], ['--version'], ['devices']]) {
      const r = run(args, env);
      assert.doesNotMatch(r.stdout + r.stderr, /deprecated/, args.join(' ') || '(none)');
    }
  } finally {
    fs.rmSync(home, { recursive: true, force: true });
  }
});

test('view --browser and --no-open point to the simulator window', () => {
  for (const flag of ['--browser', '--no-open']) {
    const r = run(['view', flag]);
    assert.equal(r.status, 1, flag);
    assert.match(r.stderr, new RegExp(NO_BROWSER.replace(/[[\]()]/g, '\\$&')), flag);
  }
});

test('the window is looked for in the planned order', () => {
  const env = { DEVBRIDGE_VIEW_EXE: 'C:\\x\\view.exe', LOCALAPPDATA: 'C:\\Users\\me\\AppData\\Local' };
  const r = 'C:\\repo';
  assert.deepEqual(viewerCandidates(env, r), [
    'C:\\x\\view.exe',
    path.join(env.LOCALAPPDATA, 'Programs', 'devbridge', 'devbridge-view.exe'),
    path.join(r, 'target', 'release', 'devbridge-view.exe'),
    path.join(r, 'target', 'debug', 'devbridge-view.exe'),
    path.join(r, 'desktop', 'target', 'release', 'devbridge-view.exe'),
    path.join(r, 'desktop', 'target', 'debug', 'devbridge-view.exe'),
  ]);
  assert.deepEqual(viewerCandidates({}, r), viewerCandidates(env, r).slice(2));
});

test('view without the window is an error with install hints', () => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-view-'));
  try {
    fs.writeFileSync(path.join(home, 'config.json'), JSON.stringify({ host: '127.0.0.1', port: 1, token: 't', clientId: 'c' }));
    const env = { DEVBRIDGE_CLIENT_HOME: home, DEVBRIDGE_VIEW_EXE: path.join(home, 'missing.exe'), LOCALAPPDATA: home };
    // A window built in this checkout would be found (and started): don't run then.
    if (process.platform === 'win32' && viewerCandidates(env).some((p) => fs.existsSync(p))) return;
    const r = run(['view'], env);
    assert.equal(r.status, 1);
    if (process.platform !== 'win32') assert.match(r.stderr, /Windows-only/);
    else {
      assert.ok(r.stderr.includes(NO_VIEWER.split('\n')[0]), r.stderr);
      assert.match(r.stderr, /install\.ps1 \| iex/);
    }
  } finally {
    fs.rmSync(home, { recursive: true, force: true });
  }
});
