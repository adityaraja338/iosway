// Fake `pod install` (no-op) and `pod --version`. Not installed (exit 127)
// when state podInstalled is false.
import { notInstalled, readState, start } from './_lib.js';

const args = start('pod');
if (!readState().podInstalled) notInstalled('pod');
if (args[0] === '--version') console.log('1.16.2');
