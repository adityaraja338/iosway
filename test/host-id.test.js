// The host ID: 9 digits from the Mac's hardware UUID (fake ioreg), the same
// after ~/.iosway is deleted, and no host at all without the UUID.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { formatHostId, hostIdFrom } from '../src/agent/state.js';

const testDir = path.dirname(fileURLToPath(import.meta.url));
const bin = path.join(testDir, '..', 'bin', 'iosway-host.js');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'iosway-host-id-'));
after(() => fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5 }));

const env = { ...process.env, NO_COLOR: '1', HOME: tmp, USERPROFILE: tmp };
for (const k of ['IOSWAY_PORT', 'IOSWAY_FAKE_FAIL', 'XPC_SERVICE_NAME']) delete env[k];
Object.assign(env, {
  IOSWAY_HOME: path.join(tmp, 'agent'),
  IOSWAY_LOG_FILE: path.join(tmp, 'agent.log'),
  IOSWAY_FAKE_TOOLS: path.join(testDir, 'fakes'),
  IOSWAY_FAKE_STATE: path.join(tmp, 'fake-state.json'),
  IOSWAY_FAKE_LOG: path.join(tmp, 'fake-calls.jsonl'),
});

// `serve --port 0` until it prints its port: { child, port, output }.
async function serve() {
  const child = spawn(process.execPath, [bin, 'serve', '--port', '0'], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  let output = '';
  child.stdout.on('data', (d) => { output += d; });
  child.stderr.on('data', (d) => { output += d; });
  const exited = once(child, 'exit');
  for (const end = Date.now() + 20000; ;) {
    const m = output.match(/listening on port (\d+)/);
    if (m) return { child, exited, port: Number(m[1]), output: () => output };
    if (child.exitCode !== null) return { child, exited, port: null, output: () => output };
    if (Date.now() > end) { child.kill(); throw new Error(`serve didn't start:\n${output}`); }
    await new Promise((r) => setTimeout(r, 50));
  }
}

function getJson(port, pathname) {
  return new Promise((resolve, reject) => {
    http.get({ host: '127.0.0.1', port, path: pathname }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve(JSON.parse(Buffer.concat(chunks).toString())));
    }).on('error', reject);
  });
}

test('hostIdFrom: sha256("iosway-host-id:" + uuid), first 8 bytes big-endian mod 1e9, 9 digits', () => {
  const uuid = '00000000-1111-2222-3333-444444444444';
  const h = crypto.createHash('sha256').update(`iosway-host-id:${uuid}`).digest();
  assert.equal(hostIdFrom(uuid), (h.readBigUInt64BE(0) % 1_000_000_000n).toString().padStart(9, '0'));
  assert.match(hostIdFrom(uuid), /^\d{9}$/);
  assert.notEqual(hostIdFrom(uuid), hostIdFrom('00000000-1111-2222-3333-444444444445'));
});

test('formatHostId groups by three', () => assert.equal(formatHostId('740078558'), '740 078 558'));

test('/health reports the same agentId across a deleted IOSWAY_HOME', async () => {
  fs.rmSync(env.IOSWAY_FAKE_STATE, { force: true });
  const ids = [];
  for (let i = 0; i < 2; i++) {
    const s = await serve();
    assert.ok(s.port, s.output());
    ids.push((await getJson(s.port, '/health')).agentId);
    s.child.kill();
    await s.exited;
    fs.rmSync(env.IOSWAY_HOME, { recursive: true, force: true });
  }
  assert.equal(ids[0], hostIdFrom('00000000-1111-2222-3333-444444444444'));
  assert.equal(ids[1], ids[0]);
});

test('no IOPlatformUUID: serve exits with "Can\'t read this Mac\'s hardware ID (ioreg)"', async () => {
  fs.writeFileSync(env.IOSWAY_FAKE_STATE, JSON.stringify({ platformUUID: null }));
  const s = await serve();
  const [code] = await s.exited;
  assert.equal(s.port, null, s.output());
  assert.equal(code, 1);
  assert.match(s.output(), /Can't read this Mac's hardware ID \(ioreg\)/);
});
