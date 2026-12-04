import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { agentEnv, run, runOk } from './exec.js';
import { CRASH_DIR } from './paths.js';

function runtimeLabel(id) {
  const m = /SimRuntime\.([A-Za-z]+)-(\d+)-(\d+)(?:-(\d+))?$/.exec(id);
  return m ? `${m[1]} ${m[2]}.${m[3]}${m[4] ? `.${m[4]}` : ''}` : id;
}

function runtimeRank(id) {
  const m = /-(\d+)-(\d+)(?:-(\d+))?$/.exec(id);
  return m ? Number(m[1]) * 10000 + Number(m[2]) * 100 + Number(m[3] || 0) : 0;
}

export async function listDevices({ all = false } = {}) {
  const { stdout } = await runOk('xcrun', ['simctl', 'list', 'devices', 'available', '-j'], { capture: true });
  const data = JSON.parse(stdout.toString());
  const devices = [];
  for (const [runtime, list] of Object.entries(data.devices || {})) {
    if (!all && !/SimRuntime\.iOS-/.test(runtime)) continue;
    for (const d of list) {
      if (d.isAvailable === false) continue;
      devices.push({ udid: d.udid, name: d.name, state: d.state, runtime: runtimeLabel(runtime), rank: runtimeRank(runtime) });
    }
  }
  devices.sort((a, b) => b.rank - a.rank || a.name.localeCompare(b.name));
  return devices;
}

// Accepts a UDID, an exact name, or part of a name. Defaults to a booted
// device, then the newest iPhone.
export async function resolveDevice(query) {
  const devices = await listDevices();
  if (!devices.length) {
    throw new Error('No iOS simulators are available. Add an iOS runtime in Xcode > Settings > Components.');
  }
  if (query) {
    const q = query.toLowerCase();
    const hit = devices.find((d) => d.udid.toLowerCase() === q)
      || devices.find((d) => d.name.toLowerCase() === q)
      || devices.find((d) => d.name.toLowerCase().includes(q));
    if (!hit) throw new Error(`No simulator matches "${query}". Run "iosway devices" to list them.`);
    return hit;
  }
  return devices.find((d) => d.state === 'Booted') || devices.find((d) => /^iPhone/.test(d.name)) || devices[0];
}

export async function boot(udid) {
  const res = await run('xcrun', ['simctl', 'boot', udid]);
  if (res.code !== 0 && !res.tail.join('\n').includes('Booted')) {
    const err = new Error(`Could not boot simulator ${udid}`);
    err.tail = res.tail;
    throw err;
  }
  await runOk('xcrun', ['simctl', 'bootstatus', udid, '-b']);
}

// Xcode 27 replaced Simulator.app with Device Hub (com.apple.dt.Devices).
export async function showUI() {
  for (const args of [['-b', 'com.apple.dt.Devices'], ['-a', 'Simulator']]) {
    const res = await run('open', args);
    if (res.code === 0) return true;
  }
  return false;
}

export const shutdown = (udid) => run('xcrun', ['simctl', 'shutdown', udid]);
export async function erase(udid) {
  await shutdown(udid);
  await runOk('xcrun', ['simctl', 'erase', udid]);
}
export const install = (udid, appPath) => runOk('xcrun', ['simctl', 'install', udid, appPath]);
export const terminate = (udid, bundleId) => run('xcrun', ['simctl', 'terminate', udid, bundleId]);
// A React Native app builds its accessibility tree (what /ui reads) only when
// this is on as it starts; switched on before every launch.
export const enableAccessibility = (udid) => run('xcrun', [
  'simctl', 'spawn', udid, 'defaults', 'write', 'com.apple.Accessibility', 'ApplicationAccessibilityEnabled', '-bool', 'true',
]);
// expo-dev-menu (expo-dev-client) covers the app at launch with its menu
// (EXDevMenuShowsAtLaunch defaults to true on iOS) and, the first time, an
// onboarding sheet. Both off in the app's defaults (the same route as
// RCT_jsLocation below), so the app itself is what's on screen.
export async function quietDevMenu(udid, bundleId) {
  for (const [key, value] of [['EXDevMenuShowsAtLaunch', 'false'], ['EXDevMenuIsOnboardingFinished', 'true']]) {
    await run('xcrun', ['simctl', 'spawn', udid, 'defaults', 'write', bundleId, key, '-bool', value]);
  }
}
export async function launch(udid, bundleId) {
  await enableAccessibility(udid);
  await quietDevMenu(udid, bundleId);
  return runOk('xcrun', ['simctl', 'launch', udid, bundleId]);
}
export const openUrl = (udid, url) => runOk('xcrun', ['simctl', 'openurl', udid, url]);
// iOS asks "Open in <app>?" the first time a scheme is opened on a device, and
// waits for a tap. Its answers live in this preference (key "<opener>--><scheme>",
// value the app's bundle id); writing it first means it never asks.
export const approveScheme = (udid, scheme, bundleId) => run('xcrun', [
  'simctl', 'spawn', udid, 'defaults', 'write', 'com.apple.launchservices.schemeapproval',
  `com.apple.CoreSimulator.CoreSimulatorBridge-->${scheme}`, '-string', bundleId,
]);
// Where a React Native debug build without expo-dev-client loads its JS from
// ("host:port"): RCTBundleURLProvider reads RCT_jsLocation from the app's defaults.
export const setJsLocation = (udid, bundleId, hostPort) => run('xcrun', [
  'simctl', 'spawn', udid, 'defaults', 'write', bundleId, 'RCT_jsLocation', hostPort,
]);
export const appearance = (udid, mode) => runOk('xcrun', ['simctl', 'ui', udid, 'appearance', mode]);
export const setLocation = (udid, latLon) => runOk('xcrun', ['simctl', 'location', udid, 'set', latLon]);
export const clearLocation = (udid) => runOk('xcrun', ['simctl', 'location', udid, 'clear']);

