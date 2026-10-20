// Fake `xcodebuild`.
//   -version                    "Xcode 26.0\nBuild version 17A324"
//   -license check|accept       exit 0/1 per state license; accept needs root and sets it
//   -checkFirstLaunchStatus     exit 0, or 69 when state firstLaunch is false
//   -runFirstLaunch             needs root; sets firstLaunch
//   -downloadPlatform iOS       prints progress, sets runtime
//   anything else: a build. It writes <derivedDataPath>/Build/Products/Debug-iphonesimulator/<Scheme>.app
//   with an Info.plist built from the project's app.json. The plist is JSON, which
//   the fake plutil prints as is.
import fs from 'node:fs';
import path from 'node:path';
import { appJson, fail, flag, isRoot, readState, start, writeState } from './_lib.js';

const args = start('xcodebuild');
const state = readState();

if (args.includes('-version')) {
  console.log('Xcode 26.0\nBuild version 17A324');
  process.exit(0);
}
if (args[0] === '-license') {
  if (args[1] === 'check') {
    if (state.license) process.exit(0);
    console.error('You have not agreed to the Xcode license agreements. Please run \'sudo xcodebuild -license\' from within a Terminal window to review and agree to the Xcode and Apple SDKs license.');
    process.exit(1);
  }
  if (args[1] === 'accept') {
    if (!isRoot()) fail('Agreeing to the Xcode/iOS license requires admin privileges, please run "sudo xcodebuild -license" and then retry this command.', 69);
    writeState({ license: true });
    process.exit(0);
  }
  fail(`unsupported xcodebuild ${args.join(' ')}`);
}
if (args[0] === '-checkFirstLaunchStatus') process.exit(state.firstLaunch ? 0 : 69);
if (args[0] === '-runFirstLaunch') {
  if (!isRoot()) fail('-runFirstLaunch requires admin privileges, please run "sudo xcodebuild -runFirstLaunch".');
  console.log('Install Started\n1%.........20.........40.........60.........80.........\nInstall Succeeded');
  writeState({ firstLaunch: true });
  process.exit(0);
}
if (args[0] === '-downloadPlatform') {
  if (args[1] !== 'iOS') fail(`unsupported platform ${args[1]}`);
  for (const pct of ['0.0', '25.0', '50.0', '75.0', '100.0']) console.log(`Downloading iOS 26.0 Simulator (23A343): ${pct}% (${(8.4 * Number(pct) / 100).toFixed(1)} GB of 8.4 GB)`);
  console.log('Downloading iOS 26.0 Simulator (23A343): Done.');
  writeState({ runtime: true });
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
