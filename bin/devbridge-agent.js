#!/usr/bin/env node
// devbridge-agent was renamed devbridge-host in 0.8. This name goes away in 0.9.
import { main } from '../src/agent/cli.js';

console.error('devbridge-agent is now devbridge-host. This name goes away in 0.9.');
main(process.argv.slice(2)).then((code) => {
  process.exitCode = code ?? 0;
}).catch((err) => {
  console.error(`\x1b[31m✗ ${err.message}\x1b[0m`);
  if (err.tail?.length) console.error(err.tail.join('\n'));
  if (process.env.DEVBRIDGE_DEBUG) console.error(err.stack);
  process.exit(1);
});
