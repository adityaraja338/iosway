import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { DEFAULT_METRO_PORT, DEFAULT_PORT, VERSION, color } from './common.js';
import { configDir, loadConfig, newClientId, requireConfig, saveConfig } from './client/config.js';
import { CLIENT_PROTOCOL, agentError, agentProtocol, localAddressTo, macTooOld, protocolProblem, readBody, request, requestJson } from './client/http.js';
import { holdSession } from './client/session.js';
import { detectCng, findProjectRoot, projectId, syncProject } from './client/sync.js';

// Keeps a control connection open for the command's lifetime and stops the
// command as soon as the Mac stops answering, instead of hanging.
async function stayConnected(cfg, whenLost) {
  return holdSession(cfg, (msg) => {
    console.log(color.red(`\n✗ ${msg}`));
    if (whenLost) console.log(color.dim(`  ${whenLost}`));
    process.exit(1);
  });
}

// The Error for an agent's error answer (its JSON `error`, or the status).
function failedWith(res, buf) {
  let data;
  try {
    data = JSON.parse(buf.toString() || '{}');
  } catch {
    data = { error: buf.toString() || undefined };
  }
  return agentError(res.statusCode, data);
}
const failed = async (res) => failedWith(res, await readBody(res));

// How long a command whose connection just broke waits for the session to report
// the Mac lost (as LOSS_GRACE in crates/cli/src/cmd/mod.rs).
const lossGrace = () => new Promise((resolve) => setTimeout(resolve, 1500));

const HELP = `devbridge ${VERSION} — use your Mac's iOS Simulator from Windows

On the Mac, install the agent with: brew install adityaraja338/devbridge/devbridge-agent (see README)

On Windows (inside your Expo project):
  devbridge pair <mac-ip> <token>   Connect this PC to the Mac (the Mac works with one PC)
      --force                       Take the Mac over even if another PC is using it
  devbridge doctor                  Check the Mac, Metro and the network
  devbridge devices                 List iOS simulators on the Mac
  devbridge sync                    Copy changed project files to the Mac
  devbridge run ios                 Sync, build if native code changed, install, launch
      --device <name|udid>          Pick a simulator ("iPhone 17 Pro", "iPad")
      --rebuild                     Force a native build
      --clean                       Clean prebuild and Xcode build folders
      --metro-port <port>           Metro port on this PC (default 8081)
      --metro-host <ip>             Override the IP the Mac uses to reach Metro
      --verbose                     Show the full build output
      --show-mac                    Also open Device Hub/Simulator on the Mac
  devbridge run android             Run "npx expo run:android" on this PC
  devbridge sim <action> [value]    boot | shutdown | erase | show | dark | light |
                                    url <link> | location <lat,lon|clear> |
                                    push [payload.json] | screenshot [file.png]
  devbridge logs [--all]            Stream the app's native logs from the simulator
  devbridge stream-test [--device]  Check the live screen stream without the window
  devbridge view [--device <name>]  Open a simulator window on this PC (one device per window).
                                    No device: brings the most recent window forward.
                                    A device that's open: brings its window forward.
                                    Otherwise asks: switch the most recent window, or a new one
      --new-window                  Open the device in a new window without asking
      --replace                     Switch the most recent window to it without asking
                                    (shuts down that window's simulator on the Mac)
      --quality <q>                 sharp | balanced (default) | light
`;

// devbridge.exe (crates/cli) replaces this CLI on Windows. Shown on --help and doctor only.
export const DEPRECATION = '! The Node CLI is deprecated and will be removed in 0.8 (M4). Install devbridge.exe: https://github.com/adityaraja338/devbridge#2-install-devbridge-on-windows';

function deprecationNotice() {
  if (process.platform === 'win32') console.error(color.yellow(DEPRECATION));
}

export async function main(argv) {
  const [cmd, ...rest] = argv;
  switch (cmd) {
    case 'agent': case 'install-agent': case 'uninstall-agent': case 'token': return macCmd(cmd);
    case 'pair': return pairCmd(rest);
    case 'doctor': return doctorCmd(rest);
    case 'devices': return devicesCmd(rest);
    case 'sync': return syncCmd();
    case 'run': return runCmd(rest);
    case 'sim': return simCmd(rest);
    case 'logs': return logsCmd(rest);
    case 'view': return viewCmd(rest);
    case 'stream-test': return streamTestCmd(rest);
    case '-v': case '--version': return console.log(VERSION);
    case '--help':
      deprecationNotice();
      return console.log(HELP);
    default: console.log(HELP);
  }
}

