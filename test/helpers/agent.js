// Starts a real agent in this process, with fake Mac tools (test/fakes/) and
// temp folders for both the agent's and the client's state. One agent per test
// file: node --test runs each file in its own process.
import crypto from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import readline from 'node:readline';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
export const testDir = path.dirname(here);
export const fixturesDir = path.join(testDir, 'fixtures');
const fakesDir = path.join(testDir, 'fakes');

// No keep-alive in the tests' HTTP requests (these helpers and the Node client):
// the agent destroys a replaced or unpaired PC's sockets 300 ms later, and a
// pooled socket reused by a later request in that window was reset (ECONNRESET).
http.globalAgent = new http.Agent({ keepAlive: false });

// Options:
// - sharedToken: an agent.json with a shared token, as on a Mac upgraded from
//   0.6 (default true: the Node client pairs with it). false: a fresh install.
// - env: more environment for the agent (DEVBRIDGE_PAIRING_MS, ...).
// - files: { name: object } written as JSON into the agent's folder first (client.json, ...).
export async function startTestAgent({ sharedToken = true, env = {}, files = {} } = {}) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'devbridge-test-'));
  const fakeLog = path.join(tmp, 'fake-calls.jsonl');
  // Must be set before the agent and client modules are imported: they read it once.
  Object.assign(process.env, {
    DEVBRIDGE_HOME: path.join(tmp, 'agent'),
    DEVBRIDGE_CLIENT_HOME: path.join(tmp, 'client'),
    DEVBRIDGE_FAKE_TOOLS: fakesDir,
    DEVBRIDGE_FAKE_LOG: fakeLog,
    NO_COLOR: '1',
  });
  delete process.env.DEVBRIDGE_PORT;
  delete process.env.DEVBRIDGE_FAKE_FAIL;
  Object.assign(process.env, env);
  fs.writeFileSync(fakeLog, '');
  fs.mkdirSync(path.join(tmp, 'agent'), { recursive: true });
  for (const [name, value] of Object.entries(files)) fs.writeFileSync(path.join(tmp, 'agent', name), JSON.stringify(value));
  if (sharedToken) {
    fs.mkdirSync(path.join(tmp, 'agent'), { recursive: true });
    // Like 0.6's agent.json; a token that can't start with "-".
    fs.writeFileSync(path.join(tmp, 'agent', 'agent.json'), JSON.stringify({ token: `t${crypto.randomBytes(24).toString('base64url')}`, port: 7878 }));
  }

  const { startAgent } = await import('../../src/agent/server.js');
  const server = startAgent({ port: '0' });
  if (!server.listening) await once(server, 'listening');
  const { port } = server.address();
  // The agent asks scutil for the Mac's name and then starts dns-sd in the
  // background; wait for both, so their fake calls don't land in a test's log
  // after it was reset. The server chained bonjour.start onto macName() first,
  // so once it resolves the state is "starting" (or "off").
  const { macName } = await import('../../src/agent/state.js');
  const bonjour = await import('../../src/agent/bonjour.js');
  await macName();
  for (const end = Date.now() + 10000; bonjour.status().state === 'starting';) {
    if (Date.now() > end) throw new Error(`Bonjour didn't settle: ${JSON.stringify(bonjour.status())}`);
    await new Promise((r) => setTimeout(r, 20));
  }
  fs.writeFileSync(fakeLog, '');
  const agentJson = () => JSON.parse(fs.readFileSync(path.join(tmp, 'agent', 'agent.json'), 'utf8'));
  const { token = null, adminToken, agentId } = agentJson();
  const client = await clientModules();
  const adminHeaders = { authorization: `Bearer ${adminToken}` };

  return {
    tmp,
    port,
    token,
    adminToken,
    agentId,
    agentJson,
    client,
    agentHome: path.join(tmp, 'agent'),
    // The way "devbridge pair" does it: health, pair, info, then save the config.
    async pair({ clientId = client.config.newClientId(), force = false } = {}) {
      const cfg = { host: '127.0.0.1', port, token, clientId };
      await client.http.requestJson(cfg, 'GET', '/health');
      await client.http.requestJson(cfg, 'POST', '/pair', { json: { force } });
      await client.http.requestJson(cfg, 'GET', '/info');
      client.config.saveConfig(cfg);
      return cfg;
    },
    // A Mac-local admin call: { status, body }.
    admin(method, pathname, json) {
      return api(port, method, pathname, { headers: adminHeaders, json });
    },
    // Code pairing as a protocol-2 PC: opens a window (unless `code` is given),
    // POST /pair/code, and returns { status, body, cfg } where cfg has the
    // PC's own token when it worked.
    async pairWithCode({ clientId = client.config.newClientId(), name = 'PC-CODE', code, force } = {}) {
      if (code === undefined) code = (await this.admin('POST', '/admin/pairing', {})).body.code;
      const res = await api(port, 'POST', '/pair/code', {
        headers: { 'x-devbridge-client': clientId, 'x-devbridge-client-name': name, 'x-devbridge-protocol': '2' },
        json: force === undefined ? { code } : { code, force },
      });
      const cfg = { host: '127.0.0.1', port, token: res.body.token || null, clientId, name };
      return { ...res, cfg };
    },
    // A request as a PC (cfg from pair or pairWithCode): { status, body }.
    as(cfg, method, pathname, { json, protocol = '2', headers = {} } = {}) {
      return api(port, method, pathname, { headers: { ...pcHeaders(cfg, protocol), ...headers }, json });
    },
    // Each call to a fake tool, in order: { cmd, args, cwd }.
    fakeCalls() {
      return fs.readFileSync(fakeLog, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    },
    resetFakeCalls() {
      fs.writeFileSync(fakeLog, '');
    },
    projectSrc(id) {
      return path.join(tmp, 'agent', 'projects', id, 'src');
    },
    // A fresh copy of a fixture, so each test gets its own project id on the agent.
    copyFixture(name, as = name) {
      const dest = path.join(tmp, 'work', as);
      fs.cpSync(path.join(fixturesDir, name), dest, { recursive: true });
      return dest;
    },
    async stop() {
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
      fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5 });
    },
  };
}

