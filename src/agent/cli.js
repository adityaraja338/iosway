// devbridge-agent: the Mac side of devbridge, as a command (installed by Homebrew).
// main(argv) returns the exit code; bin/devbridge-agent.js sets it.
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import { parseArgs } from 'node:util';
import { DEFAULT_PORT, VERSION, color } from '../common.js';
import { BREW_LABEL, LEGACY_LABEL, LOG_FILE, isMac } from './paths.js';
import { clearStatus, flushStatus, pidAlive, readStatus, writeStatus } from './runtime.js';
import { loadAgentConfig, readAgentConfigSafe } from './state.js';

// Exit codes (sysexits where one fits).
const USAGE = 64;
const UNAVAILABLE = 70;

const HELP = `devbridge-agent ${VERSION}: the Mac side of devbridge (use this Mac's iOS Simulator from a Windows PC)

Usage: devbridge-agent <command> [options]

Getting started:
  setup [--check] [--yes]    Check this Mac and fix what's missing (Xcode, simulators, CocoaPods)
        [--download]         With --yes, also download the iOS Simulator runtime (about 8 GB)
  pair                       Show the command to run on your Windows PC
  status                     Is the agent running? Version, port, paired PC
  doctor                     Check everything, change nothing

Running the agent:
  serve [--port N]           Run the agent in this terminal (brew services runs it for you)
  install [--port N]         Without Homebrew: run the agent at login (a LaunchAgent)
  uninstall                  Remove that LaunchAgent
  logs [-f] [-n N]           Show the agent's log (-f keeps following it)

Housekeeping:
  clean [--yes] [--dry-run]  Free disk space: old builds, idle DerivedData, dead simulators
  token                      Print the pairing token and addresses

Options:
  --json                     Machine-readable output (pair, status, token, setup, doctor, clean)
  --help                     Show this help
  --version                  Print the version

With Homebrew, the agent runs as a service: brew services start devbridge-agent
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
    console.error(`Unknown command "${cmd}". Run devbridge-agent --help to see the commands.`);
    return USAGE;
  }
  if (!isMac()) {
    console.error(`devbridge-agent ${cmd} runs on the Mac. On your Windows PC, use the devbridge command.`);
    return 1;
  }
  try {
    return await handler(args);
  } catch (err) {
    if (err.code?.startsWith?.('ERR_PARSE_ARGS')) {
      console.error(`${err.message}\nRun devbridge-agent --help for usage.`);
      return USAGE;
    }
    throw err;
  }
}

const COMMANDS = {
  serve: serveCmd,
  token: tokenCmd,
  pair: pairCmd,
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

// GET /health on this Mac. The parsed body when a devbridge agent answers, else null.
export function agentHealth(port, timeoutMs = 1500) {
  return new Promise((resolve) => {
    const req = http.get({ host: '127.0.0.1', port, path: '/health', timeout: timeoutMs }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        try {
          const body = JSON.parse(Buffer.concat(chunks).toString());
          resolve(res.statusCode === 200 && body?.name === 'devbridge-agent' ? body : null);
        } catch {
          resolve(null);
        }
      });
      res.on('error', () => resolve(null));
    });
    req.on('timeout', () => req.destroy());
    req.on('error', () => resolve(null));
  });
}

// The port the agent listens on: the running agent's, else agent.json's.
function agentPort(status = readStatus()) {
  if (status?.port && pidAlive(status.pid)) return Number(status.port);
  return Number(process.env.DEVBRIDGE_PORT || readAgentConfigSafe().port || DEFAULT_PORT);
}

const pairCommand = (addr, token, port) => `devbridge pair ${addr} ${token}${port !== DEFAULT_PORT ? ` --port ${port}` : ''}`;

function managerOf(env = process.env) {
  if (env.XPC_SERVICE_NAME === BREW_LABEL) return 'brew';
  if (env.XPC_SERVICE_NAME === LEGACY_LABEL) return 'launchd';
  return 'foreground';
}

function printJson(value) {
  console.log(JSON.stringify(value, null, 2));
}

// ---- serve -----------------------------------------------------------------

const ROTATE_BYTES = 10 * 1024 * 1024;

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
  if (prev && prev.pid !== process.pid && pidAlive(prev.pid) && prev.port && await agentHealth(prev.port)) {
    const how = { brew: 'by brew services', launchd: 'by the LaunchAgent', foreground: 'in a terminal' }[prev.manager] || 'elsewhere';
    console.log(`Another devbridge agent is already running ${how} (pid ${prev.pid}, port ${prev.port}).`);
    return 0;
  }

  if (process.env.XPC_SERVICE_NAME) rotateLog();
  const cfg = loadAgentConfig();
  const port = Number(values.port ?? (process.env.DEVBRIDGE_PORT || cfg.port));
  clearStatus();
  writeStatus({
    pid: process.pid,
    port,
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

  if (!server || typeof server.on !== 'function') return new Promise(() => {});
  const listening = () => {
    const actual = server.address()?.port;
    if (actual) writeStatus({ port: actual });
    flushStatus(); // `status` and a second `serve` read it right away
  };
  if (server.listening) listening();
  else server.once('listening', listening);
  // Runs until a signal; resolves only if the server closes on its own.
  return new Promise((resolve) => server.once('close', () => resolve(0)));
}

// ---- token / pair ----------------------------------------------------------

async function pairingInfo() {
  const cfg = loadAgentConfig();
  const port = agentPort();
  const addrs = addresses();
  return { token: cfg.token, port, addresses: addrs, pairedPC: await pairedPC() };
}

function printPairCommands(info) {
  for (const a of info.addresses.length ? info.addresses : ['<mac-ip>']) {
    console.log(color.cyan(`  ${pairCommand(a, info.token, info.port)}`));
  }
}

function printPairedPC(info) {
  if (info.pairedPC) {
    const since = info.pairedPC.pairedAt ? ` (since ${info.pairedPC.pairedAt})` : '';
    console.log(`\nPaired PC: ${info.pairedPC.name}${since}. Pairing another PC replaces it.`);
  } else {
    console.log('\nNo PC is paired yet.');
  }
}

async function tokenCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' } } });
  const info = await pairingInfo();
  if (values.json) {
    printJson(info);
    return 0;
  }
  console.log(`Token: ${info.token}`);
  console.log('\nPair from your Windows PC with:');
  printPairCommands(info);
  printPairedPC(info);
  return 0;
}

// M3 replaces the body with code pairing; the name, flags and JSON keys stay.
async function pairCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' } } });
  const port = agentPort();
  const health = await agentHealth(port);
  if (!health) {
    if (values.json) printJson({ running: false, port, error: 'The agent is not running.' });
    else {
      console.error(color.yellow(`The agent isn't running (nothing answered on port ${port}).`));
      console.error(`Start it with: ${color.cyan('brew services start devbridge-agent')}`);
      console.error(`or, in this terminal: ${color.cyan('devbridge-agent serve')}`);
    }
    return 2;
  }
  const info = await pairingInfo();
  if (values.json) {
    printJson({ running: true, ...info });
    return 0;
  }
  console.log('On your Windows PC, run:');
  printPairCommands(info);
  printPairedPC(info);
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

