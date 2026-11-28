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

// A hardware address we can't wake with: missing, all zeros, or locally
// administered (bit 0x02 of the first octet), such as the 02:00:00:00:00:00
// macOS 27 reports to Node for every interface (privacy masking).
const unusableMac = (mac) => !mac || /^(00:){5}00$/.test(mac) || (parseInt(mac.slice(0, 2), 16) & 0x02) !== 0;

// The address in `networksetup -getmacaddress <interface>` output
// ("Ethernet Address: aa:bb:… (Device: en0)"), else null.
export function parseMacAddress(output) {
  return /Ethernet Address:\s*([0-9a-f]{2}(?::[0-9a-f]{2}){5})/i.exec(output || '')?.[1].toLowerCase() || null;
}

// Wake-on-LAN details of the interface a request came in on: the interface in
// os.networkInterfaces() whose IPv4 address equals `localAddress`
// (req.socket.localAddress; an IPv4-mapped "::ffff:" prefix is removed):
// { mac, interface, address, netmask }, else null (an IPv6 or loopback address,
// no such interface, or no usable hardware address). When Node's MAC is masked,
// the real one comes from networksetup (ifconfig run by Node is masked too).
export async function wakeInfo(localAddress, interfaces = os.networkInterfaces(), macOf = (name) => probe('networksetup', ['-getmacaddress', name])) {
  const address = String(localAddress || '').replace(/^::ffff:/i, '');
  if (!/^\d{1,3}(\.\d{1,3}){3}$/.test(address)) return null;
  for (const [name, addrs] of Object.entries(interfaces || {})) {
    for (const a of addrs || []) {
      const v4 = a.family === 'IPv4' || a.family === 4;
      if (!v4 || a.internal || a.address !== address) continue;
      let mac = a.mac?.toLowerCase();
      if (unusableMac(mac)) mac = parseMacAddress(await macOf(name));
      if (unusableMac(mac)) return null;
      return { mac, interface: name, address, netmask: a.netmask || null };
    }
  }
  return null;
}
