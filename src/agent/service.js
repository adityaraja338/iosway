// How the agent keeps running: a LaunchAgent (com.devbridge.agent) in your
// logged-in session, not a system daemon. The simulator and code signing both
// need that session.
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { fileURLToPath } from 'node:url';
import { color } from '../common.js';
import { run, spawnTool } from './exec.js';
import { AGENT_LABEL, LAUNCH_AGENTS_DIR, LOG_FILE, uid } from './paths.js';

const BIN = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'bin', 'devbridge-host.js');

// Settings a user may have exported when running `install`; the service should
// see the same ones, since launchd starts it with an almost empty environment.
const CARRIED_ENV = ['DEVBRIDGE_EXTRA_PATH', 'DEVBRIDGE_HOME', 'DEVBRIDGE_LOG_FILE', 'DEVBRIDGE_TUNNEL_PORT_OFFSET'];

// The CARRIED_ENV values an existing plist has, so running setup again (after
// an upgrade, say) keeps them unless the shell sets them anew.
const unxml = (s) => s.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&amp;/g, '&');
export function plistEnv(text) {
  const env = {};
  for (const [, k, v] of text.matchAll(/<key>([A-Z_]+)<\/key><string>([^<]*)<\/string>/g)) {
    if (CARRIED_ENV.includes(k)) env[k] = unxml(v);
  }
  return env;
}

// A Homebrew Cellar path names one version (…/Cellar/node/25.1.0/…), gone after
// `brew upgrade`; its opt link (…/opt/node/…) follows upgrades.
export const stablePath = (p) => p.replace(/\/Cellar\/([^/]+)\/[^/]+\//, '/opt/$1/');

export const plistPath = (label) => path.join(LAUNCH_AGENTS_DIR, `${label}.plist`);
const domain = () => `gui/${uid()}`;

const xml = (s) => String(s)
  .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  .replace(/"/g, '&quot;').replace(/'/g, '&apos;');

export function renderPlist({ label = AGENT_LABEL, programArguments, env = {}, logFile = LOG_FILE }) {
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
  <key>KeepAlive</key><true/>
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

export async function installCmd(args = []) {
  const { values } = parseArgs({ args, options: { port: { type: 'string' }, json: { type: 'boolean' } } });
  if (values.port !== undefined && !/^\d+$/.test(values.port)) {
    console.error(`--port must be a number, not "${values.port}".`);
    return 64;
  }
  const file = plistPath(AGENT_LABEL);
  let kept = {};
  try { kept = plistEnv(fs.readFileSync(file, 'utf8')); } catch { /* no plist yet */ }
  const env = { LANG: 'en_US.UTF-8', ...kept };
  for (const key of CARRIED_ENV) if (process.env[key]) env[key] = process.env[key];
  const programArguments = [stablePath(process.execPath), stablePath(BIN), 'serve', ...(values.port ? ['--port', values.port] : [])];
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.mkdirSync(path.dirname(LOG_FILE), { recursive: true });
  fs.writeFileSync(file, renderPlist({ programArguments, env }));

  // bootstrap refuses a job that is already loaded, so unload the old one first.
  await bootout(AGENT_LABEL);
  const res = await run('launchctl', ['bootstrap', domain(), file]);
  if (res.code !== 0) {
    console.error(color.red(`launchctl bootstrap failed (exit ${res.code}): ${res.tail.join(' ')}`));
    console.error(`The LaunchAgent is at ${file}. Check the log: ${LOG_FILE}`);
    return 1;
  }
  console.log(color.green('Agent installed and started. It starts again when you log in.'));
  console.log(`  LaunchAgent: ${file}`);
  console.log(`  Log:         ${LOG_FILE}`);
  console.log(`\nNext, connect your computer: ${color.cyan('devbridge-host pair')}`);
  return 0;
}

export async function uninstallCmd(args = []) {
  parseArgs({ args, options: { port: { type: 'string' }, json: { type: 'boolean' } } });
  const file = plistPath(AGENT_LABEL);
  const wasLoaded = await bootout(AGENT_LABEL);
  const hadFile = fs.existsSync(file);
  fs.rmSync(file, { force: true });
  if (!wasLoaded && !hadFile) {
    console.log(`No devbridge LaunchAgent was installed (${file}).`);
  } else {
    console.log(color.green('Agent stopped and removed.'));
    if (hadFile) console.log(`  Removed ${file}`);
  }
  return 0;
}
