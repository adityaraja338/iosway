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
import { MIN_CLIENT_PROTOCOL, PROTOCOL, VERSION } from '../src/common.js';

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

test('package.json version equals VERSION in src/common.js', () => {
  assert.equal(pkg.version, VERSION);
});

test('the Cargo workspace version equals package.json', () => {
  const cargo = fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8');
  const section = cargo.match(/^\[workspace\.package\]\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m);
  assert.ok(section, 'Cargo.toml has no [workspace.package] section');
  const version = section[1].match(/^version\s*=\s*"([^"]+)"/m);
  assert.ok(version, '[workspace.package] has no version');
  assert.equal(version[1], pkg.version);
});

test('PROTOCOL in crates/core/src/version.rs equals PROTOCOL in src/common.js', () => {
  const rs = fs.readFileSync(path.join(root, 'crates', 'core', 'src', 'version.rs'), 'utf8');
  const m = rs.match(/^pub const PROTOCOL: u32 = (\d+);/m);
  assert.ok(m, 'no `pub const PROTOCOL: u32 = N;` in version.rs');
  assert.equal(Number(m[1]), PROTOCOL);
});

test('MIN_CLIENT_PROTOCOL is the same in both copies, and the Rust client keeps the previous protocol', () => {
  const rs = fs.readFileSync(path.join(root, 'crates', 'core', 'src', 'version.rs'), 'utf8');
  const constant = (name) => {
    const m = rs.match(new RegExp(`^pub const ${name}: u32 = (\\d+);`, 'm'));
    assert.ok(m, `no \`pub const ${name}: u32 = N;\` in version.rs`);
    return Number(m[1]);
  };
  assert.equal(constant('MIN_CLIENT_PROTOCOL'), MIN_CLIENT_PROTOCOL);
  // Each release keeps the previous protocol (docs/protocol.md, "Versioning").
  assert.ok(constant('MIN_AGENT_PROTOCOL') <= PROTOCOL - 1);
  assert.ok(MIN_CLIENT_PROTOCOL <= PROTOCOL - 1);
});

test('the Node CLI says it goes in 0.8', () => {
  const cli = fs.readFileSync(path.join(root, 'src', 'cli.js'), 'utf8');
  assert.match(cli, /will be removed in 0\.8 \(M4\)/);
});

test('the package.json files whitelist leaves out the Rust and Windows packaging folders', () => {
  for (const entry of pkg.files) {
    assert.doesNotMatch(entry, /^(\.\/)?(crates|target|desktop|packaging|\.cargo)(\/|$)|^Cargo\./, `files lists ${entry}`);
  }
});

test('npm pack ships the bins, proto and agent code, and nothing from desktop/, test/, docs/ or the Rust build', () => {
  // npm is a .cmd shim on Windows, which spawn can only run through a shell.
  const res = spawnSync('npm pack --dry-run --json --ignore-scripts', {
    cwd: root, shell: true, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024,
  });
  assert.equal(res.status, 0, res.stderr);
  const [info] = JSON.parse(res.stdout.slice(res.stdout.indexOf('[')));
  const files = info.files.map((f) => f.path.replaceAll('\\', '/'));
  for (const want of ['bin/devbridge-host.js', 'bin/devbridge-agent.js', 'proto/idb.proto', 'src/agent/recipes/expo.js', 'package.json']) {
    assert.ok(files.includes(want), `${want} missing from the package`);
  }
  const unwanted = files.filter((f) => /^(desktop|test|docs|crates|target|\.cargo|packaging\/windows)\/|^Cargo\./.test(f));
  assert.deepEqual(unwanted, []);
  assert.deepEqual(files.filter((f) => f === 'bin/devbridge.js' || f.startsWith('src/client/') || f === 'src/cli.js'), [], 'the Node client is not in the host package');
  assert.equal(info.filename, `devbridge-host-${VERSION}.tgz`);
});

test('render-formula.mjs fills every placeholder with the version, url and sha256', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-formula-'));
  try {
    const tgz = path.join(tmp, `devbridge-${VERSION}.tgz`);
    fs.writeFileSync(tgz, crypto.randomBytes(1024));
    const sha = crypto.createHash('sha256').update(fs.readFileSync(tgz)).digest('hex');
    const url = `https://example.com/download/v${VERSION}/devbridge-${VERSION}.tgz`;
    const out = path.join(tmp, 'devbridge-host.rb');

    execFileSync(process.execPath, [path.join(root, 'scripts', 'render-formula.mjs'), url, tgz, out]);
    const rb = fs.readFileSync(out, 'utf8');
    assert.ok(!rb.includes('{{'), 'unfilled placeholder');
    assert.ok(rb.includes(`url "${url}"`));
    assert.ok(rb.includes(`sha256 "${sha}"`));
    assert.ok(rb.includes(VERSION));
    assert.match(rb, /^class DevbridgeHost < Formula$/m);

    // Without `out` it writes to stdout.
    const stdout = execFileSync(process.execPath, [path.join(root, 'scripts', 'render-formula.mjs'), url, tgz], { encoding: 'utf8' });
    assert.equal(stdout, rb);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('bin/devbridge-host.js --version prints the version', () => {
  const out = execFileSync(process.execPath, [path.join(root, 'bin', 'devbridge-host.js'), '--version'], { encoding: 'utf8' });
  assert.equal(out.trim(), VERSION);
});

test('package bins: devbridge-host, dbh, and the devbridge-agent shim', () => {
  const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  assert.deepEqual(pkg.bin, { 'devbridge-host': 'bin/devbridge-host.js', dbh: 'bin/devbridge-host.js', 'devbridge-agent': 'bin/devbridge-agent.js' });
});

test('devbridge-agent shim says it was renamed and forwards', () => {
  const r = spawnSync(process.execPath, [path.join(root, 'bin', 'devbridge-agent.js'), '--version'], { encoding: 'utf8' });
  assert.equal(r.status, 0);
  assert.equal(r.stderr.split('\n')[0], 'devbridge-agent is now devbridge-host. This name goes away in 0.9.');
  assert.equal(r.stdout.trim(), VERSION);
});
