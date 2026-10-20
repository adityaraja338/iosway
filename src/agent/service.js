// The non-brew way to keep the agent running: a LaunchAgent (com.devbridge.agent)
// in your logged-in session, not a system daemon. The simulator and code signing
// both need that session. Brew users get the same from `brew services`.
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { fileURLToPath } from 'node:url';
import { color } from '../common.js';
import { run, spawnTool } from './exec.js';
import { BREW_LABEL, LAUNCH_AGENTS_DIR, LEGACY_LABEL, LOG_FILE, installedViaBrew, uid } from './paths.js';
import { readStatus } from './runtime.js';

const BIN = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'bin', 'devbridge-agent.js');

// Settings a user may have exported when running `install`; the service should
// see the same ones, since launchd starts it with an almost empty environment.
const CARRIED_ENV = ['DEVBRIDGE_EXTRA_PATH', 'DEVBRIDGE_HOME', 'DEVBRIDGE_LOG_FILE'];

export const plistPath = (label) => path.join(LAUNCH_AGENTS_DIR, `${label}.plist`);
const domain = () => `gui/${uid()}`;

// True when launchd has the job loaded in this user's GUI session.
export async function isLoaded(label) {
  try {
    return (await run('launchctl', ['print', `${domain()}/${label}`])).code === 0;
  } catch {
    return false;
  }
}

const xml = (s) => String(s)
  .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  .replace(/"/g, '&quot;').replace(/'/g, '&apos;');

export function renderPlist({ label = LEGACY_LABEL, programArguments, env = {}, logFile = LOG_FILE }) {
  const strings = (items, indent) => items.map((s) => `${indent}<string>${xml(s)}</string>`).join('\n');
  const envLines = Object.entries(env).map(([k, v]) => `    <key>${xml(k)}</key><string>${xml(v)}</string>`).join('\n');
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>${xml(label)}</string>
  <key>ProgramArguments</key>
  <array>
${strings(programArguments, '    ')}
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key><false/>
  </dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardOutPath</key><string>${xml(logFile)}</string>
  <key>StandardErrorPath</key><string>${xml(logFile)}</string>
  <key>EnvironmentVariables</key>
  <dict>
${envLines}
  </dict>
</dict>
</plist>
`;
}

// Unloads a job; "not loaded" (3, or 113 "could not find service") is fine.
async function bootout(label) {
  const res = await run('launchctl', ['bootout', `${domain()}/${label}`]);
  if (res.code !== 0 && res.code !== 3 && res.code !== 113) {
    throw new Error(`launchctl bootout ${label} failed (exit ${res.code}): ${res.tail.join(' ')}`);
  }
  return res.code === 0;
}

// The 0.4 LaunchAgent has KeepAlive true and now runs `serve`. With brew's agent
// on the port, serve steps aside (exit 0) and launchd restarts it every 10 s,
// forever. When this process is that job and brew runs the other agent, move the
// plist aside (the user's file, so not deleted) and unload the job. bootout ends
// this process too, so it goes last, detached. Returns true when it retired it.
export function retireLegacyJob(other = readStatus()) {
  if (process.env.XPC_SERVICE_NAME !== LEGACY_LABEL) return false;
  if (other?.manager !== 'brew' && !fs.existsSync(plistPath(BREW_LABEL))) return false;
  const file = plistPath(LEGACY_LABEL);
  try {
    if (fs.existsSync(file)) fs.renameSync(file, `${file}.disabled`);
  } catch (err) {
    console.error(`Could not move ${file} aside: ${err.message}`);
  }
  console.log(`Removed the old ${LEGACY_LABEL} LaunchAgent; Homebrew runs the agent now.`);
  try {
    const child = spawnTool('launchctl', ['bootout', `${domain()}/${LEGACY_LABEL}`], { detached: true, stdio: 'ignore' });
    child.on('error', () => {});
    child.unref();
  } catch { /* launchd restarts us; the moved plist stops it at next login */ }
  return true;
}

export async function installCmd(args = []) {
  const { values } = parseArgs({ args, options: { port: { type: 'string' }, json: { type: 'boolean' } } });
  if (values.port !== undefined && !/^\d+$/.test(values.port)) {
    console.error(`--port must be a number, not "${values.port}".`);
    return 64;
  }
  // Two services for one agent would fight over the port.
  if (installedViaBrew() || fs.existsSync(plistPath(BREW_LABEL))) {
    console.error(color.yellow('Homebrew manages this agent, so a separate LaunchAgent isn\'t needed.'));
    console.error(`Start it with: ${color.cyan('brew services start devbridge-agent')}`);
    return 1;
  }

  const env = { LANG: 'en_US.UTF-8' };
  for (const key of CARRIED_ENV) if (process.env[key]) env[key] = process.env[key];
  const file = plistPath(LEGACY_LABEL);
  const programArguments = [process.execPath, BIN, 'serve', ...(values.port ? ['--port', values.port] : [])];
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.mkdirSync(path.dirname(LOG_FILE), { recursive: true });
  fs.writeFileSync(file, renderPlist({ programArguments, env }));

  // bootstrap refuses a job that is already loaded, so unload the old one first.
  await bootout(LEGACY_LABEL);
  const res = await run('launchctl', ['bootstrap', domain(), file]);
  if (res.code !== 0) {
    console.error(color.red(`launchctl bootstrap failed (exit ${res.code}): ${res.tail.join(' ')}`));
    console.error(`The LaunchAgent is at ${file}. Check the log: ${LOG_FILE}`);
    return 1;
  }
  console.log(color.green('Agent installed and started. It starts again when you log in.'));
  console.log(`  LaunchAgent: ${file}`);
  console.log(`  Log:         ${LOG_FILE}`);
  console.log(`\nNext, connect your PC: ${color.cyan('devbridge-agent pair')}`);
  return 0;
}

export async function uninstallCmd(args = []) {
  parseArgs({ args, options: { port: { type: 'string' }, json: { type: 'boolean' } } });
  const file = plistPath(LEGACY_LABEL);
  const wasLoaded = await bootout(LEGACY_LABEL);
  const hadFile = fs.existsSync(file);
  fs.rmSync(file, { force: true });
  if (!wasLoaded && !hadFile) {
    console.log(`No devbridge LaunchAgent was installed (${file}).`);
  } else {
    console.log(color.green('Agent stopped and removed.'));
    if (hadFile) console.log(`  Removed ${file}`);
  }
  if (fs.existsSync(plistPath(BREW_LABEL))) {
    console.log(`Homebrew still manages an agent. Stop it with: ${color.cyan('brew services stop devbridge-agent')}`);
  }
  return 0;
}
