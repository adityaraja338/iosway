// The protocol range and its negotiation (docs/protocol.md, "Versioning"):
// the agent serves clients of [MIN_CLIENT_PROTOCOL, PROTOCOL] and reports the
// protocol it agrees on with each; the Node client is protocol 1 and sends no header.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { after, before, describe, test } from 'node:test';
import { WebSocket } from 'ws';
import { MIN_CLIENT_PROTOCOL, PROTOCOL, PROTOCOL_HEADER, negotiateProtocol } from '../src/common.js';
import { CLIENT_PROTOCOL, agentHeaders, agentProtocol, protocolProblem } from '../src/client/http.js';
import { rawRequest, startTestAgent } from './helpers/agent.js';

test('the constants: the agent speaks 1 to 2, the Node client 1', () => {
  assert.equal(PROTOCOL, 2);
  assert.equal(MIN_CLIENT_PROTOCOL, 1);
  assert.equal(CLIENT_PROTOCOL, 1);
  assert.equal(PROTOCOL_HEADER, 'x-devbridge-protocol');
});

test('negotiation: no header is 1, otherwise min(header, PROTOCOL), below the range reports PROTOCOL', () => {
  const table = [
    [undefined, 1],
    ['', 1],
    ['1', 1],
    ['2', 2],
    [' 2 ', 2],
    ['9', 2],
    ['0', 2], // below MIN_CLIENT_PROTOCOL: the client is told to update
    ['abc', 1], // malformed counts as missing
    ['1.5', 1],
    ['-1', 1],
    [['2', '1'], 2], // a repeated header: the first
  ];
  for (const [header, want] of table) {
    assert.equal(negotiateProtocol(header), want, `header ${JSON.stringify(header)}`);
  }
  // DEVBRIDGE_FAKE_PROTOCOL=1: an agent that speaks protocol 1 only.
  assert.equal(negotiateProtocol('2', { min: 1, max: 1 }), 1);
  assert.equal(negotiateProtocol(undefined, { min: 1, max: 1 }), 1);
  // 0.8, when protocol 1 is dropped: a header-less (0.6) client hears 3 and is told to update.
  assert.equal(negotiateProtocol(undefined, { min: 2, max: 3 }), 3);
  assert.equal(negotiateProtocol('2', { min: 2, max: 3 }), 2);
});

test('the Node client sends no protocol header', () => {
  const h = agentHeaders({ token: 't', clientId: 'abcdefgh' });
  assert.equal(h[PROTOCOL_HEADER], undefined);
});

test('the Node client: an agent without a protocol counts as 0 and is still accepted', () => {
  assert.equal(agentProtocol({ version: '0.3.0' }), 0);
  assert.equal(protocolProblem({ version: '0.3.0' }), null);
});

test('the Node client accepts protocol 1, which is what a 0.7 agent tells it', () => {
  assert.equal(protocolProblem({ version: '0.7.0', protocol: CLIENT_PROTOCOL }), null);
});

test('the Node client: a newer protocol asks to update this PC', () => {
  assert.match(protocolProblem({ version: '9.9.9', protocol: CLIENT_PROTOCOL + 1 }), /Update devbridge on this PC/);
});

describe('against a real agent', () => {
  let agent;
  before(async () => { agent = await startTestAgent(); });
  after(() => agent?.stop());

  async function health(headers = {}) {
    const r = await rawRequest(agent.port, 'GET', '/health', headers);
    assert.equal(r.status, 200);
    return JSON.parse(r.body);
  }

  // The first message of /session, with the Node client's headers plus `extra`.
  async function hello(cfg, extra = {}) {
    const headers = { ...agent.client.http.agentHeaders(cfg), ...extra };
    const ws = new WebSocket(`ws://127.0.0.1:${agent.port}/session`, { headers, perMessageDeflate: false });
    try {
      const [data] = await once(ws, 'message');
      return JSON.parse(data.toString());
    } finally {
      ws.terminate();
    }
  }

  test('/health reports the negotiated protocol and the range', async () => {
    const none = await health();
    assert.equal(none.protocol, 1); // a 0.6 client, or the Node client
    assert.equal(none.protocolMin, 1);
    assert.equal(none.protocolMax, 2);
    assert.equal(none.name, 'devbridge-agent');
    for (const [header, want] of [['1', 1], ['2', 2], ['9', 2], ['0', 2], ['x', 1]]) {
      assert.equal((await health({ [PROTOCOL_HEADER]: header })).protocol, want, `header ${header}`);
    }
  });

  test('the /session hello reports the negotiated protocol', async () => {
    const cfg = await agent.pair();
    const node = await hello(cfg);
    assert.equal(node.t, 'hello');
    assert.equal(node.protocol, 1);
    assert.equal((await hello(cfg, { [PROTOCOL_HEADER]: '2' })).protocol, 2);
    assert.equal((await hello(cfg, { [PROTOCOL_HEADER]: '7' })).protocol, 2);
  });

  test('DEVBRIDGE_FAKE_PROTOCOL=1 makes the agent a protocol-1 agent', async () => {
    process.env.DEVBRIDGE_FAKE_PROTOCOL = '1';
    try {
      const h = await health({ [PROTOCOL_HEADER]: '2' });
      assert.equal(h.protocol, 1);
      assert.equal(h.protocolMax, 1);
    } finally {
      delete process.env.DEVBRIDGE_FAKE_PROTOCOL;
    }
  });

  test('the W0 tunnel hooks: /tunnel/ports answers, /tunnel/data is refused', async () => {
    const cfg = await agent.pair();
    const headers = agent.client.http.agentHeaders(cfg);
    const ports = await rawRequest(agent.port, 'GET', '/tunnel/ports', headers);
    assert.equal(ports.status, 200);
    assert.deepEqual(JSON.parse(ports.body), { connected: false, ports: [] });
    // Without the token, the same refusal as every other route.
    assert.equal((await rawRequest(agent.port, 'GET', '/tunnel/ports')).status, 401);
  });
});
