// Builds icon.ico from icon.svg at every size.
// Needs resvg on PATH: cargo install resvg
//   node desktop/assets/make-icon.mjs
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const dir = path.dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1'));
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-icon-'));
const sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];

const pngs = sizes.map((size) => {
  const svg = path.join(dir, 'icon.svg');
  const out = path.join(tmp, `${size}.png`);
  execFileSync('resvg', ['-w', String(size), '-h', String(size), svg, out]);
  return { size, data: fs.readFileSync(out) };
});

// ICO: a 6-byte header, a 16-byte entry per image, then the PNGs themselves.
const header = Buffer.alloc(6);
header.writeUInt16LE(0, 0);
header.writeUInt16LE(1, 2);
header.writeUInt16LE(pngs.length, 4);
let offset = 6 + 16 * pngs.length;
const entries = pngs.map(({ size, data }) => {
  const e = Buffer.alloc(16);
  e.writeUInt8(size >= 256 ? 0 : size, 0);
  e.writeUInt8(size >= 256 ? 0 : size, 1);
  e.writeUInt16LE(1, 4); // planes
  e.writeUInt16LE(32, 6); // bits per pixel
  e.writeUInt32LE(data.length, 8);
  e.writeUInt32LE(offset, 12);
  offset += data.length;
  return e;
});
fs.writeFileSync(path.join(dir, 'icon.ico'), Buffer.concat([header, ...entries, ...pngs.map((p) => p.data)]));
fs.rmSync(tmp, { recursive: true, force: true });
console.log(`icon.ico: ${sizes.join(', ')} px, ${offset} bytes`);
