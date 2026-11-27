import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import { VERSION } from '../../src/common.js';

// The protocol this (deprecated) Node client speaks. It sends no
// x-devbridge-protocol header, so a 0.7 agent treats it as protocol 1, exactly
// like a 0.6 client; it never gets the M3 features (code pairing, the tunnel,
// reverse). PROTOCOL in common.js is the agent's.
export const CLIENT_PROTOCOL = 1;

// The protocol an agent reports in /health or the session hello. Agents from
// before versioning report none and count as 0.
export const agentProtocol = (msg) => (Number.isInteger(msg.protocol) ? msg.protocol : 0);
export const macTooOld = (msg) => `The Mac runs devbridge ${msg.version} (protocol ${agentProtocol(msg)}). Update it on the Mac: brew upgrade devbridge-host && brew services restart devbridge-host`;
const pcTooOld = (msg) => `This PC runs devbridge ${VERSION} but the Mac expects protocol ${agentProtocol(msg)}. Update devbridge on this PC.`;

// Null when this PC can work with the agent. Protocol 0 agents are still used
// for what they support; a missing endpoint is reported where it's hit.
export function protocolProblem(msg) {
  const theirs = agentProtocol(msg);
  if (theirs === CLIENT_PROTOCOL || theirs === 0) return null;
  return theirs < CLIENT_PROTOCOL ? macTooOld(msg) : pcTooOld(msg);
}

// Sent with every request: the token, and which PC this is.
export function agentHeaders(cfg) {
  return {
    authorization: `Bearer ${cfg.token}`,
    'x-devbridge-client': cfg.clientId || '',
    'x-devbridge-client-name': os.hostname().replace(/[^\x20-\x7e]/g, '') || 'PC',
  };
}

export function request(cfg, method, pathname, { json, body, headers = {}, timeout = 0 } = {}) {
  return new Promise((resolve, reject) => {
    const req = http.request({
      host: cfg.host,
      port: cfg.port,
      method,
      path: pathname,
      timeout,
      headers: {
        ...agentHeaders(cfg),
        ...(json !== undefined ? { 'content-type': 'application/json' } : {}),
        ...headers,
      },
    }, resolve);
    req.on('timeout', () => req.destroy(new Error(`Timed out talking to the Mac at ${cfg.host}:${cfg.port}`)));
    req.on('error', (err) => reject(unreachable(cfg, err)));
    if (body) body.on('error', reject).pipe(req);
    else req.end(json !== undefined ? JSON.stringify(json) : undefined);
  });
}

export async function readBody(res) {
  const chunks = [];
  for await (const c of res) chunks.push(c);
  return Buffer.concat(chunks);
}

export async function requestJson(cfg, method, pathname, opts) {
  const res = await request(cfg, method, pathname, { timeout: 120000, ...opts });
  const text = (await readBody(res)).toString('utf8');
  let data;
  try {
    data = JSON.parse(text);
  } catch {
    data = { error: text };
  }
  if (res.statusCode >= 400) throw agentError(res.statusCode, data);
  return data;
}

// What "devbridge pair" means for this CLI, which can't pair with a code (M3).
const CODE_PAIRING = 'This Node CLI can\'t pair with a code. Install devbridge.exe and run devbridge pair: https://github.com/adityaraja338/devbridge#2-install-devbridge-on-windows';
const SHARED_PAIRING = 'With this Node CLI: devbridge pair <mac-ip> <token> [--force] (devbridge-host token on the Mac prints the token).';

// The agent's 0.7 refusals tell the PC to run "devbridge pair", which is
// devbridge.exe's pairing (with a code). Says what that means for this CLI.
export function withPairHint(msg) {
  if (!/\bdevbridge pair\b/.test(msg || '')) return msg;
  const hint = /pairs with a code/.test(msg) ? CODE_PAIRING : SHARED_PAIRING;
  return `${msg}\n  ${hint}`;
}

// An agent error answer ({ error, code, tail, ... }) as an Error.
export function agentError(statusCode, data = {}) {
  const err = new Error(withPairHint(data.error || `HTTP ${statusCode}`));
  err.statusCode = statusCode;
  err.code = data.code;
  err.tail = data.tail;
  return err;
}

// A connection error, said the same way for every way of reaching the agent.
function unreachable(cfg, err) {
  if (err.code === 'ECONNREFUSED' || err.code === 'EHOSTUNREACH' || err.code === 'ETIMEDOUT') {
    return new Error(`Can't reach the Mac agent at ${cfg.host}:${cfg.port} (${err.code}). Is it running?`);
  }
  return err;
}

// The address this PC uses to reach the Mac, which is also the address the
// Mac should use to reach Metro on this PC.
export function localAddressTo(cfg) {
  return new Promise((resolve, reject) => {
    const sock = net.connect({ host: cfg.host, port: cfg.port, timeout: 5000 }, () => {
      const addr = sock.localAddress.replace(/^::ffff:/, '');
      sock.destroy();
      resolve(addr);
    });
    sock.on('timeout', () => { sock.destroy(); reject(new Error('Timed out connecting to the Mac')); });
    sock.on('error', (err) => reject(unreachable(cfg, err)));
  });
}
