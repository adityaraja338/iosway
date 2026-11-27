import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import * as tar from 'tar';
import { IGNORE_ANYWHERE, IGNORE_AT_ROOT, globToRegExp, mapLimit, sha1, sha1File } from '../../src/common.js';
import { configDir } from './config.js';
import { request, requestJson } from './http.js';

export function findProjectRoot(start = process.cwd()) {
  let dir = path.resolve(start);
  while (true) {
    if (fs.existsSync(path.join(dir, 'package.json'))) return dir;
    const parent = path.dirname(dir);
    if (parent === dir) throw new Error('No package.json found here or in any parent folder. Run this inside your Expo project.');
    dir = parent;
  }
}

export function projectId(root) {
  const name = path.basename(root).replace(/[^A-Za-z0-9._-]/g, '-').slice(0, 60) || 'app';
  return `${name}-${sha1(path.resolve(root).toLowerCase()).slice(0, 8)}`;
}

// Prebuild mode (Continuous Native Generation): ios/ is generated on the Mac.
// Used when the project has no ios/ folder, or when ios/ is gitignored.
export function detectCng(root) {
  if (!fs.existsSync(path.join(root, 'ios'))) return true;
  try {
    const lines = fs.readFileSync(path.join(root, '.gitignore'), 'utf8').split(/\r?\n/).map((l) => l.trim());
    return lines.some((l) => ['ios', '/ios', 'ios/', '/ios/'].includes(l));
  } catch {
    return false;
  }
}

export function makeIgnore(root, { cng }) {
  const atRoot = new Set(IGNORE_AT_ROOT);
  if (cng) atRoot.add('ios');
  const patterns = [];
  const file = path.join(root, '.devbridgeignore');
  if (fs.existsSync(file)) {
    for (const raw of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
      const line = raw.trim();
      if (!line || line.startsWith('#')) continue;
      const glob = line.replace(/^\//, '').replace(/\/$/, '');
      patterns.push({ re: globToRegExp(glob), anchored: line.startsWith('/') || glob.includes('/') });
    }
  }
  return (rel, name) => {
    if (IGNORE_ANYWHERE.has(name)) return true;
    if (!rel.includes('/') && atRoot.has(name)) return true;
    return patterns.some(({ re, anchored }) => re.test(rel) || (!anchored && re.test(name)));
  };
}

export async function listFiles(root, ignore) {
  const files = [];
  const stack = [''];
  while (stack.length) {
    const rel = stack.pop();
    const entries = await fsp.readdir(rel ? path.join(root, rel) : root, { withFileTypes: true });
    for (const ent of entries) {
      const child = rel ? `${rel}/${ent.name}` : ent.name;
      if (ignore(child, ent.name)) continue;
      if (ent.isDirectory()) stack.push(child);
      else if (ent.isFile()) files.push(child);
    }
  }
  return files;
}

export async function syncProject(cfg, root, { cng, log = () => {} }) {
  const id = projectId(root);
  const files = await listFiles(root, makeIgnore(root, { cng }));

  // Hash cache lives outside the project so your repo stays clean.
  const cacheFile = path.join(configDir, 'cache', `${id}.json`);
  let cache = {};
  try {
    cache = JSON.parse(fs.readFileSync(cacheFile, 'utf8'));
  } catch {
    // first sync
  }
  const manifest = {};
  const nextCache = {};
  await mapLimit(files, 16, async (rel) => {
    const st = await fsp.stat(path.join(root, rel));
    const hit = cache[rel];
    const hash = hit && hit.size === st.size && hit.mtimeMs === st.mtimeMs ? hit.sha1 : await sha1File(path.join(root, rel));
    manifest[rel] = hash;
    nextCache[rel] = { size: st.size, mtimeMs: st.mtimeMs, sha1: hash };
  });
  fs.mkdirSync(path.dirname(cacheFile), { recursive: true });
  fs.writeFileSync(cacheFile, JSON.stringify(nextCache));

  const answer = await requestJson(cfg, 'POST', '/sync/manifest', { json: { project: id, files: manifest } });
  // Only files from the manifest are sent, whatever the agent asks for, so a path
  // like "../x" or "C:\x" can't take a file from outside the project.
  const need = answer.need.filter((rel) => Object.hasOwn(manifest, rel));
  const { deleted } = answer;
  if (need.length) {
    log(`Uploading ${need.length} changed file${need.length === 1 ? '' : 's'}`);
    const stream = tar.c({ gzip: true, cwd: root, portable: true }, need);
    const res = await request(cfg, 'POST', `/sync/upload?project=${encodeURIComponent(id)}`, {
      body: stream,
      headers: { 'content-type': 'application/gzip' },
    });
    const chunks = [];
    for await (const c of res) chunks.push(c);
    if (res.statusCode >= 400) {
      const body = Buffer.concat(chunks).toString();
      throw new Error(`Upload failed: ${JSON.parse(body || '{}').error || res.statusCode}`);
    }
  }
  return { id, total: files.length, uploaded: need.length, deleted };
}
