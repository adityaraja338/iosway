import os from 'node:os';
import path from 'node:path';
import { agentHome } from './state.js';

// Read once at import, like agentHome: tests set the env before importing.
const home = os.homedir();

export const LOG_FILE = process.env.IOSWAY_LOG_FILE || path.join(home, 'Library', 'Logs', 'iosway-host.log');
// Crash reports (*.ips), the simulator's apps' included: GET /crashes.
export const CRASH_DIR = process.env.IOSWAY_CRASH_DIR || path.join(home, 'Library', 'Logs', 'DiagnosticReports');
export const STATUS_FILE = path.join(agentHome, 'agent-status.json');
// Tools setup installs without Homebrew (idb_companion). On the agent's PATH
// through agent.json extraPath (addExtraPath in checks.js).
export const HOST_BIN = path.join(agentHome, 'bin');
export const LAUNCH_AGENTS_DIR = path.join(home, 'Library', 'LaunchAgents');
// The agent's LaunchAgent, written by setup/install.
export const AGENT_LABEL = 'com.iosway.host';

// 501 is the first user account on a Mac; only matters off macOS (tests).
export const uid = () => process.getuid?.() ?? 501;

export const isMac = () => process.platform === 'darwin' || Boolean(process.env.IOSWAY_FAKE_TOOLS);

// The name a running host gives in /health.
export const HOST_NAMES = ['iosway-host'];