// The headers a PC sends (protocol null: none, like the Node client).
export function pcHeaders(cfg, protocol = '2') {
  return {
    authorization: `Bearer ${cfg.token}`,
    'x-devbridge-client': cfg.clientId,
    'x-devbridge-client-name': cfg.name || 'TEST-PC',
    ...(protocol ? { 'x-devbridge-protocol': String(protocol) } : {}),
  };
}

// A JSON request: { status, body } (body parsed when it is JSON, else { text }).
export function api(port, method, pathname, { headers = {}, json } = {}) {
  return new Promise((resolve, reject) => {
    const req = http.request({
      host: '127.0.0.1', port, method, path: pathname,
      headers: { ...headers, ...(json !== undefined ? { 'content-type': 'application/json' } : {}) },
    }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        const text = Buffer.concat(chunks).toString();
        let body;
        try { body = JSON.parse(text); } catch { body = { text }; }
        resolve({ status: res.statusCode, body, headers: res.headers });
      });
    });
    req.on('error', reject);
    req.end(json !== undefined ? JSON.stringify(json) : undefined);
  });
}

async function clientModules() {
  return {
    config: await import('../../src/client/config.js'),
    http: await import('../../src/client/http.js'),
    sync: await import('../../src/client/sync.js'),
  };
}

// POST /run and collect the NDJSON events until the agent ends the response.
export async function runEvents(client, cfg, body) {
  const res = await client.http.request(cfg, 'POST', '/run', { json: body });
  if (res.statusCode !== 200) {
    const text = (await client.http.readBody(res)).toString();
    throw new Error(`POST /run answered ${res.statusCode}: ${text}`);
  }
  const events = [];
  for await (const line of readline.createInterface({ input: res })) {
    if (line.trim()) events.push(JSON.parse(line));
  }
  return events;
}

// A plain request with whatever headers the test wants (for auth checks).
export function rawRequest(port, method, pathname, headers = {}) {
  return new Promise((resolve, reject) => {
    const req = http.request({ host: '127.0.0.1', port, method, path: pathname, headers }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve({ status: res.statusCode, body: Buffer.concat(chunks).toString() }));
    });
    req.on('error', reject);
    req.end();
  });
}

// An HTTP server that isn't Metro: /status answers 503, so the agent's Metro
// probe fails at once (a closed port can take seconds to refuse on Windows).
export async function startDeadMetro() {
  const server = http.createServer((req, res) => {
    res.writeHead(503);
    res.end('not metro');
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    stop: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}

// True when `wanted` appears in `list` in this order (other items may sit between).
export function inOrder(list, wanted, match = (item, w) => item === w) {
  let i = 0;
  for (const item of list) if (i < wanted.length && match(item, wanted[i])) i++;
  return i === wanted.length;
}

// Short labels for fake calls: "simctl boot", "npx expo prebuild", "xcodebuild", ...
export function label(call) {
  if (call.cmd === 'xcrun') return `simctl ${call.args[1]}`;
  if (call.cmd === 'npx') return `npx ${call.args.slice(0, 2).join(' ')}`;
  if (call.cmd === 'xcodebuild') return 'xcodebuild';
  return `${call.cmd} ${call.args[0] || ''}`.trim();
}
