// devbridge-host: the Mac side of devbridge, as a command (installed with npm or Homebrew).
// main(argv) returns the exit code; bin/devbridge-host.js sets it.
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import readline from 'node:readline';
import { parseArgs } from 'node:util';
import { DEFAULT_PORT, VERSION, color } from '../common.js';
import { LEGACY_LABEL, LOG_FILE, isBrewLabel, isMac } from './paths.js';
import { agentHealth, agentPort, clearStatus, isAgentHealth, pidAlive, readStatus, watchForUpgrade, writeStatus } from './runtime.js';
import { loadAgentConfig, pairCommand, readAgentConfigSafe, removeSharedToken } from './state.js';

// Exit codes (sysexits where one fits).
const USAGE = 64;
const UNAVAILABLE = 70;

const HELP = `devbridge-host ${VERSION}: the Mac side of devbridge (use this Mac's iOS Simulator from a Windows PC)

Usage: devbridge-host <command> [options]

Getting started:
  setup [--check] [--yes]    Check this Mac and fix what's missing (Xcode, simulators, CocoaPods)
        [--download]         With --yes, also download the iOS Simulator runtime (about 8 GB)
  pair [--seconds N]         Show a pairing code to type into devbridge pair on your Windows PC
  status                     Is the agent running? Version, port, active PC
  doctor                     Check everything, change nothing

Running the agent:
  serve [--port N]           Run the agent in this terminal (the LaunchAgent runs it for you)
  install [--port N]         Run the agent at login, as a LaunchAgent (setup does this)
  uninstall                  Remove that LaunchAgent
  logs [-f] [-n N]           Show the agent's log (-f keeps following it)

Housekeeping:
  clean [--yes] [--dry-run]  Free disk space: old builds, idle DerivedData, dead simulators

Paired PCs:
  pcs                        List the paired PCs (the Mac works with one at a time)
  unpair <name|id> | --all   Unpair a PC: it has to pair again to use this Mac
  token [--revoke]           Print the shared token for devbridge 0.6 PCs, or delete it

Options:
  --json                     Machine-readable output (pair, pcs, unpair, status, token, setup, doctor, clean)
  --help                     Show this help
  --version                  Print the version

setup starts the agent at login as a LaunchAgent (com.devbridge.agent).
Log: ${LOG_FILE}
`;

export async function main(argv = []) {
  if (argv.includes('--version') || argv[0] === 'version' || argv[0] === '-v') {
    console.log(VERSION);
    return 0;
  }
  // Commands with their own usage text get --help passed through.
  const ownHelp = ['clean'].includes(argv[0]);
  if (argv.length === 0 || argv[0] === 'help' || (!ownHelp && (argv.includes('--help') || argv.includes('-h')))) {
    process.stdout.write(HELP);
    return 0;
  }
  const [cmd, ...args] = argv;
  const handler = COMMANDS[cmd];
  if (!handler) {
    console.error(`Unknown command "${cmd}". Run devbridge-host --help to see the commands.`);
    return USAGE;
  }
  if (!isMac()) {
    console.error(`devbridge-host ${cmd} runs on the Mac. On your Windows PC, use the devbridge command.`);
    return 1;
  }
  try {
    return await handler(args);
  } catch (err) {
    if (err.code?.startsWith?.('ERR_PARSE_ARGS')) {
      console.error(`${err.message}\nRun devbridge-host --help for usage.`);
      return USAGE;
    }
    throw err;
  }
}

const COMMANDS = {
  serve: serveCmd,
  token: tokenCmd,
  pair: pairCmd,
  pcs: pcsCmd,
  unpair: unpairCmd,
  status: statusCmd,
  logs: logsCmd,
  setup: (args) => external('./setup.js', 'setupCmd', 'setup', args, ['./checks.js']),
  doctor: (args) => external('./checks.js', 'doctorCmd', 'doctor', args, ['./setup.js']),
  clean: (args) => external('./clean.js', 'cleanCmd', 'clean', args),
  install: (args) => external('./service.js', 'installCmd', 'install', args),
  uninstall: (args) => external('./service.js', 'uninstallCmd', 'uninstall', args),
};

