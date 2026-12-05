// Fake `ioreg -rd1 -c IOPlatformExpertDevice` (state platformUUID; null leaves
// the IOPlatformUUID line out, as a VM or a broken registry might).
import { fail, readState, start } from './_lib.js';

const args = start('ioreg');
const uuid = readState().platformUUID;

if (args.join(' ') !== '-rd1 -c IOPlatformExpertDevice') fail(`unsupported ioreg ${args.join(' ')}`);
console.log('+-o Mac16,10  <class IOPlatformExpertDevice, id 0x100000214, registered, matched, active, busy 0 (1 ms), retain 39>');
console.log('  {');
console.log('    "IOPlatformSerialNumber" = "TESTSERIAL1"');
if (uuid !== null) console.log(`    "IOPlatformUUID" = "${uuid}"`);
console.log('    "model" = <"Mac16,10">');
console.log('  }');
