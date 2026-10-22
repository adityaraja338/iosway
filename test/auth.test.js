import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import WebSocket from 'ws';
import { api, pcHeaders, rawRequest, startTestAgent } from './helpers/agent.js';

let agent;
before(async () => { agent = await startTestAgent(); });
after(() => agent?.stop());

test('/health answers without a token', async () => {
  const res = await rawRequest(agent.port, 'GET', '/health');
  assert.equal(res.status, 200);
  assert.equal(JSON.parse(res.body).ok, true);
});

test('a request without a token is refused', async () => {
  const res = await rawRequest(agent.port, 'GET', '/devices');
  assert.equal(res.status, 401);
});

test('a request with the wrong token is refused', async () => {
  const res = await rawRequest(agent.port, 'GET', '/devices', { authorization: `Bearer ${agent.token}x` });
  assert.equal(res.status, 401);
});

test('POST /run with the wrong token is refused before anything runs', async () => {
  agent.resetFakeCalls();
  const res = await rawRequest(agent.port, 'POST', '/run', { authorization: 'Bearer nope' });
  assert.equal(res.status, 401);
  assert.deepEqual(agent.fakeCalls(), []);
});

test('pairing with the right token works, and the device list comes from the fake simctl', async () => {
  const cfg = await agent.pair();
  const { devices } = await agent.client.http.requestJson(cfg, 'GET', '/devices');
  assert.deepEqual(devices.map((d) => d.name), ['iPad Air 13-inch (M3)', 'iPhone 17 Pro', 'iPhone 16']);
  assert.ok(devices.every((d) => d.runtime.startsWith('iOS')), 'watchOS devices are left out');
});

test('a new agent token never starts with "-", so `devbridge pair <ip> <token>` reads it as the token', async () => {
  const { newToken } = await import('../src/agent/state.js');
  for (let i = 0; i < 2000; i++) {
    const token = newToken();
    assert.match(token, /^[A-Za-z0-9_][A-Za-z0-9_-]{31}$/);
  }
});

test('the pair command puts an old token that starts with "-" after "--"', async () => {
  const { pairCommand } = await import('../src/agent/state.js');
  assert.equal(pairCommand('10.0.0.5', 'abc', 7878), 'devbridge pair 10.0.0.5 abc');
  assert.equal(pairCommand('10.0.0.5', 'abc', 7979), 'devbridge pair 10.0.0.5 abc --port 7979');
  assert.equal(pairCommand('10.0.0.5', '-abc', 7878), 'devbridge pair 10.0.0.5 -- -abc');
  assert.equal(pairCommand('10.0.0.5', '-abc', 7979), 'devbridge pair 10.0.0.5 --port 7979 -- -abc');
});

// ---- M3: own tokens, the active PC, unpairing, rotation, the shared token ----

