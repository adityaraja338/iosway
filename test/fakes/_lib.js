// Shared by the fake Mac tools. Each fake records its call as one JSON line in
// $DEVBRIDGE_FAKE_LOG, and exits 1 when its name is listed in $DEVBRIDGE_FAKE_FAIL.
import fs from 'node:fs';
import path from 'node:path';

export function start(cmd) {
  const args = process.argv.slice(2);
  if (process.env.DEVBRIDGE_FAKE_LOG) {
    fs.appendFileSync(process.env.DEVBRIDGE_FAKE_LOG, `${JSON.stringify({ cmd, args, cwd: process.cwd() })}\n`);
  }
  const failing = (process.env.DEVBRIDGE_FAKE_FAIL || '').split(',').map((s) => s.trim());
  if (failing.includes(cmd)) {
    console.error(`error: fake ${cmd} was told to fail`);
    process.exit(1);
  }
  return args;
}

export function flag(args, name) {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
}

// The project's app.json, read from the working directory (or its parent, for ios/).
export function appJson(dir = process.cwd()) {
  for (const d of [dir, path.dirname(dir)]) {
    const file = path.join(d, 'app.json');
    if (fs.existsSync(file)) return JSON.parse(fs.readFileSync(file, 'utf8')).expo || {};
  }
  return {};
}

export function fail(msg) {
  console.error(`fake: ${msg}`);
  process.exit(1);
}
