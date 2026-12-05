// Keep-awake: a PC session, a sync and a build each hold the Mac awake through
// one (fake) `caffeinate -i -w <agent pid>`, which ends a grace period after the
// last hold is released.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import WebSocket from 'ws';
import { inOrder, label, runEvents, startDeadMetro, startTestAgent } from './helpers/agent.js';

const GRACE_MS = 300;
const stateDir = fs.mkdtempSync(path.join(os.tmpdir(), 'iosway-awake-'));
const stateFile = path.join(stateDir, 'fake-state.json');
// Read by the agent and the fakes; must be set before the agent is imported.
process.env.IOSWAY_AWAKE_GRACE_MS = String(GRACE_MS);
process.env.IOSWAY_FAKE_STATE = stateFile;
process.env.IOSWAY_FAKE_CAFFEINATE_MAX_MS = '30000';
process.env.IOSWAY_AWAKE_RESPAWN_MS = '100';

let agent;
let cfg;
let metro;
let awake;
before(async () => {
  agent = await startTestAgent();
  cfg = await agent.pair();
  metro = await startDeadMetro();
  awake = await import('../src/agent/awake.js');
});
after(async () => {
  await waitFor(() => liveCaffeinates().length === 0, 'caffeinate to end').catch(() => {});
  await metro?.stop();
  await agent?.stop();
  fs.rmSync(stateDir, { recursive: true, force: true, maxRetries: 5 });
});

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitFor(fn, what, timeout = 5000) {
  const end = Date.now() + timeout;
  for (;;) {
    if (await fn()) return;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(25);
  }
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === 'EPERM';
  }
}

// Fake caffeinates still running (a killed one can stay listed on Windows).
function liveCaffeinates() {
  let state = {};
  try { state = JSON.parse(fs.readFileSync(stateFile, 'utf8')); } catch { /* not written yet */ }
  return (state.caffeinate || []).filter((c) => alive(c.pid));
}

const caffeinateCalls = () => agent.fakeCalls().filter((c) => c.cmd === 'caffeinate');
const info = () => agent.client.http.requestJson(cfg, 'GET', '/info');
// The agent's status file, or {} while it isn't written yet (or is mid-write).
function status() {
  try {
    return JSON.parse(fs.readFileSync(path.join(agent.agentHome, 'agent-status.json'), 'utf8'));
  } catch {
    return {};
  }
}

// A /session control connection, the way the Windows CLI opens one.
async function openSession() {
  const ws = new WebSocket(`ws://127.0.0.1:${cfg.port}/session`, { headers: agent.client.http.agentHeaders(cfg), perMessageDeflate: false });
  await once(ws, 'open');
  return ws;
}
async function closeSession(ws) {
  ws.close();
  await once(ws, 'close');
}

async function waitAsleep() {
  await waitFor(async () => !(await info()).awake.held, '/info awake.held false');
  // held goes false at release, but caffeinate lives on through the grace period
  // (and a fresh one may not have registered in the fake state yet), so wait it out.
  await sleep(GRACE_MS + 200);
  await waitFor(() => liveCaffeinates().length === 0, 'caffeinate to end');
}

function sync(root) {
  const { detectCng, syncProject } = agent.client.sync;
  return syncProject(cfg, root, { cng: detectCng(root) });
}

describe('sessions', () => {
  let ws;

  test('/info reports awake, not held before anything happens', async () => {
    assert.deepEqual((await info()).awake, { held: false, reasons: [], since: null });
  });

  test('opening a session starts caffeinate -i -w <agent pid>', async () => {
    agent.resetFakeCalls();
    ws = await openSession();
    await waitFor(() => liveCaffeinates().length === 1, 'a live caffeinate');
    const calls = caffeinateCalls();
    assert.equal(calls.length, 1);
    assert.deepEqual(calls[0].args, ['-i', '-w', String(process.pid)]);
    const a = (await info()).awake;
    assert.equal(a.held, true);
    assert.deepEqual(a.reasons, ['pc']);
    assert.ok(!Number.isNaN(Date.parse(a.since)), `since: ${a.since}`);
  });

  test('the status file has connected and awake', async () => {
    await waitFor(() => status().connected?.length && status().awake?.held, 'status file to update');
    assert.ok(status().connected.every((name) => typeof name === 'string'));
    assert.deepEqual(status().awake.reasons, ['pc']);
  });

  test('a new session during the grace period reuses the same caffeinate', async () => {
    const [first] = liveCaffeinates();
    await closeSession(ws);
    await waitFor(() => !awake.awakeStatus().held, 'hold released'); // /info is slower than the grace
    ws = await openSession();
    await sleep(GRACE_MS * 2);
    assert.equal(caffeinateCalls().length, 1, 'no second caffeinate');
    assert.deepEqual(liveCaffeinates().map((c) => c.pid), [first.pid], 'the first one is still running');
  });

  test('closing the last session ends caffeinate after the grace period', async () => {
    await closeSession(ws);
    assert.equal(liveCaffeinates().length, 1, 'still running right after the close');
    await waitAsleep();
    await waitFor(() => status().connected?.length === 0 && status().awake?.held === false, 'status file to update');
  });
});