// Command modules load when used, so a missing or broken one only affects its command.
// setupCmd and doctorCmd may live in setup.js or checks.js; the first module that
// exports the function wins. A module that exists but fails to load is a real error.
async function external(spec, name, cmd, args, fallbacks = []) {
  for (const s of [spec, ...fallbacks]) {
    const url = new URL(s, import.meta.url);
    if (!fs.existsSync(url)) continue;
    const mod = await import(url.href);
    if (typeof mod[name] === 'function') return (await mod[name](args)) ?? 0;
  }
  console.error(`${cmd} isn't available in this build.`);
  return UNAVAILABLE;
}

// ---- shared ----------------------------------------------------------------

const addresses = () => Object.values(os.networkInterfaces()).flat()
  .filter((a) => a && a.family === 'IPv4' && !a.internal).map((a) => a.address);

async function pairedPC() {
  const { pairedClient } = await import('./clients.js');
  return pairedClient() || null;
}

// /health's body when a devbridge agent answers on this Mac's port, else null.
async function runningAgent(port) {
  const h = await agentHealth(port);
  return isAgentHealth(h) ? h : null;
}


function managerOf(env = process.env) {
  if (isBrewLabel(env.XPC_SERVICE_NAME)) return 'brew';
  if (env.XPC_SERVICE_NAME === LEGACY_LABEL) return 'launchd';
  return 'foreground';
}

function printJson(value) {
  console.log(JSON.stringify(value, null, 2));
}

// ---- serve -----------------------------------------------------------------

const ROTATE_BYTES = 10 * 1024 * 1024;
const ROTATE_CHECK_MS = 60 * 60 * 1000;

// launchd appends to the log forever. Copy it aside and truncate in place: launchd
// keeps the file open, so renaming it would leave the agent writing to the old one.
function rotateLog() {
  try {
    if (fs.statSync(LOG_FILE).size <= ROTATE_BYTES) return;
    fs.copyFileSync(LOG_FILE, `${LOG_FILE}.1`);
    fs.truncateSync(LOG_FILE, 0);
  } catch { /* no log yet */ }
}

async function serveCmd(args) {
  const { values } = parseArgs({ args, options: { port: { type: 'string' }, json: { type: 'boolean' } } });
  if (values.port !== undefined && !/^\d+$/.test(values.port)) {
    console.error(`--port must be a number, not "${values.port}".`);
    return USAGE;
  }

  // One agent at a time: a second one (a terminal while brew runs it, say) steps aside.
  const prev = readStatus();
  if (prev && prev.pid !== process.pid && pidAlive(prev.pid) && prev.port && await runningAgent(prev.port)) {
    const how = { brew: 'by brew services', launchd: 'by the LaunchAgent', foreground: 'in a terminal' }[prev.manager] || 'elsewhere';
    console.log(`Another devbridge agent is already running ${how} (pid ${prev.pid}, port ${prev.port}).`);
    return 0;
  }

  if (process.env.XPC_SERVICE_NAME) {
    rotateLog();
    setInterval(rotateLog, ROTATE_CHECK_MS).unref(); // the agent runs for weeks
  }
  const cfg = loadAgentConfig();
  const port = Number(values.port ?? (process.env.DEVBRIDGE_PORT || cfg.port));
  const ownStatus = (boundPort) => ({
    pid: process.pid,
    port: boundPort,
    version: VERSION,
    manager: managerOf(),
    startedAt: new Date().toISOString(),
    logFile: LOG_FILE,
  });

  // Only remove the status file if it is still ours (a newer agent may have replaced it).
  process.on('exit', () => {
    if (readStatus()?.pid === process.pid) clearStatus();
  });

  const { startAgent } = await import('./server.js');
  const server = await startAgent({ port: values.port });

  // startAgent has its own SIGINT/SIGTERM cleanup that exits; this one runs
  // after it, and covers a server without one. The exit hook clears the status.
  for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => process.exit(0));

  if (!server || typeof server.on !== 'function') {
    writeStatus(ownStatus(port), { replace: true, now: true });
    return new Promise(() => {});
  }
  // The status file is only ours once we own the port: a second serve that loses
  // the port (EADDRINUSE) must leave the running agent's file alone. Replacing it
  // atomically, rather than deleting first, never leaves a gap for readers.
  const listening = () => {
    writeStatus(ownStatus(server.address()?.port || port), { replace: true, now: true });
  };
  if (server.listening) listening();
  else server.once('listening', listening);
  // Restart into a newer install, never during a sync or build or while a screen is
  // watched. Only as the LaunchAgent: its KeepAlive starts the new version, while
  // a terminal's serve or brew's old plist (KeepAlive only on failure) would stay down.
  const { liveStatus } = await import('./live.js');
  if (process.env.XPC_SERVICE_NAME === LEGACY_LABEL) watchForUpgrade({
    isBusy: () => Boolean(readStatus()?.busy) || liveStatus().some((l) => l.viewers > 0),
    exit: (code) => process.exit(code),
    intervalMs: Number(process.env.DEVBRIDGE_UPGRADE_CHECK_MS) || undefined,
  });
  // Runs until a signal; resolves only if the server closes on its own.
  return new Promise((resolve) => server.once('close', () => resolve(0)));
}

