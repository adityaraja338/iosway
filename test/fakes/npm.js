// Fake `npm ci` / `npm install`: just creates node_modules/.
import fs from 'node:fs';
import path from 'node:path';
import { fail, start } from './_lib.js';

const args = start('npm');
if (!['ci', 'install'].includes(args[0])) fail(`unsupported npm ${args.join(' ')}`);
fs.mkdirSync(path.join(process.cwd(), 'node_modules'), { recursive: true });
