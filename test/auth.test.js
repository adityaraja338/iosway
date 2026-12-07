import assert from 'node:assert/strict';
import http from 'node:http';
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
  const res = await rawRequest(agent.port, 'GET', '/devices', { authorization: 'Bearer wrong' });
  assert.equal(res.status, 401);
});

test('POST /run with the wrong token is refused before anything runs', async () => {
  agent.resetFakeCalls();
  const res = await rawRequest(agent.port, 'POST', '/run', { authorization: 'Bearer nope' });
  assert.equal(res.status, 401);
  assert.deepEqual(agent.fakeCalls(), []);
});

test('pairing with a code works, and the device list comes from the fake simctl', async () => {
  const cfg = await agent.pair();
  const { devices } = await agent.client.http.requestJson(cfg, 'GET', '/devices');
  assert.deepEqual(devices.map((d) => d.name), ['iPad Air 13-inch (M3)', 'iPhone 17 Pro', 'iPhone 16']);
  assert.ok(devices.every((d) => d.runtime.startsWith('iOS')), 'watchOS devices are left out');
});

test('a new token never starts with "-", so a command line never reads it as an option', async () => {
  const { newToken } = await import('../src/agent/state.js');
  for (let i = 0; i < 2000; i++) {
    const token = newToken();
    assert.match(token, /^[A-Za-z0-9_][A-Za-z0-9_-]{31}$/);
  }
});

// ---- M3: own tokens, several PCs, unpairing, rotation ----

async function session(cfg, { protocol = '2' } = {}) {
  const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/session`, { headers: pcHeaders(cfg, protocol) });
  const closed = new Promise((resolve) => ws.on('close', (code, reason) => resolve({ code, reason: reason.toString() })));
  const refused = new Promise((resolve) => ws.on('unexpected-response', (req, res) => resolve({ status: res.statusCode, error: decodeURIComponent(res.headers['x-iosway-error'] || '') })));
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

test('negotiation: no header or 4 gets protocol 5 (so the PC updates), 5 gets 5, 9 gets 5 (in /health and the session hello)', async () => {
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health')).body).protocol, 5);
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health', { 'x-iosway-protocol': '4' })).body).protocol, 5);
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health', { 'x-iosway-protocol': '5' })).body).protocol, 5);
  assert.equal(JSON.parse((await rawRequest(agent.port, 'GET', '/health', { 'x-iosway-protocol': '9' })).body).protocol, 5);
  const pc = await agent.pairWithCode({ name: 'NEGOTIATE' });
  for (const [header, want] of [[null, 5], ['4', 5], ['5', 5], ['9', 5]]) {
    const s = await session(pc.cfg, { protocol: header });
    assert.equal(s.hello.protocol, want, String(header));
    await close(s);
  }
  await agent.admin('DELETE', `/admin/pcs/${pc.cfg.clientId}`);
});

test('an own token works, and another PC\'s token is refused', async () => {
  const a = (await agent.pairWithCode({ name: 'PC-A' })).cfg;
  assert.equal((await agent.as(a, 'GET', '/devices')).status, 200);
  // The Node client with an own token in config.json.
  const { devices } = await agent.client.http.requestJson(a, 'GET', '/devices');
  assert.ok(devices.length > 0);
  // Another PC presenting A's token.
  const stolen = await agent.as({ ...a, clientId: 'pc-thief-0001' }, 'GET', '/devices');
  assert.equal(stolen.status, 401);
  assert.equal(stolen.body.error, 'This token belongs to another PC. Pair again: iosway pair');
  // A token without a client id.
  const noId = await api(agent.port, 'GET', '/devices', { headers: { authorization: `Bearer ${a.token}` } });
  assert.equal(noId.status, 403);
  assert.equal(noId.body.code, 'other-client');
  const info = (await agent.as(a, 'GET', '/info', { protocol: null })).body;
  assert.equal(info.agentId, agent.agentId);
  assert.ok(info.macName);
  assert.ok(info.pcs >= 1);
  assert.deepEqual(info.tunnel, { connected: false, ports: [] });
  assert.ok('wake' in info && 'bonjour' in info);
});

// A /live window for a PC: resolves with its first message (or the refusal) and how it closed.
function liveView(cfg, device = '') {
  const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/live?device=${encodeURIComponent(device)}`, { headers: pcHeaders(cfg, '5') });
  const closed = new Promise((resolve) => ws.on('close', (code) => resolve(code)));
  const first = new Promise((resolve) => {
    ws.once('message', (m) => resolve(JSON.parse(m.toString())));
    ws.on('unexpected-response', (req, res) => resolve({ refused: res.statusCode }));
  });
  return { ws, closed, first };
}

