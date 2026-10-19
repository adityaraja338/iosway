import http from 'node:http';
import net from 'node:net';
import os from 'node:os';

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
    req.on('error', (err) => {
      if (err.code === 'ECONNREFUSED' || err.code === 'EHOSTUNREACH' || err.code === 'ETIMEDOUT') {
        reject(new Error(`Can't reach the Mac agent at ${cfg.host}:${cfg.port} (${err.code}). Is it running?`));
      } else reject(err);
    });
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
  if (res.statusCode >= 400) {
    const err = new Error(data.error || `HTTP ${res.statusCode}`);
    err.tail = data.tail;
    throw err;
  }
  return data;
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
    sock.on('error', reject);
  });
}
