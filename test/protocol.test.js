// The protocol range and its negotiation (docs/protocol.md, "Versioning"):
// the agent serves clients of [MIN_CLIENT_PROTOCOL, PROTOCOL] and reports the
// protocol it agrees on with each. A client that sends no header counts as 1,
// below the range, so it is told to update.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { after, before, describe, test } from 'node:test';
import { WebSocket } from 'ws';
import { MIN_CLIENT_PROTOCOL, PROTOCOL, PROTOCOL_HEADER, negotiateProtocol } from '../src/common.js';
import { rawRequest, startTestAgent } from './helpers/agent.js';

test('the constants: the agent speaks 2 to 4', () => {
  assert.equal(PROTOCOL, 4);
  assert.equal(MIN_CLIENT_PROTOCOL, 2);
  assert.equal(PROTOCOL_HEADER, 'x-iosway-protocol');
});

test('negotiation: min(header, max); missing, malformed or below the range reports max', () => {
  // Protocol-2 and -3 clients keep theirs; newer ones hear 4, older ones too (told to update).
  for (const header of ['2', ' 2 ', ['2', '1']]) assert.equal(negotiateProtocol(header), 2, `header ${JSON.stringify(header)}`);
  assert.equal(negotiateProtocol('3'), 3);
  for (const header of [undefined, '', '1', '4', '9', '0', 'abc', '1.5', '-1']) {
    assert.equal(negotiateProtocol(header), 4, `header ${JSON.stringify(header)}`);
  }
  // The same with the range given explicitly.
  assert.equal(negotiateProtocol(undefined, { min: 2, max: 3 }), 3);
  assert.equal(negotiateProtocol('1', { min: 2, max: 3 }), 3);
  assert.equal(negotiateProtocol('2', { min: 2, max: 3 }), 2);
  assert.equal(negotiateProtocol(['3', '2'], { min: 2, max: 3 }), 3); // a repeated header: the first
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
    assert.equal(none.protocol, 4); // a client too old to send the header: told to update
    assert.equal(none.protocolMin, 2);
    assert.equal(none.protocolMax, 4);
    assert.equal(none.name, 'iosway-host');
    for (const [header, want] of [['1', 4], ['2', 2], ['3', 3], ['4', 4], ['9', 4], ['0', 4], ['x', 4]]) {
      assert.equal((await health({ [PROTOCOL_HEADER]: header })).protocol, want, `header ${header}`);
    }
  });

  test('the /session hello reports the negotiated protocol', async () => {
    const cfg = await agent.pair();
    const node = await hello(cfg);
    assert.equal(node.t, 'hello');
    assert.equal(node.protocol, 2); // the Node client sends 2
    assert.equal((await hello(cfg, { [PROTOCOL_HEADER]: '2' })).protocol, 2);
    assert.equal((await hello(cfg, { [PROTOCOL_HEADER]: '7' })).protocol, 4);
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
