// Fake `plutil -convert json -o - <file>`: the fake Info.plist is already JSON.
import fs from 'node:fs';
import { fail, start } from './_lib.js';

const args = start('plutil');
if (args[0] !== '-convert' || args[1] !== 'json') fail(`unsupported plutil ${args.join(' ')}`);
process.stdout.write(fs.readFileSync(args[args.length - 1], 'utf8'));
