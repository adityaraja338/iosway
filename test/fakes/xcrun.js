// Fake `xcrun simctl ...`. Output is always JSON (-j is accepted, not required).
// Devices come from state.devices, else simulators.json (or the file named by
// $DEVBRIDGE_FAKE_SIMULATORS). State unavailableDevices adds that many
// unavailable devices on a missing iOS 17.5 runtime.
//   list [devices|runtimes|devicetypes|pairs] [available|unavailable|booted] -j
//   create <name> <devicetype> <runtime>   adds a device to state.devices, prints its UDID;
//                                          exit 1 for an unknown type or unavailable runtime
//   delete unavailable                     sets unavailableDevices to 0
//   install, boot, launch, ...             as before
import fs from 'node:fs';
import path from 'node:path';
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
  const file = process.env.DEVBRIDGE_FAKE_SIMULATORS || path.join(fakesDir, 'simulators.json');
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

switch (sub) {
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
  case 'terminate': case 'openurl': case 'ui': case 'location': case 'push':
    break;
  default:
    fail(`unsupported simctl ${sub}`);
}
