// What `devbridge-host setup` and `doctor` look at. Each check only probes the
// Mac; it never changes anything. A fix is data (the commands to run and
// whether they need sudo), and setup.js decides whether to run it.
//
// A check: { id, title, in: ['setup','doctor'], needs: [ids], level: 'fail'|'warn',
//   check(ctx) -> { ok, detail, data?, status? }   (status overrides the level when not ok)
//   manual?: string | (ctx, result) -> string       what the user has to do by hand
//   fix?: { sudo, slow?, confirm?, what, commands(ctx, result) -> [[cmd, ...args] | step] | null } }
//   A step is { text, run: async () => exitCode }: work done in-process (a checked
//   download), shown as `text`.
// `ctx.results` holds the results so far by id, so a check can use an earlier one's data.
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { VERSION } from '../common.js';
import { run } from './exec.js';
import { readAgentConfigSafe, saveAgentConfig } from './state.js';
import { hostAppRunning } from './live.js';
import { developerDir, freeDiskGB, macosVersion, probe } from './macinfo.js';
import { BREW_LABELS, HOST_BIN, HOST_NAMES, LAUNCH_AGENTS_DIR, LEGACY_LABEL, LOG_FILE, brewPlist, installedViaBrew, isBrewLabel, isMac, uid } from './paths.js';
import { agentHealth as health, agentPort, readStatus } from './runtime.js';
import { listDevices } from './sim.js';

const AGENT_BIN = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'bin', 'devbridge-host.js');
const MIN_MACOS = 14;
const MIN_NODE = 20;
const LOW_DISK_GB = 25;

// ---- small probes -------------------------------------------------------------

// Exit code and output of a command; 127 when it isn't installed.
async function tryRun(cmd, args) {
  try {
    const r = await run(cmd, args, { capture: true });
    return { code: r.code, out: r.stdout.toString().trim(), tail: r.tail };
  } catch {
    return { code: 127, out: '', tail: [] };
  }
}

const brewPresent = async () => (await tryRun('brew', ['--version'])).code === 0;
const IDB_FORMULA = 'facebook/fb/idb-companion';
// Apple silicon only: facebook/idb publishes no Intel build outside Homebrew.
const IDB_URL = 'https://github.com/facebook/idb/releases/download/v1.7.8/idb-companion.macos-arm64.tar.gz';
const NO_BREW_INTEL = 'idb_companion has no download for Intel Macs. Install Homebrew, then run devbridge-host setup again: https://brew.sh';

// Adds a folder to agent.json extraPath, which agentEnv() puts on every tool's PATH.
function addExtraPath(dir) {
  const cfg = readAgentConfigSafe();
  const list = [].concat(cfg.extraPath || []);
  if (!list.includes(dir)) saveAgentConfig({ ...cfg, extraPath: [...list, dir] });
}

// The idb_companion release tarball, checked against its .sha256 asset, unpacked into HOST_BIN.
async function downloadIdbCompanion() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-idb-'));
  const tgz = path.join(tmp, 'idb.tar.gz');
  const sum = path.join(tmp, 'idb.sha256');
  try {
    for (const [file, url] of [[tgz, IDB_URL], [sum, `${IDB_URL}.sha256`]]) {
      const r = await run('curl', ['-fsSL', '-o', file, url]);
      if (r.code !== 0) {
        console.log(`  Could not download ${url} (curl exited with ${r.code}).`);
        return r.code || 1;
      }
    }
    const want = fs.readFileSync(sum, 'utf8').trim().split(/\s+/)[0].toLowerCase();
    const got = crypto.createHash('sha256').update(fs.readFileSync(tgz)).digest('hex');
    if (want !== got) {
      console.log(`  The download's checksum (${got}) does not match the published one (${want}); nothing was installed.`);
      return 1;
    }
    const staging = `${HOST_BIN}.new`;
    fs.rmSync(staging, { recursive: true, force: true });
    fs.mkdirSync(staging, { recursive: true });
    const r = await run('tar', ['-xzf', tgz, '-C', staging]);
    if (r.code !== 0) {
      fs.rmSync(staging, { recursive: true, force: true });
      console.log(`  Could not unpack the download (tar exited with ${r.code}).`);
      return r.code;
    }
    // ponytail: HOST_BIN holds only idb_companion and its bundles, so it is replaced whole.
    fs.rmSync(HOST_BIN, { recursive: true, force: true });
    fs.renameSync(staging, HOST_BIN);
    addExtraPath(HOST_BIN);
    return 0;
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

// `gem install --user-install` puts pod in Gem.user_dir/bin; that folder goes on the agent's PATH.
async function addGemBin() {
  const r = await tryRun('ruby', ['-e', 'print Gem.user_dir']);
  if (r.code !== 0 || !r.out) {
    console.log("  Could not ask Ruby where it installs user gems (ruby -e 'print Gem.user_dir').");
    return r.code || 1;
  }
  addExtraPath(path.join(r.out, 'bin'));
  return 0;
}

async function simctlJson(kind) {
  const r = await tryRun('xcrun', ['simctl', 'list', kind, '-j']);
  if (r.code !== 0) return null;
  try {
    return JSON.parse(r.out)[kind] || null;
  } catch {
    return null;
  }
}

function compareVersions(a, b) {
  const pa = String(a || '').split(/[^\d]+/).filter(Boolean).map(Number);
  const pb = String(b || '').split(/[^\d]+/).filter(Boolean).map(Number);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] || 0) - (pb[i] || 0);
    if (d) return d;
  }
  return 0;
}

