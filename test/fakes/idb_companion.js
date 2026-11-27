// Fake `idb_companion`: `--boot <udid>` succeeds and `--version` prints one. The
// gRPC server mode (live view) isn't faked; nothing on the run path uses it.
// Not installed (exit 127) when state idbInstalled is false, unless setup put
// one in $DEVBRIDGE_HOME/bin and that folder is on PATH (the download without brew).
import fs from 'node:fs';
import path from 'node:path';
import { fail, notInstalled, readState, start } from './_lib.js';

const args = start('idb_companion');
const hostBin = process.env.DEVBRIDGE_HOME && path.join(process.env.DEVBRIDGE_HOME, 'bin');
const downloaded = hostBin && (process.env.PATH || '').split(path.delimiter).includes(hostBin)
  && fs.existsSync(path.join(hostBin, 'idb_companion'));
if (!readState().idbInstalled && !downloaded) notInstalled('idb_companion');
if (args[0] === '--version') console.log('1.1.8');
else if (args[0] !== '--boot') fail(`unsupported idb_companion ${args.join(' ')}`);