// ---- Mac side -------------------------------------------------------------

// The Mac agent is its own command (devbridge-agent, from Homebrew). The old
// names only say where it went, on every platform (no forwarding since 0.6).
function macCmd(cmd) {
  console.error(color.red(`"devbridge ${cmd}" runs on the Mac. Install the agent there with: brew install adityaraja338/devbridge/devbridge-agent`));
  process.exitCode = 1;
}

// ---- Windows side ---------------------------------------------------------

async function pairCmd(args) {
  const { values, positionals } = parseArgs({ args, allowPositionals: true, options: { port: { type: 'string' }, force: { type: 'boolean' } } });
  const [host, token] = positionals;
  if (!host || !token) throw new Error('Usage: devbridge pair <mac-ip> <token> [--port 7878] [--force]');
  const cfg = { host, port: Number(values.port || DEFAULT_PORT), token, clientId: loadConfig()?.clientId || newClientId() };
  const health = await requestJson(cfg, 'GET', '/health');
  const problem = protocolProblem(health);
  if (problem) throw new Error(problem);
  let paired;
  try {
    paired = await requestJson(cfg, 'POST', '/pair', { json: { force: !!values.force } });
  } catch (err) {
    // Protocol 0 covers agents from before pairing, which have no /pair.
    if (err.statusCode === 404) throw new Error(macTooOld(health));
    throw err;
  }
  const info = await requestJson(cfg, 'GET', '/info');
  const file = saveConfig(cfg);
  console.log(color.green(`Paired with ${host} (agent ${health.version}).`));
  if (paired.previous) console.log(color.yellow(`  The Mac was paired with ${paired.previous}, which is now disconnected.`));
  console.log(`  macOS ${info.macos}, ${info.xcode || 'Xcode not found'}, ${info.memoryGB} GB RAM`);
  console.log(color.dim(`  Saved to ${file}`));
}

