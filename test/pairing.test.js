// Pairing with a code (docs/protocol.md, "Pairing by code") and the Mac-local
// admin API, against a real agent on a fresh install (no shared token).
import assert from 'node:assert/strict';
import { once } from 'node:events';
import fs from 'node:fs';
import path from 'node:path';
import { after, before, test } from 'node:test';
import WebSocket from 'ws';
import { api, pcHeaders, startTestAgent } from './helpers/agent.js';

let agent;
let clients;
let admin;
before(async () => {
  agent = await startTestAgent({ sharedToken: false });
  clients = await import('../src/agent/clients.js');
  admin = await import('../src/agent/admin.js');
});
after(() => agent?.stop());

const health = async () => (await api(agent.port, 'GET', '/health')).body;
const windowState = async () => (await agent.admin('GET', '/admin/pairing')).body;
const wrongOf = (code) => String((Number(code) + 1) % 1e6).padStart(6, '0');

// A /session for a PC; resolves once the hello arrived. `closed` resolves with { code, reason }.
async function session(cfg) {
  const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/session`, { headers: pcHeaders(cfg) });
  const closed = new Promise((resolve) => ws.on('close', (code, reason) => resolve({ code, reason: reason.toString() })));
  const [msg] = await once(ws, 'message');
  assert.equal(JSON.parse(msg.toString()).t, 'hello');
  return { ws, closed };
}

test('a fresh install has no shared token, but an agent id and an admin token', () => {
  const cfg = agent.agentJson();
  assert.equal(cfg.token, undefined);
  assert.match(cfg.agentId, /^[A-Za-z0-9_-]{22}$/);
  assert.match(cfg.adminToken, /^[A-Za-z0-9_-]{32}$/);
  assert.equal(cfg.bonjour, true);
});

test('/health reports the agent id, the Mac name and whether pairing is open', async () => {
  const h = await health();
  assert.equal(h.agentId, agent.agentId);
  assert.ok(typeof h.macName === 'string' && h.macName.length > 0);
  assert.equal(h.pairing, false);
  assert.equal(h.protocolMin, 1);
  assert.equal(h.protocolMax, 2);
});

test('a 0.6 client is told to pair with a code; a 0.7 one that it isn\'t paired', async () => {
  const old = await api(agent.port, 'GET', '/devices', { headers: { authorization: 'Bearer x', 'x-devbridge-client': 'pc-0000-old' } });
  assert.equal(old.status, 401);
  assert.equal(old.body.error, 'This Mac pairs with a code now. Install devbridge 0.7 on this PC and run devbridge pair.');
  const now = await api(agent.port, 'GET', '/devices', { headers: { authorization: 'Bearer x', 'x-devbridge-client': 'pc-0000-new', 'x-devbridge-protocol': '2' } });
  assert.equal(now.status, 401);
  assert.equal(now.body.error, 'This PC isn\'t paired with this Mac. Pair again: devbridge pair');
});

test('no window open: pairing-closed; a missing client id: 400', async () => {
  const res = await agent.pairWithCode({ code: '123456' });
  assert.equal(res.status, 403);
  assert.equal(res.body.code, 'pairing-closed');
  assert.equal(res.body.error, 'Pairing isn\'t open on the Mac. Run devbridge-agent pair on the Mac.');
  const bad = await api(agent.port, 'POST', '/pair/code', { json: { code: '123456' } });
  assert.equal(bad.status, 400);
});

test('a window opens, shows in /health, and expires', async () => {
  process.env.DEVBRIDGE_PAIRING_MS = '300';
  try {
    const opened = await agent.admin('POST', '/admin/pairing', {});
    assert.equal(opened.status, 200);
    assert.match(opened.body.code, /^\d{6}$/);
    assert.equal(opened.body.attemptsLeft, 3);
    assert.equal((await health()).pairing, true);
    assert.equal((await windowState()).open, true);
    await new Promise((r) => setTimeout(r, 400));
    const st = await windowState();
    assert.deepEqual({ open: st.open, closedBecause: st.closedBecause }, { open: false, closedBecause: 'expired' });
    assert.equal((await health()).pairing, false);
    const late = await agent.pairWithCode({ code: opened.body.code });
    assert.equal(late.body.code, 'pairing-closed');
  } finally {
    delete process.env.DEVBRIDGE_PAIRING_MS;
  }
  // Without the seam, a window lasts the seconds asked for (2 minutes by default).
  const { body } = await agent.admin('POST', '/admin/pairing', {});
  assert.ok(Math.abs(Date.parse(body.expiresAt) - Date.now() - 120000) < 5000);
  const custom = await agent.admin('POST', '/admin/pairing', { seconds: 30 });
  assert.ok(Math.abs(Date.parse(custom.body.expiresAt) - Date.now() - 30000) < 5000);
  // Opening one replaced the other: the first code is dead.
  assert.equal((await agent.pairWithCode({ code: body.code })).body.code, body.code === custom.body.code ? undefined : 'wrong-code');
  await agent.admin('DELETE', '/admin/pairing');
  assert.equal((await windowState()).closedBecause, 'cancelled');
});

test('three wrong codes close the window, and then even the right code is refused', async () => {
  const { code } = (await agent.admin('POST', '/admin/pairing', {})).body;
  const wrong = wrongOf(code);
  let res = await agent.pairWithCode({ code: wrong });
  assert.equal(res.status, 403);
  assert.deepEqual([res.body.code, res.body.attemptsLeft], ['wrong-code', 2]);
  res = await agent.pairWithCode({ code: 'not a code' });
  assert.deepEqual([res.body.code, res.body.attemptsLeft], ['wrong-code', 1]);
  res = await agent.pairWithCode({ code: wrong });
  assert.equal(res.status, 403);
  assert.equal(res.body.code, 'pairing-locked');
  assert.equal((await windowState()).closedBecause, 'locked');
  res = await agent.pairWithCode({ code });
  assert.equal(res.body.code, 'pairing-closed');
});

let first; // the first PC paired with a code (cfg)

test('the right code pairs once: a token for this PC, stored only as a hash', async () => {
  const { code } = (await agent.admin('POST', '/admin/pairing', {})).body;
  const res = await agent.pairWithCode({ code: ` ${code.slice(0, 3)}-${code.slice(3)} `, name: 'FIRST-PC' });
  assert.equal(res.status, 200, JSON.stringify(res.body));
  assert.equal(res.body.ok, true);
  assert.equal(res.body.active, true);
  assert.equal(res.body.previous, null);
  assert.equal(res.body.agentId, agent.agentId);
  assert.ok(res.body.macName);
  assert.match(res.body.token, /^[A-Za-z0-9_][A-Za-z0-9_-]{31}$/);
  first = res.cfg;
  const st = await windowState();
  assert.equal(st.closedBecause, 'paired');
  assert.deepEqual(st.pairedPC, { id: first.clientId, name: 'FIRST-PC' });
  // Single use.
  assert.equal((await agent.pairWithCode({ code })).body.code, 'pairing-closed');
  // The token works.
  const devices = await agent.as(first, 'GET', '/devices');
  assert.equal(devices.status, 200);
  // Only its hash is on disk.
  const text = fs.readFileSync(path.join(agent.agentHome, 'clients.json'), 'utf8');
  assert.ok(!text.includes(res.body.token), 'the token itself is not stored');
  const db = JSON.parse(text);
  const rec = db.pcs.find((pc) => pc.id === first.clientId);
  assert.equal(rec.tokenHash, clients.hashToken(res.body.token));
  assert.equal(rec.via, 'code');
  assert.equal(db.active, first.clientId);
  // The 0.6 mirror names the active PC.
  const mirror = JSON.parse(fs.readFileSync(path.join(agent.agentHome, 'client.json'), 'utf8'));
  assert.deepEqual(Object.keys(mirror).sort(), ['id', 'name', 'pairedAt']);
  assert.equal(mirror.id, first.clientId);
});

test('the right code while another PC is connected: 409 in-use, the code still works, and force takes over', async () => {
  const s = await session(first);
  const { code } = (await agent.admin('POST', '/admin/pairing', {})).body;
  const second = { clientId: 'pc-second-0001', name: 'SECOND-PC' };
  let res = await agent.pairWithCode({ ...second, code });
  assert.equal(res.status, 409);
  assert.equal(res.body.code, 'in-use');
  assert.equal(res.body.by, 'FIRST-PC');
  let st = await windowState();
  assert.equal(st.open, true, 'the code is not used up');
  assert.equal(st.attemptsLeft, 3, 'no try is counted');
  res = await agent.pairWithCode({ ...second, code, force: true });
  assert.equal(res.status, 200, JSON.stringify(res.body));
  assert.equal(res.body.previous, 'FIRST-PC');
  const closed = await s.closed;
  assert.equal(closed.code, 4003);
  assert.equal(closed.reason, 'This Mac was paired with SECOND-PC');
  st = await windowState();
  assert.equal(st.closedBecause, 'paired');
  assert.equal(clients.pairedClient().id, second.clientId);
});

test('two PCs racing with one code: the first wins, the second gets pairing-closed', async () => {
  const { code } = (await agent.admin('POST', '/admin/pairing', {})).body;
  const [a, b] = await Promise.all([
    agent.pairWithCode({ clientId: 'pc-race-a-001', name: 'RACE-A', code }),
    agent.pairWithCode({ clientId: 'pc-race-b-001', name: 'RACE-B', code }),
  ]);
  const statuses = [a.status, b.status].sort();
  assert.deepEqual(statuses, [200, 403]);
  const loser = a.status === 403 ? a : b;
  assert.equal(loser.body.code, 'pairing-closed');
});

test('the admin API: loopback only, and only with the admin token', async () => {
  // Through the server, from 127.0.0.1: the token decides.
  let res = await api(agent.port, 'GET', '/admin/pcs');
  assert.equal(res.status, 401);
  res = await api(agent.port, 'GET', '/admin/pcs', { headers: { authorization: 'Bearer nope' } });
  assert.equal(res.status, 401);
  res = await api(agent.port, 'POST', '/admin/pairing', { headers: pcHeaders(first) });
  assert.equal(res.status, 401, 'a PC token is not the admin token');
  res = await agent.admin('GET', '/admin/pcs');
  assert.equal(res.status, 200);
  assert.ok(res.body.pcs.length >= 3);
  for (const pc of res.body.pcs) {
    assert.equal(typeof pc.active, 'boolean');
    assert.equal(typeof pc.connected, 'boolean');
    assert.ok(!('tokenHash' in pc) && !('prevTokenHash' in pc));
  }
  assert.equal((await agent.admin('GET', '/admin/nothing')).status, 404);
  assert.equal((await agent.admin('DELETE', '/admin/pcs/no-such-pc')).status, 404);

  // The handler itself, with a socket from elsewhere: refused even with the right token.
  const fakeRes = () => {
    const r = { status: null, body: null };
    r.writeHead = (status) => { r.status = status; };
    r.end = (text) => { r.body = JSON.parse(text); };
    return r;
  };
  for (const remoteAddress of ['10.0.0.5', '::ffff:192.168.1.20', undefined]) {
    const req = { method: 'GET', url: '/admin/pcs', socket: { remoteAddress }, headers: { authorization: `Bearer ${agent.adminToken}` } };
    const out = fakeRes();
    await admin.handle(req, out, { adminToken: agent.adminToken });
    assert.equal(out.status, 403, String(remoteAddress));
  }
  for (const remoteAddress of ['127.0.0.1', '::1', '::ffff:127.0.0.1']) {
    const req = { method: 'GET', url: '/admin/pcs', socket: { remoteAddress }, headers: { authorization: `Bearer ${agent.adminToken}` } };
    const out = fakeRes();
    await admin.handle(req, out, { adminToken: agent.adminToken });
    assert.equal(out.status, 200, remoteAddress);
  }
});

test('at most 16 paired PCs: the 17th is refused and the window stays open', async () => {
  for (let i = clients.list().length; i < clients.MAX_PCS; i++) {
    const res = await agent.pairWithCode({ clientId: `pc-many-${String(i).padStart(4, '0')}`, name: `MANY-${i}` });
    assert.equal(res.status, 200, JSON.stringify(res.body));
  }
  assert.equal(clients.list().length, 16);
  const { code } = (await agent.admin('POST', '/admin/pairing', {})).body;
  const res = await agent.pairWithCode({ clientId: 'pc-too-many-01', name: 'SEVENTEEN', code });
  assert.equal(res.status, 403);
  assert.equal(res.body.code, 'too-many-pcs');
  assert.equal((await windowState()).open, true);
  // A PC that is already paired can still pair again.
  const again = await agent.pairWithCode({ clientId: first.clientId, name: 'FIRST-PC', code });
  assert.equal(again.status, 200, JSON.stringify(again.body));
  assert.equal(clients.list().length, 16);
  await agent.admin('DELETE', '/admin/pairing');
});
