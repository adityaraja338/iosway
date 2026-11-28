import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { rawRequest, startTestAgent } from './helpers/agent.js';

let agent;
before(async () => { agent = await startTestAgent(); });
after(() => agent?.stop());

test('/health advertises the doctor route', async () => {
  const res = await rawRequest(agent.port, 'GET', '/health');
  assert.deepEqual(JSON.parse(res.body).features, ['doctor']);
});

test('GET /doctor without a token is refused', async () => {
  const res = await rawRequest(agent.port, 'GET', '/doctor');
  assert.equal(res.status, 401);
});

test('GET /doctor gives the host checks in their public shape', async () => {
  const { cfg } = await agent.pairWithCode();
  const res = await agent.as(cfg, 'GET', '/doctor');
  assert.equal(res.status, 200);
  assert.ok(Array.isArray(res.body.checks) && res.body.checks.length > 0);
  for (const c of res.body.checks) {
    assert.deepEqual(Object.keys(c).sort(), ['detail', 'fix', 'id', 'manual', 'status', 'title']);
    assert.ok(['ok', 'warn', 'fail', 'skipped'].includes(c.status), c.status);
  }
});

// GET /logs drops simctl's noise before the app's lines (server.js logNoise).
test('the log stream drops the getpwuid_r and "Filtering the log data" lines only', async () => {
  const { logNoise } = await import('../src/agent/server.js');
  assert.equal(logNoise('getpwuid_r did not find a match for uid 501'), true);
  assert.equal(logNoise('Filtering the log data using "process == "MyApp""'), true);
  for (const line of [
    'Timestamp               Ty Process[PID:TID]',
    '2026-11-28 12:00:01.000 Df MyApp[4242:1001] getpwuid_r did not find a match for uid 501',
    'Filtering',
    '',
  ]) assert.equal(logNoise(line), false, line);
});
