// Bonjour advertising (src/agent/bonjour.js) with the fake dns-sd
// (test/fakes/dns-sd.js), which records each call in the fake state's `dnssd`
// list, and its mDNS responder (SIMCAST_FAKE_MDNS_PORT). Also macinfo's
// computerName (fake scutil) and wakeInfo.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import dgram from 'node:dgram';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { startTestAgent } from './helpers/agent.js';

const here = path.dirname(fileURLToPath(import.meta.url));
const fakeDnsSd = path.join(here, 'fakes', 'dns-sd.js');
const agentBin = path.join(here, '..', 'bin', 'simcast-host.js');

let agent;
let stateFile;
let bonjour;
let macinfo;
let runtime;
let VERSION;

before(async () => {
  stateFile = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'simcast-bonjour-')), 'fake-state.json');
  process.env.SIMCAST_FAKE_STATE = stateFile; // startTestAgent leaves it alone
  delete process.env.SIMCAST_BONJOUR;
  agent = await startTestAgent();
  bonjour = await import('../src/agent/bonjour.js');
  macinfo = await import('../src/agent/macinfo.js');
  runtime = await import('../src/agent/runtime.js');
  ({ VERSION } = await import('../src/common.js'));
});
after(async () => {
  bonjour?.stop();
  await agent?.stop();
  fs.rmSync(path.dirname(stateFile), { recursive: true, force: true });
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(fn, what, ms = 8000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
    await sleep(25);
  }
}

const readState = () => {
  try {
    return JSON.parse(fs.readFileSync(stateFile, 'utf8'));
  } catch {
    return {};
  }
};
const dnssdCalls = () => readState().dnssd || [];
const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err.code === 'EPERM';
  }
};
const liveDnssd = () => dnssdCalls().filter((c) => alive(c.pid));
const statusFile = () => runtime.readStatus() || {};

