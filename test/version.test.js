// Packaging: one version everywhere, the npm pack contents the formula installs,
// the formula renderer, and the agent bin.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { VERSION } from '../src/common.js';

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

test('package.json version equals VERSION in src/common.js', () => {
  assert.equal(pkg.version, VERSION);
});

test('npm pack ships the bins, proto and agent code, and nothing from desktop/, test/ or docs/', () => {
  // npm is a .cmd shim on Windows, which spawn can only run through a shell.
  const res = spawnSync('npm pack --dry-run --json --ignore-scripts', {
    cwd: root, shell: true, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024,
  });
  assert.equal(res.status, 0, res.stderr);
  const [info] = JSON.parse(res.stdout.slice(res.stdout.indexOf('[')));
  const files = info.files.map((f) => f.path.replaceAll('\\', '/'));
  for (const want of ['bin/devbridge-agent.js', 'bin/devbridge.js', 'proto/idb.proto', 'src/agent/recipes/expo.js', 'package.json']) {
    assert.ok(files.includes(want), `${want} missing from the package`);
  }
  const unwanted = files.filter((f) => /^(desktop|test|docs)\//.test(f));
  assert.deepEqual(unwanted, []);
  assert.equal(info.filename, `devbridge-${VERSION}.tgz`);
});

test('render-formula.mjs fills every placeholder with the version, url and sha256', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-formula-'));
  try {
    const tgz = path.join(tmp, `devbridge-${VERSION}.tgz`);
    fs.writeFileSync(tgz, crypto.randomBytes(1024));
    const sha = crypto.createHash('sha256').update(fs.readFileSync(tgz)).digest('hex');
    const url = `https://example.com/download/v${VERSION}/devbridge-${VERSION}.tgz`;
    const out = path.join(tmp, 'devbridge-agent.rb');

    execFileSync(process.execPath, [path.join(root, 'scripts', 'render-formula.mjs'), url, tgz, out]);
    const rb = fs.readFileSync(out, 'utf8');
    assert.ok(!rb.includes('{{'), 'unfilled placeholder');
    assert.ok(rb.includes(`url "${url}"`));
    assert.ok(rb.includes(`sha256 "${sha}"`));
    assert.ok(rb.includes(VERSION));
    assert.match(rb, /^class DevbridgeAgent < Formula$/m);

    // Without `out` it writes to stdout.
    const stdout = execFileSync(process.execPath, [path.join(root, 'scripts', 'render-formula.mjs'), url, tgz], { encoding: 'utf8' });
    assert.equal(stdout, rb);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('bin/devbridge-agent.js --version prints the version', () => {
  const out = execFileSync(process.execPath, [path.join(root, 'bin', 'devbridge-agent.js'), '--version'], { encoding: 'utf8' });
  assert.equal(out.trim(), VERSION);
});
