import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import { fixturesDir, runEvents, startDeadMetro, startTestAgent } from './helpers/agent.js';

let agent;
let cfg;
let metro;
let pickRecipe;
let kit;
let expo;
let LOCKFILES;
before(async () => {
  agent = await startTestAgent();
  cfg = await agent.pair();
  metro = await startDeadMetro();
  // Imported after startTestAgent: the agent modules read the fake-tool env once.
  ({ pickRecipe } = await import('../src/agent/recipes/index.js'));
  kit = await import('../src/agent/recipes/kit.js');
  expo = await import('../src/agent/recipes/expo.js');
  ({ LOCKFILES } = await import('../src/common.js'));
});
after(async () => {
  await metro?.stop();
  await agent?.stop();
});

// The fallback fingerprint as build.js computed it before recipes. Build caches
// are keyed on it, so kit.hashPaths must give the same bytes.
function oldFallbackHash(src, { cng }) {
  const hash = crypto.createHash('sha1');
  const files = [
    'package.json', ...LOCKFILES.map(([f]) => f), 'app.json', 'app.config.js',
    'app.config.ts', 'app.config.mjs', 'app.config.cjs', 'eas.json',
  ];
  for (const f of files) {
    const p = path.join(src, f);
    if (fs.existsSync(p)) hash.update(`${f}\0`).update(fs.readFileSync(p));
  }
  const dirs = ['plugins', ...(cng ? [] : ['ios'])];
  for (const dir of dirs) oldHashDir(hash, src, dir);
  return hash.digest('hex');
}

function oldHashDir(hash, root, rel) {
  const abs = path.join(root, rel);
  if (!fs.existsSync(abs)) return;
  for (const ent of fs.readdirSync(abs, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    if (['Pods', 'build', 'node_modules', 'xcuserdata'].includes(ent.name)) continue;
    const child = `${rel}/${ent.name}`;
    if (ent.isDirectory()) oldHashDir(hash, root, child);
    else if (ent.isFile()) hash.update(`${child}\0`).update(fs.readFileSync(path.join(root, child)));
  }
}

describe('pickRecipe', () => {
  test('detects Expo on both fixtures', () => {
    for (const name of ['expo-cng', 'expo-synced-ios']) {
      assert.equal(pickRecipe(path.join(fixturesDir, name)).id, 'expo', name);
    }
  });

  test('a project without expo gets an error naming the frameworks and CONTRIBUTING.md', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-norecipe-'));
    try {
      fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ dependencies: { react: '19.1.0' } }));
      assert.throws(() => pickRecipe(dir), (err) => /Expo/.test(err.message) && /CONTRIBUTING\.md/.test(err.message));
      fs.rmSync(path.join(dir, 'package.json'));
      assert.throws(() => pickRecipe(dir), /CONTRIBUTING\.md/, 'an empty folder too');
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  test('an explicit id picks that recipe, an unknown one throws', () => {
    assert.equal(pickRecipe(path.join(fixturesDir, 'expo-cng'), 'expo').id, 'expo');
    assert.throws(() => pickRecipe(path.join(fixturesDir, 'expo-cng'), 'nope'), /Unknown recipe "nope"\. Available: expo/);
  });
});

describe('fingerprint fallback', () => {
  test('kit.hashPaths matches the old fallback hash, so existing caches still hit', () => {
    for (const [name, cng] of [['expo-synced-ios', false], ['expo-synced-ios', true], ['expo-cng', true]]) {
      const src = path.join(fixturesDir, name);
      const files = [
        'package.json', ...LOCKFILES.map(([f]) => f), 'app.json', 'app.config.js',
        'app.config.ts', 'app.config.mjs', 'app.config.cjs', 'eas.json',
      ];
      const dirs = ['plugins', ...(cng ? [] : ['ios'])];
      assert.equal(kit.hashPaths(src, { files, dirs }), oldFallbackHash(src, { cng }), `${name} cng=${cng}`);
    }
  });

  test('the Expo recipe falls back to the same hash without @expo/fingerprint', async () => {
    const src = path.join(fixturesDir, 'expo-synced-ios');
    for (const cng of [false, true]) {
      const fp = await expo.fingerprint({ src, options: { cng } });
      assert.deepEqual(fp, { hash: oldFallbackHash(src, { cng }), source: 'fallback' });
    }
  });
});

