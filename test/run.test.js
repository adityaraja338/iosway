import assert from 'node:assert/strict';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import { inOrder, label, runEvents, startDeadMetro, startTestAgent } from './helpers/agent.js';

const IPHONE = 'AAAAAAAA-0000-4000-8000-000000000001'; // newest iPhone in test/fakes/simulators.json

let agent;
let cfg;
let metro;
before(async () => {
  agent = await startTestAgent();
  cfg = await agent.pair();
  metro = await startDeadMetro();
});
after(async () => {
  await metro?.stop();
  await agent?.stop();
});

// Syncs a fixture copy and runs it, the way "iosway run ios" does.
async function syncAndRun(root, extra = {}) {
  const { detectCng, syncProject } = agent.client.sync;
  const cng = detectCng(root);
  const { id } = await syncProject(cfg, root, { cng });
  agent.resetFakeCalls();
  const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng, ...extra });
  return { id, events, calls: agent.fakeCalls(), done: events.find((e) => e.t === 'done') };
}

const labels = (calls) => calls.map(label);

describe('expo-cng: first run', () => {
  let first;
  before(async () => { first = await syncAndRun(agent.copyFixture('expo-cng')); });

  test('finishes with done.ok and a log file', () => {
    assert.equal(first.done?.ok, true, first.done?.error);
    assert.ok(first.done.logFile);
    assert.equal(first.events.at(-1).t, 'done', 'done is the last event');
  });

  test('reports steps in order: simulator, deps, fingerprint, build, install, launch', () => {
    const steps = first.events.filter((e) => e.t === 'step').map((e) => e.msg);
    const wanted = [/simulator/i, /dependencies/i, /fingerprint/i, /prebuild/i, /cocoapods/i, /xcodebuild/i, /install/i, /launch/i];
    assert.ok(inOrder(steps, wanted, (msg, re) => re.test(msg)), `steps were:\n${steps.join('\n')}`);
  });

  test('calls the Mac tools in order: boot, deps, prebuild, pods, xcodebuild, install, open', () => {
    const wanted = ['simctl list', 'simctl boot', 'simctl bootstatus', 'npm ci', 'npx expo prebuild', 'pod install', 'xcodebuild', 'simctl install', 'simctl launch', 'simctl openurl'];
    assert.ok(inOrder(labels(first.calls), wanted), `calls were:\n${labels(first.calls).join('\n')}`);
  });

  test('boots and installs on the newest iPhone', () => {
    const boot = first.calls.find((c) => label(c) === 'simctl boot');
    const install = first.calls.find((c) => label(c) === 'simctl install');
    assert.equal(boot.args[2], IPHONE);
    assert.equal(install.args[2], IPHONE);
    assert.match(install.args[3], /IoswayCng\.app$/);
  });

  test('opens the dev client with the exp+<slug> scheme and the Metro URL', async () => {
    // Imported here, not at the top: agent modules read their data folder when
    // loaded, and startTestAgent points it at a temp folder first.
    const { LAUNCH_SETTLE_MS } = await import('../src/agent/recipes/expo.js');
    const open = first.calls.find((c) => label(c) === 'simctl openurl');
    assert.deepEqual(open.args.slice(2), [IPHONE, `exp+iosway-cng://expo-development-client/?url=${encodeURIComponent(metro.url)}`]);
    // The scheme approved first, so iOS doesn't ask "Open in <app>?" for the URL.
    const approve = first.calls.find((c) => label(c) === 'simctl spawn');
    assert.deepEqual(approve.args.slice(2), [IPHONE, 'defaults', 'write', 'com.apple.launchservices.schemeapproval',
      'com.apple.CoreSimulator.CoreSimulatorBridge-->exp+iosway-cng', '-string', 'com.iosway.test.cng']);
    const launch = first.calls.find((c) => label(c) === 'simctl launch');
    assert.ok(launch, 'the app is launched before the URL is opened');
    assert.deepEqual(launch.args.slice(2, 3), [IPHONE]);
    assert.ok(inOrder(labels(first.calls), ['simctl spawn', 'simctl launch', 'simctl openurl']));
    // ...and given time to start its JS runtime, which the URL tears down (else a
    // red "React Native Runtime is shutting down" toast).
    assert.ok(open.at - launch.at >= LAUNCH_SETTLE_MS, `openurl came ${open.at - launch.at} ms after launch`);
  });

  test('turns the dev menu at launch and its onboarding off in the app\'s defaults before launching', () => {
    const launchAt = first.calls.findIndex((c) => label(c) === 'simctl launch');
    for (const [key, value] of [['EXDevMenuShowsAtLaunch', 'false'], ['EXDevMenuIsOnboardingFinished', 'true']]) {
      const at = first.calls.findIndex((c) => c.args.includes(key));
      assert.ok(at >= 0, `no ${key} write`);
      assert.deepEqual(first.calls[at].args, ['simctl', 'spawn', IPHONE, 'defaults', 'write', 'com.iosway.test.cng', key, '-bool', value]);
      assert.ok(at < launchAt, `${key} written after launch`);
    }
  });

  test('builds the prebuilt workspace for the simulator', () => {
    const xb = first.calls.find((c) => c.cmd === 'xcodebuild');
    const arg = (name) => xb.args[xb.args.indexOf(name) + 1];
    assert.equal(path.basename(arg('-workspace')), 'IoswayCng.xcworkspace');
    assert.equal(arg('-scheme'), 'IoswayCng');
    assert.equal(arg('-sdk'), 'iphonesimulator');
  });

  test('an unreachable Metro is only a warning', () => {
    const warns = first.events.filter((e) => e.t === 'warn').map((e) => e.msg);
    assert.ok(warns.some((m) => m.includes(metro.url)), `warnings were: ${JSON.stringify(warns)}`);
    // It names the port to open in the firewall.
    const port = new URL(metro.url).port;
    assert.ok(warns.some((m) => m.includes(`is port ${port} allowed through your computer's firewall`)), `warnings were: ${JSON.stringify(warns)}`);
    assert.equal(first.done.ok, true);
  });
});

