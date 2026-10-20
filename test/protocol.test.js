import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PROTOCOL } from '../src/common.js';
import { agentProtocol, protocolProblem } from '../src/client/http.js';

test('an agent without a protocol counts as 0 and is still accepted', () => {
  assert.equal(agentProtocol({ version: '0.3.0' }), 0);
  assert.equal(protocolProblem({ version: '0.3.0' }), null);
});

test('the same protocol is accepted', () => {
  assert.equal(protocolProblem({ version: '9.9.9', protocol: PROTOCOL }), null);
});

test('a newer agent asks to update this PC', () => {
  assert.match(protocolProblem({ version: '9.9.9', protocol: PROTOCOL + 1 }), /Update devbridge on this PC/);
});

test('an older versioned agent asks to update the Mac', { skip: PROTOCOL < 2 && 'needs PROTOCOL >= 2' }, () => {
  assert.match(protocolProblem({ version: '0.4.0', protocol: PROTOCOL - 1 }), /brew upgrade devbridge-agent && brew services restart devbridge-agent/);
});
