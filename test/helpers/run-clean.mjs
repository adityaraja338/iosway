// Runs `devbridge-agent clean` in its own process, so agentHome and the other
// import-time paths pick up the env the test set. Arguments go to cleanCmd().
// With CLEAN_GUARD=<JSON array of [target, roots|null]> it instead prints, one
// line per pair, what assertSafePath does: {"ok":path} or {"error":message}
// (null roots: the real allowed roots).
// With CLEAN_BUSY_AT=plan (or item) the agent "becomes busy" once the plan is
// made (or after the first deleted item): a status file with this live pid and
// busy: 'build' is written, as the agent's claim() would.
import fs from 'node:fs';
import path from 'node:path';

const { assertSafePath, cleanCmd } = await import('../../src/agent/clean.js');

const becomeBusy = () => fs.writeFileSync(
  path.join(process.env.DEVBRIDGE_HOME, 'agent-status.json'),
  JSON.stringify({ pid: process.pid, port: 7878, busy: 'build' }),
);
const hooks = {
  plan: { afterPlan: becomeBusy },
  item: { afterItem: becomeBusy },
}[process.env.CLEAN_BUSY_AT] || {};

if (process.env.CLEAN_GUARD) {
  for (const [target, roots] of JSON.parse(process.env.CLEAN_GUARD)) {
    try {
      console.log(JSON.stringify({ ok: assertSafePath(target, roots ?? undefined) }));
    } catch (err) {
      console.log(JSON.stringify({ error: err.message }));
    }
  }
} else {
  process.exitCode = await cleanCmd(process.argv.slice(2), hooks);
}