// ---- talking to the running agent ---------------------------------------------

// A call to the running agent's Mac-local admin API (agent.json adminToken):
// { status, body }, or null when nothing answered.
function adminCall(port, method, pathname, json) {
  const { adminToken } = readAgentConfigSafe();
  if (!adminToken) return Promise.resolve(null);
  return new Promise((resolve) => {
    const req = http.request({
      host: '127.0.0.1', port, method, path: pathname, timeout: 5000,
      headers: { authorization: `Bearer ${adminToken}`, ...(json !== undefined ? { 'content-type': 'application/json' } : {}) },
    }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        let body = {};
        try { body = JSON.parse(Buffer.concat(chunks).toString('utf8')); } catch { /* not JSON */ }
        resolve({ status: res.statusCode, body });
      });
      res.on('error', () => resolve(null));
    });
    req.on('timeout', () => req.destroy());
    req.on('error', () => resolve(null));
    req.end(json !== undefined ? JSON.stringify(json) : undefined);
  });
}

// Whether a /health body comes from an agent with code pairing (0.7 or later).
const pairsWithCode = (health) => Boolean(health?.agentId) && (health.protocolMax ?? health.protocol ?? 0) >= 2;

// The paired PCs: from the running agent (with `connected` and the tunnel), or
// from clients.json when no 0.7 agent runs. { pcs, live }.
async function pcsNow(port) {
  const health = await runningAgent(port);
  if (pairsWithCode(health)) {
    const r = await adminCall(port, 'GET', '/admin/pcs');
    if (r?.status === 200 && Array.isArray(r.body.pcs)) return { pcs: r.body.pcs, live: true, health };
  }
  const { readDb, publicRecord } = await import('./clients.js');
  const { db } = readDb();
  const pcs = db.pcs.map((pc) => publicRecord(pc, { active: pc.id === db.active, connected: false, tunnel: null }));
  return { pcs, live: false, health };
}

// Removes PCs from clients.json directly (no agent running; it loads the file at start).
async function unpairOffline(ids) {
  const { readDb, writeDb } = await import('./clients.js');
  const { db } = readDb();
  db.pcs = db.pcs.filter((pc) => !ids.includes(pc.id));
  if (ids.includes(db.active)) db.active = null;
  writeDb(db);
}

const tokenKind = (pc) => (pc.ownToken ? 'own token' : 'shared token');

// ---- token / pair ----------------------------------------------------------

async function pairingInfo() {
  const cfg = readAgentConfigSafe(); // never creates a token
  const port = agentPort();
  const addrs = addresses();
  return { token: cfg.token || null, port, addresses: addrs, pairedPC: await pairedPC() };
}

function printPairCommands(info) {
  for (const a of info.addresses.length ? info.addresses : ['<mac-ip>']) {
    console.log(color.cyan(`  ${pairCommand(a, info.token, info.port)}`));
  }
}

