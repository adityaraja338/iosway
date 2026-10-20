// Fake `idb_companion`: `--boot <udid>` succeeds. The gRPC server mode (live
// view) isn't faked; nothing on the run path uses it.
import { fail, start } from './_lib.js';

const args = start('idb_companion');
if (args[0] !== '--boot') fail(`unsupported idb_companion ${args.join(' ')}`);
