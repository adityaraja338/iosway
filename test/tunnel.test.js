// The agent's tunnel (src/agent/tunnel.js, docs/protocol.md "Tunnel"), driven by
// a fake PC written here: a `ws` client on /tunnel plus raw upgrade clients for
// /tunnel/data, and "Mac-side" programs connecting to the agent's listeners.
//
// Most tests run tunnel.js behind a small server that routes the two upgrades
// the way server.js does, with the auth stubbed (the client id is taken from
// the header), so several PCs can be connected at once whatever clients.js's
// admit rule is. The last describe goes through the real agent (server.js).
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { once } from 'node:events';
import http from 'node:http';
import net from 'node:net';
import { after, before, describe, test } from 'node:test';
import WebSocket, { WebSocketServer } from 'ws';
import { startTestAgent } from './helpers/agent.js';

let agent;
let tunnel;
let harness;
let pcSeq = 0;
const openSockets = new Set();

before(async () => {
  // The real agent first: it points IOSWAY_HOME at a temp folder, which the
  // agent modules (tunnel.js imports awake.js) read once when imported.
  agent = await startTestAgent();
  tunnel = await import('../src/agent/tunnel.js');
  harness = await startHarness();
});
after(async () => {
  tunnel.stopAll();
  for (const s of openSockets) s.destroy();
  await harness?.close();
  await agent?.stop();
});

// ---- helpers -------------------------------------------------------------------

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sha1 = (buf) => crypto.createHash('sha1').update(buf).digest('hex');

function withTimeout(promise, ms, what) {
  let timer;
  return Promise.race([
    promise.finally(() => clearTimeout(timer)),
    new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`timed out after ${ms} ms: ${what}`)), ms); }),
  ]);
}

async function waitFor(fn, what, ms = 5000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
    await sleep(20);
  }
}

function setEnv(vars) {
  const old = {};
  for (const [k, v] of Object.entries(vars)) {
    old[k] = process.env[k];
    if (v === undefined) delete process.env[k];
    else process.env[k] = String(v);
  }
  return () => setEnv(old);
}