async function tokenCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' }, revoke: { type: 'boolean' } } });
  if (values.revoke) {
    const port = agentPort();
    let revoked;
    let live = false;
    if (pairsWithCode(await runningAgent(port))) {
      const r = await adminCall(port, 'POST', '/admin/token/revoke');
      if (r?.status === 200) { revoked = Boolean(r.body.revoked); live = true; }
    }
    if (!live) revoked = removeSharedToken();
    if (values.json) printJson({ revoked, live });
    else if (revoked) {
      console.log(color.green('Revoked the shared token.'));
      console.log('PCs that still use it must pair again with a code: devbridge-host pair on this Mac, then devbridge pair on the PC.');
    } else {
      console.log('There is no shared token, so there was nothing to revoke.');
    }
    return 0;
  }
  const info = await pairingInfo();
  if (values.json) {
    printJson({ ...info, shared: Boolean(info.token) });
    return 0;
  }
  if (!info.token) {
    console.log(`No shared token: this Mac pairs with a code. Run ${color.cyan('devbridge-host pair')}.`);
    return 0;
  }
  console.log(`Shared token (for devbridge 0.6 PCs; removed in 0.8): ${info.token}`);
  console.log('\nA devbridge 0.6 PC pairs with:');
  printPairCommands(info);
  console.log(`\nPCs with devbridge 0.7 pair with a code instead: ${color.cyan('devbridge-host pair')}.`);
  console.log(`To stop accepting the shared token: ${color.cyan('devbridge-host token --revoke')}`);
  return 0;
}

const prettyCode = (code) => `${code.slice(0, 3)} ${code.slice(3)}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function waitForEnter() {
  return new Promise((resolve) => {
    const rl = readline.createInterface({ input: process.stdin });
    rl.once('line', () => { rl.close(); resolve(true); });
    rl.once('close', () => resolve(false));
  });
}

// Opens a pairing window on the running agent and shows its code. --json
// prints it and leaves the window open (for scripts); otherwise this waits
// until a PC pairs, the code expires (Enter for a new one on a terminal; without
// one it just exits), three wrong codes close it, or Ctrl+C (which closes the
// window).
async function pairCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' }, seconds: { type: 'string' } } });
  let seconds;
  if (values.seconds !== undefined) {
    seconds = Number(values.seconds);
    if (!/^\d+$/.test(values.seconds) || seconds < 10 || seconds > 600) {
      console.error(`--seconds must be a whole number from 10 to 600, not "${values.seconds}".`);
      return USAGE;
    }
  }
  const port = agentPort();
  const health = await runningAgent(port);
  if (!health) {
    if (values.json) printJson({ running: false, port, error: 'The agent is not running.' });
    else {
      console.error(color.yellow(`The agent isn't running (nothing answered on port ${port}).`));
      console.error(`Start it with: ${color.cyan('devbridge-host setup')}`);
      console.error(`or, in this terminal: ${color.cyan('devbridge-host serve')}`);
    }
    return 2;
  }
  if (!pairsWithCode(health)) {
    const msg = `The running agent is ${health.version}; restart it to pair with a code: devbridge-host setup`;
    if (values.json) printJson({ running: true, port, version: health.version, error: msg });
    else console.error(color.yellow(msg));
    return 1;
  }
  const openWindow = async () => {
    const r = await adminCall(port, 'POST', '/admin/pairing', seconds === undefined ? {} : { seconds });
    if (r?.status !== 200) throw new Error(r?.body?.error || 'The agent didn\'t answer the admin API.');
    return r.body;
  };
  let win;
  try {
    win = await openWindow();
  } catch (err) {
    if (values.json) printJson({ running: true, port, error: err.message });
    else console.error(color.red(`Could not open pairing: ${err.message}`));
    return 1;
  }
  const info = { running: true, code: win.code, expiresAt: win.expiresAt, attemptsLeft: win.attemptsLeft, port, addresses: addresses(), agentId: health.agentId, macName: health.macName };
  if (values.json) {
    printJson(info);
    return 0;
  }

  const show = (w) => {
    const mins = Math.max(1, Math.round((Date.parse(w.expiresAt) - Date.now()) / 60000));
    console.log(`\nPairing code: ${color.bold(prettyCode(w.code))}`);
    console.log(`On your Windows PC, run ${color.cyan('devbridge pair')} and type this code.`);
    console.log(color.dim(`  It works once, for ${mins} minute${mins === 1 ? '' : 's'}. Pick ${health.macName || 'this Mac'} if the PC lists several Macs.`));
    console.log(color.dim(`  Or, if the PC doesn't find this Mac: devbridge pair ${info.addresses[0] || '<mac-ip>'}${port !== DEFAULT_PORT ? ` --port ${port}` : ''}`));
  };
  show(win);
  console.log(color.dim(process.stdin.isTTY
    ? '  Waiting for the PC. Ctrl+C to stop.'
    : '  Waiting for the PC until the code expires.'));
  const stop = () => {
    adminCall(port, 'DELETE', '/admin/pairing').finally(() => {
      console.log('\nPairing cancelled.');
      process.exit(130);
    });
  };
  process.once('SIGINT', stop);
  try {
    for (;;) {
      await sleep(500);
      const r = await adminCall(port, 'GET', '/admin/pairing');
      if (r?.status !== 200) {
        console.error(color.red('✗ The agent stopped answering.'));
        return 1;
      }
      const st = r.body;
      if (st.open) continue;
      if (st.closedBecause === 'paired') {
        console.log(color.green(`✓ Paired with ${st.pairedPC?.name || 'the PC'}.`));
        return 0;
      }
      if (st.closedBecause === 'locked') {
        console.error(color.red('✗ Three wrong codes, so pairing closed. Run devbridge-host pair for a new code.'));
        return 1;
      }
      if (st.closedBecause === 'expired' && process.stdin.isTTY) {
        console.log(color.yellow('The code expired.') + ' Press Enter for a new code, or Ctrl+C to stop.');
        if (!await waitForEnter()) return 1;
        win = await openWindow();
        show(win);
        continue;
      }
      if (st.closedBecause === 'expired') {
        console.error(color.yellow('The code expired. Run devbridge-host pair for a new one.'));
        return 1;
      }
      console.error('Pairing was cancelled.');
      return 1;
    }
  } finally {
    process.removeListener('SIGINT', stop);
  }
}

