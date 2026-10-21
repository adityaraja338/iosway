// The deprecated Node CLI (bin/devbridge.js) against a 0.7 agent with fake Mac
// tools: it keeps working with the shared token (pair, devices, run ios) and
// with a config.json holding a Rust-issued own token, and it words the 0.7
// refusals (401, 403, 409, close code 4001) for itself.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import WebSocket from 'ws';
import { pcHeaders, startDeadMetro, startTestAgent } from './helpers/agent.js';

const bin = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'bin', 'devbridge.js');

let agent;
let metro;
let configFile;
before(async () => {
  agent = await startTestAgent({
    env: { DEVBRIDGE_BONJOUR: '0', DEVBRIDGE_MDNS_TARGET: 'off', DEVBRIDGE_WAKE_TARGET: 'off' },
  });
  metro = await startDeadMetro();
  configFile = path.join(process.env.DEVBRIDGE_CLIENT_HOME, 'config.json');
});
after(async () => {
  await metro?.stop();
  await agent?.stop();
});

// Runs the Node CLI as a child process (the agent runs in this one): { status, stdout, stderr }.
function cli(args, { cwd = process.cwd(), timeout = 60000 } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [bin, ...args], { cwd, env: { ...process.env, NO_COLOR: '1' } });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (d) => { stdout += d; });
    child.stderr.on('data', (d) => { stderr += d; });
    const timer = setTimeout(() => { child.kill(); reject(new Error(`devbridge ${args.join(' ')} timed out\n${stdout}\n${stderr}`)); }, timeout);
    child.on('close', (status) => { clearTimeout(timer); resolve({ status, stdout, stderr }); });
  });
}

const readConfig = () => JSON.parse(fs.readFileSync(configFile, 'utf8'));
const writeConfig = (cfg) => fs.writeFileSync(configFile, JSON.stringify(cfg, null, 2));
const metroPort = () => new URL(metro.url).port;