function xcodeAppVersion(app) {
  for (const file of ['version.plist', 'Info.plist']) {
    try {
      const xml = fs.readFileSync(path.join(app, 'Contents', file), 'utf8');
      const m = /<key>CFBundleShortVersionString<\/key>\s*<string>([^<]+)<\/string>/.exec(xml);
      if (m) return m[1];
    } catch { /* not readable: try the next one */ }
  }
  return /Xcode[-_ ]?(\d+(?:\.\d+)*)/i.exec(path.basename(app))?.[1] || null;
}

// Every Xcode on the Mac, newest first (Spotlight, then /Applications/Xcode*.app).
async function findXcodeApps() {
  const found = await probe('mdfind', ["kMDItemCFBundleIdentifier == 'com.apple.dt.Xcode'"]);
  let apps = (found || '').split('\n').map((s) => s.trim()).filter((s) => s.endsWith('.app'));
  if (!apps.length) {
    try {
      apps = fs.readdirSync('/Applications').filter((n) => /^Xcode.*\.app$/.test(n)).map((n) => `/Applications/${n}`);
    } catch {
      apps = [];
    }
  }
  const list = [...new Set(apps)].map((app, i) => ({ app, version: xcodeAppVersion(app), i }));
  list.sort((a, b) => compareVersions(b.version, a.version) || a.i - b.i);
  return list.map(({ app, version }) => ({ app, version }));
}

// launchctl print gui/<uid>/<label> answers 0 for a loaded job. (service.js has
// the same, as isLoaded(label); this copy keeps checks.js independent of it.)
async function launchdLoaded(label) {
  return (await tryRun('launchctl', ['print', `gui/${uid()}/${label}`])).code === 0;
}

// The brew service's label if launchd has it loaded (either name), else null.
async function loadedBrewLabel() {
  const loaded = await Promise.all(BREW_LABELS.map(launchdLoaded));
  return BREW_LABELS.find((_, i) => loaded[i]) || null;
}

const plistFile = (label) => path.join(LAUNCH_AGENTS_DIR, `${label}.plist`);
const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

// The newest non-Pro/Max iPhone the newest iOS runtime supports, e.g. "iPhone 17".
function pickIphone(types) {
  const iphones = types.map((t, i) => ({ ...t, i }))
    .filter((t) => /^iPhone\b/.test(t.name) && !/\b(Pro|Max)\b/.test(t.name) && (!t.productFamily || t.productFamily === 'iPhone'));
  const rank = (t) => {
    const m = /^iPhone (\d+)(\S*)/.exec(t.name);
    return [m ? Number(m[1]) : 0, m && !m[2] && !/\bPlus\b/.test(t.name) ? 1 : 0, t.i];
  };
  iphones.sort((a, b) => {
    const ra = rank(a), rb = rank(b);
    return rb[0] - ra[0] || rb[1] - ra[1] || rb[2] - ra[2];
  });
  return iphones[0] || null;
}

