// Fake `axe` (AXe, brew install cameroncooke/axe/axe): not installed, so the
// agent streams with simctl screenshots on every OS, whatever `axe` the test
// machine happens to have on PATH.
import { fail, start } from './_lib.js';

start('axe');
fail('axe: command not found', 127);
