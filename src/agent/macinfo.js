// Small probes of the Mac's toolchain, shared by /info, status and the checks.
// Each answers null when the tool is missing or fails.
import os from 'node:os';
import { run } from './exec.js';

// Trimmed stdout of a command that exits 0, else null.
export async function probe(cmd, args = []) {
  try {
    const r = await run(cmd, args, { capture: true });
    return r.code === 0 ? r.stdout.toString().trim() : null;
  } catch {
    return null;
  }
}

// "Xcode 26.0" (the first line of xcodebuild -version).
export async function xcodeVersion() {
  return (await probe('xcodebuild', ['-version']))?.split('\n')[0] || null;
}

// e.g. /Applications/Xcode.app/Contents/Developer
export function developerDir() {
  return probe('xcode-select', ['-p']);
}

// Free space on the volume holding the home folder, in whole GB (1e9 bytes).
export async function freeDiskGB() {
  const df = await probe('df', ['-k', os.homedir()]);
  const availKb = df ? Number(df.split('\n')[1]?.trim().split(/\s+/)[3]) : NaN;
  return Number.isFinite(availKb) ? Math.round(availKb / 1e6) : null;
}

// e.g. "15.5"
export function macosVersion() {
  return probe('sw_vers', ['-productVersion']);
}
