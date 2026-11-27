// Fake `brew`. Refuses to run as root, like the real one.
//   install <formula...>    cocoapods -> podInstalled, [facebook/fb/]idb-companion -> idbInstalled;
//                           a tap formula (user/tap/name) must be trusted first, like Homebrew
//                           since 2026-05, unless state.brewTrust is false (an older Homebrew)
//   trust --formula <name>  adds it to state.brewTrusted; trust --help fails without brewTrust
//   list <formula>          exit 1 when that formula isn't installed
//   tap <tap>               logged
//   --prefix [formula], --version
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
  default:
    fail(`unsupported brew ${args.join(' ')}`);
}

