// Runs `devbridge-agent clean` in its own process, so agentHome and the other
// import-time paths pick up the env the test set. Arguments go to cleanCmd().
// With CLEAN_GUARD=<JSON array of [target, roots|null]> it instead prints, one
// line per pair, what assertSafePath does: {"ok":path} or {"error":message}
// (null roots: the real allowed roots).
const { assertSafePath, cleanCmd } = await import('../../src/agent/clean.js');

if (process.env.CLEAN_GUARD) {
  for (const [target, roots] of JSON.parse(process.env.CLEAN_GUARD)) {
    try {
      console.log(JSON.stringify({ ok: assertSafePath(target, roots ?? undefined) }));
    } catch (err) {
      console.log(JSON.stringify({ error: err.message }));
    }
  }
} else {
  process.exitCode = await cleanCmd(process.argv.slice(2));
}