describe('the agent advertises itself', () => {
  test('after listen: dns-sd -R with the service type, port and TXT record', async () => {
    const [call] = await waitFor(() => (dnssdCalls().length ? dnssdCalls() : null), 'the agent to start dns-sd');
    const [flag, name, type, domain, port, ...txt] = call.args;
    // server.js passes the hostname today; W1 switches it to the Mac's ComputerName (fake scutil).
    assert.ok([os.hostname().replace(/\.local$/i, ''), 'Test Mac'].includes(name), name);
    assert.deepEqual([flag, type, domain, port], ['-R', '_simcast._tcp', 'local', String(agent.port)]);
    const keys = txt.map((kv) => kv.split('=')[0]);
    assert.deepEqual(keys.filter((k) => k !== 'id'), ['name', 'proto', 'port', 'ver']);
    const tx = Object.fromEntries(txt.map((kv) => [kv.slice(0, kv.indexOf('=')), kv.slice(kv.indexOf('=') + 1)]));
    assert.equal(tx.name, name);
    assert.equal(tx.proto, '2');
    assert.equal(tx.port, String(agent.port));
    assert.equal(tx.ver, VERSION);
    await waitFor(() => bonjour.status().state === 'registered', 'the registration');
    assert.deepEqual(bonjour.status(), { state: 'registered', name });
    runtime.flushStatus();
    assert.deepEqual(statusFile().bonjour, { state: 'registered', name });
  });

  test('a second start replaces the registration (with id=, and the name as given)', async () => {
    const before = liveDnssd().map((c) => c.pid);
    bonjour.start({ port: 7878, agentId: 'AbCdEfGhIjKlMnOpQrStUv', macName: 'Studio Mac' });
    const call = await waitFor(() => liveDnssd().find((c) => !before.includes(c.pid)), 'the new dns-sd');
    assert.deepEqual(call.args, ['-R', 'Studio Mac', '_simcast._tcp', 'local', '7878',
      'id=AbCdEfGhIjKlMnOpQrStUv', 'name=Studio Mac', 'proto=2', 'port=7878', `ver=${VERSION}`]);
    await waitFor(() => before.every((pid) => !alive(pid)), 'the old dns-sd to be killed');
    await waitFor(() => bonjour.status().state === 'registered', 'the registration');
    assert.equal(bonjour.status().name, 'Studio Mac');
  });

  test('without a name, the Mac\'s ComputerName (scutil) is used', async () => {
    assert.equal(await macinfo.computerName(), 'Test Mac');
    bonjour.start({ port: 7878, agentId: 'id1' });
    await waitFor(() => bonjour.status().state === 'registered', 'the registration');
    assert.equal(bonjour.status().name, 'Test Mac');
    assert.equal(liveDnssd().at(-1).args[1], 'Test Mac');
  });

  test('dns-sd exiting is retried with a backoff, and registers once it works again', async () => {
    process.env.SIMCAST_FAKE_FAIL = 'dns-sd';
    try {
      const n = dnssdCalls().length;
      bonjour.start({ port: 7878, agentId: 'id1', macName: 'Flaky Mac' });
      await waitFor(() => bonjour.status().state === 'failed', 'the failure');
      // 1 s, then 2 s: three runs in a bit over 3 s, not more.
      await waitFor(() => dnssdCalls().length >= n + 3, 'two restarts', 6000);
      const at = dnssdCalls().slice(n).map((c) => c.at);
      assert.ok(at[1] - at[0] >= 900, `first retry after ~1 s (${at[1] - at[0]} ms)`);
      assert.ok(at[2] - at[1] >= 1800, `second after ~2 s (${at[2] - at[1]} ms)`);
      runtime.flushStatus();
      assert.equal(statusFile().bonjour.state, 'failed');
    } finally {
      delete process.env.SIMCAST_FAKE_FAIL;
    }
    await waitFor(() => bonjour.status().state === 'registered', 'the registration after the fix', 10_000);
    assert.equal(bonjour.status().name, 'Flaky Mac');
  });

  test('a name conflict is reported as failed', async () => {
    fs.writeFileSync(stateFile, JSON.stringify({ ...readState(), dnssdConflict: true }));
    try {
      bonjour.start({ port: 7878, agentId: 'id1', macName: 'Taken Mac' });
      await waitFor(() => bonjour.status().state === 'failed', 'the conflict');
      assert.equal(bonjour.status().name, 'Taken Mac');
    } finally {
      fs.writeFileSync(stateFile, JSON.stringify({ ...readState(), dnssdConflict: false }));
      bonjour.stop();
    }
  });

  test('stop() kills dns-sd and reports off', async () => {
    bonjour.start({ port: 7878, agentId: 'id1', macName: 'Stop Mac' });
    await waitFor(() => bonjour.status().state === 'registered', 'the registration');
    const { pid } = liveDnssd().at(-1);
    bonjour.stop();
    assert.deepEqual(bonjour.status(), { state: 'off', name: null });
    await waitFor(() => !alive(pid), 'dns-sd to exit');
  });

  test('off with SIMCAST_BONJOUR=0 or agent.json "bonjour": false', async () => {
    const n = dnssdCalls().length;
    process.env.SIMCAST_BONJOUR = '0';
    try {
      bonjour.start({ port: 7878, agentId: 'id1', macName: 'Off Mac' });
      assert.deepEqual(bonjour.status(), { state: 'off', name: null });
    } finally {
      delete process.env.SIMCAST_BONJOUR;
    }
    const cfgFile = path.join(agent.agentHome, 'agent.json');
    const cfg = JSON.parse(fs.readFileSync(cfgFile, 'utf8'));
    fs.writeFileSync(cfgFile, JSON.stringify({ ...cfg, bonjour: false }));
    try {
      bonjour.start({ port: 7878, agentId: 'id1', macName: 'Off Mac' });
      assert.deepEqual(bonjour.status(), { state: 'off', name: null });
    } finally {
      fs.writeFileSync(cfgFile, JSON.stringify(cfg));
    }
    await sleep(300);
    assert.equal(dnssdCalls().length, n, 'dns-sd was not started');
    runtime.flushStatus();
    assert.deepEqual(statusFile().bonjour, { state: 'off', name: null });
  });
});