async function doctorCmd(args) {
  const { values } = parseArgs({ args, options: { 'metro-port': { type: 'string' } } });
  const metroPort = Number(values['metro-port'] || DEFAULT_METRO_PORT);
  deprecationNotice();
  const ok = (m) => console.log(`${color.green('✓')} ${m}`);
  const bad = (m) => console.log(`${color.red('✗')} ${m}`);
  const warn = (m) => console.log(`${color.yellow('!')} ${m}`);

  if (!loadConfig()) return bad('Not paired. Run "devbridge pair <mac-ip> <token>" (the Mac prints this command).');
  const cfg = requireConfig();
  ok(`Paired with ${cfg.host}:${cfg.port}`);

  let info;
  try {
    info = await requestJson(cfg, 'GET', '/info');
    ok(`Agent ${info.version} on macOS ${info.macos} (${info.arch})`);
  } catch (err) {
    return bad(err.message);
  }
  const health = await requestJson(cfg, 'GET', '/health').catch(() => null);
  if (health) {
    const theirs = agentProtocol(health);
    const problem = protocolProblem(health);
    if (problem) bad(problem);
    else if (theirs !== CLIENT_PROTOCOL) warn(`Agent protocol ${theirs} (from before protocol versioning), this PC protocol ${CLIENT_PROTOCOL}. Most things work; update the Mac to ${VERSION} when you can.`);
    else ok(`Protocol ${theirs} on the Mac and on this PC`);
  }
  if (info.xcode) ok(`${info.xcode}${info.deviceHub ? ', Device Hub present' : ''}`);
  else bad('Xcode not found. Install it and run: sudo xcode-select -s /Applications/Xcode.app');
  if (info.cocoapods) ok(`CocoaPods ${info.cocoapods}`);
  else bad('CocoaPods not found on the Mac. Install it with: brew install cocoapods');
  if (info.idbCompanion) ok(`idb_companion found (real-time video and live touch)`);
  else warn('idb_companion is not installed on the Mac, so the window is slow and view-only. Install it on the Mac with: devbridge-agent setup --only idb-companion');
  if (info.hostApp) warn(`${info.hostApp} is open on the Mac. While it shows a simulator, it takes that simulator's screen and the Windows window gets no picture. Quit it on the Mac.`);
  ok(`Node ${info.node} on the Mac`);
  const mem = `${info.memoryGB} GB RAM, ${info.freeMemoryGB} GB free right now`;
  if (info.memoryGB <= 8) warn(`${mem}. Keep Xcode's window closed and run one simulator at a time.`);
  else ok(mem);
  if (info.freeDiskGB !== null) {
    if (info.freeDiskGB < 25) warn(`Only ${info.freeDiskGB} GB free on the Mac. Low disk makes macOS swap badly and freeze. Try: xcrun simctl delete unavailable`);
    else ok(`${info.freeDiskGB} GB free disk on the Mac`);
  }

  const local = await fetch(`http://127.0.0.1:${metroPort}/status`, { signal: AbortSignal.timeout(2000) })
    .then((r) => r.text()).catch(() => '');
  if (!local.includes('running')) {
    warn(`Metro isn't running on this PC (port ${metroPort}). Start it in your project: npx expo start --dev-client`);
  } else {
    ok(`Metro is running on this PC (port ${metroPort})`);
    const myIp = await localAddressTo(cfg);
    const remote = await requestJson(cfg, 'GET', `/probe?url=${encodeURIComponent(`http://${myIp}:${metroPort}/status`)}`);
    if (remote.ok) ok(`The Mac can reach Metro at http://${myIp}:${metroPort}`);
    else {
      bad(`The Mac can't reach Metro at http://${myIp}:${metroPort} (${remote.error || remote.status}).`);
      // EHOSTUNREACH comes from macOS's Local Network privacy blocking the agent;
      // Windows Firewall drops packets, which times out instead.
      if (String(remote.error).includes('EHOSTUNREACH')) {
        console.log(color.dim('  macOS keeps the agent off your network. On the Mac, turn on node in'));
        console.log(color.dim('  System Settings › Privacy & Security › Local Network, then run: brew services restart devbridge-agent'));
      } else {
        console.log(color.dim('  Allow it in Windows Firewall (PowerShell as admin):'));
        console.log(color.dim(`  New-NetFirewallRule -DisplayName "Metro ${metroPort}" -Direction Inbound -Protocol TCP -LocalPort ${metroPort} -Action Allow -Profile Private`));
      }
    }
  }

  try {
    const root = findProjectRoot();
    ok(`Project: ${root} (${detectCng(root) ? 'prebuild mode, ios/ is generated on the Mac' : 'ios/ folder is synced from this PC'})`);
  } catch {
    warn('Not inside a project folder, so project checks were skipped.');
  }
}

async function devicesCmd(args) {
  const cfg = requireConfig();
  const all = args.includes('--all');
  const { devices } = await requestJson(cfg, 'GET', `/devices${all ? '?all=1' : ''}`);
  if (!devices.length) return console.log('No simulators found.');
  const w = Math.max(...devices.map((d) => d.name.length));
  for (const d of devices) {
    const state = d.state === 'Booted' ? color.green('Booted ') : color.dim('Shutdown');
    console.log(`${d.name.padEnd(w)}  ${d.runtime.padEnd(10)}  ${state}  ${color.dim(d.udid)}`);
  }
}

async function doSync(cfg, root) {
  const cng = detectCng(root);
  const t = Date.now();
  const r = await syncProject(cfg, root, { cng, log: (m) => console.log(color.dim(`  ${m}`)) });
  console.log(`${color.green('✓')} Synced ${r.total} files (${r.uploaded} uploaded, ${r.deleted} removed) in ${((Date.now() - t) / 1000).toFixed(1)}s`);
  return { ...r, cng };
}

async function syncCmd() {
  const cfg = requireConfig();
  await doSync(cfg, findProjectRoot());
}

const IMPORTANT = /\berror\b|\*\* BUILD|\[!\]|fatal|❌/i;

async function runCmd(args) {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: {
      device: { type: 'string', short: 'd' },
      rebuild: { type: 'boolean' },
      clean: { type: 'boolean' },
      'metro-port': { type: 'string' },
      'metro-host': { type: 'string' },
      verbose: { type: 'boolean', short: 'v' },
      'skip-sync': { type: 'boolean' },
      'show-mac': { type: 'boolean' },
    },
  });
  const platform = positionals[0] || 'ios';
  const root = findProjectRoot();

  if (platform === 'android') {
    const child = spawn('npx', ['expo', 'run:android', ...positionals.slice(1)], { cwd: root, stdio: 'inherit', shell: true });
    return new Promise((resolve) => child.on('close', (code) => { process.exitCode = code; resolve(); }));
  }
  if (platform !== 'ios') throw new Error(`Unknown platform "${platform}". Use ios or android.`);

  const cfg = requireConfig();
  const metroPort = Number(values['metro-port'] || DEFAULT_METRO_PORT);
  const metroHost = values['metro-host'] || await localAddressTo(cfg);
  const metroUrl = `http://${metroHost}:${metroPort}`;

  const local = await fetch(`http://127.0.0.1:${metroPort}/status`, { signal: AbortSignal.timeout(2000) })
    .then((r) => r.text()).catch(() => '');
  if (!local.includes('running')) {
    console.log(color.yellow(`! Metro isn't running on port ${metroPort}. Start it in another terminal: npx expo start --dev-client`));
  }

  const session = await stayConnected(cfg, 'If a build was running, it keeps going on the Mac; run "devbridge run ios" again to pick it up.');
  const { id, cng } = values['skip-sync'] ? { id: projectId(root), cng: detectCng(root) } : await doSync(cfg, root);

  const res = await request(cfg, 'POST', '/run', {
    json: { project: id, device: values.device, metroUrl, rebuild: !!values.rebuild, clean: !!values.clean, cng, showUI: !!values['show-mac'] },
  });
  if (res.statusCode >= 400) throw await failed(res);

  const recent = [];
  let result = null;
  try {
    for await (const line of readline.createInterface({ input: res })) {
      if (!line.trim()) continue;
      const ev = JSON.parse(line);
      if (ev.t === 'step') console.log(color.cyan(`▸ ${ev.msg}`));
      else if (ev.t === 'info') console.log(color.dim(`  ${ev.msg}`));
      else if (ev.t === 'warn') console.log(color.yellow(`  ! ${ev.msg}`));
      else if (ev.t === 'log') {
        recent.push(ev.line);
        if (recent.length > 40) recent.shift();
        if (values.verbose) console.log(color.dim(`    ${ev.line}`));
        else if (IMPORTANT.test(ev.line)) console.log(`    ${ev.line}`);
      } else if (ev.t === 'done') result = ev;
    }
  } catch (err) {
    await lossGrace();
    throw err;
  }

  // When the agent dies, the /run response and the session break together; give
  // the session the time to say "Lost the connection" (it exits) before blaming the run.
  if (!result) await lossGrace();
  session.close();
  if (!result) throw new Error('The connection to the Mac closed before the run finished.');
  const secs = (result.ms / 1000).toFixed(1);
  if (result.ok) {
    console.log(color.green(`✓ Running on the simulator (${secs}s). Edit on this PC and Fast Refresh will update it.`));
  } else {
    console.log(color.red(`✗ ${result.error}`));
    const tail = result.tail?.length ? result.tail : recent.slice(-25);
    if (!values.verbose) for (const l of tail) console.log(color.dim(`    ${l}`));
    console.log(color.dim(`  Full log on the Mac: ${result.logFile}`));
    process.exitCode = 1;
  }
}