// ---- pcs / unpair ----------------------------------------------------------

async function pcsCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' } } });
  const { pcs, live } = await pcsNow(agentPort());
  if (values.json) {
    printJson({ pcs, live });
    return 0;
  }
  if (!pcs.length) {
    console.log(`No PC is paired yet. Run ${color.cyan('devbridge-host pair')} on this Mac, then ${color.cyan('devbridge pair')} on the PC.`);
    return 0;
  }
  console.log(`Paired PCs (${pcs.length}):`);
  const width = Math.max(...pcs.map((pc) => pc.name.length));
  for (const pc of pcs) {
    const state = live ? (pc.connected ? 'connected' : 'idle') : 'agent not running';
    const seen = pc.lastSeenAt ? `last seen ${pc.lastSeenAt.slice(0, 16).replace('T', ' ')}` : 'never seen';
    console.log(`  ${pc.active ? '*' : ' '} ${pc.name.padEnd(width)}  ${tokenKind(pc).padEnd(12)}  ${state.padEnd(9)}  ${seen}  id ${pc.id.slice(0, 8)}`);
  }
  console.log(color.dim('  * the active PC: the Mac works with one PC at a time, and switches when the active one is idle.'));
  return 0;
}

async function unpairCmd(args) {
  const { values, positionals } = parseArgs({ args, allowPositionals: true, options: { all: { type: 'boolean' }, json: { type: 'boolean' } } });
  const query = positionals.join(' ').trim();
  if (!values.all === !query) {
    console.error('Usage: devbridge-host unpair <name|id-prefix>, or devbridge-host unpair --all');
    return USAGE;
  }
  const port = agentPort();
  const { pcs, live } = await pcsNow(port);
  let matches = pcs;
  if (!values.all) {
    matches = pcs.filter((pc) => pc.name.toLowerCase() === query.toLowerCase());
    if (!matches.length) matches = pcs.filter((pc) => pc.id.startsWith(query));
    if (!matches.length) {
      console.error(`No paired PC matches "${query}". devbridge-host pcs lists them.`);
      return 1;
    }
    if (matches.length > 1) {
      console.error(`"${query}" matches ${matches.length} PCs: ${matches.map((pc) => `${pc.name} (id ${pc.id.slice(0, 8)})`).join(', ')}. Use more of the id.`);
      return 1;
    }
  }
  if (live) {
    for (const pc of matches) {
      const r = await adminCall(port, 'DELETE', `/admin/pcs/${encodeURIComponent(pc.id)}`);
      if (r?.status !== 200 && r?.status !== 404) {
        console.error(color.red(`Could not unpair ${pc.name}: ${r?.body?.error || 'the agent didn\'t answer'}`));
        return 1;
      }
    }
  } else {
    await unpairOffline(matches.map((pc) => pc.id));
  }
  if (values.json) {
    printJson({ unpaired: matches.map((pc) => ({ id: pc.id, name: pc.name })), live });
    return 0;
  }
  if (!matches.length) console.log('No PC is paired, so there was nothing to unpair.');
  for (const pc of matches) console.log(`Unpaired ${pc.name}. It has to pair again (devbridge pair) to use this Mac.`);
  return 0;
}