describe('caffeinate dying', () => {
  test('a caffeinate killed while a session is open is started again', async () => {
    const ws = await openSession();
    await waitFor(() => liveCaffeinates().length === 1, 'a live caffeinate');
    agent.resetFakeCalls();
    const [first] = liveCaffeinates();
    process.kill(first.pid);
    await waitFor(() => caffeinateCalls().length === 1, 'a new caffeinate spawn');
    await waitFor(() => liveCaffeinates().some((c) => c.pid !== first.pid), 'the new caffeinate running');
    assert.deepEqual(caffeinateCalls()[0].args, ['-i', '-w', String(process.pid)]);
    await closeSession(ws);
    await waitAsleep();
  });
});

describe('sync and run', () => {
  let root;
  let id;
  before(async () => {
    root = agent.copyFixture('expo-cng', 'awake-run');
    ({ id } = await sync(root));
    await waitAsleep();
  });

  test('a run holds the Mac awake for its build and releases it after', async () => {
    agent.resetFakeCalls();
    const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng: true });
    const done = events.find((e) => e.t === 'done');
    assert.equal(done?.ok, true, done?.error);
    const labels = agent.fakeCalls().map(label);
    assert.equal(caffeinateCalls().length, 1);
    assert.ok(inOrder(labels, ['caffeinate -i', 'xcodebuild']), `calls were:\n${labels.join('\n')}`);
    await waitFor(() => status().busy === null, 'busy cleared in the status file');
    await waitAsleep();
  });

  test('while a session is open, a run starts no second caffeinate', async () => {
    const ws = await openSession();
    await waitFor(() => liveCaffeinates().length === 1, 'a live caffeinate');
    agent.resetFakeCalls();
    const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng: true, rebuild: true });
    assert.equal(events.find((e) => e.t === 'done')?.ok, true);
    assert.equal(caffeinateCalls().length, 0);
    assert.deepEqual((await info()).awake.reasons, ['pc'], 'build released, pc still held');
    await closeSession(ws);
    await waitAsleep();
  });

  test('a failed run leaves the Mac free and asleep-able', async () => {
    process.env.IOSWAY_FAKE_FAIL = 'xcodebuild';
    try {
      const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng: true, rebuild: true });
      assert.equal(events.find((e) => e.t === 'done')?.ok, false);
    } finally {
      delete process.env.IOSWAY_FAKE_FAIL;
    }
    const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng: true });
    const done = events.find((e) => e.t === 'done');
    assert.equal(done?.ok, true, done?.error);
    await waitAsleep();
  });

  test('a rejected sync manifest releases busy', async () => {
    await assert.rejects(
      agent.client.http.requestJson(cfg, 'POST', '/sync/manifest', { json: { project: id, files: { '../escape': 'x' } } }),
      /Unsafe path/,
    );
    const r = await sync(root);
    assert.equal(typeof r.id, 'string');
    await waitAsleep();
  });
});

describe('hold and release', () => {
  test('release is idempotent and holds with the same reason are counted', () => {
    const a = awake.hold('test');
    const b = awake.hold('test');
    a();
    a();
    assert.deepEqual(awake.awakeStatus().reasons, ['test'], 'b still holds');
    b();
    b();
    assert.equal(awake.awakeStatus().held, false);
    assert.equal(awake.awakeStatus().since, null);
  });
});