// tunnel.js behind a server that routes /tunnel and /tunnel/data like server.js.
async function startHarness() {
  const server = http.createServer((req, res) => { res.writeHead(404); res.end(); });
  const wss = new WebSocketServer({ noServer: true, perMessageDeflate: false });
  server.on('upgrade', (req, socket, head) => {
    socket.on('error', () => {});
    const url = new URL(req.url, 'http://agent');
    const id = String(req.headers['x-iosway-client'] || '');
    const client = { id, name: String(req.headers['x-iosway-client-name'] || id) };
    socket.setNoDelay(true);
    if (url.pathname === '/tunnel/data') return tunnel.handleData(req, socket, head, client);
    if (url.pathname === '/tunnel') return wss.handleUpgrade(req, socket, head, (ws) => tunnel.attachControl(ws, client, { protocol: 2 }));
    socket.destroy();
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    port: server.address().port,
    close: () => new Promise((resolve) => { server.closeAllConnections(); server.close(resolve); }),
  };
}

// A port nothing listens on right now (on 127.0.0.1 and, where there is one, ::1).
async function freePort() {
  const s = net.createServer();
  s.listen(0, '127.0.0.1');
  await once(s, 'listening');
  const { port } = s.address();
  await new Promise((r) => s.close(r));
  return port;
}

let ipv6;
async function hasIpv6Loopback() {
  if (ipv6 !== undefined) return ipv6;
  const s = net.createServer();
  ipv6 = await new Promise((resolve) => {
    s.once('error', () => resolve(false));
    s.listen(0, '::1', () => resolve(true));
  });
  if (ipv6) await new Promise((r) => s.close(r));
  return ipv6;
}

// Pipes two sockets both ways the way the PC does: FIN becomes end(), an error
// or an unclean close becomes a reset of the other side.
function join(a, b) {
  for (const [from, to] of [[a, b], [b, a]]) {
    from.pipe(to);
    from.on('error', () => { if (!to.destroyed) to.resetAndDestroy(); });
    from.once('close', () => {
      if (!(from.readableEnded && from.writableFinished) && !to.destroyed) to.resetAndDestroy();
    });
  }
}

// GET /tunnel/data?id= on a fresh connection. Resolves { status, socket, rest }:
// the socket paused after the response header, `rest` the bytes that came after it.
function upgrade(port, id, headers) {
  return new Promise((resolve, reject) => {
    const socket = net.connect({ host: '127.0.0.1', port, allowHalfOpen: true });
    openSockets.add(socket);
    socket.once('close', () => openSockets.delete(socket));
    socket.on('error', reject);
    let buf = Buffer.alloc(0);
    const onData = (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      const end = buf.indexOf('\r\n\r\n');
      if (end < 0) return;
      socket.off('data', onData);
      socket.pause();
      socket.off('error', reject);
      const header = buf.subarray(0, end).toString('latin1');
      resolve({ status: Number(/^HTTP\/1\.1 (\d+)/.exec(header)?.[1]), header, socket, rest: buf.subarray(end + 4) });
    };
    socket.on('data', onData);
    socket.once('end', () => { if (!buf.includes('\r\n\r\n')) reject(new Error(`closed before a response: ${buf}`)); });
    const lines = [
      `GET /tunnel/data?id=${encodeURIComponent(id)} HTTP/1.1`, `Host: 127.0.0.1:${port}`,
      'Connection: Upgrade', 'Upgrade: iosway-tcp',
      ...Object.entries(headers).map(([k, v]) => `${k}: ${v}`),
    ];
    socket.write(`${lines.join('\r\n')}\r\n\r\n`);
  });
}

// A fake PC: one /tunnel control connection; for each `open` it dials the
// agent's /tunnel/data and its own local 127.0.0.1:pcPort and joins them.
// onOpen(msg, pc) replaces that (return without dialling to ignore the open).
class FakePC {
  constructor({ id = `test-pc-${++pcSeq}-abcdefgh`, name = `PC ${pcSeq}`, port = harness.port, token = null, onOpen = null } = {}) {
    Object.assign(this, { id, name, port, token, onOpen });
    this.messages = [];
    this.waiters = [];
    this.opens = [];
  }

  get headers() {
    return {
      'x-iosway-client': this.id,
      'x-iosway-client-name': this.name,
      'x-iosway-protocol': '5',
      ...(this.token ? { authorization: `Bearer ${this.token}` } : {}),
    };
  }

  async connect() {
    this.ws = new WebSocket(`ws://127.0.0.1:${this.port}/tunnel`, { headers: this.headers, perMessageDeflate: false });
    this.ws.on('error', () => {});
    this.closed = new Promise((resolve) => this.ws.once('close', (code, reason) => resolve({ code, reason: reason.toString() })));
    this.ws.on('message', (data) => {
      const msg = JSON.parse(data.toString());
      this.messages.push(msg);
      if (msg.t === 'open') {
        this.opens.push(msg);
        if (this.onOpen) this.onOpen(msg, this);
        else this.dial(msg).catch(() => {});
      }
      this.waiters = this.waiters.filter((w) => !(w.pred(msg) && (w.resolve(msg), true)));
    });
    const hello = this.next((m) => m.t === 'hello');
    const ports = this.next((m) => m.t === 'ports'); // the current set, right after the hello
    await ports;
    return hello;
  }

  // The next message (from now on) matching pred.
  next(pred, ms = 5000) {
    return withTimeout(new Promise((resolve) => this.waiters.push({ pred, resolve })), ms, 'a tunnel message');
  }

  send(msg) {
    this.ws.send(typeof msg === 'string' ? msg : JSON.stringify(msg));
  }

  // Sends the wanted ports and resolves the agent's ports answer.
  async setPorts(ports) {
    const answer = this.next((m) => m.t === 'ports');
    this.send({ t: 'ports', ports });
    return (await answer).ports;
  }

  upgrade(id) {
    return upgrade(this.port, id, this.headers);
  }

  async dial(msg) {
    const local = net.connect({ host: '127.0.0.1', port: msg.pcPort, allowHalfOpen: true });
    openSockets.add(local);
    local.once('close', () => openSockets.delete(local));
    local.on('error', () => {});
    const [up] = await Promise.all([this.upgrade(msg.id), once(local, 'connect')]);
    assert.equal(up.status, 101, up.header);
    if (up.rest.length) local.write(up.rest);
    join(up.socket, local);
    up.socket.resume();
  }

  async close() {
    if (this.ws.readyState === WebSocket.OPEN) this.ws.close();
    await this.closed;
  }
}

// The PC's local service: `handler(socket)` for each connection (allowHalfOpen).
async function pcService(handler) {
  const server = net.createServer({ allowHalfOpen: true }, (sock) => {
    openSockets.add(sock);
    sock.once('close', () => openSockets.delete(sock));
    sock.on('error', () => {});
    handler(sock);
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return { port: server.address().port, close: () => new Promise((r) => { server.close(r); for (const s of openSockets) if (s.server === server) s.destroy(); }) };
}

const echoService = () => pcService((sock) => sock.pipe(sock));

// A "program on the Mac" connecting to a tunnel port.
function macClient(port, host = '127.0.0.1') {
  const sock = net.connect({ host, port, allowHalfOpen: true });
  openSockets.add(sock);
  const result = { sock, chunks: [], ended: false, error: null };
  sock.on('data', (c) => result.chunks.push(c));
  sock.on('end', () => { result.ended = true; });
  sock.on('error', (err) => { result.error = err; });
  result.closed = new Promise((resolve) => sock.once('close', () => { openSockets.delete(sock); resolve(); }));
  result.data = () => Buffer.concat(result.chunks);
  return result;
}

async function roundTrip(port, text, host) {
  const c = macClient(port, host);
  c.sock.end(text);
  await withTimeout(c.closed, 5000, 'the echo to come back');
  assert.equal(c.error, null);
  return c.data().toString();
}

// A PC with one port tunnelled to `service` (an echo server by default).
async function pcWithPort(opts = {}, service) {
  service ||= await echoService();
  const pc = new FakePC(opts);
  await pc.connect();
  const port = await freePort();
  const ports = await pc.setPorts([{ port, pcPort: service.port, name: 'reverse' }]);
  assert.deepEqual(ports, [{ port, pcPort: service.port, macPort: port, listening: true }]);
  return { pc, port, service };
}

// ---- tests ---------------------------------------------------------------------

describe('the control connection', () => {
  test('hello first, then the current ports; a ports message opens listeners and is answered', async () => {
    const pc = new FakePC();
    const hello = await pc.connect();
    assert.equal(hello.protocol, 2);
    assert.match(hello.version, /^\d+\.\d+\.\d+/);
    assert.deepEqual(pc.messages.slice(0, 2).map((m) => m.t), ['hello', 'ports']);
    assert.deepEqual(pc.messages[1].ports, []);
    const svc = await echoService();
    const port = await freePort();
    const ports = await pc.setPorts([{ port, pcPort: svc.port, name: 'reverse' }]);
    assert.deepEqual(ports, [{ port, pcPort: svc.port, macPort: port, listening: true }]);
    assert.equal(tunnel.listening(port), true);
    assert.deepEqual(tunnel.portsFor(pc.id), { connected: true, ports: [{ port, pcPort: svc.port, macPort: port, listening: true, connections: 0 }] });

    // Removing the port closes the listener.
    assert.deepEqual(await pc.setPorts([]), []);
    assert.equal(tunnel.listening(port), false);
    const c = macClient(port);
    await c.closed;
    assert.equal(c.error?.code, 'ECONNREFUSED');
    await pc.close();
    await svc.close();
  });

  test('bad messages get an error; bad ports are reported, not opened', async () => {
    const pc = new FakePC();
    await pc.connect();
    let err = pc.next((m) => m.t === 'error');
    pc.send('not json');
    assert.match((await err).msg, /JSON/);
    err = pc.next((m) => m.t === 'error');
    pc.send({ nope: 1 });
    assert.match((await err).msg, /type/);

    const own = harness.port;
    const ports = await pc.setPorts([{ port: 80, pcPort: 80 }, { port: own, pcPort: 4000 }]);
    assert.deepEqual(ports, [
      { port: 80, pcPort: 80, macPort: 80, listening: false, error: 'Ports below 1024 can\'t be used on the Mac.' },
      { port: own, pcPort: 4000, macPort: own, listening: false, error: `Port ${own} is the iosway host's own port.` },
    ]);

    // A list with a bad entry still gets its ports answer (here empty); waited
    // for, so it can't be taken for the answer below.
    err = pc.next((m) => m.t === 'error');
    const cleared = pc.next((m) => m.t === 'ports');
    pc.send({ t: 'ports', ports: [{ port: 'x' }] });
    assert.match((await err).msg, /Not a port/);
    assert.deepEqual((await cleared).ports, []);

    // At most 16 ports.
    const many = [];
    for (let i = 0; i < 17; i++) many.push({ port: 40000 + i, pcPort: 40000 + i });
    err = pc.next((m) => m.t === 'error');
    const answer = pc.next((m) => m.t === 'ports');
    pc.send({ t: 'ports', ports: many });
    assert.match((await err).msg, /At most 16 ports/);
    assert.equal((await answer).ports.length, 16);
    await pc.close();
  });

  test('a port already in use on the Mac is reported, and taken once it is free', async () => {
    const port = await freePort();
    const blocker = net.createServer();
    blocker.listen(port, '127.0.0.1');
    await once(blocker, 'listening');
    const svc = await echoService();
    const pc = new FakePC();
    await pc.connect();
    const want = [{ port, pcPort: svc.port, name: 'reverse' }];
    assert.deepEqual(await pc.setPorts(want), [{ port, pcPort: svc.port, macPort: port, listening: false, error: `Port ${port} is in use on the Mac.` }]);
    await new Promise((r) => blocker.close(r));
    assert.deepEqual(await pc.setPorts(want), [{ port, pcPort: svc.port, macPort: port, listening: true }]);
    assert.equal(await roundTrip(port, 'hi'), 'hi');
    await pc.close();
    await svc.close();
  });

  test('a second /tunnel from the same PC closes the first with 4009 and keeps the ports', async () => {
    const { pc, port, service } = await pcWithPort();
    const pc2 = new FakePC({ id: pc.id, name: pc.name });
    await pc2.connect();
    assert.deepEqual((await pc.closed).code, 4009);
    // The second one got the ports as they are, still listening.
    assert.deepEqual(pc2.messages[1].ports, [{ port, pcPort: service.port, macPort: port, listening: true }]);
    assert.equal(await roundTrip(port, 'via the new tunnel'), 'via the new tunnel');
    assert.ok(pc2.opens.length === 1 && pc.opens.length === 0);
    await pc2.close();
    await service.close();
  });
});

describe('data streams', () => {
  test('20 MB each way arrive byte-exact (sha1), with half-close from the Mac side', async () => {
    const up = crypto.randomBytes(20 * 1024 * 1024);
    const down = crypto.randomBytes(20 * 1024 * 1024);
    let received;
    // The PC's service reads everything, and only after the Mac side's FIN sends its own 20 MB.
    const service = await pcService((sock) => {
      const chunks = [];
      sock.on('data', (c) => chunks.push(c));
      sock.on('end', () => {
        received = Buffer.concat(chunks);
        sock.end(down);
      });
    });
    const { pc, port } = await pcWithPort({}, service);
    const c = macClient(port);
    c.sock.end(up);
    await withTimeout(c.closed, 60_000, '20 MB both ways');
    assert.equal(c.error, null);
    assert.equal(received.length, up.length);
    assert.equal(sha1(received), sha1(up));
    const got = c.data();
    assert.equal(got.length, down.length);
    assert.equal(sha1(got), sha1(down));
    await waitFor(() => tunnel.portsFor(pc.id).ports[0].connections === 0, 'the stream to be counted out');
    await pc.close();
    await service.close();
  });

  test('half-close from the PC side: the PC sends FIN, the Mac side still sends a reply', async () => {
    let reply;
    const service = await pcService((sock) => {
      const chunks = [];
      sock.on('data', (c) => chunks.push(c));
      sock.on('end', () => { reply = Buffer.concat(chunks).toString(); });
      sock.end('hello from the PC'); // FIN right away
    });
    const { pc, port } = await pcWithPort({}, service);
    const c = macClient(port);
    await waitFor(() => c.ended, 'the PC\'s FIN on the Mac side');
    assert.equal(c.data().toString(), 'hello from the PC');
    assert.equal(c.sock.destroyed, false, 'the Mac side can still write');
    c.sock.end('reply after FIN');
    await withTimeout(c.closed, 5000, 'the stream to close');
    await waitFor(() => reply !== undefined, 'the reply on the PC');
    assert.equal(reply, 'reply after FIN');
    assert.equal(c.error, null);
    await pc.close();
    await service.close();
  });

  test('bytes the PC sends right behind its upgrade request are not lost', async () => {
    const pc = new FakePC({
      onOpen: async (msg, self) => {
        // No local service: the "PC" writes straight after the request header.
        const s = net.connect({ host: '127.0.0.1', port: self.port, allowHalfOpen: true });
        openSockets.add(s);
        s.on('error', () => {});
        const head = [`GET /tunnel/data?id=${msg.id} HTTP/1.1`, 'Host: x', 'Connection: Upgrade', 'Upgrade: iosway-tcp',
          ...Object.entries(self.headers).map(([k, v]) => `${k}: ${v}`)].join('\r\n');
        s.end(`${head}\r\n\r\nearly bytes`);
      },
    });
    await pc.connect();
    const port = await freePort();
    await pc.setPorts([{ port, pcPort: 1234 }]);
    const c = macClient(port);
    await waitFor(() => c.data().toString() === 'early bytes', 'the early bytes on the Mac side');
    c.sock.destroy();
    await pc.close();
  });

  test('a reset on the PC side resets the Mac side', async () => {
    const service = await pcService((sock) => sock.once('data', () => sock.resetAndDestroy()));
    const { pc, port } = await pcWithPort({}, service);
    const c = macClient(port);
    c.sock.write('ping');
    await withTimeout(c.closed, 5000, 'the reset');
    assert.equal(c.error?.code, 'ECONNRESET');
    assert.equal(c.ended, false, 'a reset, not a FIN');
    await pc.close();
    await service.close();
  });

  test('a reset on the Mac side resets the PC side', async () => {
    let seen;
    const service = await pcService((sock) => {
      sock.on('error', (err) => { seen = err.code; });
      sock.on('end', () => { seen ||= 'FIN'; });
      sock.write('ready');
    });
    const { pc, port } = await pcWithPort({}, service);
    const c = macClient(port);
    await waitFor(() => c.data().toString() === 'ready', 'the PC\'s greeting');
    c.sock.resetAndDestroy();
    await waitFor(() => seen, 'the PC side to notice');
    assert.equal(seen, 'ECONNRESET');
    await pc.close();
    await service.close();
  });

  test('the ::1 listener works too', async (t) => {
    if (!(await hasIpv6Loopback())) return t.skip('no IPv6 loopback here');
    const { pc, port, service } = await pcWithPort();
    assert.equal(await roundTrip(port, 'over ::1', '::1'), 'over ::1');
    await pc.close();
    await service.close();
  });
});

describe('connections the PC does not take', () => {
  test('no data stream within the pending time: the Mac side is reset, and the id then answers 410', async () => {
    const restore = setEnv({ IOSWAY_TUNNEL_PENDING_MS: 300 });
    try {
      const pc = new FakePC({ onOpen: () => {} });
      await pc.connect();
      const port = await freePort();
      await pc.setPorts([{ port, pcPort: 1024 }]);
      const c = macClient(port);
      const open = await pc.next((m) => m.t === 'open');
      assert.equal(open.port, port);
      assert.equal(open.pcPort, 1024);
      assert.match(open.id, /^[A-Za-z0-9_-]{22}$/, '16 random bytes, base64url');
      await withTimeout(c.closed, 3000, 'the pending connection to be reset');
      assert.ok(c.error, 'reset, not closed cleanly');
      const late = await pc.upgrade(open.id);
      assert.equal(late.status, 410);
      assert.match(decodeURIComponent(/x-iosway-error: (.*)/.exec(late.header)[1]), /expired/);
      const unknown = await pc.upgrade('AAAAAAAAAAAAAAAAAAAAAA');
      assert.equal(unknown.status, 404);
      await pc.close();
    } finally {
      restore();
    }
  });

  test('"refused" from the PC resets the Mac side at once', async () => {
    const pc = new FakePC({ onOpen: (msg, self) => self.send({ t: 'refused', id: msg.id, msg: 'connect ECONNREFUSED 127.0.0.1:1024' }) });
    await pc.connect();
    const port = await freePort();
    await pc.setPorts([{ port, pcPort: 1024 }]);
    const started = Date.now();
    const c = macClient(port);
    await withTimeout(c.closed, 3000, 'the refused connection to be reset');
    assert.ok(Date.now() - started < 2000, 'well before the 5 s pending time');
    assert.ok(c.error);
    await pc.close();
  });

  test('an id belonging to another PC is refused (404), and still works for its own PC', async () => {
    const svc = await echoService();
    const a = new FakePC({ onOpen: () => {} });
    await a.connect();
    const port = await freePort();
    await a.setPorts([{ port, pcPort: svc.port }]);
    const b = new FakePC();
    await b.connect();
    const c = macClient(port);
    const open = await a.next((m) => m.t === 'open');
    const stolen = await b.upgrade(open.id);
    assert.equal(stolen.status, 404);
    stolen.socket.destroy();
    await a.dial(open);
    c.sock.end('mine');
    await withTimeout(c.closed, 5000, 'the echo');
    assert.equal(c.data().toString(), 'mine');
    await a.close();
    await b.close();
    await svc.close();
  });

  test('at most 256 connections waiting or open per PC; the next one is closed', async () => {
    const restore = setEnv({ IOSWAY_TUNNEL_PENDING_MS: 60_000 });
    try {
      const pc = new FakePC({ onOpen: () => {} });
      await pc.connect();
      const port = await freePort();
      await pc.setPorts([{ port, pcPort: 1024 }]);
      // One at a time: Windows refuses part of a burst of connects (accept backlog).
      const clients = [];
      for (let i = 0; i < tunnel.MAX_CONNECTIONS; i++) {
        const c = macClient(port);
        await once(c.sock, 'connect');
        clients.push(c);
      }
      await waitFor(() => pc.opens.length === tunnel.MAX_CONNECTIONS, `${tunnel.MAX_CONNECTIONS} opens`, 15000);
      assert.equal(tunnel.portsFor(pc.id).ports[0].connections, tunnel.MAX_CONNECTIONS);
      const extra = macClient(port);
      await waitFor(() => extra.ended || extra.error, 'the extra connection to be closed by the agent', 3000);
      extra.sock.destroy();
      await sleep(100);
      assert.equal(pc.opens.length, tunnel.MAX_CONNECTIONS, 'no open for the extra one');
      assert.equal(clients.some((c) => c.sock.destroyed), false, 'the others still wait');
      tunnel.closeFor(pc.id, 4001, 'test over');
      await Promise.all(clients.map((c) => withTimeout(c.closed, 5000, 'closeFor to reset the waiting ones')));
      await pc.closed;
    } finally {
      restore();
    }
  });
});

describe('losing the control connection', () => {
  test('ports and streams survive the grace; a connection made during it waits for the tunnel to come back', async () => {
    const restore = setEnv({ IOSWAY_TUNNEL_GRACE_MS: 1500, IOSWAY_TUNNEL_PENDING_MS: 3000 });
    try {
      const { pc, port, service } = await pcWithPort();
      const longLived = macClient(port);
      longLived.sock.write('one');
      await waitFor(() => longLived.data().toString() === 'one', 'the first echo');

      pc.ws.terminate(); // the network goes away
      await waitFor(() => !tunnel.portsFor(pc.id).connected, 'the agent to notice');
      assert.equal(tunnel.listening(port), true, 'still listening during the grace');
      const waiting = macClient(port);
      waiting.sock.write('while away');
      await sleep(200);
      assert.equal(waiting.sock.destroyed, false);

      const back = new FakePC({ id: pc.id, name: pc.name });
      await back.connect();
      await waitFor(() => waiting.data().toString() === 'while away', 'the waiting connection to go through');
      longLived.sock.write(' two');
      await waitFor(() => longLived.data().toString() === 'one two', 'the old stream to keep going');
      waiting.sock.destroy();
      longLived.sock.destroy();
      await back.close();
      await service.close();
    } finally {
      restore();
    }
  });

  test('after the grace, the listeners close and the PC\'s streams are destroyed', async () => {
    const restore = setEnv({ IOSWAY_TUNNEL_GRACE_MS: 400 });
    try {
      const { pc, port, service } = await pcWithPort();
      const stream = macClient(port);
      stream.sock.write('x');
      await waitFor(() => stream.data().length === 1, 'the echo');
      pc.ws.terminate();
      await withTimeout(stream.closed, 5000, 'the stream to be destroyed after the grace');
      assert.equal(tunnel.listening(port), false);
      assert.deepEqual(tunnel.portsFor(pc.id), { connected: false, ports: [] });
      const late = macClient(port);
      await late.closed;
      assert.equal(late.error?.code, 'ECONNREFUSED');
      await service.close();
    } finally {
      restore();
    }
  });

  test('closeFor closes at once with its code, and stopAll ends every tunnel with 1001', async () => {
    const one = await pcWithPort();
    const stream = macClient(one.port);
    stream.sock.write('x');
    await waitFor(() => stream.data().length === 1, 'the echo');
    tunnel.closeFor(one.pc.id, 4001, 'This PC was unpaired on the Mac.');
    const { code, reason } = await one.pc.closed;
    assert.equal(code, 4001);
    assert.match(reason, /unpaired/);
    await withTimeout(stream.closed, 3000, 'the stream to be reset');
    assert.equal(tunnel.listening(one.port), false);

    const two = await pcWithPort();
    tunnel.stopAll();
    assert.equal((await two.pc.closed).code, 1001);
    assert.equal(tunnel.listening(two.port), false);
    await one.service.close();
    await two.service.close();
  });
});

// `n` consecutive ports nothing listens on right now (the Metro range for a
// test), below the ports the system hands out, so the test's own servers can't
// land in it.
async function freeRange(n) {
  for (;;) {
    const base = 20000 + Math.floor(Math.random() * 10000);
    const servers = [];
    let ok = true;
    for (let p = base; p < base + n && ok; p++) {
      const s = net.createServer();
      ok = await new Promise((resolve) => {
        s.once('error', () => resolve(false));
        s.listen(p, '127.0.0.1', () => resolve(true));
      });
      if (ok) servers.push(s);
    }
    await Promise.all(servers.map((s) => new Promise((r) => s.close(r))));
    if (ok) return base;
  }
}

describe('Metro ports', () => {
  let base;
  let restore;
  before(async () => {
    base = await freeRange(4);
    restore = setEnv({ IOSWAY_TUNNEL_METRO_BASE: base });
  });
  after(() => restore());
  // At once, not after the grace, so the next test finds the range free.
  const done = async (pc) => {
    tunnel.closeFor(pc.id, 4001, 'test over');
    await pc.closed;
  };

  test('METRO_BASE is 18081', () => assert.equal(tunnel.METRO_BASE, 18081));

  test('two PCs each asking for metro 8081 get the first two Mac ports, and connections reach each PC\'s own server', async () => {
    const svcA = await pcService((sock) => sock.end('A'));
    const svcB = await pcService((sock) => sock.end('B'));
    const a = new FakePC();
    const b = new FakePC();
    await a.connect();
    await b.connect();
    assert.deepEqual(await a.setPorts([{ port: 8081, pcPort: svcA.port, name: 'metro' }]), [{ port: 8081, pcPort: svcA.port, macPort: base, listening: true }]);
    assert.deepEqual(await b.setPorts([{ port: 8081, pcPort: svcB.port, name: 'metro' }]), [{ port: 8081, pcPort: svcB.port, macPort: base + 1, listening: true }]);
    assert.equal(await roundTrip(base, ''), 'A');
    assert.equal(await roundTrip(base + 1, ''), 'B');

    // Re-sending the same ports keeps the macPort.
    assert.deepEqual(await a.setPorts([{ port: 8081, pcPort: svcA.port, name: 'metro' }]), [{ port: 8081, pcPort: svcA.port, macPort: base, listening: true }]);
    // A PC's second Metro (8082) gets the next free one.
    const two = await a.setPorts([{ port: 8081, pcPort: svcA.port, name: 'metro' }, { port: 8082, pcPort: svcA.port, name: 'metro' }]);
    assert.deepEqual(two.map((p) => p.macPort), [base, base + 2]);
    await done(a);
    await done(b);
    await svcA.close();
    await svcB.close();
  });

  test('a Mac port held by another program is skipped', async () => {
    const blocker = net.createServer();
    blocker.listen(base, '127.0.0.1');
    await once(blocker, 'listening');
    const svc = await echoService();
    const pc = new FakePC();
    await pc.connect();
    assert.deepEqual(await pc.setPorts([{ port: 8081, pcPort: svc.port, name: 'metro' }]), [{ port: 8081, pcPort: svc.port, macPort: base + 1, listening: true }]);
    assert.equal(await roundTrip(base + 1, 'hi'), 'hi');
    await done(pc);
    await svc.close();
    await new Promise((r) => blocker.close(r));
  });

  test('no free port in the range: an error naming it', async () => {
    const restoreBase = setEnv({ IOSWAY_TUNNEL_METRO_BASE: 65500 }); // 65500..65599 runs past 65535
    const blockers = [];
    try {
      for (let p = 65500; p <= 65535; p++) {
        const s = net.createServer();
        await new Promise((resolve) => { s.once('error', resolve); s.listen(p, '127.0.0.1', resolve); });
        blockers.push(s);
      }
      const pc = new FakePC();
      await pc.connect();
      assert.deepEqual(await pc.setPorts([{ port: 8081, pcPort: 8081, name: 'metro' }]), [
        { port: 8081, pcPort: 8081, macPort: 0, listening: false, error: 'No free port for Metro on the Mac (65500–65599).' },
      ]);
      await done(pc);
    } finally {
      restoreBase();
      for (const s of blockers) s.close();
    }
  });

  test('reverse ports still listen on their own port (+ the test offset)', async () => {
    const svc = await echoService();
    const pc = new FakePC();
    await pc.connect();
    const port = await freePort();
    assert.deepEqual(await pc.setPorts([{ port, pcPort: svc.port, name: 'reverse' }]), [{ port, pcPort: svc.port, macPort: port, listening: true }]);
    await done(pc);
    await svc.close();
  });
});

describe('through the real agent', () => {
  test('/tunnel and /tunnel/data go through server.js, and GET /tunnel/ports reports the port', async () => {
    const cfg = await agent.pair();
    const svc = await echoService();
    const pc = new FakePC({ id: cfg.clientId, name: 'real agent PC', port: agent.port, token: cfg.token });
    const hello = await pc.connect();
    assert.equal(hello.protocol, 5);
    const port = await freePort();
    assert.deepEqual(await pc.setPorts([{ port, pcPort: svc.port, name: 'reverse' }]), [{ port, pcPort: svc.port, macPort: port, listening: true }]);
    assert.equal(await roundTrip(port, 'through the agent'), 'through the agent');
    const ports = await agent.client.http.requestJson(cfg, 'GET', '/tunnel/ports');
    assert.equal(ports.connected, true);
    assert.deepEqual(ports.ports.map(({ port: p, listening }) => ({ p, listening })), [{ p: port, listening: true }]);
    // The agent's own port can't be tunnelled.
    const own = await pc.setPorts([{ port: agent.port, pcPort: svc.port }]);
    assert.match(own[0].error, /host's own port/);
    await pc.close();
    await svc.close();
  });
});
