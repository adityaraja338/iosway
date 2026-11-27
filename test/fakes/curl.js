// Fake `curl -fsSL -o <file> <url>` for the idb_companion release on GitHub.
//   .../idb-companion.macos-arm64.tar.gz          a real tar.gz holding a shell-script idb_companion
//                                                 and a .bundle folder (made once per state folder)
//   .../idb-companion.macos-arm64.tar.gz.sha256   "<sha256>  idb-companion.macos-arm64.tar.gz";
//                                                 state curlBadChecksum: true sends a wrong one
// Any other URL fails like a 404 under -f (exit 22).
import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fail, flag, readState, start } from './_lib.js';

const args = start('curl');
const out = flag(args, '-o');
const url = args.filter((a) => !a.startsWith('-') && a !== out).pop() || '';
const NAME = 'idb-companion.macos-arm64.tar.gz';

function tarball() {
  const dir = process.env.DEVBRIDGE_FAKE_STATE ? path.dirname(process.env.DEVBRIDGE_FAKE_STATE) : os.tmpdir();
  const file = path.join(dir, `fake-${NAME}`);
  if (fs.existsSync(file)) return file;
  const src = fs.mkdtempSync(path.join(dir, 'idb-src-'));
  fs.writeFileSync(path.join(src, 'idb_companion'), '#!/bin/sh\necho 1.7.8\n', { mode: 0o755 });
  fs.mkdirSync(path.join(src, 'SwiftProtobuf_SwiftProtobuf.bundle'));
  const r = spawnSync('tar', ['-czf', file, '-C', src, '.']);
  if (r.status !== 0) fail(`tar failed: ${r.stderr}`);
  return file;
}

let body;
if (url.endsWith(`/${NAME}`)) body = fs.readFileSync(tarball());
else if (url.endsWith(`/${NAME}.sha256`)) {
  const sum = readState().curlBadChecksum ? '0'.repeat(64) : crypto.createHash('sha256').update(fs.readFileSync(tarball())).digest('hex');
  body = `${sum}  ${NAME}\n`;
} else fail(`curl: (22) The requested URL returned error: 404 (${url})`, 22);
if (out) fs.writeFileSync(out, body);
else process.stdout.write(body);