// GET /stream for a PC: resolves once the first JPEG frame arrived.
function firstFrame(cfg) {
  return new Promise((resolve, reject) => {
    const req = http.get({ host: '127.0.0.1', port: agent.port, path: '/stream?fps=5', headers: pcHeaders(cfg, '5') }, (res) => {
      if (res.statusCode !== 200) return reject(new Error(`/stream answered ${res.statusCode}`));
      let seen = Buffer.alloc(0);
      res.on('data', (chunk) => {
        seen = Buffer.concat([seen, chunk]);
        if (seen.includes('Content-Type: image/jpeg')) { req.destroy(); resolve(true); }
      });
    });
    req.on('error', (err) => { if (err.code !== 'ECONNRESET') reject(err); });
  });
}

test('two paired PCs hold /session and /live at once; neither is closed', async () => {
  const a = (await agent.pairWithCode({ name: 'MANY-A' })).cfg;
  const b = (await agent.pairWithCode({ name: 'MANY-B' })).cfg;
  const sa = await session(a);
  const sb = await session(b);
  assert.ok(sa.hello && sb.hello, 'both sessions are let in');
  // Both open a window, each on its own simulator (one PC per simulator): neither
  // is refused (the fake idb then fails the video with 1011).
  const [la, lb] = [liveView(a, 'iPhone 17 Pro'), liveView(b, 'iPhone 16')];
  assert.equal((await la.first).t, 'status');
  assert.equal((await lb.first).t, 'status');
  assert.notEqual(await la.closed, 4003);
  assert.notEqual(await lb.closed, 4003);
  // Both get frames, and both still make requests.
  assert.deepEqual(await Promise.all([firstFrame(a), firstFrame(b)]), [true, true]);
  assert.equal((await agent.as(a, 'GET', '/devices')).status, 200);
  assert.equal((await agent.as(b, 'GET', '/devices')).status, 200);
  assert.equal(sa.ws.readyState, WebSocket.OPEN);
  assert.equal(sb.ws.readyState, WebSocket.OPEN);
  // The status file and /info list both.
  const { readStatus } = await import('../src/agent/runtime.js');
  await waitFor(() => ['MANY-A', 'MANY-B'].every((n) => readStatus()?.connected?.includes(n)));
  const info = (await agent.as(a, 'GET', '/info')).body;
  assert.deepEqual(info.connectedPcs.filter((n) => n.startsWith('MANY-')).sort(), ['MANY-A', 'MANY-B']);
  assert.ok(!('pairedWith' in info));
  await close(sa);
  await close(sb);
  await waitFor(() => !readStatus()?.connected?.some((n) => n.startsWith('MANY-')));
});

test('POST /pair is gone: there is no active PC to claim', async () => {
  const a = (await agent.pairWithCode({ name: 'NO-CLAIM' })).cfg;
  assert.equal((await agent.as(a, 'POST', '/pair', { json: { force: true } })).status, 404);
});

async function waitFor(fn, ms = 5000) {
  for (const end = Date.now() + ms; !fn();) {
    if (Date.now() > end) throw new Error('timed out waiting');
    await new Promise((r) => setTimeout(r, 20));
  }
}

test('unpairing closes the PC\'s session with 4001, and its token gives 401 afterwards', async () => {
  const a = (await agent.pairWithCode({ name: 'UNPAIR-A' })).cfg;
  const s = await session(a);
  const res = await agent.admin('DELETE', `/admin/pcs/${a.clientId}`);
  assert.equal(res.status, 200);
  assert.equal(res.body.pc.name, 'UNPAIR-A');
  const closed = await s.closed;
  assert.equal(closed.code, 4001);
  assert.equal(closed.reason, 'This PC was unpaired on the Mac. Pair again: iosway pair');
  const after = await agent.as(a, 'GET', '/devices');
  assert.equal(after.status, 401);
  assert.equal(after.body.error, 'This PC isn\'t paired with this Mac. Pair again: iosway pair');

  // DELETE /pair: a PC unpairs itself.
  const b = (await agent.pairWithCode({ name: 'UNPAIR-B' })).cfg;
  assert.deepEqual((await agent.as(b, 'DELETE', '/pair')).body, { ok: true });
  assert.equal((await agent.as(b, 'GET', '/devices')).status, 401);
  assert.ok(!(await agent.admin('GET', '/admin/pcs')).body.pcs.some((pc) => pc.id === b.clientId));
});

test('rotation: an own token is replaced, the old one valid for 7 days', async () => {
  const clients = await import('../src/agent/clients.js');
  const own = await agent.pair();
  const old = own;
  const r = await agent.as(own, 'POST', '/token/rotate');
  assert.equal(r.status, 200);
  assert.equal(r.body.agentId, agent.agentId);
  assert.ok(r.body.macName && r.body.issuedAt);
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