function iosRuntimes(runtimes) {
  return (runtimes || [])
    .filter((r) => (r.platform === 'iOS' || /SimRuntime\.iOS-/.test(r.identifier || '')) && r.isAvailable !== false)
    .sort((a, b) => compareVersions(b.version, a.version));
}

async function pmsetValue(key) {
  const out = await probe('pmset', ['-g']);
  const m = out && new RegExp(`^\\s*${key}\\s+(\\d+)`, 'm').exec(out);
  return m ? Number(m[1]) : null;
}

// ---- the checks -----------------------------------------------------------------

const BOTH = ['setup', 'doctor'];
const DOCTOR = ['doctor'];

export const CHECKS = [
  {
    id: 'macos',
    title: 'macOS',
    in: BOTH,
    needs: [],
    level: 'fail',
    async check() {
      if (!isMac()) return { ok: false, detail: `This is ${process.platform}, not a Mac.` };
      const v = await macosVersion();
      if (!v) return { ok: false, detail: 'Could not read the macOS version (sw_vers failed).' };
      if (compareVersions(v, String(MIN_MACOS)) < 0) return { ok: false, detail: `macOS ${v} is too old; Xcode needs macOS ${MIN_MACOS} or later.` };
      return { ok: true, detail: `macOS ${v}` };
    },
    manual: `Update macOS to version ${MIN_MACOS} or later in System Settings > General > Software Update.`,
  },
  {
    id: 'node',
    title: 'Node.js',
    in: BOTH,
    needs: [],
    level: 'fail',
    async check() {
      const major = Number(process.versions.node.split('.')[0]);
      if (major < MIN_NODE) return { ok: false, detail: `Node ${process.versions.node} is too old; devbridge-host needs Node ${MIN_NODE} or later.` };
      return { ok: true, detail: `Node ${process.versions.node}` };
    },
    manual: 'Update Node: brew upgrade node',
  },
  {
    id: 'xcode-app',
    title: 'Xcode',
    in: BOTH,
    needs: ['macos'],
    level: 'fail',
    async check() {
      const apps = await findXcodeApps();
      if (!apps.length) return { ok: false, detail: 'Xcode is not installed.', data: { apps } };
      const newest = apps[0];
      const more = apps.length > 1 ? ` (and ${plural(apps.length - 1, 'other')})` : '';
      return { ok: true, detail: `${newest.app}${newest.version ? `, version ${newest.version}` : ''}${more}`, data: { apps, newest } };
    },
    manual: 'Install Xcode from the App Store (or developer.apple.com/xcode), then run devbridge-host setup again.',
  },
  {
    id: 'xcode-select',
    title: 'Xcode selected',
    in: BOTH,
    needs: ['xcode-app'],
    level: 'fail',
    async check(ctx) {
      const dir = await developerDir();
      const newest = ctx.results['xcode-app']?.data?.newest?.app;
      if (!dir) return { ok: false, detail: 'No Xcode is selected for command-line builds.', data: { newest } };
      if (dir.includes('CommandLineTools')) return { ok: false, detail: `Only the Command Line Tools are selected (${dir}), not Xcode.`, data: { newest, dir } };
      return { ok: true, detail: dir, data: { dir } };
    },
    fix: {
      sudo: true,
      what: 'Select Xcode for command-line builds',
      commands: (ctx, result) => {
        const app = result.data?.newest || ctx.results['xcode-app']?.data?.newest?.app;
        return app ? [['xcode-select', '-s', app]] : null;
      },
    },
  },
  {
    id: 'xcode-license',
    title: 'Xcode license',
    in: BOTH,
    needs: ['xcode-select'],
    level: 'fail',
    async check() {
      const r = await tryRun('xcodebuild', ['-license', 'check']);
      return r.code === 0 ? { ok: true, detail: 'Accepted' } : { ok: false, detail: 'The Xcode license has not been accepted.' };
    },
    fix: { sudo: true, what: 'Accept the Xcode license', commands: () => [['xcodebuild', '-license', 'accept']] },
  },
  {
    id: 'xcode-first-launch',
    title: 'Xcode components',
    in: BOTH,
    needs: ['xcode-license'],
    level: 'fail',
    async check() {
      const r = await tryRun('xcodebuild', ['-checkFirstLaunchStatus']);
      return r.code === 0 ? { ok: true, detail: 'Installed' } : { ok: false, detail: "Xcode's first-launch components are not installed." };
    },
    fix: { sudo: true, what: "Install Xcode's first-launch components", commands: () => [['xcodebuild', '-runFirstLaunch']] },
  },
  {
    id: 'ios-runtime',
    title: 'iOS Simulator runtime',
    in: BOTH,
    needs: ['xcode-first-launch'],
    level: 'fail',
    async check() {
      const runtimes = await simctlJson('runtimes');
      if (!runtimes) return { ok: false, detail: 'Could not list simulator runtimes (xcrun simctl failed).' };
      const ios = iosRuntimes(runtimes);
      if (!ios.length) return { ok: false, detail: 'No iOS Simulator runtime is installed.' };
      const more = ios.length > 1 ? ` (and ${plural(ios.length - 1, 'other')})` : '';
      return { ok: true, detail: `${ios[0].name}${more}`, data: { newest: ios[0] } };
    },
    fix: {
      sudo: false,
      slow: true,
      what: 'Download the iOS Simulator runtime, about 8 GB',
      commands: () => [['xcodebuild', '-downloadPlatform', 'iOS']],
    },
  },
  {
    id: 'cocoapods',
    title: 'CocoaPods',
    in: BOTH,
    needs: ['macos'],
    level: 'fail',
    async check() {
      const r = await tryRun('pod', ['--version']);
      if (r.code === 0) return { ok: true, detail: `pod ${r.out.split('\n')[0]}` };
      return { ok: false, detail: r.code === 127 ? 'CocoaPods is not installed.' : 'pod is installed but does not run.', data: { brew: await brewPresent() } };
    },
    fix: {
      sudo: false,
      what: 'Install CocoaPods',
      // Without Homebrew: the system Ruby's user gems, so no admin password.
      commands: (ctx, result) => (result.data?.brew === false
        ? [['gem', 'install', '--user-install', 'cocoapods'], { text: "add Ruby's user gem bin folder to the agent's PATH", run: addGemBin }]
        : [['brew', 'install', 'cocoapods']]),
    },
  },
  {
    id: 'idb-companion',
    title: 'idb_companion (live view)',
    in: BOTH,
    needs: ['macos'],
    level: 'warn',
    async check() {
      const r = await tryRun('idb_companion', ['--version']);
      if (r.code === 0) return { ok: true, detail: `idb_companion ${r.out.split('\n')[0]}` };
      const brew = await brewPresent();
      // Homebrew since 2026-05 refuses formulae from a tap nobody trusted.
      const trust = brew && (await tryRun('brew', ['trust', '--help'])).code === 0;
      const intel = !brew && (await tryRun('uname', ['-m'])).out === 'x86_64';
      return { ok: false, detail: 'idb_companion is not installed, so devbridge view has no live screen.', data: { brew, trust, intel } };
    },
    fix: {
      sudo: false,
      what: 'Install idb_companion',
      commands: (ctx, result) => {
        if (result.data?.intel) return null;
        if (result.data?.brew === false) return [{ text: `curl -fsSL ${IDB_URL} (checksum checked) into ~/.devbridge/bin`, run: downloadIdbCompanion }];
        return [
          ['brew', 'tap', 'facebook/fb'],
          ...(result.data?.trust ? [['brew', 'trust', '--formula', IDB_FORMULA]] : []),
          ['brew', 'install', IDB_FORMULA],
        ];
      },
    },
    manual: (ctx, result) => (result.data?.intel ? NO_BREW_INTEL : null),
  },
  {
    id: 'default-simulator',
    title: 'iPhone simulator',
    in: BOTH,
    needs: ['ios-runtime'],
    level: 'fail',
    async check() {
      let devices;
      try {
        devices = await listDevices();
      } catch {
        return { ok: false, detail: 'Could not list simulators (xcrun simctl failed).' };
      }
      const iphones = devices.filter((d) => /^iPhone\b/.test(d.name));
      if (iphones.length) {
        const more = iphones.length > 1 ? ` (and ${plural(iphones.length - 1, 'other')})` : '';
        return { ok: true, detail: `${iphones[0].name}, ${iphones[0].runtime}${more}` };
      }
      const runtime = iosRuntimes(await simctlJson('runtimes'))[0] || null;
      const all = await simctlJson('devicetypes') || [];
      const supported = runtime?.supportedDeviceTypes?.length
        ? runtime.supportedDeviceTypes.map((t) => all.find((d) => d.identifier === t.identifier) || t)
        : all;
      const type = pickIphone(supported);
      return { ok: false, detail: 'There is no iPhone simulator.', data: { runtime, type } };
    },
    fix: {
      sudo: false,
      what: 'Create an iPhone simulator',
      commands: (ctx, result) => {
        const { runtime, type } = result.data || {};
        return runtime && type ? [['xcrun', 'simctl', 'create', type.name, type.identifier, runtime.identifier]] : null;
      },
    },
    manual: (ctx, result) => (result.data && !result.data.type
      ? 'Create an iPhone simulator in Xcode: Window > Devices and Simulators > Simulators > +.'
      : null),
  },
  {
    id: 'legacy-agent',
    title: 'Old LaunchAgent',
    in: BOTH,
    needs: ['macos'],
    level: 'warn',
    async check() {
      const legacy = plistFile(LEGACY_LABEL);
      // Installed with brew but not started as a service yet counts too: the old
      // agent would keep answering, and the brew one would never take over.
      const brewManaged = installedViaBrew() || Boolean(brewPlist());
      if (!brewManaged || !fs.existsSync(legacy)) return { ok: true, detail: 'None' };
      return {
        ok: false,
        detail: `Homebrew installs the agent now, but the old ${LEGACY_LABEL} LaunchAgent is still there; two agents would fight over the port.`,
        data: { legacy, loaded: await launchdLoaded(LEGACY_LABEL) },
      };
    },
    fix: {
      sudo: false,
      what: `Remove the old ${LEGACY_LABEL} LaunchAgent`,
      commands: (ctx, result) => [
        ...(result.data?.loaded ? [['launchctl', 'bootout', `gui/${uid()}/${LEGACY_LABEL}`]] : []),
        ['rm', '-f', result.data?.legacy || plistFile(LEGACY_LABEL)],
      ],
    },
  },
  {
    id: 'service',
    title: 'Agent service',
    in: BOTH,
    needs: ['macos'],
    level: 'fail',
    async check() {
      const port = agentPort();
      const [h, brewLoaded, legacyLoaded, brew] = await Promise.all([
        health(port), loadedBrewLabel(), launchdLoaded(LEGACY_LABEL), brewPresent(),
      ]);
      const label = brewLoaded || (legacyLoaded ? LEGACY_LABEL : null);
      const data = { port, label, brew, running: h?.version || null };
      if (h && !HOST_NAMES.includes(h.name)) {
        return { ok: false, detail: `Port ${port} is used by something else, not devbridge-host.`, data };
      }
      if (h && label) return { ok: true, detail: `Running on port ${port} (${brewLoaded ? 'brew services' : 'LaunchAgent'})`, data };
      if (h) {
        return { ok: false, status: 'warn', detail: `Running on port ${port}, but not as a service, so it won't start at login.`, data };
      }
      if (label) return { ok: false, detail: `${label} is loaded but nothing answers on port ${port}. See ${LOG_FILE}.`, data };
      return { ok: false, detail: `The agent is not running (nothing answers on port ${port}).`, data };
    },
    fix: {
      sudo: false,
      what: 'Start the agent at login',
      settleMs: 15000, // the agent takes a moment to answer /health
      commands: (ctx, result) => {
        // Loaded but not answering: often it exited because another agent held
        // the port (a clean exit, so launchd left it down). Restart it.
        if (isBrewLabel(result.data?.label)) return [['brew', 'services', 'restart', 'devbridge-host']];
        if (result.data?.label) return [[process.execPath, AGENT_BIN, 'install']];
        return result.data?.brew && installedViaBrew()
          ? [['brew', 'services', 'start', 'devbridge-host']]
          : [[process.execPath, AGENT_BIN, 'install']];
      },
    },
    manual: (ctx, result) => (isBrewLabel(result.data?.label)
      ? `Look at ${LOG_FILE}, then run: brew services restart devbridge-host`
      : result.data?.label ? `Look at ${LOG_FILE}, then run: devbridge-host install` : null),
  },
  {
    id: 'agent-version',
    title: 'Agent version',
    in: DOCTOR,
    needs: ['service'],
    level: 'warn',
    async check(ctx) {
      const running = ctx.results.service?.data?.running || (await health())?.version;
      if (!running) return { ok: false, detail: 'The running agent did not say its version.' };
      if (running === VERSION) return { ok: true, detail: VERSION };
      return { ok: false, detail: `The running agent is ${running}, but ${VERSION} is installed.`, data: { running } };
    },
    manual: () => (installedViaBrew() ? 'Restart it: brew services restart devbridge-host' : 'Restart it: devbridge-host install'),
  },
  {
    // What the running agent wrote to its status file (bonjour.js). Whether
    // dns-sd under launchd needs Local Network is not known yet, so a failure
    // points there, and at pairing by address.
    id: 'bonjour',
    title: 'Bonjour',
    in: DOCTOR,
    needs: ['service'],
    level: 'warn',
    async check() {
      const b = readStatus()?.bonjour;
      // An agent older than 0.7 reports nothing; agent-version warns about that.
      if (!b) return { ok: true, detail: 'Not reported by the running agent' };
      if (b.state === 'registered') return { ok: true, detail: `Advertised as "${b.name}", so PCs on this network find the Mac by itself` };
      if (b.state === 'off') return { ok: true, detail: 'Off (agent.json "bonjour": false or DEVBRIDGE_BONJOUR=0): PCs pair by address' };
      if (b.state === 'starting') return { ok: false, detail: 'Not registered yet: PCs can\'t find this Mac by itself.', data: { state: b.state } };
      return { ok: false, detail: `Registering "${b.name || 'this Mac'}" failed, so PCs can't find this Mac by itself.`, data: { state: b.state } };
    },
    manual: 'On the Mac, turn on node in System Settings › Privacy & Security › Local Network, then run: brew services restart devbridge-host. '
      + 'Or pair by address from the PC: devbridge pair <mac-ip>',
  },
  {
    id: 'wake-for-network',
    title: 'Wake for network access',
    in: BOTH,
    needs: ['macos'],
    level: 'warn',
    async check() {
      const womp = await pmsetValue('womp');
      if (womp === null) return { ok: true, detail: 'Not offered on this Mac' };
      return womp ? { ok: true, detail: 'On' } : { ok: false, detail: 'Off: the PC cannot reach this Mac while it sleeps.' };
    },
    fix: { sudo: true, confirm: true, what: 'Turn on wake for network access', commands: () => [['pmset', '-a', 'womp', '1']] },
  },
  {
    id: 'autorestart',
    title: 'Restart after power failure',
    in: DOCTOR,
    needs: ['macos'],
    level: 'warn',
    async check() {
      const v = await pmsetValue('autorestart');
      if (v === null) return { ok: true, detail: 'Not offered on this Mac' };
      return v ? { ok: true, detail: 'On' } : { ok: false, detail: 'Off: after a power cut the Mac stays off until someone presses the power button.' };
    },
    fix: { sudo: true, confirm: true, what: 'Restart automatically after a power failure', commands: () => [['pmset', '-a', 'autorestart', '1']] },
  },
  {
    id: 'reboot-login',
    title: 'Back after a restart',
    in: DOCTOR,
    needs: ['macos'],
    level: 'warn',
    async check() {
      const fv = await probe('fdesetup', ['status']);
      if (fv && /\bOn\b/.test(fv)) {
        return { ok: false, detail: 'FileVault is on, so after a restart the Mac waits at the login screen and the agent does not start.', data: { fileVault: true } };
      }
      const user = await probe('defaults', ['read', '/Library/Preferences/com.apple.loginwindow', 'autoLoginUser']);
      if (!user) return { ok: false, detail: 'Automatic login is off, so after a restart the agent waits until someone logs in.', data: { fileVault: false } };
      return { ok: true, detail: `Logs in automatically as ${user}` };
    },
    manual: (ctx, result) => (result.data?.fileVault
      ? 'Log in on the Mac after each restart, or turn FileVault off in System Settings > Privacy & Security and then turn on automatic login.'
      : 'Turn on automatic login in System Settings > Users & Groups, or log in on the Mac after each restart.'),
  },
  {
    id: 'disk',
    title: 'Free disk space',
    in: DOCTOR,
    needs: [],
    level: 'warn',
    async check() {
      const gb = await freeDiskGB();
      if (gb === null) return { ok: false, detail: 'Could not read the free space (df failed).' };
      if (gb < LOW_DISK_GB) return { ok: false, detail: `Only ${gb} GB free; builds and simulator runtimes need ${LOW_DISK_GB} GB or more.`, data: { gb } };
      return { ok: true, detail: `${gb} GB free` };
    },
    manual: 'Free up space: devbridge-host clean (add --xcode-derived-data to also clear Xcode\'s build folder).',
  },
  {
    id: 'host-app',
    title: 'Simulator app',
    in: DOCTOR,
    needs: ['macos'],
    level: 'warn',
    async check() {
      const app = await hostAppRunning();
      if (!app) return { ok: true, detail: 'Not open' };
      return { ok: false, detail: `${app} is open, so devbridge view gets no picture of the simulators it shows.`, data: { app } };
    },
    manual: (ctx, result) => `Quit ${result.data?.app || 'Simulator'} on the Mac while you use devbridge view.`,
  },
];

