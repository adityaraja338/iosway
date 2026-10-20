import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { agentHome } from './state.js';

// Read once at import, like agentHome: tests set the env before importing.
const home = os.homedir();

export const LOG_FILE = process.env.DEVBRIDGE_LOG_FILE || path.join(home, 'Library', 'Logs', 'devbridge-agent.log');
export const STATUS_FILE = path.join(agentHome, 'agent-status.json');
export const LAUNCH_AGENTS_DIR = path.join(home, 'Library', 'LaunchAgents');
export const LEGACY_LABEL = 'com.devbridge.agent';
export const BREW_LABEL = 'homebrew.mxcl.devbridge-agent';

// 501 is the first user account on a Mac; only matters off macOS (tests).
export const uid = () => process.getuid?.() ?? 501;

export const isMac = () => process.platform === 'darwin' || Boolean(process.env.DEVBRIDGE_FAKE_TOOLS);

function realPath(file) {
  try {
    return fs.realpathSync(file).replace(/\\/g, '/');
  } catch {
    return '';
  }
}

// brew links bin/devbridge-agent into its prefix; the real file lives in the Cellar.
// This module is checked too, for callers not started from the bin (tests, REPL).
export function installedViaBrew() {
  const marker = '/Cellar/devbridge-agent/';
  return [process.argv[1], fileURLToPath(import.meta.url)].some((f) => f && realPath(f).includes(marker));
}
