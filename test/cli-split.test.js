import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { macTooOld } from '../src/client/http.js';

const bin = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'bin', 'devbridge.js');
const run = (...args) => spawnSync(process.execPath, [bin, ...args], { encoding: 'utf8', env: { ...process.env, NO_COLOR: '1' } });

test('macTooOld tells you to upgrade the Homebrew agent', () => {
  assert.match(macTooOld({ version: '0.4.0', protocol: 1 }), /brew upgrade devbridge-agent/);
});

test('"devbridge agent" off the Mac exits 1 and says it runs on the Mac', { skip: process.platform === 'darwin' && 'forwards to devbridge-agent on a Mac' }, () => {
  for (const cmd of ['agent', 'install-agent', 'uninstall-agent', 'token']) {
    const r = run(cmd);
    assert.equal(r.status, 1, cmd);
    assert.match(r.stdout + r.stderr, /runs on the Mac/, cmd);
    assert.match(r.stdout + r.stderr, /brew install adityaraja338\/devbridge\/devbridge-agent/, cmd);
  }
});

test('--help points at devbridge-agent instead of the old Mac commands', () => {
  const r = run('--help');
  assert.equal(r.status, 0);
  assert.doesNotMatch(r.stdout, /install-agent/);
  assert.match(r.stdout, /devbridge-agent/);
});