describe('expo-cng: later runs', () => {
  let root;
  before(async () => {
    root = agent.copyFixture('expo-cng', 'expo-cng-again');
    const { done } = await syncAndRun(root);
    assert.equal(done?.ok, true, done?.error);
  });

  test('a second run reuses the cached build', async () => {
    const { done, calls } = await syncAndRun(root);
    assert.equal(done?.ok, true, done?.error);
    const l = labels(calls);
    assert.equal(l.includes('xcodebuild'), false, `calls were:\n${l.join('\n')}`);
    assert.equal(l.includes('npx expo prebuild'), false);
    assert.equal(l.includes('npm ci'), false, 'dependencies unchanged');
    assert.ok(inOrder(l, ['simctl install', 'simctl openurl']));
  });

  test('rebuild: true runs xcodebuild again', async () => {
    const { done, calls } = await syncAndRun(root, { rebuild: true });
    assert.equal(done?.ok, true, done?.error);
    assert.ok(labels(calls).includes('xcodebuild'));
  });

  test('a failing xcodebuild ends with done.ok false and the error', async () => {
    process.env.IOSWAY_FAKE_FAIL = 'xcodebuild';
    try {
      const { done, calls } = await syncAndRun(root, { rebuild: true });
      assert.equal(done?.ok, false);
      assert.match(done.error, /xcodebuild/);
      assert.ok(done.tail.some((l) => l.includes('fake xcodebuild was told to fail')), `tail: ${JSON.stringify(done.tail)}`);
      assert.equal(labels(calls).includes('simctl install'), false, 'nothing is installed after a failed build');
    } finally {
      delete process.env.IOSWAY_FAKE_FAIL;
    }
  });

  test('the agent accepts a new run after a failed one', async () => {
    const { done } = await syncAndRun(root);
    assert.equal(done?.ok, true, done?.error);
  });
});

describe('expo-synced-ios', () => {
  let run;
  before(async () => { run = await syncAndRun(agent.copyFixture('expo-synced-ios')); });

  test('builds and launches without prebuild', () => {
    assert.equal(run.done?.ok, true, run.done?.error);
    const l = labels(run.calls);
    assert.equal(l.some((c) => c.startsWith('npx')), false, `calls were:\n${l.join('\n')}`);
    assert.ok(inOrder(l, ['pod install', 'xcodebuild', 'simctl install', 'simctl openurl']));
  });

  test('uses the committed workspace and runs pod install inside ios/', () => {
    const pod = run.calls.find((c) => label(c) === 'pod install');
    assert.equal(path.basename(pod.cwd), 'ios');
    const xb = run.calls.find((c) => c.cmd === 'xcodebuild');
    assert.equal(path.basename(xb.args[xb.args.indexOf('-workspace') + 1]), 'IoswaySynced.xcworkspace');
  });
});
