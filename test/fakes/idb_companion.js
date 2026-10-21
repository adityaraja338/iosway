// Fake `idb_companion`: `--boot <udid>` succeeds and `--version` prints one. The
// gRPC server mode (live view) isn't faked; nothing on the run path uses it.
// Not installed (exit 127) when state idbInstalled is false.
import { fail, notInstalled, readState, start } from './_lib.js';

const args = start('idb_companion');
if (!readState().idbInstalled) notInstalled('idb_companion');
if (args[0] === '--version') console.log('1.1.8');
else if (args[0] !== '--boot') fail(`unsupported idb_companion ${args.join(' ')}`);
