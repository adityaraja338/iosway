// Fake `npx expo prebuild`: creates ios/<Name>.xcworkspace, named after app.json.
import fs from 'node:fs';
import path from 'node:path';
import { appJson, fail, start } from './_lib.js';

const args = start('npx');
if (args[0] !== 'expo' || args[1] !== 'prebuild') fail(`unsupported npx ${args.join(' ')}`);
const name = (appJson().name || 'App').replace(/[^A-Za-z0-9]/g, '');
const ios = path.join(process.cwd(), 'ios');
if (args.includes('--clean')) fs.rmSync(ios, { recursive: true, force: true });
fs.mkdirSync(path.join(ios, `${name}.xcworkspace`), { recursive: true });
fs.writeFileSync(path.join(ios, `${name}.xcworkspace`, 'contents.xcworkspacedata'), '<Workspace version="1.0"/>\n');
fs.writeFileSync(path.join(ios, 'Podfile'), '# fake\n');