async function statusCmd(args) {
  const { values } = parseArgs({ args, options: { json: { type: 'boolean' } } });
  const raw = readStatus();
  const alive = raw && pidAlive(raw.pid) ? raw : null; // a crashed agent leaves its file behind
  const port = agentPort(raw);
  const health = await agentHealth(port);
  const running = Boolean(health);
  const startedAt = alive?.startedAt || null;
  const uptimeSeconds = running && startedAt ? Math.max(0, Math.round((Date.now() - Date.parse(startedAt)) / 1000)) : null;
  // W7's live fields (connected, busy, awake) are passed through as written.
  const s = running ? alive || {} : {};
  const out = {
    running,
    version: { running: health?.version || null, installed: VERSION },
    port,
    pid: running ? alive?.pid ?? null : null,
    startedAt: running ? startedAt : null,
    uptimeSeconds,
    manager: running ? alive?.manager || 'unknown' : 'none',
    logFile: alive?.logFile || LOG_FILE,
    pairedPC: await pairedPC(),
    connected: s.connected ?? null,
    busy: s.busy ?? null,
    awake: s.awake ?? null,
    health: running,
  };
  if (values.json) {
    printJson(out);
    return running ? 0 : 3;
  }

  if (!running) {
    console.log(color.yellow(`The agent is not running (nothing answered on port ${port}).`));
    console.log(`Start it with: ${color.cyan('brew services start devbridge-agent')}, or ${color.cyan('devbridge-agent serve')}`);
  } else {
    console.log(color.green(`The agent is running on port ${port}.`));
  }
  const rows = [
    ['Version', running && out.version.running !== VERSION ? `${out.version.running} running, ${VERSION} installed (restart the agent to update)` : VERSION],
    running && ['Pid', out.pid ?? 'unknown'],
    running && ['Uptime', formatUptime(uptimeSeconds) ?? 'unknown'],
    running && ['Started by', out.manager],
    ['Log', out.logFile],
    ['Paired PC', out.pairedPC ? out.pairedPC.name : 'none (run devbridge-agent pair)'],
    running && out.connected != null && ['Connected now', describe(out.connected)],
    running && out.busy != null && ['Busy', describe(out.busy, 'no')],
    running && out.awake != null && ['Keep-awake', describeAwake(out.awake)],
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
    const text = fs.readFileSync(LOG_FILE, 'utf8');
    offset = Buffer.byteLength(text);
    const lines = text.split('\n');
    if (lines.at(-1) === '') lines.pop();
    if (n > 0 && lines.length) process.stdout.write(`${lines.slice(-n).join('\n')}\n`);
  } else if (!values.follow) {
    console.error(`No log yet at ${LOG_FILE}. The agent writes it when brew services or install runs it.`);
    return 1;
  }
  if (!values.follow) return 0;

  // Poll rather than fs.watch: it survives the file being created, truncated or rotated.
  return new Promise(() => {
    fs.watchFile(LOG_FILE, { interval: 500 }, (cur) => {
      if (cur.size < offset) offset = 0; // truncated (rotated)
      if (cur.size === offset) return;
      const fd = fs.openSync(LOG_FILE, 'r');
      try {
        const buf = Buffer.alloc(cur.size - offset);
        fs.readSync(fd, buf, 0, buf.length, offset);
        offset = cur.size;
        process.stdout.write(buf);
      } finally {
        fs.closeSync(fd);
      }
    });
  });
}
