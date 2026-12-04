// Fake `xcrun simctl ...`. Output is always JSON (-j is accepted, not required).
// Devices come from state.devices, else simulators.json (or the file named by
// $IOSWAY_FAKE_SIMULATORS). State unavailableDevices adds that many
// unavailable devices on a missing iOS 17.5 runtime.
//   list [devices|runtimes|devicetypes|pairs] [available|unavailable|booted] -j
//   create <name> <devicetype> <runtime>   adds a device to state.devices, prints its UDID;
//                                          exit 1 for an unknown type or unavailable runtime
//   delete unavailable                     sets unavailableDevices to 0
//   io <udid> screenshot [--type=png|jpeg] <file>
//                                          writes a small valid PNG (4x8 pixels) to <file>,
//                                          or with --type=jpeg a JPEG whose SOF0 says 1206x2622
//   spawn <udid> log stream [...]          prints simctl's getpwuid_r line (stderr), a header and three log lines for the
//                                          --predicate's process (else "FakeApp"), then
//                                          keeps running until killed, like the real one;
//                                          with state logStreamExits it exits 0 instead
//   spawn <udid> defaults write ...        exits 0 (the scheme approval)
//   privacy <udid> grant <service> <bundle> exits 0
//   install, boot, launch, ...             as before
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fail, fakesDir, readState, start, writeState } from './_lib.js';

const args = start('xcrun');
if (args[0] !== 'simctl') fail(`unsupported xcrun ${args.join(' ')}`);
const [sub, ...rest] = args.slice(1);
const state = readState();

const RT = 'com.apple.CoreSimulator.SimRuntime.';
const DT = 'com.apple.CoreSimulator.SimDeviceType.';
const DEVICE_TYPES = [
  ['iPhone 16e', 'iPhone-16e', 'iPhone'],
  ['iPhone 17', 'iPhone-17', 'iPhone'],
  ['iPhone 17 Pro', 'iPhone-17-Pro', 'iPhone'],
  ['iPhone 17 Pro Max', 'iPhone-17-Pro-Max', 'iPhone'],
  ['iPhone Air', 'iPhone-Air', 'iPhone'],
  ['iPad Air 13-inch (M3)', 'iPad-Air-13-inch-M3', 'iPad'],
].map(([name, id, productFamily]) => ({ name, identifier: DT + id, productFamily, minRuntimeVersionString: '18.0.0', maxRuntimeVersionString: '65535.255.255' }));

// Both iOS runtimes, but only when the iOS platform is installed.
const runtimes = () => (state.runtime ? [['26.0', '23A343'], ['18.6', '22G86']] : []).map(([version, buildversion]) => ({
  identifier: `${RT}iOS-${version.replace('.', '-')}`,
  name: `iOS ${version}`,
  version,
  buildversion,
  platform: 'iOS',
  isAvailable: true,
  isInternal: false,
  bundlePath: `/Library/Developer/CoreSimulator/Volumes/iOS_${buildversion}/Library/Developer/CoreSimulator/Profiles/Runtimes/iOS ${version}.simruntime`,
  supportedDeviceTypes: DEVICE_TYPES.map(({ name, identifier, productFamily }) => ({ name, identifier, productFamily })),
}));

function baseDevices() {
  if (state.devices) return state.devices;
  const file = process.env.IOSWAY_FAKE_SIMULATORS || path.join(fakesDir, 'simulators.json');
  return JSON.parse(fs.readFileSync(file, 'utf8')).devices;
}

function allDevices() {
  const devices = structuredClone(baseDevices());
  for (let i = 1; i <= state.unavailableDevices; i++) {
    (devices[`${RT}iOS-17-5`] ||= []).push({
      udid: `DDDDDDDD-0000-4000-8000-${String(i).padStart(12, '0')}`,
      name: `iPhone 15 (${i})`,
      state: 'Shutdown',
      isAvailable: false,
      availabilityError: 'runtime profile not found using "System" match policy',
    });
  }
  return devices;
}

function list() {
  const words = rest.filter((a) => !a.startsWith('-'));
  const type = ['devices', 'runtimes', 'devicetypes', 'pairs'].includes(words[0]) ? words.shift() : null;
  const keep = { available: (d) => d.isAvailable, unavailable: (d) => !d.isAvailable, booted: (d) => d.state === 'Booted' }[words[0]] || (() => true);
  const devices = Object.fromEntries(Object.entries(allDevices()).map(([rt, ds]) => [rt, ds.filter(keep)]));
  const all = { devicetypes: DEVICE_TYPES, runtimes: runtimes(), devices, pairs: {} };
  console.log(JSON.stringify(type ? { [type]: all[type] } : all, null, 2));
}

