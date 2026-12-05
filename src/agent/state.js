import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DEFAULT_PORT } from '../common.js';

export const agentHome = process.env.IOSWAY_HOME || path.join(os.homedir(), '.iosway');
export const agentConfigFile = path.join(agentHome, 'agent.json');

// base64url can start with "-", which a command line reads as an option, so
// draw again until it doesn't.
export function newToken() {
  let token;
  do token = crypto.randomBytes(24).toString('base64url');
  while (token.startsWith('-'));
  return token;
}

// agent.json. Keys:
// - port
// - adminToken: for the Mac-local /admin API, 24 random bytes (created at first start)
// - bonjour: advertise with dns-sd (default true)
// - extraPath (see readAgentConfigSafe)
export function loadAgentConfig() {
  const file = agentConfigFile;
  fs.mkdirSync(agentHome, { recursive: true });
  let cfg = fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : null;
  let changed = false;
  if (!cfg || typeof cfg !== 'object' || Array.isArray(cfg)) {
    cfg = { port: DEFAULT_PORT };
    changed = true;
  }
  if (typeof cfg.adminToken !== 'string' || !cfg.adminToken) {
    cfg.adminToken = newToken();
    changed = true;
  }
  if (cfg.bonjour === undefined) {
    cfg.bonjour = true;
    changed = true;
  }
  if (changed) saveAgentConfig(cfg);
  return cfg;
}

// Writes agent.json (0600) through a temp file, so a reader never sees half of it.
export function saveAgentConfig(cfg) {
  fs.mkdirSync(agentHome, { recursive: true });
  const tmp = `${agentConfigFile}.${process.pid}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(cfg, null, 2), { mode: 0o600 });
  try { fs.chmodSync(tmp, 0o600); } catch { /* not on Windows */ }
  fs.renameSync(tmp, agentConfigFile);
}

// The Mac's name for pairing, /health and Bonjour: macinfo.computerName()
// (`scutil --get ComputerName`), else os.hostname() without ".local". Asked
// once per process (a promise).
const hostName = () => os.hostname().replace(/\.local$/i, '') || 'Mac';
let macNameAsked = null;
let macNameKnown = null;
export function macName() {
  macNameAsked ??= (async () => {
    let name = null;
    try {
      // macinfo.js imports exec.js, which imports this module: load it when first needed.
      const { computerName } = await import('./macinfo.js');
      name = await computerName();
    } catch { /* no scutil */ }
    macNameKnown = String(name || '').replace(/[\r\n]/g, ' ').trim().slice(0, 63) || hostName();
    return macNameKnown;
  })();
  return macNameAsked;
}

// macName() without waiting: the answer once known, else the hostname.
export const macNameNow = () => macNameKnown || hostName();

// The host ID (agentId everywhere): 9 digits from the Mac's hardware UUID, so
// it survives a reinstall or a deleted ~/.iosway, and the UUID itself is never
// sent. The prefix keeps it from matching other apps' hashes of the same UUID.
export function hostIdFrom(uuid) {
  const h = crypto.createHash('sha256').update(`iosway-host-id:${uuid}`).digest();
  return (h.readBigUInt64BE(0) % 1_000_000_000n).toString().padStart(9, '0');
}

// "740078558" -> "740 078 558", as a person reads it out.
export const formatHostId = (id) => String(id).replace(/(.{3})(?=.)/g, '$1 ');

// The IOPlatformUUID from ioreg, hashed (hostIdFrom). Asked once per process.
// No UUID is an error, not a random ID: a host that changes ID is a new Mac to
// every PC.
let hostIdAsked = null;
export function hostId() {
  hostIdAsked ??= (async () => {
    const { probe } = await import('./macinfo.js'); // see macName()
    const out = await probe('ioreg', ['-rd1', '-c', 'IOPlatformExpertDevice']);
    const uuid = out?.match(/"IOPlatformUUID" = "([^"]+)"/)?.[1];
    if (!uuid) throw new Error("Can't read this Mac's hardware ID (ioreg)");
    return hostIdFrom(uuid);
  })();
  return hostIdAsked;
}

// For readers that must not create agent.json or a token as a side effect
// (agentEnv, CLI checks). Missing or unreadable means {}. Optional keys:
// extraPath, a PATH-style string or an array of folders put first on the agent's PATH.
export function readAgentConfigSafe() {
  try {
    const cfg = JSON.parse(fs.readFileSync(agentConfigFile, 'utf8'));
    return cfg && typeof cfg === 'object' ? cfg : {};
  } catch {
    return {};
  }
}

export function projectPaths(id) {
  const base = path.join(agentHome, 'projects', id);
  return {
    base,
    src: path.join(base, 'src'),
    derived: path.join(base, 'DerivedData'),
    builds: path.join(base, 'builds'),
    logs: path.join(base, 'logs'),
    state: path.join(base, 'state.json'),
  };
}

export function loadState(id) {
  const p = projectPaths(id);
  try {
    return JSON.parse(fs.readFileSync(p.state, 'utf8'));
  } catch {
    return { manifest: {}, pending: [], lockHash: null, lastRun: null };
  }
}

export function saveState(id, state) {
  const p = projectPaths(id);
  fs.mkdirSync(p.base, { recursive: true });
  const tmp = `${p.state}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(state));
  fs.renameSync(tmp, p.state);
}