export async function push(udid, bundleId, payload) {
  const file = path.join(os.tmpdir(), `iosway-push-${Date.now()}.json`);
  fs.writeFileSync(file, JSON.stringify(payload));
  try {
    await runOk('xcrun', ['simctl', 'push', udid, bundleId, file]);
  } finally {
    fs.rmSync(file, { force: true });
  }
}

// The simulator's pasteboard, as text.
export async function pasteboard(udid) {
  const { stdout } = await runOk('xcrun', ['simctl', 'pbpaste', udid], { capture: true });
  return stdout.toString('utf8');
}

export function setPasteboard(udid, text) {
  return new Promise((resolve, reject) => {
    const child = spawn('xcrun', ['simctl', 'pbcopy', udid], { env: agentEnv(), stdio: ['pipe', 'ignore', 'pipe'] });
    let err = '';
    child.stderr.on('data', (d) => { err += d; });
    child.on('error', reject);
    child.on('close', (code) => (code === 0 ? resolve() : reject(new Error(`simctl pbcopy failed: ${err.trim() || `code ${code}`}`))));
    child.stdin.end(text, 'utf8');
  });
}

// A PNG of the screen; with `width`, scaled to that many pixels wide (height follows).
export async function screenshot(udid, width = null) {
  const file = path.join(os.tmpdir(), `iosway-shot-${Date.now()}.png`);
  try {
    await runOk('xcrun', ['simctl', 'io', udid, 'screenshot', '--type=png', file]);
    if (width) await runOk('sips', ['--resampleWidth', String(width), file]);
    return fs.readFileSync(file);
  } finally {
    fs.rmSync(file, { force: true });
  }
}

// What `simctl privacy grant` takes.
export const PRIVACY_SERVICES = ['all', 'calendar', 'contacts', 'location', 'location-always', 'photos', 'photos-add',
  'media-library', 'microphone', 'motion', 'reminders', 'siri', 'camera'];
export const grant = (udid, service, bundleId) => runOk('xcrun', ['simctl', 'privacy', udid, 'grant', service, bundleId]);

// "2026-12-04 09:10:02.00 +0000" (an .ips header's timestamp) -> a Date.
const ipsTime = (t) => new Date(String(t).replace(' ', 'T').replace(/ ([+-]\d\d)(\d\d)$/, '$1:$2'));

// One .ips report (a JSON header line, then a JSON body) -> a short summary:
// the exception, a reason, and the crashed thread's top 10 frames.
function summarise(file, header, body) {
  const ex = body.exception || {};
  const reason = ex.subtype ?? Object.values(body.asi || {}).flat()[0] ?? body.termination?.indicator ?? null;
  const thread = body.threads?.[body.faultingThread] ?? body.threads?.find((t) => t.triggered);
  const images = body.usedImages || [];
  const frames = (thread?.frames || []).slice(0, 10).map((f) => {
    const image = images[f.imageIndex]?.name ?? '?';
    return f.symbol ? `${f.symbol} (${image})` : `${image} + 0x${Number(f.imageOffset).toString(16)}`;
  });
  return {
    file,
    time: ipsTime(header.timestamp).toISOString(),
    exception: ex.type ? `${ex.type}${ex.signal ? ` (${ex.signal})` : ''}` : null,
    reason: reason == null ? null : String(reason),
    frames,
  };
}

// The app's crash reports in CRASH_DIR, newest first: those whose header names
// `bundleId`, from `since` (a Date) on, at most `max`.
// ponytail: reads every .ips header each call; the folder is small (macOS trims it).
export function listCrashes(bundleId, { since = null, max = 5 } = {}) {
  let names;
  try { names = fs.readdirSync(CRASH_DIR).filter((n) => n.endsWith('.ips')); } catch { return []; }
  const out = [];
  for (const name of names) {
    try {
      const text = fs.readFileSync(path.join(CRASH_DIR, name), 'utf8');
      const nl = text.indexOf('\n');
      const header = JSON.parse(text.slice(0, nl));
      if (header.bundleID !== bundleId) continue;
      if (since && ipsTime(header.timestamp) < since) continue;
      out.push(summarise(name, header, JSON.parse(text.slice(nl + 1))));
    } catch { /* not a report we can read */ }
  }
  return out.sort((a, b) => b.time.localeCompare(a.time)).slice(0, max);
}