async function simCmd(args) {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: { device: { type: 'string', short: 'd' }, bundle: { type: 'string' } },
  });
  const [action, value] = positionals;
  if (!action) throw new Error('Usage: devbridge sim <boot|shutdown|erase|show|dark|light|url|location|push|screenshot> [value]');
  const cfg = requireConfig();
  let project = null;
  try {
    project = projectId(findProjectRoot());
  } catch {
    // not in a project; fine for most actions
  }

  if (action === 'screenshot') {
    const q = values.device ? `?device=${encodeURIComponent(values.device)}` : '';
    const res = await request(cfg, 'GET', `/screenshot${q}`);
    const buf = await readBody(res);
    if (res.statusCode >= 400) throw failedWith(res, buf);
    const file = path.resolve(value || `screenshot-${new Date().toISOString().replace(/[:.]/g, '-')}.png`);
    fs.writeFileSync(file, buf);
    return console.log(`${color.green('✓')} Saved ${file}`);
  }

  let payload = value;
  if (action === 'push' && value) payload = JSON.parse(fs.readFileSync(value, 'utf8'));
  const r = await requestJson(cfg, 'POST', '/sim', { json: { action, value: payload, device: values.device, bundleId: values.bundle, project } });
  console.log(`${color.green('✓')} ${action} on ${r.device.name}`);
}

