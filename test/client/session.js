import WebSocket from 'ws';
import { heartbeat } from '../../src/common.js';
import { agentHeaders, protocolProblem, withPairHint } from './http.js';

const UNPAIRED = 'This PC was unpaired on the Mac. Pair again: devbridge pair';

// A control connection to the Mac, kept open while a long-running command runs.
// Both sides send heartbeats, so a lost connection is noticed within about 3 s.
// onState gets 'online', 'offline' (lost; retried when reconnect is set) or
// 'refused' (the Mac won't talk to this PC: wrong token, or paired with another PC).
export function openSession(cfg, { reconnect = false, onState = () => {} } = {}) {
  let ws = null;
  let stopped = false;
  let state = null;
  let retry = null;
  const set = (next, msg) => {
    if (next === state) return;
    state = next;
    onState(next, msg);
  };

  const connect = () => {
    const sock = new WebSocket(`ws://${cfg.host}:${cfg.port}/session`, {
      headers: agentHeaders(cfg), handshakeTimeout: 3000, perMessageDeflate: false,
    });
    ws = sock;
    let refused = null;
    sock.on('open', () => {
      sock._socket?.setNoDelay(true);
      heartbeat(sock);
      set('online');
    });
    sock.on('unexpected-response', (_req, res) => {
      const msg = decodeURIComponent(res.headers['x-devbridge-error'] || '') || `The Mac answered HTTP ${res.statusCode}.`;
      if (res.statusCode === 401 || res.statusCode === 403) refused = withPairHint(msg);
      else if (res.statusCode === 404) refused = 'The Mac runs an older devbridge agent. Update it on the Mac: brew upgrade devbridge-host && brew services restart devbridge-host';
      sock.terminate();
    });
    sock.on('message', (data) => {
      let msg;
      try {
        msg = JSON.parse(data.toString());
      } catch {
        return;
      }
      if (msg.t !== 'hello') return;
      const problem = protocolProblem(msg);
      if (problem) {
        refused = problem;
        sock.close();
      }
    });
    sock.on('error', () => { /* followed by close */ });
    sock.on('close', (code, reason) => {
      if (stopped || ws !== sock) return;
      if (code === 4003) refused = reason.toString() || 'This Mac was paired with another PC.';
      // 0.7 agents: this PC was unpaired on the Mac, or its token revoked.
      if (code === 4001) refused = withPairHint(reason.toString() || UNPAIRED);
      if (refused) {
        stopped = true;
        set('refused', refused);
        return;
      }
      set('offline', state === 'online' ? 'Lost the connection to the Mac.' : `Can't reach the Mac at ${cfg.host}:${cfg.port}.`);
      if (reconnect) retry = setTimeout(connect, 1000);
    });
  };
  connect();

  return {
    get online() { return state === 'online'; },
    get state() { return state; },
    close() {
      stopped = true;
      clearTimeout(retry);
      ws?.close();
    },
  };
}

// For one-off CLI commands: resolves once connected, rejects if the Mac can't be
// reached, and calls onLost (once) if the connection drops later.
export function holdSession(cfg, onLost) {
  return new Promise((resolve, reject) => {
    let connected = false;
    const session = openSession(cfg, {
      onState: (state, msg) => {
        if (state === 'online') {
          connected = true;
          resolve(session);
        } else if (!connected) {
          reject(new Error(msg));
        } else {
          onLost(msg);
        }
      },
    });
  });
}
