// Fake `caffeinate [-dimsu] [-w pid] [-t seconds]`. While alive it is listed in
// state.caffeinate, which `pmset -g assertions` reads. It exits 0 on
// SIGTERM/SIGINT/SIGHUP, when the -w pid dies, after -t seconds, or after a
// safety timeout ($DEVBRIDGE_FAKE_CAFFEINATE_MAX_MS, default 60 s) so it can't
// outlive a test run. On Windows kill() can't be caught, so the entry stays,
// but pmset skips dead pids.
import { flag, pidAlive, start, writeState } from './_lib.js';

const args = start('caffeinate');
const watch = Number(flag(args, '-w')) || null;
const seconds = Number(flag(args, '-t')) || null;

writeState((s) => ({ caffeinate: [...s.caffeinate.filter((c) => pidAlive(c.pid)), { pid: process.pid, args }] }));

function done() {
  writeState((s) => ({ caffeinate: s.caffeinate.filter((c) => c.pid !== process.pid && pidAlive(c.pid)) }));
  process.exit(0);
}
for (const sig of ['SIGTERM', 'SIGINT', 'SIGHUP']) process.on(sig, done);
if (watch) setInterval(() => { if (!pidAlive(watch)) done(); }, 100);
if (seconds) setTimeout(done, seconds * 1000);
setTimeout(done, Number(process.env.DEVBRIDGE_FAKE_CAFFEINATE_MAX_MS) || 60_000);
