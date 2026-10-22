import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DEFAULT_PORT } from '../common.js';

export const agentHome = process.env.DEVBRIDGE_HOME || path.join(os.homedir(), '.devbridge');
export const agentConfigFile = path.join(agentHome, 'agent.json');

// base64url can start with "-", and `devbridge pair <ip> -abc…` then reads the
// token as an option, so draw again until it doesn't.
export function newToken() {
  let token;
  do token = crypto.randomBytes(24).toString('base64url');
  while (token.startsWith('-'));
  return token;
}

// The command a PC pairs with. A token from before newToken can still start with
// "-", so it goes after "--" (both CLIs read what follows as positional).
export function pairCommand(addr, token, port) {
  const portArg = port !== DEFAULT_PORT ? ` --port ${port}` : '';
  return token.startsWith('-')
    ? `devbridge pair ${addr}${portArg} -- ${token}`
    : `devbridge pair ${addr} ${token}${portArg}`;
}

// agent.json. Keys:
// - port
// - agentId: the Mac's identity, 16 random bytes in base64url (created at first start)
// - adminToken: for the Mac-local /admin API, 24 random bytes (created at first start)
// - bonjour: advertise with dns-sd (default true)
// - token: the shared token. Kept on Macs upgraded from 0.6 for 0.7.x, never
//   created on a fresh install, removed in 0.8 (devbridge-agent token --revoke).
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
  if (typeof cfg.agentId !== 'string' || !cfg.agentId) {
    cfg.agentId = crypto.randomBytes(16).toString('base64url');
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

// Deletes the shared token from agent.json. True when there was one.
export function removeSharedToken() {
  const cfg = readAgentConfigSafe();
  if (!cfg.token) return false;
  delete cfg.token;
  saveAgentConfig(cfg);
  return true;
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
