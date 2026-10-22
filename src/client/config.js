import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const configDir = process.env.DEVBRIDGE_CLIENT_HOME
  || (process.env.APPDATA ? path.join(process.env.APPDATA, 'devbridge') : path.join(os.homedir(), '.config', 'devbridge'));
const configFile = path.join(configDir, 'config.json');

export function loadConfig() {
  try {
    return JSON.parse(fs.readFileSync(configFile, 'utf8'));
  } catch {
    return null;
  }
}

export function saveConfig(cfg) {
  fs.mkdirSync(configDir, { recursive: true });
  fs.writeFileSync(configFile, JSON.stringify(cfg, null, 2), { mode: 0o600 });
  return configFile;
}

// Identifies this PC to the Mac, which only works with the PC it's paired with.
// base64url can start with "-", which `devbridge-agent unpair <id>` would read as
// an option, so draw again until it doesn't (as newToken does on the Mac).
export function newClientId() {
  let id;
  do id = crypto.randomBytes(16).toString('base64url');
  while (id.startsWith('-'));
  return id;
}

export function requireConfig() {
  const cfg = loadConfig();
  if (!cfg?.host || !cfg?.token) throw new Error('Not paired with a Mac yet. Run: devbridge pair <mac-ip> <token>');
  if (!cfg.clientId) {
    cfg.clientId = newClientId();
    saveConfig(cfg);
  }
  return cfg;
}
