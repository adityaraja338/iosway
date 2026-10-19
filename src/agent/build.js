import crypto from 'node:crypto';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { LOCKFILES, sha1File } from '../common.js';
import { agentEnv, runOk } from './exec.js';

// Installs JS dependencies on the Mac, only when the lockfile changed.
export async function ensureDeps(src, state, { onLine }) {
  const lock = LOCKFILES.find(([file]) => fs.existsSync(path.join(src, file)));
  const lockFile = lock ? lock[0] : 'package.json';
  const hash = await sha1File(path.join(src, lockFile));
  if (state.lockHash === hash && fs.existsSync(path.join(src, 'node_modules'))) return false;
  const [cmd, ...args] = lock ? lock[1] : ['npm', 'install'];
  await runOk(cmd, args, { cwd: src, env: agentEnv({ CI: '1' }), onLine });
  state.lockHash = hash;
  return true;
}

// Hash of everything that affects the native binary. Uses Expo's own
// @expo/fingerprint from the project when available.
export async function fingerprint(src, { cng }) {
  try {
    const req = createRequire(path.join(src, 'package.json'));
    const mod = req('@expo/fingerprint');
    const create = mod.createFingerprintAsync || mod.default?.createFingerprintAsync;
    const options = { platforms: ['ios'] };
    // In prebuild mode, ios/ is generated on the Mac and must not change the hash.
    if (cng) options.ignorePaths = ['ios/**', 'android/**'];
    const result = await create(src, options);
    if (result?.hash) return { hash: result.hash, source: '@expo/fingerprint' };
  } catch {
    // fall through to the simple fingerprint
  }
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
  for (const dir of dirs) hashDir(hash, src, dir);
  return { hash: hash.digest('hex'), source: 'fallback' };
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

export async function buildIos({ src, derived, cng, clean, onLine, onStep }) {
  const ios = path.join(src, 'ios');
  if (cng) {
    onStep('Running expo prebuild');
    const args = ['expo', 'prebuild', '--platform', 'ios', '--no-install'];
    if (clean) args.push('--clean');
    await runOk('npx', args, { cwd: src, env: agentEnv({ CI: '1' }), onLine });
  } else if (!fs.existsSync(ios)) {
    throw new Error('This project has no ios/ folder. Remove it from .gitignore rules or let devbridge run prebuild.');
  }

  onStep('Installing CocoaPods');
  await runOk('pod', ['install'], { cwd: ios, onLine });

  const workspace = fs.readdirSync(ios).find((f) => f.endsWith('.xcworkspace'));
  if (!workspace) throw new Error('No .xcworkspace found in ios/ after pod install.');
  const scheme = path.basename(workspace, '.xcworkspace');
  if (clean) fs.rmSync(derived, { recursive: true, force: true });

  onStep(`Compiling with xcodebuild (scheme ${scheme})`);
  const arch = process.arch === 'arm64' ? 'arm64' : 'x86_64';
  await runOk('xcodebuild', [
    '-workspace', path.join(ios, workspace),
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
  ], {
    cwd: src,
    // Don't bundle JS into the app and don't start a Metro on the Mac:
    // the app loads JS from Metro on the Windows PC.
    env: agentEnv({ SKIP_BUNDLING: '1', RCT_NO_LAUNCH_PACKAGER: '1' }),
    onLine,
  });

  const products = path.join(derived, 'Build', 'Products', 'Debug-iphonesimulator');
  const apps = fs.readdirSync(products).filter((f) => f.endsWith('.app'));
  const app = apps.find((f) => f === `${scheme}.app`) || apps[0];
  if (!app) throw new Error(`Build finished but no .app was found in ${products}`);
  return path.join(products, app);
}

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

export async function readAppMeta(appPath) {
  const { stdout } = await runOk('plutil', ['-convert', 'json', '-o', '-', path.join(appPath, 'Info.plist')], { capture: true });
  const info = JSON.parse(stdout.toString());
  const schemes = (info.CFBundleURLTypes || []).flatMap((t) => t.CFBundleURLSchemes || []);
  return {
    bundleId: info.CFBundleIdentifier,
    executable: info.CFBundleExecutable,
    // expo-dev-client registers an "exp+<slug>" scheme.
    devClientScheme: schemes.find((s) => s.startsWith('exp+')) || null,
  };
}
