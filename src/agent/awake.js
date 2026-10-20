// Keeps the Mac from idle-sleeping while a PC is connected or a sync or build
// runs: one `caffeinate -i -w <agent pid>` for all holds. After the last hold
// ends it stays a while (DEVBRIDGE_AWAKE_GRACE_MS, default 2 minutes), so a PC
// that reconnects or runs again soon doesn't find the Mac asleep. caffeinate
// exits on its own if the agent dies (-w).
import { spawnTool } from './exec.js';
import { isMac } from './paths.js';
import { writeStatus } from './runtime.js';

let lastLog = null;
// Only changes: a sync right after another (manifest, then upload) logs once.
const log = (msg) => {
  if (msg === lastLog) return;
  lastLog = msg;
  console.log(`[${new Date().toISOString()}] awake: ${msg}`);
};

const holds = new Map(); // reason -> number of active holds
let since = null; // when the current hold period began
let child = null;
let graceTimer = null;
let warned = false;

const graceMs = () => {
  const ms = Number(process.env.DEVBRIDGE_AWAKE_GRACE_MS);
  return Number.isFinite(ms) && ms >= 0 ? ms : 120_000;
};

export function awakeStatus() {
  return { held: holds.size > 0, reasons: [...holds.keys()], since };
}

const report = () => writeStatus({ awake: awakeStatus() });

function startCaffeinate() {
  if (child) return;
  let proc;
  try {
    proc = spawnTool('caffeinate', ['-i', '-w', String(process.pid)], { stdio: 'ignore' });
  } catch (err) {
    failed(err);
    return;
  }
  child = proc;
  proc.unref();
  proc.on('error', (err) => {
    if (child === proc) child = null;
    failed(err);
  });
  proc.on('exit', () => {
    if (child !== proc) return; // stopped on purpose, or already replaced
    child = null;
    if (holds.size) respawnSoon();
  });
}

// caffeinate died (killed by hand, say) while the Mac should stay awake: start
// another after DEVBRIDGE_AWAKE_RESPAWN_MS (default 5 s), so one that keeps
// dying restarts at most that often. One log line per burst of respawns.
const respawnMs = () => {
  const ms = Number(process.env.DEVBRIDGE_AWAKE_RESPAWN_MS);
  return Number.isFinite(ms) && ms >= 0 ? ms : 5_000;
};
let respawnTimer = null;
let lastRespawn = 0;
let respawnLogged = false;

function respawnSoon() {
  if (respawnTimer) return;
  // A caffeinate that lived a while since the last respawn starts a new burst.
  if (Date.now() - lastRespawn > 2 * respawnMs() + 1000) respawnLogged = false;
  if (!respawnLogged) {
    respawnLogged = true;
    console.log(`[${new Date().toISOString()}] awake: caffeinate exited while the Mac should stay awake; starting it again`);
  }
  respawnTimer = setTimeout(() => {
    respawnTimer = null;
    if (!holds.size || child) return;
    lastRespawn = Date.now();
    startCaffeinate();
  }, respawnMs());
  respawnTimer.unref();
}

function failed(err) {
  if (warned) return;
  warned = true;
  log(`could not start caffeinate, so the Mac may sleep while in use: ${err.message}`);
}

function stopCaffeinate() {
  graceTimer = null;
  if (holds.size) return;
  if (child) {
    try { child.kill('SIGTERM'); } catch { /* already gone */ }
    child = null;
  }
  log('the Mac may sleep again');
}

// Returns release(); calling it more than once does nothing.
export function hold(reason) {
  if (!isMac()) return () => {};
  const fresh = !holds.has(reason);
  holds.set(reason, (holds.get(reason) || 0) + 1);
  if (graceTimer) {
    clearTimeout(graceTimer);
    graceTimer = null;
  }
  if (!since) since = new Date().toISOString();
  startCaffeinate();
  if (fresh) {
    log(`keeping the Mac awake: ${awakeStatus().reasons.join(', ')}`);
    report();
  }

  let released = false;
  return () => {
    if (released) return;
    released = true;
    const n = holds.get(reason) - 1;
    if (n > 0) {
      holds.set(reason, n);
      return;
    }
    holds.delete(reason);
    if (holds.size) {
      log(`keeping the Mac awake: ${awakeStatus().reasons.join(', ')}`);
    } else {
      since = null;
      graceTimer = setTimeout(stopCaffeinate, graceMs());
      graceTimer.unref();
    }
    report();
  };
}
