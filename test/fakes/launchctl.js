// Fake `launchctl`. Loaded jobs live in state.launchctl ({ label: { domain, plist, pid } }),
// shared with the fake `brew services`.
//   bootstrap <domain> <plist>   load it (Label read from the plist); exit 5 if already loaded, 2 if no file
//   bootout <domain>/<label> | <domain> <plist>   unload; exit 3 if not loaded
//   load [-w] <plist> / unload [-w] <plist>       the legacy forms of the same
//   print <domain>/<label>       exit 0 with a description if loaded, else 113
//   list [label]                 loaded jobs as "PID Status Label"; a missing label exits 113
//   kickstart [-k] <domain>/<label>   exit 0 if loaded, else 113
//   enable / disable             logged, exit 0
import fs from 'node:fs';
import path from 'node:path';
import { fail, readState, start, writeState } from './_lib.js';

const args = start('launchctl');
const [sub, ...rest] = args;
const loaded = readState().launchctl;
const positional = rest.filter((a) => !a.startsWith('-'));

function labelOf(plist) {
  const m = /<key>Label<\/key>\s*<string>([^<]+)<\/string>/.exec(fs.readFileSync(plist, 'utf8'));
  return m ? m[1] : path.basename(plist, '.plist');
}
const labelFromTarget = (target) => target.split('/').slice(2).join('/'); // gui/501/<label>
const notFound = (label) => {
  console.error(`Could not find service "${label}" in domain for user gui: 501`);
  process.exit(113);
};

function load(domain, plist) {
  if (!plist || !fs.existsSync(plist)) {
    console.error('Bootstrap failed: 2: No such file or directory');
    process.exit(2);
  }
  const label = labelOf(plist);
  if (loaded[label]) {
    console.error('Bootstrap failed: 5: Input/output error');
    process.exit(5);
  }
  const pid = 40000 + Object.keys(loaded).length;
  writeState((s) => ({ launchctl: { ...s.launchctl, [label]: { domain, plist, pid } } }));
}

function unload(label) {
  if (!loaded[label]) {
    console.error('Boot-out failed: 3: No such process');
    process.exit(3);
  }
  writeState((s) => ({ launchctl: Object.fromEntries(Object.entries(s.launchctl).filter(([l]) => l !== label)) }));
}

switch (sub) {
  case 'bootstrap':
    load(positional[0], positional[1]);
    break;
  case 'load':
    load('gui/501', positional[0]);
    break;
  case 'bootout':
    unload(positional[1] ? labelOf(positional[1]) : labelFromTarget(positional[0]));
    break;
  case 'unload':
    unload(labelOf(positional[0]));
    break;
  case 'print': {
    const label = labelFromTarget(positional[0] || '');
    const job = loaded[label];
    if (!job) notFound(label);
    console.log(`${positional[0]} = {\n\tactive count = 1\n\tpath = ${job.plist || ''}\n\ttype = LaunchAgent\n\tstate = running\n\n\tprogram = /opt/homebrew/bin/node\n\tpid = ${job.pid}\n\tlast exit code = (never exited)\n}`);
    break;
  }
  case 'list':
    if (positional[0]) {
      const job = loaded[positional[0]];
      if (!job) notFound(positional[0]);
      console.log(`{\n\t"LimitLoadToSessionType" = "Aqua";\n\t"Label" = "${positional[0]}";\n\t"OnDemand" = false;\n\t"LastExitStatus" = 0;\n\t"PID" = ${job.pid};\n};`);
    } else {
      console.log(['PID\tStatus\tLabel', ...Object.entries(loaded).map(([l, j]) => `${j.pid}\t0\t${l}`)].join('\n'));
    }
    break;
  case 'kickstart': {
    const label = labelFromTarget(positional[0] || '');
    if (!loaded[label]) notFound(label);
    break;
  }
  case 'enable': case 'disable':
    break;
  default:
    fail(`unsupported launchctl ${args.join(' ')}`);
}
