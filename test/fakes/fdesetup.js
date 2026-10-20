// Fake `fdesetup status`: "FileVault is On." or "FileVault is Off." (state fileVault).
import { fail, readState, start } from './_lib.js';

const args = start('fdesetup');
if (args[0] !== 'status') fail(`unsupported fdesetup ${args.join(' ')}`);
console.log(`FileVault is ${readState().fileVault}.`);