describe('a separate agent process', () => {
  test('its dns-sd goes away when the agent stops (SIGTERM, or killed outright on Windows)', async () => {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'simcast-bonjour-agent-'));
    const state = path.join(home, 'state.json');
    const env = { ...process.env, SIMCAST_HOME: path.join(home, 'agent'), SIMCAST_FAKE_STATE: state, SIMCAST_LOG_FILE: path.join(home, 'agent.log'), NO_COLOR: '1' };
    delete env.SIMCAST_PORT;
    delete env.SIMCAST_FAKE_FAIL;
    const child = spawn(process.execPath, [agentBin, 'serve', '--port', '0'], { env, stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    child.stdout.on('data', (d) => { out += d; });
    child.stderr.on('data', (d) => { out += d; });
    try {
      const readCalls = () => {
        try { return JSON.parse(fs.readFileSync(state, 'utf8')).dnssd || []; } catch { return []; }
      };
      const [call] = await waitFor(() => (readCalls().length ? readCalls() : null), `the agent's dns-sd\n${out}`, 15_000);
      await waitFor(() => /Name Registered/.test(out), `"Name Registered" in the agent's log\n${out}`);
      assert.ok(alive(call.pid));
      child.kill('SIGTERM');
      await once(child, 'close');
      await waitFor(() => !alive(call.pid), 'dns-sd to exit with the agent', 5000);
    } finally {
      child.kill('SIGKILL');
      fs.rmSync(home, { recursive: true, force: true, maxRetries: 5 });
    }
  });
});

