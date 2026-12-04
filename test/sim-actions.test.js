import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { fixturesDir, startTestAgent } from './helpers/agent.js';

// POST /sim grant, GET /crashes and the agent action log (M5 round 1).

const UDID = 'AAAAAAAA-0000-4000-8000-000000000001'; // the fake's iPhone 17 Pro
const BUNDLE = 'com.iosway.test.cng';
let agent;
let cfg;

before(async () => {
  agent = await startTestAgent({ env: { IOSWAY_CRASH_DIR: `${fixturesDir}/crashes` } });
  cfg = await agent.pair();
  const { saveState } = await import('../src/agent/state.js');
  saveState('ran', { manifest: {}, pending: [], lockHash: null, lastRun: { udid: UDID, bundleId: BUNDLE, executable: 'cng', at: Date.now() } });
});
after(() => agent?.stop());

// The host's console lines while fn runs.
async function logged(fn) {
  const lines = [];
  const orig = console.log;
  console.log = (...a) => { lines.push(a.join(' ')); };
  try { await fn(); } finally { console.log = orig; }
  return lines;
}

test('grant runs simctl privacy grant <service> <bundle>', async () => {
  agent.resetFakeCalls();
  const res = await agent.as(cfg, 'POST', '/sim', { json: { action: 'grant', value: 'camera', project: 'ran' } });
  assert.equal(res.status, 200, JSON.stringify(res.body));
  assert.equal(res.body.ok, true);
  const call = agent.fakeCalls().find((c) => c.cmd === 'xcrun' && c.args[1] === 'privacy');
  assert.deepEqual(call.args, ['simctl', 'privacy', UDID, 'grant', 'camera', BUNDLE]);
});

test('grant with an unknown service is 400', async () => {
  const res = await agent.as(cfg, 'POST', '/sim', { json: { action: 'grant', value: 'bluetooth', project: 'ran' } });
  assert.equal(res.status, 400);
  assert.match(res.body.error, /camera/);
});

test('grant before any run is 409 no-app', async () => {
  const res = await agent.as(cfg, 'POST', '/sim', { json: { action: 'grant', value: 'camera', project: 'never-ran' } });
  assert.equal(res.status, 409);
  assert.equal(res.body.code, 'no-app');
  assert.match(res.body.error, /Run the app first/);
});

test('push before any run is 409 no-app too', async () => {
  const res = await agent.as(cfg, 'POST', '/sim', { json: { action: 'push', project: 'never-ran' } });
  assert.equal(res.status, 409);
  assert.equal(res.body.code, 'no-app');
});

test('crashes returns the app\'s reports newest first', async () => {
  const res = await agent.as(cfg, 'GET', '/crashes?project=ran');
  assert.equal(res.status, 200, JSON.stringify(res.body));
  const { crashes } = res.body;
  assert.equal(crashes.length, 2);
  assert.deepEqual(crashes.map((c) => c.file), ['cng-2026-12-04-091002.ips', 'cng-2026-12-03-101542.ips']);
  assert.deepEqual(crashes[0], {
    file: 'cng-2026-12-04-091002.ips',
    time: '2026-12-04T09:10:02.000Z',
    exception: 'EXC_BAD_ACCESS (SIGSEGV)',
    reason: 'KERN_INVALID_ADDRESS at 0x0000000000000010',
    frames: ['objc_msgSend (libobjc.A.dylib)', '-[CNGViewController viewDidLoad] (cng.debug.dylib)', 'UIApplicationMain (UIKitCore)'],
  });
  const abort = crashes[1];
  assert.equal(abort.exception, 'EXC_CRASH (SIGABRT)');
  assert.equal(abort.reason, 'abort() called');
  assert.equal(abort.frames.length, 10);
  assert.equal(abort.frames[0], '__pthread_kill (libsystem_kernel.dylib)');
  assert.equal(abort.frames[3], 'cng.debug.dylib + 0x14000', 'no symbol: the image and offset');
});

test('since filters older reports; a bundleId overrides the project', async () => {
  const res = await agent.as(cfg, 'GET', `/crashes?project=ran&since=${encodeURIComponent('2026-12-04T00:00:00Z')}`);
  assert.deepEqual(res.body.crashes.map((c) => c.file), ['cng-2026-12-04-091002.ips']);
  const other = await agent.as(cfg, 'GET', '/crashes?bundleId=com.example.other');
  assert.deepEqual(other.body.crashes.map((c) => c.exception), ['EXC_BREAKPOINT (SIGTRAP)']);
  assert.equal((await agent.as(cfg, 'GET', '/crashes?project=ran&since=yesterday')).status, 400);
});

test('crashes before any run is 409 no-app', async () => {
  const res = await agent.as(cfg, 'GET', '/crashes?project=never-ran');
  assert.equal(res.status, 409);
  assert.equal(res.body.code, 'no-app');
});

test('a call marked x-iosway-caller: mcp is logged', async () => {
  const marked = await logged(() => agent.as(cfg, 'POST', '/sim', { json: { action: 'dark' }, headers: { 'x-iosway-caller': 'mcp' } }));
  assert.ok(marked.some((l) => /\/sim dark .* on iPhone .* \(agent\)/.test(l)), marked.join('\n'));
  const plain = await logged(() => agent.as(cfg, 'POST', '/sim', { json: { action: 'dark' } }));
  assert.ok(!plain.some((l) => /\(agent\)/.test(l)), plain.join('\n'));
});

test('the log never has the push payload', async () => {
  const lines = await logged(() => agent.as(cfg, 'POST', '/sim', {
    json: { action: 'push', project: 'ran', value: { aps: { alert: 'secret-code-123' } } },
    headers: { 'x-iosway-caller': 'mcp' },
  }));
  const line = lines.find((l) => /\/sim push/.test(l));
  assert.ok(line, lines.join('\n'));
  assert.ok(!line.includes('secret-code-123'));
  assert.match(line, new RegExp(`'${BUNDLE}' on iPhone 17 Pro \\(agent\\)`));
});
