import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { startTestAgent } from './helpers/agent.js';

let agent;
let cfg;
before(async () => {
  agent = await startTestAgent();
  cfg = await agent.pair();
});
after(() => agent?.stop());

function sync(root) {
  const { detectCng, syncProject } = agent.client.sync;
  return syncProject(cfg, root, { cng: detectCng(root) });
}

// A CNG project with the folders a real one has locally but that must stay on the PC.
function cngProjectWithClutter(as) {
  const root = agent.copyFixture('expo-cng', as);
  fs.mkdirSync(path.join(root, 'node_modules', 'left-pad'), { recursive: true });
  fs.writeFileSync(path.join(root, 'node_modules', 'left-pad', 'index.js'), 'module.exports = 1;\n');
  fs.mkdirSync(path.join(root, 'ios'), { recursive: true });
  fs.writeFileSync(path.join(root, 'ios', 'Podfile'), '# generated locally\n');
  fs.writeFileSync(path.join(root, '.gitignore'), 'node_modules\n/ios\n');
  return root;
}

test('the first sync uploads every project file', async () => {
  const root = agent.copyFixture('expo-cng', 'first-sync');
  const r = await sync(root);
  assert.equal(r.uploaded, r.total);
  for (const f of ['package.json', 'app.json', 'package-lock.json', 'App.js', 'index.js']) {
    assert.equal(
      fs.readFileSync(path.join(agent.projectSrc(r.id), f), 'utf8'),
      fs.readFileSync(path.join(root, f), 'utf8'),
      `${f} on the agent matches the PC`,
    );
  }
});

test('a second sync with no changes uploads nothing', async () => {
  const root = agent.copyFixture('expo-cng', 'second-sync');
  await sync(root);
  const r = await sync(root);
  assert.equal(r.uploaded, 0);
  assert.equal(r.deleted, 0);
});

test('a changed file is the only one uploaded', async () => {
  const root = agent.copyFixture('expo-cng', 'changed-sync');
  await sync(root);
  fs.appendFileSync(path.join(root, 'App.js'), '// edited\n');
  const r = await sync(root);
  assert.equal(r.uploaded, 1);
  assert.match(fs.readFileSync(path.join(agent.projectSrc(r.id), 'App.js'), 'utf8'), /edited/);
});

test('a deleted file is removed on the agent', async () => {
  const root = agent.copyFixture('expo-cng', 'deleted-sync');
  await sync(root);
  fs.rmSync(path.join(root, 'App.js'));
  const r = await sync(root);
  assert.equal(r.deleted, 1);
  assert.equal(fs.existsSync(path.join(agent.projectSrc(r.id), 'App.js')), false);
});

test('node_modules and, in prebuild mode, ios/ are not uploaded', async () => {
  const root = cngProjectWithClutter('ignored-sync');
  const r = await sync(root);
  const src = agent.projectSrc(r.id);
  assert.equal(fs.existsSync(path.join(src, 'node_modules')), false);
  assert.equal(fs.existsSync(path.join(src, 'ios')), false);
  assert.equal(fs.existsSync(path.join(src, '.gitignore')), true);
});

test('a committed ios/ folder is uploaded, node_modules still is not', async () => {
  const root = agent.copyFixture('expo-synced-ios');
  fs.mkdirSync(path.join(root, 'node_modules', 'left-pad'), { recursive: true });
  fs.writeFileSync(path.join(root, 'node_modules', 'left-pad', 'index.js'), 'module.exports = 1;\n');
  assert.equal(agent.client.sync.detectCng(root), false);
  const r = await sync(root);
  const src = agent.projectSrc(r.id);
  assert.equal(fs.existsSync(path.join(src, 'ios', 'Podfile')), true);
  assert.equal(fs.existsSync(path.join(src, 'ios', 'DevbridgeSynced.xcworkspace', 'contents.xcworkspacedata')), true);
  assert.equal(fs.existsSync(path.join(src, 'node_modules')), false);
});
