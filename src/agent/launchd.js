import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { run } from './exec.js';

const LABEL = 'com.devbridge.agent';
const xml = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

// Runs the agent inside your logged-in session (a LaunchAgent, not a system
// daemon). The simulator and code signing both need that session.
export async function installLaunchAgent() {
  if (process.platform !== 'darwin') throw new Error('install-agent only works on macOS.');
  const bin = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'bin', 'devbridge.js');
  const plistPath = path.join(os.homedir(), 'Library', 'LaunchAgents', `${LABEL}.plist`);
  const logPath = path.join(os.homedir(), 'Library', 'Logs', 'devbridge-agent.log');
  const pathEnv = ['/opt/homebrew/bin', '/usr/local/bin', path.dirname(process.execPath), '/usr/bin', '/bin', '/usr/sbin', '/sbin'].join(':');
  const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>${LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${xml(process.execPath)}</string>
    <string>${xml(bin)}</string>
    <string>agent</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>${xml(logPath)}</string>
  <key>StandardErrorPath</key><string>${xml(logPath)}</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>${xml(pathEnv)}</string>
    <key>LANG</key><string>en_US.UTF-8</string>
  </dict>
</dict>
</plist>
`;
  fs.mkdirSync(path.dirname(plistPath), { recursive: true });
  fs.writeFileSync(plistPath, plist);
  const domain = `gui/${process.getuid()}`;
  await run('launchctl', ['bootout', domain, plistPath]);
  const res = await run('launchctl', ['bootstrap', domain, plistPath]);
  if (res.code !== 0) throw new Error(`launchctl bootstrap failed: ${res.tail.join(' ')}`);
  return { plistPath, logPath };
}

export async function uninstallLaunchAgent() {
  const plistPath = path.join(os.homedir(), 'Library', 'LaunchAgents', `${LABEL}.plist`);
  await run('launchctl', ['bootout', `gui/${process.getuid()}`, plistPath]);
  fs.rmSync(plistPath, { force: true });
  return { plistPath };
}
