import fs from 'node:fs';
import path from 'node:path';

// Built .app files, keyed by the recipe's fingerprint hash.
export function cachedApp(buildsDir, hash) {
  const dir = path.join(buildsDir, hash);
  if (!fs.existsSync(dir)) return null;
  const app = fs.readdirSync(dir).find((f) => f.endsWith('.app'));
  return app ? path.join(dir, app) : null;
}

export function cacheApp(appPath, buildsDir, hash, keep = 3) {
  const dir = path.join(buildsDir, hash);
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
  const dest = path.join(dir, path.basename(appPath));
  fs.cpSync(appPath, dest, { recursive: true, verbatimSymlinks: true });
  const old = fs.readdirSync(buildsDir)
    .map((name) => ({ name, mtime: fs.statSync(path.join(buildsDir, name)).mtimeMs }))
    .sort((a, b) => b.mtime - a.mtime)
    .slice(keep);
  for (const { name } of old) fs.rmSync(path.join(buildsDir, name), { recursive: true, force: true });
  return dest;
}
