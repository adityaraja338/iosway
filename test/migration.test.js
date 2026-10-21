// Upgrading a 0.6 Mac: client.json becomes clients.json (with the client.json
// mirror kept for downgrades), and agent.json keeps its token while a fresh
// install gets none.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { after, before, test } from 'node:test';
import { startTestAgent, testDir } from './helpers/agent.js';

const OLD_PC = { id: 'pc-upgraded-001', name: 'OLD-PC', pairedAt: '2026-09-01T10:00:00.000Z' };

let agent;
before(async () => {
  agent = await startTestAgent({ files: { 'client.json': OLD_PC } });
});
after(() => agent?.stop());

const readJson = (name) => JSON.parse(fs.readFileSync(path.join(agent.agentHome, name), 'utf8'));

test('client.json becomes one PC in clients.json: via the shared token, no token of its own, active', () => {
  const db = readJson('clients.json');
  assert.equal(db.version, 1);
  assert.equal(db.active, OLD_PC.id);
  assert.equal(db.pcs.length, 1);
  const [pc] = db.pcs;
  assert.equal(pc.id, OLD_PC.id);
  assert.equal(pc.name, 'OLD-PC');
  assert.equal(pc.via, 'shared');
  assert.equal(pc.tokenHash, null);
  assert.equal(pc.pairedAt, OLD_PC.pairedAt);
  // The mirror for a downgrade to 0.6 is still there.
  assert.deepEqual(readJson('client.json'), OLD_PC);
  if (process.platform !== 'win32') {
    assert.equal(fs.statSync(path.join(agent.agentHome, 'clients.json')).mode & 0o777, 0o600);
  }
});

test('the upgraded agent.json keeps its shared token and gains an agent id and an admin token', () => {
  const cfg = agent.agentJson();
  assert.equal(cfg.token, agent.token);
  assert.equal(cfg.port, 7878);
  assert.match(cfg.agentId, /^[A-Za-z0-9_-]{22}$/);
  assert.ok(cfg.adminToken);
  assert.equal(cfg.bonjour, true);
});

test('the migrated PC keeps working with the shared token; another PC on it is switched to while the first is idle', async () => {
  const cfg = { host: '127.0.0.1', port: agent.port, token: agent.token, clientId: OLD_PC.id };
  const { devices } = await agent.client.http.requestJson(cfg, 'GET', '/devices');
  assert.ok(devices.length > 0);
  // The name follows what the PC sends (its hostname, for the Node client).
  const name = readJson('clients.json').pcs[0].name;
  assert.equal(name, os.hostname().replace(/[^ -~]/g, '') || 'PC');
  // The plan's rule (2.3, step 8): a PC on the shared token without a record
  // gets one and becomes the active PC, since the first one isn't connected.
  const other = await agent.as({ token: agent.token, clientId: 'pc-someone-else' }, 'GET', '/devices', { protocol: null });
  assert.equal(other.status, 200, JSON.stringify(other.body));
  let db = readJson('clients.json');
  assert.equal(db.active, 'pc-someone-else');
  assert.equal(db.pcs.find((pc) => pc.id === 'pc-someone-else').via, 'shared');
  assert.equal(readJson('client.json').id, 'pc-someone-else');
  // And back, the same way.
  await agent.client.http.requestJson(cfg, 'GET', '/devices');
  db = readJson('clients.json');
  assert.equal(db.active, OLD_PC.id);
  assert.equal(db.pcs.length, 2);
});

test('the mirror follows the active PC', async () => {
  const res = await agent.pairWithCode({ clientId: 'pc-new-code-01', name: 'NEW-PC' });
  assert.equal(res.status, 200);
  assert.equal(res.body.previous, readJson('clients.json').pcs[0].name);
  const mirror = readJson('client.json');
  assert.equal(mirror.id, 'pc-new-code-01');
  assert.equal(mirror.name, 'NEW-PC');
  assert.equal(readJson('clients.json').pcs.length, 3);
  // NEW-PC isn't connected, so the old PC (on the shared token) is switched
  // back to by its next request, and the mirror follows.
  const cfg = { host: '127.0.0.1', port: agent.port, token: agent.token, clientId: OLD_PC.id };
  await agent.client.http.requestJson(cfg, 'GET', '/devices');
  assert.equal(readJson('client.json').id, OLD_PC.id);
  await agent.client.http.requestJson(cfg, 'POST', '/pair', { json: { force: false } });
  assert.equal(readJson('client.json').id, OLD_PC.id);
});

// loadAgentConfig in a separate process, with its own DEVBRIDGE_HOME.
function loadConfigIn(home) {
  const state = pathToFileURL(path.join(testDir, '..', 'src', 'agent', 'state.js')).href;
  const r = spawnSync(process.execPath, ['--input-type=module', '-e', `const m = await import(${JSON.stringify(state)}); console.log(JSON.stringify(m.loadAgentConfig()));`], {
    encoding: 'utf8', env: { ...process.env, DEVBRIDGE_HOME: home },
  });
  assert.equal(r.status, 0, r.stderr);
  return { returned: JSON.parse(r.stdout), onDisk: JSON.parse(fs.readFileSync(path.join(home, 'agent.json'), 'utf8')) };
}

test('a fresh agent.json has no shared token; an existing one is left as it is', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-migration-'));
  try {
    const fresh = loadConfigIn(path.join(tmp, 'fresh'));
    assert.equal(fresh.onDisk.token, undefined);
    assert.equal(fresh.onDisk.port, 7878);
    assert.ok(fresh.onDisk.agentId && fresh.onDisk.adminToken);
    assert.deepEqual(fresh.returned, fresh.onDisk);
    // Loading again changes nothing (the ids are stable).
    assert.deepEqual(loadConfigIn(path.join(tmp, 'fresh')).onDisk, fresh.onDisk);

    const old = path.join(tmp, 'old');
    fs.mkdirSync(old);
    fs.writeFileSync(path.join(old, 'agent.json'), JSON.stringify({ token: 'kept-token', port: 7979, extraPath: '/x', bonjour: false }));
    const upgraded = loadConfigIn(old).onDisk;
    assert.equal(upgraded.token, 'kept-token');
    assert.equal(upgraded.port, 7979);
    assert.equal(upgraded.extraPath, '/x');
    assert.equal(upgraded.bonjour, false, 'an explicit bonjour: false stays');
    assert.ok(upgraded.agentId && upgraded.adminToken);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
