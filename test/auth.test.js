import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { rawRequest, startTestAgent } from './helpers/agent.js';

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