async function logsCmd(args) {
  const { values } = parseArgs({ args, options: { device: { type: 'string', short: 'd' }, all: { type: 'boolean' } } });
  const cfg = requireConfig();
  const q = new URLSearchParams({ project: projectId(findProjectRoot()) });
  if (values.device) q.set('device', values.device);
  if (values.all) q.set('all', '1');
  await stayConnected(cfg);
  const res = await request(cfg, 'GET', `/logs?${q}`);
  if (res.statusCode >= 400) throw await failed(res);
  res.pipe(process.stdout);
  await new Promise((resolve) => res.on('end', resolve));
}

// The native window, devbridge-view.exe (Rust). Looked for in this order:
// DEVBRIDGE_VIEW_EXE, where install.ps1 puts it, this checkout's workspace
// build folders, then the old desktop/ build folders.
const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

export function viewerCandidates(env = process.env, root = REPO_ROOT) {
  const exe = 'devbridge-view.exe';
  return [
    env.DEVBRIDGE_VIEW_EXE,
    env.LOCALAPPDATA && path.join(env.LOCALAPPDATA, 'Programs', 'devbridge', exe),
    path.join(root, 'target', 'release', exe),
    path.join(root, 'target', 'debug', exe),
    path.join(root, 'desktop', 'target', 'release', exe),
    path.join(root, 'desktop', 'target', 'debug', exe),
  ].filter(Boolean);
}

function nativeViewer() {
  return viewerCandidates().find((p) => fs.existsSync(p)) || null;
}

export const NO_VIEWER = `The simulator window (devbridge-view.exe) isn't installed.
  Install devbridge.exe and the window (PowerShell):
    irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex
  Or build it from the repo with: cargo build --release -p devbridge-view`;

export const NO_BROWSER = 'The browser window was removed in devbridge 0.6. Use the simulator window instead: devbridge view [--device <name>]';

const WINDOWS_ONLY = 'The simulator window is Windows-only. Run "devbridge view" on your Windows PC.';

// Windows the native app has open: [{ udid, name, lastActive }], written by the app.
function openWindows() {
  try {
    const state = JSON.parse(fs.readFileSync(path.join(configDir, 'windows.json'), 'utf8'));
    process.kill(state.pid, 0); // throws if the app isn't running any more
    return (state.windows || []).filter((w) => w.udid);
  } catch {
    return [];
  }
}

function matchDevice(devices, query) {
  const q = query.toLowerCase();
  return devices.find((d) => d.udid.toLowerCase() === q)
    || devices.find((d) => d.name.toLowerCase() === q)
    || devices.find((d) => d.name.toLowerCase().includes(q));
}

// Returns 'replace', 'new', or null to cancel.
async function askWhere(newName, currentName) {
  console.log(`${color.bold(newName)} isn't open. Your most recent window shows ${currentName}.`);
  console.log(`  1  Open in that window ${color.dim(`(shuts down ${currentName} on the Mac)`)}`);
  console.log(`  2  Open in a new window ${color.dim(`(${currentName} stays open)`)}`);
  const rl = readline.createInterface({ input: process.stdin, output: process.stdout });
  const answer = await new Promise((resolve) => rl.question('Choose 1 or 2 (Enter for 2; anything else cancels): ', resolve));
  rl.close();
  const a = answer.trim();
  if (a === '1') return 'replace';
  if (a === '' || a === '2') return 'new';
  return null;
}

