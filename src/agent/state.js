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

export function loadAgentConfig() {
  const file = agentConfigFile;
  fs.mkdirSync(agentHome, { recursive: true });
  if (fs.existsSync(file)) return JSON.parse(fs.readFileSync(file, 'utf8'));
  const cfg = { token: newToken(), port: DEFAULT_PORT };
  fs.writeFileSync(file, JSON.stringify(cfg, null, 2), { mode: 0o600 });
  return cfg;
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