async function session(cfg, { protocol = '2' } = {}) {
  const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/session`, { headers: pcHeaders(cfg, protocol) });
  const closed = new Promise((resolve) => ws.on('close', (code, reason) => resolve({ code, reason: reason.toString() })));
  const refused = new Promise((resolve) => ws.on('unexpected-response', (req, res) => resolve({ status: res.statusCode, error: decodeURIComponent(res.headers['x-devbridge-error'] || '') })));
  const first = await Promise.race([
    new Promise((resolve) => ws.once('message', (m) => resolve({ hello: JSON.parse(m.toString()) }))),
    refused.then((r) => ({ refused: r })),
  ]);
  return { ws, closed, ...first };
}

const close = async (s) => {
  s.ws.close();
  await s.closed;
};

test('negotiation: no header gets protocol 1, 2 gets 2, 9 gets 2 (in /health and the session hello)', async () => {
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health')).body).protocol, 1);
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health', { 'x-devbridge-protocol': '2' })).body).protocol, 2);
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health', { 'x-devbridge-protocol': '9' })).body).protocol, 2);
  const pc = await agent.pairWithCode({ name: 'NEGOTIATE' });
  for (const [header, want] of [[null, 1], ['2', 2], ['9', 2]]) {
    const s = await session(pc.cfg, { protocol: header });
    assert.equal(s.hello.protocol, want, String(header));
    await close(s);
  }
  await agent.admin('DELETE', `/admin/pcs/${pc.cfg.clientId}`);
});

test('an own token works, the shared token still works, and another PC\'s token is refused', async () => {
  const a = (await agent.pairWithCode({ name: 'PC-A' })).cfg;
  assert.equal((await agent.as(a, 'GET', '/devices')).status, 200);
  // The Node client (no protocol header) with an own token in config.json.
  const { devices } = await agent.client.http.requestJson(a, 'GET', '/devices');
  assert.ok(devices.length > 0);
  // Another PC presenting A's token.
  const stolen = await agent.as({ ...a, clientId: 'pc-thief-0001' }, 'GET', '/devices');
  assert.equal(stolen.status, 401);
  assert.equal(stolen.body.error, 'This token belongs to another PC. Pair again: devbridge pair');
  // A token without a client id.
  const noId = await api(agent.port, 'GET', '/devices', { headers: { authorization: `Bearer ${a.token}` } });
  assert.equal(noId.status, 403);
  assert.equal(noId.body.code, 'other-client');
  // The shared token still pairs a 0.6 PC (POST /pair), which takes over (A is idle).
  const old = await agent.pair();
  assert.equal((await agent.as(old, 'GET', '/devices', { protocol: null })).status, 200);
  const info = (await agent.as(old, 'GET', '/info', { protocol: null })).body;
  assert.equal(info.agentId, agent.agentId);
  assert.ok(info.macName);
  assert.ok(info.pcs >= 2);
  assert.deepEqual(info.tunnel, { connected: false, ports: [] });
  assert.ok('wake' in info && 'bonjour' in info);
});

test('the Mac switches to an idle paired PC by itself, and says in-use while the active PC is connected', async () => {
  const a = (await agent.pairWithCode({ name: 'SWITCH-A' })).cfg;
  const b = (await agent.pairWithCode({ name: 'SWITCH-B' })).cfg;
  const { pairedClient } = await import('../src/agent/clients.js');
  assert.equal(pairedClient().id, b.clientId);
  // B is idle: A's request makes A the active PC.
  assert.equal((await agent.as(a, 'GET', '/devices')).status, 200);
  assert.equal(pairedClient().id, a.clientId);
  // A holds a session: B is refused, for requests and upgrades.
  const s = await session(a);
  const res = await agent.as(b, 'GET', '/devices');
  assert.equal(res.status, 403);
  assert.equal(res.body.code, 'in-use');
  assert.equal(res.body.error, 'This Mac is in use by SWITCH-A right now. Run "devbridge pair --force" on this PC to take it over.');
  const up = await session(b);
  assert.equal(up.refused.status, 403);
  assert.match(up.refused.error, /in use by SWITCH-A/);
  // POST /pair: 409 without force; with force A gets 4003.
  const claim = await agent.as(b, 'POST', '/pair', { json: {} });
  assert.equal(claim.status, 409);
  assert.equal(claim.body.code, 'in-use');
  assert.equal(claim.body.by, 'SWITCH-A');
  const forced = await agent.as(b, 'POST', '/pair', { json: { force: true } });
  assert.equal(forced.status, 200);
  assert.equal(forced.body.previous, 'SWITCH-A');
  assert.equal((await s.closed).code, 4003);
  assert.equal(pairedClient().id, b.clientId);
  // A PC on the shared token follows the same rule (plan 2.3, step 8): while
  // B is connected it's told the Mac is in use; once B is idle, a stranger
  // gets a record (via "shared") and is switched to, and so is A with the
  // shared token.
  const sb = await session(b);
  const stranger = { token: agent.token, clientId: 'pc-stranger-01', name: 'STRANGER' };
  let r = await agent.as(stranger, 'GET', '/devices', { protocol: null });
  assert.equal(r.status, 403);
  assert.equal(r.body.code, 'in-use');
  assert.equal(pairedClient().id, b.clientId);
  await close(sb);
  // The agent sees the close a moment after the client does.
  const { isConnected } = await import('../src/agent/clients.js');
  for (let i = 0; i < 100 && isConnected(b.clientId); i++) await new Promise((res) => setTimeout(res, 20));
  r = await agent.as(stranger, 'GET', '/devices', { protocol: null });
  assert.equal(r.status, 200, JSON.stringify(r.body));
  assert.equal(pairedClient().id, 'pc-stranger-01');
  assert.equal(pairedClient().via, 'shared');
  const sharedA = { ...a, token: agent.token };
  r = await agent.as(sharedA, 'GET', '/devices', { protocol: null });
  assert.equal(r.status, 200, 'A has a record and came with the shared token');
  assert.equal(pairedClient().id, a.clientId);
});

test('unpairing closes the PC\'s session with 4001, and its token gives 401 afterwards', async () => {
  const a = (await agent.pairWithCode({ name: 'UNPAIR-A' })).cfg;
  const s = await session(a);
  const res = await agent.admin('DELETE', `/admin/pcs/${a.clientId}`);
  assert.equal(res.status, 200);
  assert.equal(res.body.pc.name, 'UNPAIR-A');
  const closed = await s.closed;
  assert.equal(closed.code, 4001);
  assert.equal(closed.reason, 'This PC was unpaired on the Mac. Pair again: devbridge pair');
  const after = await agent.as(a, 'GET', '/devices');
  assert.equal(after.status, 401);
  assert.equal(after.body.error, 'This PC isn\'t paired with this Mac. Pair again: devbridge pair');

  // DELETE /pair: a PC unpairs itself.
  const b = (await agent.pairWithCode({ name: 'UNPAIR-B' })).cfg;
  assert.deepEqual((await agent.as(b, 'DELETE', '/pair')).body, { ok: true });
  assert.equal((await agent.as(b, 'GET', '/devices')).status, 401);
  assert.ok(!(await agent.admin('GET', '/admin/pcs')).body.pcs.some((pc) => pc.id === b.clientId));
});

test('rotation: the shared token gets a PC its own token; an own token is replaced, the old one valid for 7 days', async () => {
  const clients = await import('../src/agent/clients.js');
  // Through the shared token.
  const old = await agent.pair();
  let r = await agent.as(old, 'POST', '/token/rotate');
  assert.equal(r.status, 200);
  assert.equal(r.body.agentId, agent.agentId);
  assert.ok(r.body.macName && r.body.issuedAt);
  const own = { ...old, token: r.body.token };
  assert.equal((await agent.as(own, 'GET', '/devices')).status, 200);
  assert.ok(clients.list().find((pc) => pc.id === old.clientId).ownToken);

  // Through the own token: a new one, and the previous one keeps working for 7 days.
  r = await agent.as(own, 'POST', '/token/rotate');
  const newer = { ...old, token: r.body.token };
  assert.notEqual(newer.token, own.token);
  assert.equal((await agent.as(newer, 'GET', '/devices')).status, 200);
  assert.equal((await agent.as(own, 'GET', '/devices')).status, 200, 'the previous token is still valid');
  try {
    clients.setClock(() => Date.now() + 6 * 24 * 3600e3);
    assert.equal((await agent.as(own, 'GET', '/devices')).status, 200, 'still valid after 6 days');
    clients.setClock(() => Date.now() + 8 * 24 * 3600e3);
    assert.equal((await agent.as(own, 'GET', '/devices')).status, 401, 'expired after 8 days');
    assert.equal((await agent.as(newer, 'GET', '/devices')).status, 200);
  } finally {
    clients.setClock(null);
  }
});

test('the shared token can\'t replace the own token of a PC that has one (a second client claiming its id)', async () => {
  const pc = await agent.pair();
  const own = { ...pc, token: (await agent.as(pc, 'POST', '/token/rotate')).body.token };
  // Someone else with the shared token, sending this PC's client id.
  const r = await agent.as(pc, 'POST', '/token/rotate');
  assert.equal(r.status, 409);
  assert.equal(r.body.code, 'has-own-token');
  assert.equal(r.body.token, undefined, 'no token handed out');
  assert.equal((await agent.as(own, 'GET', '/devices')).status, 200, 'the PC keeps working with its own token');
});

test('token --revoke (POST /admin/token/revoke): shared-token PCs get 401, and 4001 on open sessions', async () => {
  const old = await agent.pair();
  const s = await session(old, { protocol: null });
  assert.ok(s.hello);
  const res = await agent.admin('POST', '/admin/token/revoke');
  assert.deepEqual(res.body, { ok: true, revoked: true });
  assert.equal((await s.closed).code, 4001);
  assert.equal(agent.agentJson().token, undefined, 'gone from agent.json');
  assert.ok(agent.agentJson().adminToken, 'the rest of agent.json stays');
  const r = await agent.as(old, 'GET', '/devices', { protocol: null });
  assert.equal(r.status, 401);
  assert.equal(r.body.error, 'This Mac pairs with a code now. Install devbridge 0.7 on this PC and run devbridge pair.');
  assert.equal((await agent.as(old, 'GET', '/devices')).body.error, 'This PC isn\'t paired with this Mac. Pair again: devbridge pair');
  assert.deepEqual((await agent.admin('POST', '/admin/token/revoke')).body, { ok: true, revoked: false });
  // PCs with their own token are not affected.
  const pc = (await agent.pairWithCode({ name: 'AFTER-REVOKE' })).cfg;
  assert.equal((await agent.as(pc, 'GET', '/devices')).status, 200);
});
