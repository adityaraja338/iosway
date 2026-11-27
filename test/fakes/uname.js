// Fake `uname -m`: state.arch, default arm64 (Apple silicon).
import { readState, start } from './_lib.js';

start('uname');
console.log(readState().arch || 'arm64');
