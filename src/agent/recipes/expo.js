// Expo (dev builds with expo-dev-client). The reference recipe.
import fs from 'node:fs';
import path from 'node:path';
import { LOCKFILES } from '../../common.js';
import * as tunnelModule from '../tunnel.js';
import * as kit from './kit.js';

export const id = 'expo';
export const name = 'Expo';

export function detect(src) {
  return kit.packageDeps(src).has('expo');
}

export const deps = kit.installJsDeps;

// Runs in a fresh `node` so nothing is cached between runs: in the agent's own
// process, Node's module cache and expo-modules-autolinking's memo kept the old
// hash after a native module was added. argv: src, options as JSON.
const FINGERPRINT_SCRIPT = `
const path = require('node:path');
const [src, opts] = process.argv.slice(1);
const mod = require('node:module').createRequire(path.join(src, 'package.json'))('@expo/fingerprint');
const create = mod.createFingerprintAsync || mod.default?.createFingerprintAsync;
create(src, JSON.parse(opts)).then((r) => process.stdout.write(JSON.stringify({ hash: r?.hash })));
`;

// Hash of everything that affects the native binary. Uses Expo's own
// @expo/fingerprint from the project when available.
export async function fingerprint({ src, options: { cng } }) {
  const opts = { platforms: ['ios'] };
  // In prebuild mode, ios/ is generated on the Mac and must not change the hash.
  if (cng) opts.ignorePaths = ['ios/**', 'android/**'];
  try {
    const res = await kit.run(process.execPath, ['-e', FINGERPRINT_SCRIPT, src, JSON.stringify(opts)], { cwd: src, capture: true });
    const hash = res.code === 0 && JSON.parse(res.stdout.toString().trim().split('\n').at(-1)).hash;
    if (hash) return { hash, source: '@expo/fingerprint' };
  } catch {
    // fall through to the simple fingerprint
  }
  const hash = kit.hashPaths(src, {
    files: [
      'package.json', ...LOCKFILES.map(([f]) => f), 'app.json', 'app.config.js',
      'app.config.ts', 'app.config.mjs', 'app.config.cjs', 'eas.json',
    ],
    dirs: ['plugins', ...(cng ? [] : ['ios'])],
  });
  return { hash, source: 'fallback' };
}

export async function build({ src, derived, options: { cng, clean }, onLine, step }) {
  const ios = path.join(src, 'ios');
  if (cng) {
    step('Running expo prebuild');
    const args = ['expo', 'prebuild', '--platform', 'ios', '--no-install'];
    if (clean) args.push('--clean');
    await kit.runOk('npx', args, { cwd: src, env: kit.agentEnv({ CI: '1' }), onLine });
  } else if (!fs.existsSync(ios)) {
    throw new Error('This project has no ios/ folder. Remove it from .gitignore rules or let simcast run prebuild.');
  }

  step('Installing CocoaPods');
  await kit.podInstall(ios, { onLine });

  const { workspace, scheme } = kit.findWorkspace(ios);
  step(`Compiling with xcodebuild (scheme ${scheme})`);
  return kit.xcodebuild({
    src, workspace, scheme, derived, clean, onLine,
    // Don't bundle JS into the app and don't start a Metro on the Mac:
    // the app loads JS from Metro on the Windows PC.
    env: { SKIP_BUNDLING: '1', RCT_NO_LAUNCH_PACKAGER: '1' },
  });
}

// How long the dev client gets between "simctl launch" and the openurl. Opening
// the URL tears down the JS runtime the launch started; doing it while that
// runtime is still starting shows a red "[runtime not ready]: React Native Runtime
// is shutting down" toast for a few seconds (seen on iOS 27). A guess, not
// measured: it should outlast the launcher's start-up on a normal Mac.
export const LAUNCH_SETTLE_MS = 1500;

// The warning when the agent's own Metro check fails, worded for how the PC
// reaches the Mac (docs/protocol.md, "Tunnel mode"):
//   tunnel up          a loopback URL whose port the PC's tunnel listens on
//   no tunnel          http://localhost:<p> with no tunnel listening on p
//   direct             anything else: the PC's own address (0.6 and --direct)
export function metroWarning(devServerUrl, error, tunnel) {
  const url = URL.canParse(devServerUrl) ? new URL(devServerUrl) : null;
  const port = url ? url.port || (url.protocol === 'https:' ? '443' : '80') : '8081';
  const host = url?.hostname.replace(/^\[|\]$/g, '').toLowerCase();
  const loopback = ['localhost', '127.0.0.1', '::1'].includes(host);
  if (loopback && tunnel?.listening(Number(port))) {
    return `Metro on the PC didn't answer through the tunnel (${error}). Is "npx expo start" running on the PC?`;
  }
  if (host === 'localhost') {
    return `No tunnel from the PC for port ${port}. Run simcast run ios again, or simcast tunnel to check it.`;
  }
  // EHOSTUNREACH is macOS's Local Network privacy blocking this agent (the
  // simulator's apps may still get through); Windows Firewall times out instead.
  return String(error).includes('EHOSTUNREACH')
    ? `The Mac can't reach Metro at ${devServerUrl} (${error}): macOS keeps the agent off your network. On the Mac, turn on node in System Settings › Privacy & Security › Local Network, then run: simcast-host install`
    : `The Mac can't reach Metro at ${devServerUrl} (${error}). Is "npx expo start" running, and is port ${port} allowed through your computer's firewall?`;
}

// ctx.tunnel ({ listening(port) }) comes from the agent; tunnel.js itself when
// the caller leaves it out.
export async function launch({ options: { devServerUrl }, sim, info, warn, tunnel = tunnelModule }, { udid, meta }) {
  if (devServerUrl) {
    const metro = await kit.metroRunning(devServerUrl);
    if (!metro.ok) warn(metroWarning(devServerUrl, metro.error, tunnel));
  }
  // expo-dev-client registers an "exp+<slug>" scheme.
  const devClientScheme = meta.urlSchemes.find((s) => s.startsWith('exp+'));
  if (devClientScheme && devServerUrl) {
    const url = `${devClientScheme}://expo-development-client/?url=${encodeURIComponent(devServerUrl)}`;
    // Approved first, or iOS asks "Open in <app>?" the first time and nothing
    // happens until someone taps Open. A failure only means it may ask.
    await sim.approveScheme(udid, devClientScheme, meta.bundleId);
    await sim.launch(udid, meta.bundleId);
    await new Promise((resolve) => setTimeout(resolve, LAUNCH_SETTLE_MS));
    await sim.openUrl(udid, url);
    info(`Opened ${url}`);
  } else {
    // A debug build without expo-dev-client asks React Native's default bundle
    // location, localhost:8081 on the Mac; the tunnel or --direct is elsewhere.
    if (!devClientScheme && devServerUrl && URL.canParse(devServerUrl)) {
      const url = new URL(devServerUrl);
      const hostPort = `${url.hostname}:${url.port || (url.protocol === 'https:' ? '443' : '80')}`;
      await sim.setJsLocation(udid, meta.bundleId, hostPort);
      info(`expo-dev-client isn't installed; the app loads JS from ${hostPort}`);
    }
    await sim.launch(udid, meta.bundleId);
  }
}
