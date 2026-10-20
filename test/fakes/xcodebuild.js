// Fake `xcodebuild`: writes <derivedDataPath>/Build/Products/Debug-iphonesimulator/<Scheme>.app
// with an Info.plist built from the project's app.json. The plist is JSON, which
// the fake plutil prints as is.
import fs from 'node:fs';
import path from 'node:path';
import { appJson, flag, start } from './_lib.js';

const args = start('xcodebuild');
if (args.includes('-version')) {
  console.log('Xcode 26.0 (fake)\nBuild version 17A000');
  process.exit(0);
}

const scheme = flag(args, '-scheme');
const derived = flag(args, '-derivedDataPath');
const expo = appJson();
const app = path.join(derived, 'Build', 'Products', 'Debug-iphonesimulator', `${scheme}.app`);
fs.mkdirSync(app, { recursive: true });
fs.writeFileSync(path.join(app, 'Info.plist'), JSON.stringify({
  CFBundleIdentifier: expo.ios?.bundleIdentifier || `com.example.${scheme}`,
  CFBundleExecutable: scheme,
  CFBundleURLTypes: [{ CFBundleURLSchemes: [`exp+${expo.slug || scheme}`] }],
}));
console.log('** BUILD SUCCEEDED **');
