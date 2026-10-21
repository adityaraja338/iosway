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

test('sync uploads only files from its manifest, whatever the agent asks for', async () => {
  const http = await import('node:http');
  const tar = await import('tar');
  const root = agent.copyFixture('expo-cng', 'only-manifest');
  const outside = path.join(path.dirname(root), 'secret.txt');
  fs.writeFileSync(outside, 'secret');
  let uploaded = null;
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => {
      res.setHeader('content-type', 'application/json');
      if (req.url.startsWith('/sync/manifest')) {
        res.end(JSON.stringify({ need: ['package.json', '../secret.txt', outside, 'missing.js'], deleted: 0 }));
      } else {
        uploaded = Buffer.concat(chunks);
        res.end(JSON.stringify({ ok: true }));
      }
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const rogue = { ...cfg, host: '127.0.0.1', port: server.address().port };
    const r = await agent.client.sync.syncProject(rogue, root, { cng: true });
    assert.equal(r.uploaded, 1);
    const names = [];
    await new Promise((resolve, reject) => {
      const parser = new tar.Parser({ onReadEntry: (e) => { names.push(e.path); e.resume(); } });
      parser.on('end', resolve).on('error', reject).end(uploaded);
    });
    assert.deepEqual(names, ['package.json']);
  } finally {
    server.close();
  }
});
