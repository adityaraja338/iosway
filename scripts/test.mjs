// Runs every test/*.test.js (top level only, sorted) with `node --test`.
// Node 20 and Windows shells don't expand globs, so the list is built here.
// Extra arguments (e.g. --test-name-pattern=foo) are passed to node --test.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const testDir = path.join(root, 'test');
const files = fs.readdirSync(testDir, { withFileTypes: true })
  .filter((e) => e.isFile() && e.name.endsWith('.test.js'))
  .map((e) => e.name)
  .sort()
  .map((name) => path.join('test', name));

if (!files.length) {
  console.error('No test/*.test.js files found.');
  process.exit(1);
}

const res = spawnSync(process.execPath, ['--test', ...process.argv.slice(2), ...files], {
  cwd: root,
  stdio: 'inherit',
});
if (res.error) {
  console.error(res.error.message);
  process.exit(1);
}
process.exit(res.status ?? 1);
