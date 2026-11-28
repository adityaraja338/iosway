// Building blocks for recipes. Most recipes should be a few calls to these.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { LOCKFILES, sha1File } from '../../common.js';
import { agentEnv, run, runOk } from '../exec.js';

export { agentEnv, run, runOk };

export function readJson(file) {
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

// Names of everything in package.json's dependencies and devDependencies.
export function packageDeps(src) {
  const file = path.join(src, 'package.json');
  if (!fs.existsSync(file)) return new Set();
  try {
    const pkg = readJson(file);
    return new Set([...Object.keys(pkg.dependencies || {}), ...Object.keys(pkg.devDependencies || {})]);
  } catch {
    return new Set();
  }
}

// Installs JS dependencies on the Mac, only when the lockfile changed.
export async function installJsDeps({ src, state, onLine }) {
  const lock = LOCKFILES.find(([file]) => fs.existsSync(path.join(src, file)));
  const lockFile = lock ? lock[0] : 'package.json';
  const hash = await sha1File(path.join(src, lockFile));
  if (state.lockHash === hash && fs.existsSync(path.join(src, 'node_modules'))) return false;
  const [cmd, ...args] = lock ? lock[1] : ['npm', 'install'];
  await runOk(cmd, args, { cwd: src, env: agentEnv({ CI: '1' }), onLine });
  state.lockHash = hash;
  return true;
}

// SHA-1 over the given files (paths relative to src, missing ones skipped) and
// then the given folders, walked in sorted order. Don't change the order or the
// separators: build caches are keyed on this hash.
export function hashPaths(src, { files = [], dirs = [] } = {}) {
  const hash = crypto.createHash('sha1');
  for (const f of files) {
    const p = path.join(src, f);
    if (fs.existsSync(p)) hash.update(`${f}\0`).update(fs.readFileSync(p));
  }
  for (const dir of dirs) hashDir(hash, src, dir);
  return hash.digest('hex');
}

function hashDir(hash, root, rel) {
  const abs = path.join(root, rel);
  if (!fs.existsSync(abs)) return;
  for (const ent of fs.readdirSync(abs, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    if (['Pods', 'build', 'node_modules', 'xcuserdata'].includes(ent.name)) continue;
    const child = `${rel}/${ent.name}`;
    if (ent.isDirectory()) hashDir(hash, root, child);
    else if (ent.isFile()) hash.update(`${child}\0`).update(fs.readFileSync(path.join(root, child)));
  }
}

export async function podInstall(iosDir, { onLine }) {
  await runOk('pod', ['install'], { cwd: iosDir, onLine });
}

export function findWorkspace(iosDir) {
  const workspace = fs.readdirSync(iosDir).find((f) => f.endsWith('.xcworkspace'));
  if (!workspace) throw new Error('No .xcworkspace found in ios/ after pod install.');
  return { workspace: path.join(iosDir, workspace), scheme: path.basename(workspace, '.xcworkspace') };
}

// Debug build for the simulator. Returns the path of the built .app.
export async function xcodebuild({ src, workspace, scheme, derived, clean = false, env = {}, onLine }) {
  if (clean) fs.rmSync(derived, { recursive: true, force: true });
  const arch = process.arch === 'arm64' ? 'arm64' : 'x86_64';
  await runOk('xcodebuild', [
    '-workspace', workspace,
    '-scheme', scheme,
    '-configuration', 'Debug',
    '-sdk', 'iphonesimulator',
    '-destination', 'generic/platform=iOS Simulator',
    '-derivedDataPath', derived,
    `ARCHS=${arch}`,
    'ONLY_ACTIVE_ARCH=NO',
    // Saves time and disk on a small Mac; you don't need Xcode's index here.
    'COMPILER_INDEX_STORE_ENABLE=NO',
    'build',
  ], { cwd: src, env: agentEnv(env), onLine });

  const products = path.join(derived, 'Build', 'Products', 'Debug-iphonesimulator');
  const apps = fs.readdirSync(products).filter((f) => f.endsWith('.app'));
  const app = apps.find((f) => f === `${scheme}.app`) || apps[0];
  if (!app) throw new Error(`Build finished but no .app was found in ${products}`);
  return path.join(products, app);
}

export async function readAppMeta(appPath) {
  const { stdout } = await runOk('plutil', ['-convert', 'json', '-o', '-', path.join(appPath, 'Info.plist')], { capture: true });
  const info = JSON.parse(stdout.toString());
  return {
    bundleId: info.CFBundleIdentifier,
    executable: info.CFBundleExecutable,
    urlSchemes: (info.CFBundleURLTypes || []).flatMap((t) => t.CFBundleURLSchemes || []),
  };
}

// Fetches url from the Mac's side: { ok, status, body } (the first 200
// characters), or { ok: false, error } when nothing answers.
export async function probe(url, timeoutMs = 3000) {
  try {
    const res = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
    const text = await res.text();
    return { ok: res.ok, status: res.status, body: text.slice(0, 200) };
  } catch (err) {
    return { ok: false, error: err.cause?.code || err.message };
  }
}

// Whether a Metro dev server answers at url (from the Mac's side).
export async function metroRunning(url) {
  const status = await probe(`${url}/status`);
  if (status.ok && status.body.includes('running')) return { ok: true };
  return { ok: false, error: status.error || `HTTP ${status.status}` };
}