function create([name, type, runtime]) {
  const dt = DEVICE_TYPES.find((t) => t.identifier === type || t.name === type);
  const rt = runtimes().find((r) => r.identifier === runtime || r.name === runtime);
  if (!name || !dt) fail(`An error was encountered processing the command (domain=com.apple.CoreSimulator.SimError, code=403):\nInvalid device type: ${type}`);
  if (!rt) fail(`An error was encountered processing the command (domain=com.apple.CoreSimulator.SimError, code=403):\nInvalid runtime: ${runtime}`);
  const devices = structuredClone(baseDevices());
  const count = Object.values(devices).flat().length;
  const udid = `CCCCCCCC-0000-4000-8000-${String(count + 1).padStart(12, '0')}`;
  (devices[rt.identifier] ||= []).push({ udid, name, state: 'Shutdown', isAvailable: true, deviceTypeIdentifier: dt.identifier });
  writeState({ devices });
  console.log(udid);
}

function crc32(buf) {
  let c = ~0;
  for (const b of buf) {
    c ^= b;
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}

// A valid 4x8 RGB PNG (a grey picture).
function png(width = 4, height = 8) {
  const chunk = (type, data) => {
    const td = Buffer.concat([Buffer.from(type, 'ascii'), data]);
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(td));
    return Buffer.concat([len, td, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr.set([8, 2, 0, 0, 0], 8); // 8-bit RGB
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(width * 3, 0x80)]);
  const raw = Buffer.concat(Array.from({ length: height }, () => row));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

// A structurally valid baseline JPEG (SOI, SOF0 1206x2622, SOS, a little scan
// data, EOI): enough for the agent's JpegSplitter and jpegSize.
function jpeg() {
  const sof = [0xff, 0xc0, 0x00, 0x11, 0x08, 0x0a, 0x3e, 0x04, 0xb6, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01];
  const sos = [0xff, 0xda, 0x00, 0x0c, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3f, 0x00];
  return Buffer.from([0xff, 0xd8, ...sof, ...sos, 0x12, 0x34, 0xff, 0x00, 0x56, 0xff, 0xd9]);
}

function io([udid, what, ...more]) {
  if (what !== 'screenshot') fail(`unsupported simctl io ${what}`);
  const file = more.filter((a) => !a.startsWith('-')).at(-1);
  if (!udid || !file) fail('usage: simctl io <udid> screenshot [--type=png|jpeg] <file>');
  fs.writeFileSync(file, more.includes('--type=jpeg') ? jpeg() : png());
}

function logStream([udid, tool, ...more]) {
  if (tool === 'defaults' && more[0] === 'write') return;
  if (tool !== 'log' || more[0] !== 'stream') fail(`unsupported simctl spawn ${tool} ${more.join(' ')}`);
  const at = more.indexOf('--predicate');
  const predicate = at >= 0 ? more[at + 1] || '' : null;
  const proc = predicate === null ? 'FakeApp' : predicate.match(/process == "(.*)"/)?.[1] || predicate;
  console.error('getpwuid_r did not find a match for uid 501'); // the real one does, too
  console.log(`Filtering the log data using "${predicate ?? 'all'}"`);
  console.log('Timestamp               Ty Process[PID:TID]');
  for (let i = 1; i <= 3; i++) {
    console.log(`2026-10-20 12:00:0${i}.000 Df ${proc}[4242:${1000 + i}] [${udid}] fake log line ${i}`);
  }
  if (!state.logStreamExits) setInterval(() => {}, 60_000); // until killed
}

switch (sub) {
  case 'io':
    io(rest);
    break;
  case 'spawn':
    logStream(rest);
    break;
  case 'list':
    list();
    break;
  case 'create':
    create(rest);
    break;
  case 'delete':
    if (rest[0] !== 'unavailable') fail(`unsupported simctl delete ${rest.join(' ')}`);
    writeState({ unavailableDevices: 0 });
    break;
  case 'install':
    if (!fs.existsSync(path.join(rest[1] || '', 'Info.plist'))) fail(`no app at ${rest[1]}`);
    break;
  case 'boot': case 'bootstatus': case 'shutdown': case 'erase': case 'launch':
  case 'terminate': case 'openurl': case 'ui': case 'location': case 'push': case 'privacy':
    break;
  default:
    fail(`unsupported simctl ${sub}`);
}
