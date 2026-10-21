// Fake `sw_vers [-productName|-productVersion|-buildVersion]` (state macosVersion, macosBuild).
import { fail, readState, start } from './_lib.js';

const args = start('sw_vers');
const { macosVersion, macosBuild } = readState();
const fields = { '-productName': 'macOS', '-productVersion': macosVersion, '-buildVersion': macosBuild };

if (!args.length) console.log(`ProductName:\t\tmacOS\nProductVersion:\t\t${macosVersion}\nBuildVersion:\t\t${macosBuild}`);
else if (fields[args[0]]) console.log(fields[args[0]]);
else fail(`unsupported sw_vers ${args.join(' ')}`);