const byId = new Map(CHECKS.map((c) => [c.id, c]));
export const checkById = (id) => byId.get(id);

// "a,b" or ['a', 'b,c'] -> ['a', 'b', 'c'].
export function idList(value) {
  if (value == null) return null;
  return [].concat(value).flatMap((v) => String(v).split(',')).map((s) => s.trim()).filter(Boolean);
}

export const passed = (r) => r && (r.status === 'ok' || r.status === 'warn');

function textOf(value, ctx, result) {
  return (typeof value === 'function' ? value(ctx, result) : value) || null;
}

// Runs one check against the results so far in ctx.results, and stores its result there.
export async function runCheck(check, ctx) {
  const blockers = check.needs.filter((id) => ctx.results[id] && !passed(ctx.results[id]));
  let result;
  if (blockers.length) {
    const titles = blockers.map((id) => byId.get(id)?.title || id).join(', ');
    result = { id: check.id, title: check.title, status: 'skipped', detail: `Waiting for: ${titles}`, data: {} };
  } else {
    let r;
    try {
      r = await check.check(ctx);
    } catch (err) {
      r = { ok: false, detail: `The check itself failed: ${err.message}` };
    }
    const status = r.ok ? 'ok' : r.status || check.level;
    result = { id: check.id, title: check.title, status, detail: r.detail || '', data: r.data || {} };
  }
  result.fix = null;
  result.manual = null;
  if (result.status !== 'ok') {
    if (check.fix) {
      let commands = null;
      try {
        commands = check.fix.commands(ctx, result);
      } catch {
        commands = null;
      }
      // A skipped check keeps its fix even without commands: they're worked out
      // once what it waits for is done.
      if (commands?.length || result.status === 'skipped') {
        result.fix = { commands: commands?.length ? commands : null, sudo: !!check.fix.sudo, slow: !!check.fix.slow };
      }
    }
    if (result.status !== 'skipped') result.manual = textOf(check.manual, ctx, result);
  }
  ctx.results[check.id] = result;
  return result;
}

// The checks for a scope ('setup' | 'doctor'), narrowed by only/skip (id lists).
export function selectChecks({ scope, only, skip } = {}) {
  const onlyIds = idList(only);
  const skipIds = new Set(idList(skip) || []);
  return CHECKS.filter((c) => (!scope || c.in.includes(scope))
    && (!onlyIds || onlyIds.includes(c.id))
    && !skipIds.has(c.id));
}

export function unknownIds(...lists) {
  return lists.flatMap((l) => idList(l) || []).filter((id) => !byId.has(id));
}

export function newContext() {
  return { results: {} };
}

// Runs the checks in order. A check whose `needs` ran and did not pass is
// skipped (a need that wasn't selected doesn't block).
export async function runChecks({ scope, only, skip, ctx = newContext() } = {}) {
  ctx.results ||= {};
  const results = [];
  for (const check of selectChecks({ scope, only, skip })) results.push(await runCheck(check, ctx));
  return results;
}

// The shape `--json` prints (no internal data).
export function publicResult({ id, title, status, detail, fix, manual }) {
  return { id, title, status, detail, fix, manual };
}
