// Bonjour advertising (docs/protocol.md, "Bonjour"): after listen, the agent
// runs
//   dns-sd -R "<macName>" _devbridge._tcp local <port> id=<agentId> name=<macName> proto=2 port=<port> ver=<VERSION>
// through spawnTool, logs "Name Registered" / "Name Conflict" and writes
// bonjour: { state, name } to the status file, restarts it with a backoff
// (1 s up to 30 s) if it exits, and kills it on SIGTERM, SIGINT and SIGHUP
// (server.js calls stop(); an exit hook here covers the rest).
// Off with agent.json `bonjour: false` or DEVBRIDGE_BONJOUR=0.
//
// state: "starting" (the first dns-sd runs, nothing registered yet),
// "registered", "failed" (it exited, couldn't start, or the name was taken; it
// stays "failed" through the retries until a registration succeeds) or "off".
import readline from 'node:readline';
import { MIN_CLIENT_PROTOCOL, PROTOCOL, VERSION } from '../common.js';
import { spawnTool } from './exec.js';
import { computerName } from './macinfo.js';
import { writeStatus } from './runtime.js';
import { readAgentConfigSafe } from './state.js';

export const SERVICE_TYPE = '_devbridge._tcp';
export const BACKOFF_MIN_MS = 1000;
export const BACKOFF_MAX_MS = 30_000;

const log = (msg) => console.log(`[${new Date().toISOString()}] bonjour: ${msg}`);

let run = null; // { port, agentId, macName, child, timer, backoff, stopped }
let current = { state: 'off', name: null };
let exitHooked = false;

function setStatus(state, name) {
  current = { state, name: name ?? null };
  writeStatus({ bonjour: current });
}

// Whether advertising is turned off (agent.json bonjour: false, DEVBRIDGE_BONJOUR=0).
export function disabled() {
  const env = String(process.env.DEVBRIDGE_BONJOUR ?? '').trim().toLowerCase();
  if (['0', 'false', 'off', 'no'].includes(env)) return true;
  return readAgentConfigSafe().bonjour === false;
}

// The protocol the TXT record advertises: the agent's newest (protocolMax),
// lowered by the test-only DEVBRIDGE_FAKE_PROTOCOL as /health does.
function protocolMax() {
  const fake = Number(process.env.DEVBRIDGE_FAKE_PROTOCOL);
  return Number.isInteger(fake) && fake >= MIN_CLIENT_PROTOCOL && fake < PROTOCOL ? fake : PROTOCOL;
}

// A TXT string is at most 255 bytes, a DNS label (the service name) 63.
function clip(text, maxBytes) {
  let s = String(text);
  while (Buffer.byteLength(s) > maxBytes) s = s.slice(0, -1);
  return s;
}

// dns-sd's arguments for one registration.
export function registerArgs({ port, agentId, macName }) {
  const name = clip(macName, 63);
  const txt = [
    ...(agentId ? [`id=${agentId}`] : []),
    `name=${name}`,
    `proto=${protocolMax()}`,
    `port=${port}`,
    `ver=${VERSION}`,
  ].map((kv) => clip(kv, 255));
  return ['-R', name, SERVICE_TYPE, 'local', String(port), ...txt];
}

// Starts advertising. Safe to call once; a second call restarts with the new
// values. `macName` defaults to macinfo.computerName().
export function start({ port, agentId, macName } = {}) {
  stop();
  // The status file is written a tick later: `serve` replaces the whole file
  // in its own 'listening' handler, which runs after the one calling start().
  if (disabled()) {
    log('off (agent.json "bonjour": false or DEVBRIDGE_BONJOUR=0)');
    current = { state: 'off', name: null };
    queueMicrotask(() => { if (!run) setStatus('off', null); });
    return;
  }
  if (!port) return;
  if (!exitHooked) {
    exitHooked = true;
    process.once('exit', () => kill(run?.child));
  }
  const r = { port, agentId, macName, child: null, timer: null, backoff: BACKOFF_MIN_MS, stopped: false };
  run = r;
  current = { state: 'starting', name: macName || null };
  (macName ? Promise.resolve(macName) : computerName()).then((name) => {
    if (r.stopped) return;
    r.macName = name;
    setStatus('starting', name);
    spawnOnce(r);
  });
}

function spawnOnce(r) {
  r.timer = null;
  let child;
  try {
    child = spawnTool('dns-sd', registerArgs(r), { stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (err) {
    return ended(r, null, `could not start dns-sd: ${err.message}`);
  }
  r.child = child; // the state stays "failed" through retries, until it registers
  // dns-sd alone must not keep this process alive (the server does that); the
  // exit hook kills it.
  child.unref();
  child.stdout?.unref?.();
  child.stderr?.unref?.();
  let done = false;
  const finish = (why) => {
    if (done) return;
    done = true;
    if (r.child === child) r.child = null;
    ended(r, child, why);
  };
  child.on('error', (err) => finish(err.code === 'ENOENT' ? 'dns-sd is not installed' : `dns-sd: ${err.message}`));
  child.on('close', (code, signal) => finish(`dns-sd exited (${signal || `code ${code}`})`));
  for (const stream of [child.stdout, child.stderr]) {
    readline.createInterface({ input: stream }).on('line', (line) => onLine(r, child, line));
  }
}

// "Got a reply for service Test Mac._devbridge._tcp.local.: Name now registered and active"
// (the name can differ from the one asked for: mDNSResponder renames on a conflict).
const REPLY = /Got a reply for service (.+?)\._devbridge\._tcp\.?(?:local\.?)?:\s*(.*)$/i;

function onLine(r, child, line) {
  if (r.stopped || r.child !== child) return;
  const m = REPLY.exec(line);
  const name = m?.[1] || r.macName;
  const what = m?.[2] || line;
  if (/Name now registered and active|Name Registered/i.test(what)) {
    r.backoff = BACKOFF_MIN_MS;
    log(`Name Registered: "${name}" (${SERVICE_TYPE}, port ${r.port})`);
    setStatus('registered', name);
  } else if (/Name in use|Name Conflict/i.test(what)) {
    log(`Name Conflict: "${name}" is taken on this network`);
    setStatus('failed', name);
  } else if (/registration removed/i.test(what)) {
    log(`"${name}" is no longer registered`);
    setStatus('failed', name);
  } else if (/error|failed|-65\d\d\d/i.test(line)) {
    log(`dns-sd: ${line.trim()}`);
  }
}

function ended(r, child, why) {
  if (r.stopped || run !== r) return;
  const wait = r.backoff;
  r.backoff = Math.min(r.backoff * 2, BACKOFF_MAX_MS);
  log(`${why}; trying again in ${Math.round(wait / 1000)} s`);
  setStatus('failed', current.name || r.macName);
  r.timer = setTimeout(() => spawnOnce(r), wait);
  r.timer.unref();
}

function kill(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  try { child.kill('SIGTERM'); } catch { /* gone */ }
}

// Stops advertising (kills dns-sd and cancels any restart).
export function stop() {
  const r = run;
  run = null;
  if (!r) return;
  r.stopped = true;
  clearTimeout(r.timer);
  kill(r.child);
  r.child = null;
  setStatus('off', null);
}

// { state: "starting" | "registered" | "failed" | "off", name }, for /info and the status file.
export function status() {
  return { ...current };
}