describe('POST /run with a recipe id', () => {
  test('an unknown recipe is a 400 and leaves the agent free for the next run', async () => {
    const root = agent.copyFixture('expo-cng', 'expo-cng-recipe');
    const { detectCng, syncProject } = agent.client.sync;
    const cng = detectCng(root);
    const { id } = await syncProject(cfg, root, { cng });

    await assert.rejects(
      runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng, recipe: 'nope' }),
      /answered 400: .*Unknown recipe/,
    );

    const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng, recipe: 'expo' });
    const done = events.find((e) => e.t === 'done');
    assert.equal(done?.ok, true, done?.error);
    assert.ok(events.some((e) => e.t === 'info' && e.msg === 'Expo project'));
    assert.ok(events.some((e) => e.t === 'info' && e.msg.includes(encodeURIComponent(metro.url))), 'devServerUrl reaches the dev client');
  });
});

// expo.launch's Metro warning in its three wordings (docs/protocol.md, "Tunnel
// mode"). No exp+ scheme in meta, so launch skips the openurl and its wait.
describe('the Metro warning: tunnel, no tunnel, direct', () => {
  async function launchWarnings(devServerUrl, tunnel) {
    const warns = [];
    const launched = [];
    const ctx = {
      options: { devServerUrl },
      sim: { launch: async (udid, bundleId) => launched.push([udid, bundleId]), openUrl: async () => assert.fail('no openurl without exp+') },
      info: () => {},
      warn: (msg) => warns.push(msg),
      ...(tunnel === undefined ? {} : { tunnel }),
    };
    await expo.launch(ctx, { udid: 'UDID', meta: { bundleId: 'com.test.app', urlSchemes: [] } });
    assert.deepEqual(launched, [['UDID', 'com.test.app']]);
    return warns.filter((w) => !w.includes('expo-dev-client'));
  }
  const listeningOn = (port) => ({ listening: (p) => p === port });
  // A port nothing listens on: refused at once on 127.0.0.1 and ::1.
  async function closedPort() {
    const s = net.createServer();
    s.listen(0, '127.0.0.1');
    await once(s, 'listening');
    const { port } = s.address();
    await new Promise((r) => s.close(r));
    return port;
  }

  test('tunnel up: Metro on the PC didn\'t answer through the tunnel', async () => {
    const port = Number(new URL(metro.url).port);
    for (const url of [`http://localhost:${port}`, metro.url]) {
      const warns = await launchWarnings(url, listeningOn(port));
      assert.deepEqual(warns, ['Metro on the PC didn\'t answer through the tunnel (HTTP 503). Is "npx expo start" running on the PC?'], url);
    }
  });

  test('a localhost URL with no tunnel on its port: run ios again, or devbridge tunnel', async () => {
    const port = await closedPort();
    const want = [`No tunnel from the PC for port ${port}. Run devbridge run ios again, or devbridge tunnel to check it.`];
    assert.deepEqual(await launchWarnings(`http://localhost:${port}`, listeningOn(port + 1)), want);
    // Without ctx.tunnel the recipe asks tunnel.js, where no PC has this port.
    assert.deepEqual(await launchWarnings(`http://localhost:${port}`), want);
  });

  test('direct mode names the firewall', async () => {
    const port = new URL(metro.url).port;
    assert.deepEqual(await launchWarnings(metro.url, listeningOn(-1)), [
      `The Mac can't reach Metro at ${metro.url} (HTTP 503). Is "npx expo start" running, and is port ${port} allowed through your computer's firewall?`,
    ]);
    assert.match(expo.metroWarning('http://192.168.1.5:8081', 'EHOSTUNREACH', listeningOn(8081)), /Local Network/);
  });

  test('no warning when Metro answers through localhost', async () => {
    const server = http.createServer((req, res) => res.end(req.url === '/status' ? 'packager-status:running' : ''));
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    try {
      const { port } = server.address();
      assert.deepEqual(await launchWarnings(`http://127.0.0.1:${port}`, listeningOn(port)), []);
    } finally {
      await new Promise((r) => { server.closeAllConnections(); server.close(r); });
    }
  });
});
