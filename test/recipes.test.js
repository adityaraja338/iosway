import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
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
      runEvents(agent.client, cfg, { project: id, metroUrl: metro.url, cng, recipe: 'nope' }),
      /answered 400: .*Unknown recipe/,
    );

    const events = await runEvents(agent.client, cfg, { project: id, devServerUrl: metro.url, cng, recipe: 'expo' });
    const done = events.find((e) => e.t === 'done');
    assert.equal(done?.ok, true, done?.error);
    assert.ok(events.some((e) => e.t === 'info' && e.msg === 'Expo project'));
    assert.ok(events.some((e) => e.t === 'info' && e.msg.includes(encodeURIComponent(metro.url))), 'devServerUrl reaches the dev client');
  });
});
