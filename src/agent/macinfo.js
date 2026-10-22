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

// The Mac's name for pairing and Bonjour: `scutil --get ComputerName`, else
// os.hostname() without ".local".
export async function computerName() {
  return (await probe('scutil', ['--get', 'ComputerName'])) || os.hostname().replace(/\.local$/i, '');
}

// Wake-on-LAN details of the interface a request came in on: the interface in
// os.networkInterfaces() whose IPv4 address equals `localAddress`
// (req.socket.localAddress; an IPv4-mapped "::ffff:" prefix is removed):
// { mac, interface, address, netmask }, else null (an IPv6 or loopback address,
// no such interface, or one without a hardware address).
export function wakeInfo(localAddress, interfaces = os.networkInterfaces()) {
  const address = String(localAddress || '').replace(/^::ffff:/i, '');
  if (!/^\d{1,3}(\.\d{1,3}){3}$/.test(address)) return null;
  for (const [name, addrs] of Object.entries(interfaces || {})) {
    for (const a of addrs || []) {
      const v4 = a.family === 'IPv4' || a.family === 4;
      if (!v4 || a.internal || a.address !== address) continue;
      if (!a.mac || /^(00:){5}00$/.test(a.mac)) return null;
      return { mac: a.mac.toLowerCase(), interface: name, address, netmask: a.netmask || null };
    }
  }
  return null;
}
