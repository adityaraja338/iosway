// Packaging: one version everywhere, the npm pack contents, and the host bin.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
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

test('PROTOCOL is 5: several PCs at once, no in-use; MIN_CLIENT_PROTOCOL is 5 too', () => {
  assert.equal(PROTOCOL, 5);
  assert.equal(MIN_CLIENT_PROTOCOL, 5);
});

test('PROTOCOL in crates/core/src/version.rs equals PROTOCOL in src/common.js', () => {
  const rs = fs.readFileSync(path.join(root, 'crates', 'core', 'src', 'version.rs'), 'utf8');
  const m = rs.match(/^pub const PROTOCOL: u32 = (\d+);/m);
  assert.ok(m, 'no `pub const PROTOCOL: u32 = N;` in version.rs');
  assert.equal(Number(m[1]), PROTOCOL);
});

test('MIN_CLIENT_PROTOCOL is the same in both copies, and the minimums are in range', () => {
  const rs = fs.readFileSync(path.join(root, 'crates', 'core', 'src', 'version.rs'), 'utf8');
  const constant = (name) => {
    const m = rs.match(new RegExp(`^pub const ${name}: u32 = (\\d+);`, 'm'));
    assert.ok(m, `no \`pub const ${name}: u32 = N;\` in version.rs`);
    return Number(m[1]);
  };
  assert.equal(constant('MIN_CLIENT_PROTOCOL'), MIN_CLIENT_PROTOCOL);
  assert.ok(constant('MIN_AGENT_PROTOCOL') <= PROTOCOL);
  assert.ok(MIN_CLIENT_PROTOCOL <= PROTOCOL);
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
  for (const want of ['bin/iosway-host.js', 'proto/idb.proto', 'src/agent/recipes/expo.js', 'package.json']) {
    assert.ok(files.includes(want), `${want} missing from the package`);
  }
  const unwanted = files.filter((f) => /^(desktop|test|docs|crates|target|\.cargo|packaging\/windows)\/|^Cargo\./.test(f));
  assert.deepEqual(unwanted, []);
  assert.deepEqual(files.filter((f) => f === 'bin/iosway.js' || f.startsWith('src/client/') || f === 'src/cli.js'), [], 'the Node client is not in the host package');
  assert.equal(info.filename, `iosway-host-${VERSION}.tgz`);
});

test('bin/iosway-host.js --version prints the version', () => {
  const out = execFileSync(process.execPath, [path.join(root, 'bin', 'iosway-host.js'), '--version'], { encoding: 'utf8' });
  assert.equal(out.trim(), VERSION);
});

test('package bins: iosway-host and its short name iwh', () => {
  assert.deepEqual(pkg.bin, { 'iosway-host': 'bin/iosway-host.js', iwh: 'bin/iosway-host.js' });
});
