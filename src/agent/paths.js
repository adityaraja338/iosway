import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { agentHome } from './state.js';

// Read once at import, like agentHome: tests set the env before importing.
const home = os.homedir();

export const LOG_FILE = process.env.DEVBRIDGE_LOG_FILE || path.join(home, 'Library', 'Logs', 'devbridge-agent.log');
export const STATUS_FILE = path.join(agentHome, 'agent-status.json');
// Tools setup installs without Homebrew (idb_companion). On the agent's PATH
// through agent.json extraPath (addExtraPath in checks.js).
export const HOST_BIN = path.join(agentHome, 'bin');
export const LAUNCH_AGENTS_DIR = path.join(home, 'Library', 'LaunchAgents');
// The agent's LaunchAgent, written by setup/install for every install (npm or brew).
export const AGENT_LABEL = 'com.devbridge.agent';
export const LEGACY_LABEL = AGENT_LABEL; // its name before 0.8, still imported elsewhere
// The launchd labels `brew services` gave the agent before 0.8 (sh.brew.<formula>
// in newer Homebrew, homebrew.mxcl.<formula> before). Legacy now: setup moves
// such an agent to AGENT_LABEL.
export const BREW_LABELS = ['sh.brew.devbridge-host', 'homebrew.mxcl.devbridge-host', 'sh.brew.devbridge-agent', 'homebrew.mxcl.devbridge-agent'];
export const isBrewLabel = (label) => BREW_LABELS.includes(label);
export const brewFormulaOf = (label) => label.replace(/^(sh\.brew\.|homebrew\.mxcl\.)/, '');
// The brew service's plist in ~/Library/LaunchAgents, or null when brew hasn't
// written one (`brew services start` has never run).
export const brewPlist = () => BREW_LABELS.map((l) => path.join(LAUNCH_AGENTS_DIR, `${l}.plist`)).find((f) => fs.existsSync(f)) || null;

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

// brew links bin/devbridge-host into its prefix; the real file lives in the Cellar.
// This module is checked too, for callers not started from the bin (tests, REPL).
export function installedViaBrew() {
  const markers = ['/Cellar/devbridge-host/', '/Cellar/devbridge-agent/'];
  return [process.argv[1], fileURLToPath(import.meta.url)].some((f) => f && markers.some((m) => realPath(f).includes(m)));
}

// The name a running host gives in /health: devbridge-host since 0.8, devbridge-agent before.
export const HOST_NAMES = ['devbridge-host', 'devbridge-agent'];