// ---- status ----------------------------------------------------------------

function formatUptime(seconds) {
  if (seconds == null) return null;
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  return m ? `${m}m` : `${seconds % 60}s`;
}

function describeTunnel(t) {
  if (!t) return 'unknown';
  if (!t.connected) return 'not connected';
  const ports = (t.ports || []).map((p) => (p.listening ? String(p.port) : `${p.port} (${p.error || 'not listening'})`));
  return ports.length ? `up, ports ${ports.join(', ')}` : 'up, no ports';
}

function describeBonjour(b) {
  if (!b || typeof b !== 'object') return 'unknown';
  return b.name ? `${b.state} as "${b.name}"` : String(b.state);
}

async function statusCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' } } });
  const raw = readStatus();
  const alive = raw && pidAlive(raw.pid) ? raw : null; // a crashed agent leaves its file behind
  const port = agentPort(raw);
  const { pcs, live, health } = await pcsNow(port);
  const running = isAgentHealth(health);
  const startedAt = alive?.startedAt || null;
  const uptimeSeconds = running && startedAt ? Math.max(0, Math.round((Date.now() - Date.parse(startedAt)) / 1000)) : null;
  // W7's live fields (connected, busy, awake) are passed through as written.
  const s = running ? alive || {} : {};
  const active = pcs.find((pc) => pc.active) || null;
  const out = {
    running,
    version: { running: health?.version || null, installed: VERSION },
    port,
    pid: running ? alive?.pid ?? null : null,
    startedAt: running ? startedAt : null,
    uptimeSeconds,
    manager: running ? alive?.manager || 'unknown' : 'none',
    logFile: alive?.logFile || LOG_FILE,
    pairedPC: active,
    pcs: pcs.length,
    connected: s.connected ?? null,
    busy: s.busy ?? null,
    awake: s.awake ?? null,
    bonjour: s.bonjour ?? null,
    tunnel: live && active ? active.tunnel ?? null : null,
    health: running,
  };
  if (values.json) {
    printJson(out);
    return running ? 0 : 3;
  }

  if (!running) {
    console.log(color.yellow(`The agent is not running (nothing answered on port ${port}).`));
    console.log(`Start it with: ${color.cyan('devbridge-host setup')}, or ${color.cyan('devbridge-host serve')}`);
  } else {
    console.log(color.green(`The agent is running on port ${port}.`));
  }
  const rows = [
    ['Version', running && out.version.running !== VERSION ? `${out.version.running} running, ${VERSION} installed (restart the agent to update)` : VERSION],
    running && ['Pid', out.pid ?? 'unknown'],
    running && ['Uptime', formatUptime(uptimeSeconds) ?? 'unknown'],
    running && ['Started by', out.manager === 'brew' ? 'brew services (run devbridge-host setup once to move it to its own LaunchAgent)' : out.manager],
    ['Log', out.logFile],
    ['Active PC', active ? `${active.name}${live && active.connected ? ' (connected)' : ''}` : 'none (run devbridge-host pair)'],
    ['Paired PCs', `${pcs.length} (devbridge-host pcs)`],
    running && out.connected != null && ['Connected now', describe(out.connected)],
    running && out.busy != null && ['Busy', describe(out.busy, 'no')],
    running && out.awake != null && ['Keep-awake', describeAwake(out.awake)],
    running && ['Bonjour', describeBonjour(out.bonjour)],
    running && live && active && ['Tunnel', describeTunnel(out.tunnel)],
  ].filter(Boolean);
  for (const [k, v] of rows) console.log(`  ${`${k}:`.padEnd(15)}${v}`);
  return running ? 0 : 3;
}

