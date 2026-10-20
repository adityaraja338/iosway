// Fake `xcrun simctl ...`. The device list comes from simulators.json, or from
// the file named by $DEVBRIDGE_FAKE_SIMULATORS.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { fail, start } from './_lib.js';

const args = start('xcrun');
if (args[0] !== 'simctl') fail(`unsupported xcrun ${args.join(' ')}`);
const [sub, ...rest] = args.slice(1);

switch (sub) {
  case 'list': {
    const file = process.env.DEVBRIDGE_FAKE_SIMULATORS
      || path.join(path.dirname(fileURLToPath(import.meta.url)), 'simulators.json');
    process.stdout.write(fs.readFileSync(file, 'utf8'));
    break;
  }
  case 'install':
    if (!fs.existsSync(path.join(rest[1] || '', 'Info.plist'))) fail(`no app at ${rest[1]}`);
    break;
  case 'boot': case 'bootstatus': case 'shutdown': case 'erase': case 'launch':
  case 'terminate': case 'openurl': case 'ui': case 'location': case 'push':
    break;
  default:
    fail(`unsupported simctl ${sub}`);
}
