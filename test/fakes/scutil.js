// Fake `scutil --get ComputerName|LocalHostName|HostName` (state computerName,
// default "Test Mac"; LocalHostName is it with runs of other characters than
// A-Z, a-z, 0-9 and "-" made "-"; HostName is not set, as on most Macs).
import { fail, readState, start } from './_lib.js';

const args = start('scutil');
const computerName = readState().computerName ?? 'Test Mac';

if (args[0] !== '--get') fail(`unsupported scutil ${args.join(' ')}`);
if (args[1] === 'ComputerName') console.log(computerName);
else if (args[1] === 'LocalHostName') console.log(computerName.replace(/[^A-Za-z0-9-]+/g, '-'));
else if (args[1] === 'HostName') {
  console.log('HostName: not set');
  process.exit(1);
} else fail(`unsupported scutil ${args.join(' ')}`);
