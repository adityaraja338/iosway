// Fake `pod install` (no-op) and `pod --version`.
import { start } from './_lib.js';

const args = start('pod');
if (args[0] === '--version') console.log('1.16.2');