function describe(v, none = 'no') {
  if (v === true) return 'yes';
  if (v === false || v === null || v === '') return none;
  if (typeof v === 'object') return v.name || v.label || v.reason || JSON.stringify(v);
  return String(v);
}

function describeAwake(a) {
  if (typeof a !== 'object' || a === null) return describe(a);
  if (!a.held) return 'off';
  const reasons = Array.isArray(a.reasons) && a.reasons.length ? ` (${a.reasons.join(', ')})` : '';
  return `on${reasons}`;
}

// ---- logs ------------------------------------------------------------------

async function logsCmd(args) {
  const { values } = parseArgs({
    args,
    options: { follow: { type: 'boolean', short: 'f' }, lines: { type: 'string', short: 'n' }, json: { type: 'boolean' } },
  });
  const n = values.lines === undefined ? 50 : Number(values.lines);
  if (!Number.isInteger(n) || n < 0) {
    console.error(`-n must be a whole number, not "${values.lines}".`);
    return USAGE;
  }
  let offset = 0;
  if (fs.existsSync(LOG_FILE)) {
    const fd = fs.openSync(LOG_FILE, 'r');
    try {
      offset = fs.fstatSync(fd).size;
      process.stdout.write(tailLines(fd, offset, n));
    } finally {
      fs.closeSync(fd);
    }
  } else if (!values.follow) {
    console.error(`No log yet at ${LOG_FILE}. The agent writes it when its LaunchAgent runs it (devbridge-host setup).`);
    return 1;
  }
  if (!values.follow) return 0;

  // Poll the size rather than fs.watch: it survives the file being created,
  // truncated or rotated. Only the new bytes are read.
  return new Promise(() => {
    setInterval(() => {
      let size;
      try {
        size = fs.statSync(LOG_FILE).size;
      } catch {
        return; // not there yet
      }
      if (size < offset) offset = 0; // truncated (rotated): start over
      if (size === offset) return;
      const fd = fs.openSync(LOG_FILE, 'r');
      try {
        while (offset < size) {
          const buf = Buffer.alloc(Math.min(size - offset, LOG_CHUNK));
          const read = fs.readSync(fd, buf, 0, buf.length, offset);
          if (!read) break;
          offset += read;
          process.stdout.write(buf.subarray(0, read));
        }
      } finally {
        fs.closeSync(fd);
      }
    }, 500);
  });
}

const LOG_CHUNK = 64 * 1024;

// The last n lines of an open file of `size` bytes, read back from the end in
// growing chunks, so a big log isn't read whole.
function tailLines(fd, size, n) {
  if (n === 0 || size === 0) return '';
  for (let chunk = LOG_CHUNK; ; chunk *= 4) {
    const start = Math.max(0, size - chunk);
    const buf = Buffer.alloc(size - start);
    fs.readSync(fd, buf, 0, buf.length, start);
    const lines = buf.toString('utf8').split('\n');
    if (lines.at(-1) === '') lines.pop();
    // Unless the chunk starts the file, its first line may be cut off: it only
    // counts once there are more than n lines.
    if (start === 0 || lines.length > n) return lines.length ? `${lines.slice(-n).join('\n')}\n` : '';
  }
}
