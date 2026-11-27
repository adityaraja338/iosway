#!/usr/bin/env node
// Prints what the Node client's sync sees, so the Rust core's golden test
// (crates/core/tests/golden.rs) can check it gets exactly the same.
//
//   node scripts/client-golden.mjs <root> [--from <subdir>] [--cache <file>] [--write-cache <file>]
//     {version, protocol, projectId, root, cng, files: {rel: sha1}, mtimeMs: {rel: n},
//      ignored: [rel...], cacheHits?: [rel...]}
//     root is findProjectRoot(<subdir> or <root>). --cache reports which files the
//     given hash cache hits (syncProject's test); --write-cache writes the cache
//     syncProject would.
//   node scripts/client-golden.mjs --globs     stdin [[glob, path], ...]  ->  [bool, ...]
//   node scripts/client-golden.mjs --ids       stdin [dir, ...]  ->  [{root, projectId, cng}, ...]
//   node scripts/client-golden.mjs --untar <file.tgz> <dest>   extracts as the agent does
import fs from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import { pipeline } from 'node:stream/promises';
import * as tar from 'tar';
import { PROTOCOL, VERSION, globToRegExp, mapLimit, sha1File } from '../src/common.js';
import { detectCng, findProjectRoot, listFiles, makeIgnore, projectId } from '../test/client/sync.js';

const args = process.argv.slice(2);
const flag = (name) => {
  const i = args.indexOf(name);
  return i === -1 ? undefined : args[i + 1];
};
const readStdin = async () => {
  const chunks = [];
  for await (const c of process.stdin) chunks.push(c);
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
};
const print = (v) => process.stdout.write(JSON.stringify(v));

if (args[0] === '--globs') {
  const pairs = await readStdin();
  print(pairs.map(([glob, p]) => globToRegExp(glob).test(p)));
} else if (args[0] === '--ids') {
  const dirs = await readStdin();
  print(dirs.map((d) => {
    const root = findProjectRoot(d);
    return { root, projectId: projectId(root), cng: detectCng(root) };
  }));
} else if (args[0] === '--untar') {
  // The agent's syncUpload: tar.x({ cwd, strict: true }) fed the request body.
  fs.mkdirSync(args[2], { recursive: true });
  await pipeline(fs.createReadStream(args[1]), tar.x({ cwd: args[2], strict: true }));
} else {
  const root = findProjectRoot(flag('--from') ?? args[0]);
  const cng = detectCng(root);
  const keep = makeIgnore(root, { cng });
  const ignored = [];
  const files = await listFiles(root, (rel, name) => {
    const skip = keep(rel, name);
    if (skip) ignored.push(rel);
    return skip;
  });
  // The same stat and hash as syncProject (which also reads the cache first).
  const cacheFile = flag('--cache');
  let cache = {};
  if (cacheFile) {
    try { cache = JSON.parse(fs.readFileSync(cacheFile, 'utf8')); } catch { /* none */ }
  }
  const hashes = {};
  const mtimeMs = {};
  const nextCache = {};
  const cacheHits = [];
  await mapLimit(files, 16, async (rel) => {
    const st = await fsp.stat(path.join(root, rel));
    const hit = cache[rel];
    if (hit && hit.size === st.size && hit.mtimeMs === st.mtimeMs) cacheHits.push(rel);
    const hash = await sha1File(path.join(root, rel));
    hashes[rel] = hash;
    mtimeMs[rel] = st.mtimeMs;
    nextCache[rel] = { size: st.size, mtimeMs: st.mtimeMs, sha1: hash };
  });
  const writeCache = flag('--write-cache');
  if (writeCache) fs.writeFileSync(writeCache, JSON.stringify(nextCache));
  const out = { version: VERSION, protocol: PROTOCOL, projectId: projectId(root), root, cng, files: hashes, mtimeMs, ignored: ignored.sort() };
  if (cacheFile) out.cacheHits = cacheHits.sort();
  print(out);
}
