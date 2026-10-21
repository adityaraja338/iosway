#!/usr/bin/env node
import { main } from '../src/agent/cli.js';

main(process.argv.slice(2)).then((code) => {
  process.exitCode = code ?? 0;
}).catch((err) => {
  console.error(`\x1b[31m✗ ${err.message}\x1b[0m`);
  if (err.tail?.length) console.error(err.tail.join('\n'));
  if (process.env.DEVBRIDGE_DEBUG) console.error(err.stack);
  process.exit(1);
});
