// Fake `xcode-select`: `-p` prints state developerDir (exit 2 when xcodeSelected
// is false), `-s|--switch <path>` (needs root) selects it, `--install` and
// `--version` print and succeed.
import { fail, isRoot, readState, start, writeState } from './_lib.js';

const args = start('xcode-select');

switch (args[0]) {
  case '-p': case '--print-path': {
    const state = readState();
    if (!state.xcodeSelected) {
      console.error('xcode-select: error: unable to get active developer directory. Use `sudo xcode-select --switch path/to/Xcode.app` to set one (or see `man xcode-select`)');
      process.exit(2);
    }
    console.log(state.developerDir);
    break;
  }
  case '-s': case '--switch': {
    if (!isRoot()) fail('xcode-select: error: --switch must be run as root (e.g. `sudo xcode-select --switch <xcode_folder_path>`).');
    if (!args[1]) fail('xcode-select: error: --switch requires a path');
    const dir = args[1].replace(/\/$/, '');
    writeState({ xcodeSelected: true, developerDir: dir.endsWith('.app') ? `${dir}/Contents/Developer` : dir });
    break;
  }
  case '--install':
    console.log('xcode-select: note: install requested for command line developer tools');
    break;
  case '-v': case '--version':
    console.log('xcode-select version 2409.');
    break;
  default:
    fail(`unsupported xcode-select ${args.join(' ')}`);
}