// A protocol-2 PC's /session, held open: { ws, closed: Promise<{code, reason}> }.
async function holdSession(cfg) {
  const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/session`, { headers: pcHeaders(cfg, '2') });
  const closed = new Promise((resolve) => ws.on('close', (code, reason) => resolve({ code, reason: reason.toString() })));
  await new Promise((resolve, reject) => { ws.once('open', resolve); ws.once('error', reject); });
  return { ws, closed };
}

describe('Node client on the shared token', () => {
  test('pair, devices, run ios', async () => {
    const paired = await cli(['pair', '127.0.0.1', agent.token, '--port', String(agent.port)]);
    assert.equal(paired.status, 0, paired.stderr);
    assert.match(paired.stdout, /Paired with 127\.0\.0\.1 \(agent 0\.7\./);
    const cfg = readConfig();
    assert.equal(cfg.token, agent.token);
    assert.equal(cfg.tokenKind, undefined, 'the Node CLI never says what kind of token it saved');

    const devices = await cli(['devices']);
    assert.equal(devices.status, 0, devices.stderr);
    assert.match(devices.stdout, /iPhone/);

    const root = agent.copyFixture('expo-cng', 'expo-cng-shared');
    const run = await cli(['run', 'ios', '--metro-port', metroPort()], { cwd: root });
    assert.equal(run.status, 0, `${run.stdout}\n${run.stderr}`);
    assert.match(run.stdout, /Running on the simulator/);
  });

  test('a wrong token: 401 with what pairing means for the Node CLI', async () => {
    const r = await cli(['pair', '127.0.0.1', 'wrong-token', '--port', String(agent.port)]);
    assert.equal(r.status, 1);
    assert.match(r.stderr, /This PC isn't paired with this Mac\. Pair again: devbridge pair\n {2}With this Node CLI: devbridge pair <mac-ip> <token>/);
  });

  test('another PC on the shared token: 403 in-use (with the hint) while the first is connected, switched to once it is idle', async () => {
    const own = readConfig();
    const held = await holdSession(own);
    writeConfig({ ...own, clientId: 'node-other-pc-0000000001' });
    try {
      const r = await cli(['devices']);
      assert.equal(r.status, 1);
      assert.match(r.stderr, /This Mac is in use by .+ right now\. Run "devbridge pair --force" on this PC to take it over\.\n {2}With this Node CLI/);
      held.ws.close();
      await held.closed;
      // The agent (in this process) sees the close a moment after the client does.
      const { isConnected } = await import('../src/agent/clients.js');
      for (let i = 0; i < 100 && isConnected(own.clientId); i++) await new Promise((res) => setTimeout(res, 20));
      const switched = await cli(['devices']);
      assert.equal(switched.status, 0, switched.stderr);
    } finally {
      held.ws.terminate();
      writeConfig(own);
    }
  });
});

describe('Node client with a Rust-issued own token', () => {
  let nodeCfg;
  let pcCfg;
  before(async () => {
    nodeCfg = readConfig();
    // What devbridge.exe saves after code pairing (or swapping the shared token).
    const r = await agent.pairWithCode({ clientId: nodeCfg.clientId, name: 'RUST-PC' });
    assert.equal(r.status, 200, JSON.stringify(r.body));
    pcCfg = r.cfg;
    writeConfig({
      host: '127.0.0.1', port: agent.port, token: r.body.token, clientId: nodeCfg.clientId,
      agentId: r.body.agentId, macName: r.body.macName, tokenKind: 'pc', tokenIssuedAt: new Date().toISOString(),
      wake: { mac: 'aa:bb:cc:dd:ee:ff', interface: 'en0', address: '127.0.0.1', netmask: '255.0.0.0' },
    });
  });

  test('devices and run ios work, and config.json is left as devbridge.exe wrote it', async () => {
    const before = fs.readFileSync(configFile, 'utf8');
    const devices = await cli(['devices']);
    assert.equal(devices.status, 0, devices.stderr);
    assert.match(devices.stdout, /iPhone/);

    const root = agent.copyFixture('expo-cng', 'expo-cng-own');
    const run = await cli(['run', 'ios', '--metro-port', metroPort()], { cwd: root });
    assert.equal(run.status, 0, `${run.stdout}\n${run.stderr}`);
    assert.match(run.stdout, /Running on the simulator/);
    assert.equal(fs.readFileSync(configFile, 'utf8'), before);
  });

  test('doctor reports protocol 1 for this CLI', async () => {
    const r = await cli(['doctor']);
    assert.equal(r.status, 0, r.stderr);
    assert.match(r.stdout, /✓ Protocol 1 on the Mac and on this PC/);
  });

  test('pair while another PC is connected: 409 in-use, then --force takes over (4003)', async () => {
    const other = await agent.pairWithCode({ name: 'BUSY-PC', force: true });
    assert.equal(other.status, 200, JSON.stringify(other.body));
    const held = await holdSession(other.cfg);
    try {
      const args = ['pair', '127.0.0.1', agent.token, '--port', String(agent.port)];
      const r = await cli(args);
      assert.equal(r.status, 1);
      assert.match(r.stderr, /This Mac is in use by BUSY-PC right now\. Pair again with --force to take it over\./);
      const forced = await cli([...args, '--force']);
      assert.equal(forced.status, 0, forced.stderr);
      assert.match(forced.stdout, /The Mac was paired with BUSY-PC, which is now disconnected\./);
      assert.equal((await held.closed).code, 4003);
    } finally {
      held.ws.terminate();
    }
  });

  test('a session ends with "unpaired" (4001) when the Mac unpairs this PC', async () => {
    const { openSession } = await import('../src/client/session.js');
    const cfg = { host: '127.0.0.1', port: agent.port, token: pcCfg.token, clientId: pcCfg.clientId };
    const states = [];
    const refused = new Promise((resolve) => {
      const s = openSession(cfg, {
        onState: (state, msg) => {
          states.push(state);
          if (state === 'online') agent.admin('DELETE', `/admin/pcs/${encodeURIComponent(cfg.clientId)}`);
          if (state !== 'online') { s.close(); resolve({ state, msg }); }
        },
      });
    });
    const end = await refused;
    assert.deepEqual(states, ['online', 'refused']);
    assert.match(end.msg, /This PC was unpaired on the Mac\. Pair again: devbridge pair\n {2}With this Node CLI/);
  });
});

describe('Node client once the shared token is revoked', () => {
  test('401: this Mac pairs with a code, which needs devbridge.exe', async () => {
    const r0 = await agent.admin('POST', '/admin/token/revoke');
    assert.equal(r0.status, 200);
    const r = await cli(['devices']);
    assert.equal(r.status, 1);
    assert.match(r.stderr, /This Mac pairs with a code now\. Install devbridge 0\.7 on this PC and run devbridge pair\.\n {2}This Node CLI can't pair with a code\. Install devbridge\.exe/);
    const pair = await cli(['pair', '127.0.0.1', agent.token, '--port', String(agent.port)]);
    assert.equal(pair.status, 1);
    assert.match(pair.stderr, /This Node CLI can't pair with a code/);
  });
});

test('a new client id never starts with "-", so devbridge-agent unpair <id> reads it as the id', async () => {
  const { newClientId } = await import('../src/client/config.js');
  for (let i = 0; i < 2000; i++) assert.match(newClientId(), /^[A-Za-z0-9_][A-Za-z0-9_-]{21}$/);
});
