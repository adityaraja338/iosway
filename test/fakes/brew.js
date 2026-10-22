// Fake `brew`. Refuses to run as root, like the real one.
//   install <formula...>    cocoapods -> podInstalled, [facebook/fb/]idb-companion -> idbInstalled;
//                           a tap formula (user/tap/name) must be trusted first, like Homebrew
//                           since 2026-05, unless state.brewTrust is false (an older Homebrew)
//   trust --formula <name>  adds it to state.brewTrusted; trust --help fails without brewTrust
//   list <formula>          exit 1 when that formula isn't installed
//   tap <tap>               logged
//   --prefix [formula], --version
//   services start|stop|restart|run|list [--json] [formula]
//       loads/unloads <brewLabelPrefix><formula> in state.launchctl (shared with the fake launchctl);
//       the prefix is sh.brew. as in current Homebrew, or homebrew.mxcl. as before it.
//       Plist files are not written.
import { fail, isRoot, readState, start, writeState } from './_lib.js';

const args = start('brew');
if (isRoot()) fail('Error: Running Homebrew as root is extremely dangerous and no longer supported.');

const FORMULAE = {
  cocoapods: { key: 'podInstalled', version: '1.16.2' },
  'idb-companion': { key: 'idbInstalled', version: '1.1.8' },
};
const formula = (name) => FORMULAE[name.split('/').pop()];
const installed = (name) => {
  const f = formula(name);
  return f ? readState()[f.key] : true;
};
const positional = args.slice(1).filter((a) => !a.startsWith('-'));

const hasTrust = () => readState().brewTrust !== false;

switch (args[0]) {
  case 'install':
    for (const name of positional) {
      if (name.split('/').length === 3 && hasTrust() && !(readState().brewTrusted || []).includes(name)) {
        const tap = name.split('/').slice(0, 2).join('/');
        fail(`Error: Refusing to load formula ${name} from untrusted tap ${tap}.\n\`brew trust --formula ${name}\` or \`brew trust ${tap}\` to trust it.`);
      }
      const f = formula(name);
      const short = name.split('/').pop();
      if (f && readState()[f.key]) {
        console.error(`Warning: ${short} ${f.version} is already installed and up-to-date.`);
        continue;
      }
      console.log(`==> Fetching ${short}\n==> Pouring ${short}--${f?.version || '1.0.0'}.arm64_tahoe.bottle.tar.gz`);
      console.log(`/opt/homebrew/Cellar/${short}/${f?.version || '1.0.0'}: 42 files, 3MB`);
      if (f) writeState({ [f.key]: true });
    }
    break;
  case 'list':
    if (positional[0] && !installed(positional[0])) {
      console.error(`Error: No such keg: /opt/homebrew/Cellar/${positional[0].split('/').pop()}`);
      process.exit(1);
    }
    break;
  case 'tap':
    break;
  case 'trust':
    if (!hasTrust()) fail('Error: Unknown command: trust');
    if (args.includes('--formula')) writeState({ brewTrusted: [...(readState().brewTrusted || []), ...positional] });
    break;
  case '--prefix':
    console.log(positional[0] ? `/opt/homebrew/opt/${positional[0].split('/').pop()}` : '/opt/homebrew');
    break;
  case '--version':
    console.log('Homebrew 4.6.0');
    break;
  case 'services':
    services(args[1], positional.slice(1)[0], args.includes('--json'));
    break;
  default:
    fail(`unsupported brew ${args.join(' ')}`);
}

function services(cmd, name = 'devbridge-agent', json = false) {
  const prefix = readState().brewLabelPrefix;
  const label = `${prefix}${name}`;
  const file = `~/Library/LaunchAgents/${label}.plist`;
  const loaded = readState().launchctl;
  const startIt = () => writeState((s) => ({ launchctl: { ...s.launchctl, [label]: { domain: 'gui/501', plist: file, pid: 41000 } } }));
  const stopIt = () => writeState((s) => ({ launchctl: Object.fromEntries(Object.entries(s.launchctl).filter(([l]) => l !== label)) }));
  switch (cmd) {
    case 'start': case 'run':
      if (loaded[label]) console.error(`Service \`${name}\` already started, use \`brew services restart ${name}\` to restart.`);
      else {
        startIt();
        console.log(`==> Successfully started \`${name}\` (label: ${label})`);
      }
      break;
    case 'stop':
      if (!loaded[label]) console.error(`Warning: Service \`${name}\` is not started.`);
      else {
        stopIt();
        console.log(`Stopping \`${name}\`... (might take a while)\n==> Successfully stopped \`${name}\` (label: ${label})`);
      }
      break;
    case 'restart':
      stopIt();
      startIt();
      console.log(`==> Successfully started \`${name}\` (label: ${label})`);
      break;
    case 'list': case undefined: {
      // devbridge-agent is always listed (it's the installed formula), plus any other started service.
      const names = new Set(['devbridge-agent', ...Object.keys(loaded).filter((l) => l.startsWith(prefix)).map((l) => l.slice(prefix.length))]);
      const rows = [...names].map((n) => {
        const job = loaded[`${prefix}${n}`];
        return { name: n, status: job ? 'started' : 'none', user: job ? 'adi' : null, file: job ? `~/Library/LaunchAgents/${prefix}${n}.plist` : null, pid: job?.pid ?? null };
      });
      if (json) {
        console.log(JSON.stringify(rows.map((r) => ({ ...r, service_name: `${prefix}${r.name}`, running: !!r.pid, loaded: !!r.pid, exit_code: r.pid ? null : 0 })), null, 2));
      } else {
        console.log(['Name            Status  User File', ...rows.map((r) => `${r.name.padEnd(15)} ${r.status.padEnd(7)} ${(r.user || '').padEnd(4)} ${r.file || ''}`.trimEnd())].join('\n'));
      }
      break;
    }
    default:
      fail(`unsupported brew services ${cmd}`);
  }
}
