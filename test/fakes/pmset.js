// Fake `pmset`: `-g` (settings, with womp and autorestart from state),
// `-g assertions` (PreventUserIdleSystemSleep etc. while a fake caffeinate is
// alive), and `-a|-b|-c|-u <key> <value>...` (needs root; sets womp/autorestart).
import { fail, isRoot, pidAlive, readState, start, writeState } from './_lib.js';

const args = start('pmset');
const state = readState();
const live = state.caffeinate.filter((c) => pidAlive(c.pid));

// caffeinate flag -> the assertion it holds.
const ASSERTS = { '-i': 'PreventUserIdleSystemSleep', '-d': 'PreventUserIdleDisplaySleep', '-m': 'PreventDiskIdle', '-s': 'PreventSystemSleep', '-u': 'UserIsActive' };
const held = (c) => {
  const kinds = c.args.filter((a) => ASSERTS[a]).map((a) => ASSERTS[a]);
  return kinds.length ? kinds : ['PreventUserIdleSystemSleep'];
};

if (args[0] === '-g' && args[1] === 'assertions') {
  const counts = Object.fromEntries(['BackgroundTask', 'ApplePushServiceTask', 'UserIsActive', 'PreventUserIdleDisplaySleep',
    'PreventSystemSleep', 'ExternalMedia', 'PreventUserIdleSystemSleep', 'NetworkClientActive'].map((k) => [k, 0]));
  for (const c of live) for (const k of held(c)) counts[k] = 1;
  const lines = [`${new Date().toISOString().replace('T', ' ').slice(0, 19)} +0000 `, 'Assertion status system-wide:'];
  for (const [k, v] of Object.entries(counts)) lines.push(`   ${k.padEnd(30)} ${v}`);
  lines.push('Listed by owning process:');
  for (const c of live) {
    for (const k of held(c)) {
      lines.push(`   pid ${c.pid}(caffeinate): [0x0000a1b2000192c3] 00:00:05 ${k} named: "caffeinate command-line tool" `);
      const w = c.args.indexOf('-w');
      if (w >= 0) lines.push(`\tDetails: caffeinate asserting on behalf of PID ${c.args[w + 1]}`);
      lines.push('\tLocalized=THE CAFFEINATE TOOL IS PREVENTING SLEEP.');
    }
  }
  lines.push('No kernel assertions.');
  console.log(lines.join('\n'));
} else if (args[0] === '-g') {
  const sleep = live.length ? '1 (sleep prevented by caffeinate)' : '1';
  const rows = [['standby', 0], ['Sleep On Power Button', 1], ['hibernatefile', '/var/vm/sleepimage'], ['powernap', 1],
    ['networkoversleep', 0], ['disksleep', 10], ['sleep', sleep], ['hibernatemode', 3], ['ttyskeepawake', 1],
    ['displaysleep', 10], ['tcpkeepalive', 1], ['lowpowermode', 0], ['womp', state.womp], ['autorestart', state.autorestart]];
  console.log(['System-wide power settings:', 'Currently in use:', ...rows.map(([k, v]) => ` ${k.padEnd(20)} ${v}`)].join('\n'));
} else if (['-a', '-b', '-c', '-u'].includes(args[0])) {
  if (!isRoot()) fail('this command requires root (run it with sudo)');
  const patch = {};
  for (let i = 1; i + 1 < args.length; i += 2) {
    if (['womp', 'autorestart'].includes(args[i])) patch[args[i]] = Number(args[i + 1]);
  }
  writeState(patch);
} else {
  fail(`unsupported pmset ${args.join(' ')}`);
}
