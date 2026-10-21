// Fills packaging/homebrew/devbridge-agent.rb.tmpl for a release.
//   node scripts/render-formula.mjs <url> <tgz-path> [out]
// The version comes from package.json and the sha256 from the tgz. Writes to
// `out`, or to stdout when it's omitted.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const templateFile = path.join(root, 'packaging', 'homebrew', 'devbridge-agent.rb.tmpl');

const [url, tgz, out] = process.argv.slice(2);
if (!url || !tgz) {
  console.error('Usage: node scripts/render-formula.mjs <url> <tgz-path> [out]');
  process.exit(64);
}

const { version } = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
const sha256 = crypto.createHash('sha256').update(fs.readFileSync(tgz)).digest('hex');
const values = { version, url, sha256 };

const rendered = fs.readFileSync(templateFile, 'utf8').replace(/\{\{(\w+)\}\}/g, (match, key) => {
  if (!(key in values)) throw new Error(`Unknown placeholder ${match} in ${templateFile}`);
  return values[key];
});
if (rendered.includes('{{')) throw new Error(`Unfilled placeholder left in ${templateFile}`);

if (out) fs.writeFileSync(out, rendered);
else process.stdout.write(rendered);
