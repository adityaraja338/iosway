// Fake `df [-k] <path>...`: one line per path on a ~1 TB volume, with Available
// = state diskFreeKB (in 512-byte blocks without -k, like the real one).
import { readState, start } from './_lib.js';

const args = start('df');
const kb = args.includes('-k');
const paths = args.filter((a) => !a.startsWith('-'));
const unit = kb ? 1 : 2;
const total = 971350180;
const avail = readState().diskFreeKB;
const used = Math.max(0, total - avail);
const cap = `${Math.round((used / total) * 100)}%`;

const rows = [['Filesystem', kb ? '1024-blocks' : '512-blocks', 'Used', 'Available', 'Capacity', 'iused', 'ifree', '%iused', 'Mounted on']];
for (const p of paths.length ? paths : ['/']) {
  const root = p === '/';
  rows.push([root ? '/dev/disk3s1s1' : '/dev/disk3s5', total * unit, used * unit, avail * unit, cap, 425798, 4123456780, '0%', root ? '/' : '/System/Volumes/Data']);
}
const widths = rows[0].map((_, i) => Math.max(...rows.map((r) => String(r[i]).length)));
const last = rows[0].length - 1;
for (const r of rows) {
  console.log(r.map((v, i) => (i === 0 || i === last ? String(v).padEnd(widths[i]) : String(v).padStart(widths[i]))).join(' ').trimEnd());
}
