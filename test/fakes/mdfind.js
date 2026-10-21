// Fake `mdfind "kMDItemCFBundleIdentifier == 'com.apple.dt.Xcode'"`: prints
// state xcodeApps, one per line. Any other query finds nothing.
import { readState, start } from './_lib.js';

const args = start('mdfind');
if (args.join(' ').includes('com.apple.dt.Xcode')) for (const app of readState().xcodeApps) console.log(app);
