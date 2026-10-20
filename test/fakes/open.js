// Fake `open`, for `sim show`: `-a Simulator` opens it; `-b com.apple.dt.Devices`
// (Xcode 27's Device Hub) works only when the state's `deviceHub` is true, as on
// a Mac without Xcode 27. Without this fake, Linux runs its own unrelated `open`.
import { fail, readState, start } from './_lib.js';

const args = start('open');
const state = readState();

if (args[0] === '-a' && args[1] === 'Simulator') {
  // opened
} else if (args[0] === '-b' && args[1] === 'com.apple.dt.Devices') {
  if (!state.deviceHub) fail(`Unable to find application with identifier ${args[1]}`);
} else {
  fail(`unsupported open ${args.join(' ')}`);
}