describe('the fake dns-sd\'s mDNS responder', () => {
  // A legacy-unicast query (id 0x1234) from an ephemeral port.
  function query(port, labels, qtype) {
    const parts = [Buffer.from([0x12, 0x34, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0])];
    for (const l of labels) parts.push(Buffer.from([Buffer.byteLength(l)]), Buffer.from(l));
    parts.push(Buffer.from([0, 0, qtype, 0, 1]));
    return new Promise((resolve, reject) => {
      const sock = dgram.createSocket('udp4');
      const timer = setTimeout(() => { sock.close(); resolve(null); }, 1000);
      sock.on('error', reject);
      sock.on('message', (msg) => { clearTimeout(timer); sock.close(); resolve(msg); });
      sock.send(Buffer.concat(parts), port, '127.0.0.1');
    });
  }

  // Minimal decoder for the fake's (uncompressed) answers.
  function decode(msg) {
    const name = (off) => {
      const labels = [];
      while (msg[off]) {
        labels.push(msg.toString('utf8', off + 1, off + 1 + msg[off]));
        off += 1 + msg[off];
      }
      return [labels.join('.'), off + 1];
    };
    const counts = [4, 6, 8, 10].map((o) => msg.readUInt16BE(o));
    let off = 12;
    for (let i = 0; i < counts[0]; i++) off = name(off)[1] + 4;
    const records = [];
    for (let i = 0; i < counts[1] + counts[3]; i++) {
      const [rname, next] = name(off);
      const type = msg.readUInt16BE(next);
      const ttl = msg.readUInt32BE(next + 4);
      const len = msg.readUInt16BE(next + 8);
      const data = msg.subarray(next + 10, next + 10 + len);
      let value;
      if (type === 12) value = name(next + 10)[0];
      else if (type === 33) value = { port: data.readUInt16BE(4), target: name(next + 16)[0] };
      else if (type === 16) {
        value = [];
        for (let o = 0; o < data.length; o += 1 + data[o]) value.push(data.toString('utf8', o + 1, o + 1 + data[o]));
      } else if (type === 1) value = [...data].join('.');
      records.push({ section: i < counts[1] ? 'answer' : 'additional', name: rname, type, ttl, value });
      off = next + 10 + len;
    }
    return { id: msg.readUInt16BE(0), flags: msg.readUInt16BE(2), counts, records };
  }

  let child;
  let port;
  before(async () => {
    const probe = dgram.createSocket('udp4');
    probe.bind(0, '127.0.0.1');
    await once(probe, 'listening');
    port = probe.address().port;
    probe.close();
    const env = { ...process.env, SIMCAST_FAKE_MDNS_PORT: String(port) };
    delete env.SIMCAST_FAKE_STATE;
    child = spawn(process.execPath, [fakeDnsSd, '-R', 'Test Mac', '_simcast._tcp', 'local', '7878',
      'id=abc', 'name=Test Mac', 'proto=2', 'port=7878', 'ver=0.7.0'], { env, stdio: ['ignore', 'pipe', 'inherit'] });
    let out = '';
    child.stdout.on('data', (d) => { out += d; });
    await waitFor(() => /Name now registered and active/.test(out), 'the fake to register');
    assert.match(out, /^Registering Service Test Mac\._simcast\._tcp\.local port 7878 TXT id=abc name=Test Mac proto=2 port=7878 ver=0\.7\.0$/m);
    assert.match(out, /Got a reply for service Test Mac\._simcast\._tcp\.local\.: Name now registered and active/);
  });
  after(() => child?.kill());

  test('PTR for _simcast._tcp.local: PTR, with SRV, TXT and A as additional records', async () => {
    let msg;
    await waitFor(async () => (msg = await query(port, ['_simcast', '_tcp', 'local'], 12)), 'an answer');
    const r = decode(msg);
    assert.equal(r.id, 0x1234);
    assert.equal(r.flags, 0x8400);
    assert.deepEqual(r.counts, [1, 1, 0, 3]);
    assert.deepEqual(r.records.map(({ section, name, type, value }) => ({ section, name, type, value })), [
      { section: 'answer', name: '_simcast._tcp.local', type: 12, value: 'Test Mac._simcast._tcp.local' },
      { section: 'additional', name: 'Test Mac._simcast._tcp.local', type: 33, value: { port: 7878, target: 'Test-Mac.local' } },
      { section: 'additional', name: 'Test Mac._simcast._tcp.local', type: 16, value: ['id=abc', 'name=Test Mac', 'proto=2', 'port=7878', 'ver=0.7.0'] },
      { section: 'additional', name: 'Test-Mac.local', type: 1, value: '127.0.0.1' },
    ]);
    assert.ok(r.records.every((x) => x.ttl === 10));
  });

  test('SRV for the instance and A for the host; other names and junk get no answer', async () => {
    const srv = decode(await query(port, ['Test Mac', '_simcast', '_tcp', 'local'], 33));
    assert.deepEqual(srv.records.map((x) => x.type), [33, 1]);
    const a = decode(await query(port, ['test-mac', 'local'], 1));
    assert.deepEqual(a.records.map((x) => [x.type, x.value]), [[1, '127.0.0.1']]);
    assert.equal(await query(port, ['_other', '_tcp', 'local'], 12), null);
    const junk = dgram.createSocket('udp4');
    junk.send(Buffer.from('not dns'), port, '127.0.0.1', () => junk.close());
    assert.ok(await query(port, ['_simcast', '_tcp', 'local'], 12), 'still answering after junk');
  });
});