async function viewCmd(args) {
  const { values } = parseArgs({
    args,
    options: {
      device: { type: 'string', short: 'd' }, port: { type: 'string' }, quality: { type: 'string' },
      'no-open': { type: 'boolean' }, browser: { type: 'boolean' },
      'new-window': { type: 'boolean' }, replace: { type: 'boolean' },
    },
  });
  // Still recognised, only to say where the browser window went.
  if (values.browser || values['no-open']) throw new Error(NO_BROWSER);
  if (process.platform !== 'win32') throw new Error(WINDOWS_ONLY);
  const cfg = requireConfig();
  const exe = nativeViewer();
  if (!exe) throw new Error(NO_VIEWER);

  // One device per window. A device that's already open comes to the front;
  // otherwise, if windows are open, ask whether to switch the most recent one
  // (shutting its simulator down) or open another window.
  let device = values.device;
  let action = values['new-window'] ? 'new' : values.replace ? 'replace' : null;
  let label = device;
  const open = device ? openWindows() : [];
  if (open.length) {
    const devices = await requestJson(cfg, 'GET', '/devices', { timeout: 5000 }).then((r) => r.devices).catch(() => null);
    if (devices) {
      const dev = matchDevice(devices, device);
      if (!dev) throw new Error(`No simulator matches "${device}". Run "devbridge devices" to list them.`);
      device = dev.udid;
      label = dev.name;
      if (!action && !open.some((w) => w.udid === dev.udid) && process.stdin.isTTY) {
        const recent = [...open].sort((a, b) => b.lastActive - a.lastActive)[0];
        action = await askWhere(dev.name, recent.name);
        if (!action) return console.log('Cancelled.');
      }
    }
    // Without an answer here (no terminal to ask in, or the Mac is unreachable),
    // the app asks in a popup.
  }
  const viewerArgs = [];
  if (device) viewerArgs.push('--device', device);
  if (values.quality) viewerArgs.push('--quality', values.quality);
  if (action) viewerArgs.push('--action', action);
  spawn(exe, viewerArgs, { detached: true, stdio: 'ignore' }).unref();
  console.log(`${color.green('✓')} Opened the simulator window${label ? ` (${label})` : ''}.`);
}

async function streamTestCmd(args) {
  const { values } = parseArgs({ args, options: { device: { type: 'string', short: 'd' }, seconds: { type: 'string' } } });
  const cfg = requireConfig();
  const seconds = Number(values.seconds || 10);
  const q = values.device ? `device=${encodeURIComponent(values.device)}` : '';
  const ok = (m) => console.log(`${color.green('✓')} ${m}`);
  const bad = (m) => console.log(`${color.red('✗')} ${m}`);

  const session = await stayConnected(cfg);
  const before = await requestJson(cfg, 'GET', `/screen?${q}`);
  ok(`Device: ${before.device.name} (${before.device.runtime}, ${before.device.state})`);

  const { JpegSplitter, jpegSize } = await import('./agent/screen.js');
  const started = Date.now();
  let first = null;
  let count = 0;
  let size = null;
  let bytes = 0;
  const res = await request(cfg, 'GET', `/stream?${q}${q ? '&' : ''}fps=30`);
  if (res.statusCode >= 400) throw await failed(res);
  ok(`The Mac answered the stream request in ${Date.now() - started} ms`);
  console.log(color.dim(`  Watching for ${seconds}s…`));
  const splitter = new JpegSplitter((frame) => {
    count++;
    if (!first) { first = Date.now() - started; size = jpegSize(frame); }
  });
  res.on('data', (d) => { bytes += d.length; splitter.push(d); });
  await new Promise((resolve) => setTimeout(resolve, seconds * 1000));
  res.destroy();

  if (count) {
    ok(`Received ${count} frames (${(count / seconds).toFixed(1)} fps), first after ${first} ms${size ? `, ${size.width}x${size.height}` : ''}`);
  } else {
    bad(`No frames arrived in ${seconds}s (${bytes} bytes received).`);
  }
  const after = await requestJson(cfg, 'GET', `/screen?${q}`);
  session.close();
  if (after.stream) {
    console.log(color.dim(`  Mac stream mode: ${after.stream.mode}, frames produced: ${after.stream.frames}`));
    if (after.stream.lastError) console.log(color.dim(`  Last message from the Mac: ${after.stream.lastError}`));
  }
  if (!count) {
    console.log(color.dim('  On the Mac, check ~/Library/Logs/devbridge-agent.log, and try a screenshot by hand:'));
    console.log(color.dim(`  xcrun simctl io ${before.device.udid} screenshot --type=jpeg /tmp/devbridge-test.jpg`));
    process.exitCode = 1;
  }
}
