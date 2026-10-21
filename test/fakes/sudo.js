// Fake `sudo [-v|-k|-n|-E|-H|-S|-u user] <cmd> [args...]`. Logs itself, then
// runs the inner command's fake (which logs too) with DEVBRIDGE_FAKE_ROOT=1 and
// exits with its code. `-v`/`-k` alone succeed. A command with no fake isn't run:
// "command not found", exit 1. $DEVBRIDGE_FAKE_FAIL=sudo simulates a refused password.
import path from 'node:path';
import { fail, runFake, start } from './_lib.js';

const args = start('sudo');
let i = 0;
while (i < args.length && args[i].startsWith('-')) {
  if (args[i] === '--') { i++; break; }
  i += ['-u', '-g', '-p', '-C', '-h'].includes(args[i]) ? 2 : 1;
}
if (i >= args.length) {
  if (args.some((a) => ['-v', '-k', '-K'].includes(a))) process.exit(0);
  fail('usage: sudo <command>');
}
const cmd = path.basename(args[i]);
if (cmd === 'true') process.exit(0);
const code = runFake(cmd, args.slice(i + 1), { ...process.env, DEVBRIDGE_FAKE_ROOT: '1' });
if (code === null) {
  console.error(`sudo: ${args[i]}: command not found`);
  process.exit(1);
}
process.exit(code);