describe('the doctor check (from the status file)', () => {
  async function bonjourCheck(value) {
    const checks = await import('../src/agent/checks.js');
    runtime.writeStatus({ bonjour: value }, { now: true });
    const ctx = checks.newContext();
    ctx.results.service = { id: 'service', status: 'ok', data: {} };
    return checks.runCheck(checks.checkById('bonjour'), ctx);
  }

  test('is doctor-only, warns at most, and waits for the agent service', async () => {
    const { checkById } = await import('../src/agent/checks.js');
    const c = checkById('bonjour');
    assert.deepEqual(c.in, ['doctor']);
    assert.equal(c.level, 'warn');
    assert.deepEqual(c.needs, ['service']);
  });

  test('registered and off are ok', async () => {
    let r = await bonjourCheck({ state: 'registered', name: 'Test Mac' });
    assert.equal(r.status, 'ok');
    assert.match(r.detail, /Advertised as "Test Mac"/);
    r = await bonjourCheck({ state: 'off', name: null });
    assert.equal(r.status, 'ok');
    assert.match(r.detail, /^Off/);
  });

  test('failed or never registered warns with the Local Network hint', async () => {
    for (const state of ['failed', 'starting']) {
      const r = await bonjourCheck({ state, name: 'Test Mac' });
      assert.equal(r.status, 'warn', state);
      assert.match(r.manual, /Privacy & Security › Local Network/);
      assert.match(r.manual, /simcast pair <mac-ip>/);
    }
    // Nothing reported (an agent older than 0.7, which agent-version flags).
    const old = await bonjourCheck(undefined);
    assert.equal(old.status, 'ok');
    assert.match(old.detail, /Not reported/);
  });
});

describe('macinfo.wakeInfo', () => {
  const ifaces = {
    lo0: [{ address: '127.0.0.1', netmask: '255.0.0.0', family: 'IPv4', mac: '00:00:00:00:00:00', internal: true }],
    en0: [
      { address: 'fe80::1', netmask: 'ffff:ffff:ffff:ffff::', family: 'IPv6', mac: 'A4:83:E7:12:34:56', internal: false },
      { address: '192.168.1.20', netmask: '255.255.255.0', family: 'IPv4', mac: 'A4:83:E7:12:34:56', internal: false },
    ],
    utun3: [{ address: '10.8.0.2', netmask: '255.255.255.0', family: 'IPv4', mac: '00:00:00:00:00:00', internal: false }],
  };

  test('the interface a request came in on, also through an IPv4-mapped address', async () => {
    const want = { mac: 'a4:83:e7:12:34:56', interface: 'en0', address: '192.168.1.20', netmask: '255.255.255.0' };
    assert.deepEqual(await macinfo.wakeInfo('192.168.1.20', ifaces), want);
    assert.deepEqual(await macinfo.wakeInfo('::ffff:192.168.1.20', ifaces), want);
  });

  test('null for loopback, IPv6, unknown addresses and interfaces without a hardware address', async () => {
    for (const addr of ['127.0.0.1', '::1', 'fe80::1', '192.168.1.99', '10.8.0.2', '', undefined]) {
      assert.equal(await macinfo.wakeInfo(addr, ifaces, () => null), null, String(addr));
    }
  });

  // macOS 27 masks every MAC as 02:00:00:00:00:00 in os.networkInterfaces().
  const NETWORKSETUP_EN0 = 'Ethernet Address: d0:11:e5:ee:38:8b (Device: en0)';

  test('parseMacAddress reads networksetup -getmacaddress', () => {
    assert.equal(macinfo.parseMacAddress(NETWORKSETUP_EN0), 'd0:11:e5:ee:38:8b');
    assert.equal(macinfo.parseMacAddress('Ethernet Address: N/A (Device: lo0)'), null);
    assert.equal(macinfo.parseMacAddress(null), null);
  });

  test('a masked or locally administered MAC is read again from networksetup, else null', async () => {
    const masked = { en0: [{ address: '192.168.29.148', netmask: '255.255.255.0', family: 'IPv4', mac: '02:00:00:00:00:00', internal: false }] };
    const asked = [];
    const wake = await macinfo.wakeInfo('192.168.29.148', masked, async (name) => { asked.push(name); return NETWORKSETUP_EN0; });
    assert.deepEqual(wake, { mac: 'd0:11:e5:ee:38:8b', interface: 'en0', address: '192.168.29.148', netmask: '255.255.255.0' });
    assert.deepEqual(asked, ['en0']);
    assert.equal(await macinfo.wakeInfo('192.168.29.148', masked, async () => null), null, 'networksetup failed');
    assert.equal(await macinfo.wakeInfo('192.168.29.148', masked, async () => 'Ethernet Address: 06:11:22:33:44:55 (Device: en0)'), null, 'still locally administered');
  });
});
