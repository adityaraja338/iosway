// The Mac-local admin API, /admin/* (docs/protocol.md, "Mac-local admin API";
// not part of the client protocol). Used by `devbridge-agent pair`, `pcs`,
// `unpair` and `token --revoke` while the agent runs.
// - The socket must come from 127.0.0.1 or ::1 (else 403), and
//   `authorization: Bearer <adminToken>` (agent.json) must match (else 401).
// - POST /admin/pairing { seconds? } → { code, expiresAt, attemptsLeft }
// - GET /admin/pairing → pairing.status()
// - DELETE /admin/pairing → closes the window
// - GET /admin/pcs → { pcs: [{ ..., active, connected, tunnel }] }
// - DELETE /admin/pcs/:id → unpairs one PC (4001, sockets destroyed, tunnel closed)
// - POST /admin/token/revoke → deletes the shared token
import crypto from 'node:crypto';
import * as clients from './clients.js';
import * as pairing from './pairing.js';
import * as tunnel from './tunnel.js';

const LOOPBACK = new Set(['127.0.0.1', '::1', '::ffff:127.0.0.1']);

// Whether the request's socket comes from this Mac.
export function isLoopback(req) {
  return LOOPBACK.has(req.socket?.remoteAddress);
}

function send(res, status, body) {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
}

function sameSecret(given, expected) {
  if (!given || !expected) return false;
  const h = (v) => crypto.createHash('sha256').update(String(v)).digest();
  return crypto.timingSafeEqual(h(given), h(expected));
}

async function readBody(req, limit = 64 * 1024) {
  const chunks = [];
  let size = 0;
  for await (const chunk of req) {
    size += chunk.length;
    if (size > limit) return { tooLarge: true };
    chunks.push(chunk);
  }
  try {
    const body = JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
    return { body: body && typeof body === 'object' ? body : {} };
  } catch {
    return { bad: true };
  }
}

// The PCs for `pcs` and `status`: each with `active`, `connected` and its tunnel.
export function pcsList() {
  return clients.list().map((pc) => {
    let t = { connected: false, ports: [] };
    try { t = tunnel.portsFor(pc.id) || t; } catch { /* no tunnel */ }
    return { ...pc, tunnel: t };
  });
}

// Handles one /admin/* request: `url` is the parsed URL, `adminToken` the
// agent.json admin token. Writes the response itself.
export async function handle(req, res, { url = new URL(req.url, 'http://agent'), adminToken } = {}) {
  if (!isLoopback(req)) return send(res, 403, { error: 'The admin API only answers on this Mac.' });
  const m = /^Bearer (\S+)$/.exec(String(req.headers.authorization || ''));
  if (!sameSecret(m?.[1], adminToken)) return send(res, 401, { error: 'Bad or missing admin token (agent.json adminToken).' });

  const route = `${req.method} ${url.pathname}`;
  try {
    if (route === 'POST /admin/pairing') {
      const { body, tooLarge, bad } = await readBody(req);
      if (tooLarge) return send(res, 413, { error: 'Request body too large' });
      if (bad) return send(res, 400, { error: 'Invalid JSON body' });
      return send(res, 200, pairing.open(body.seconds));
    }
    if (route === 'GET /admin/pairing') return send(res, 200, pairing.status());
    if (route === 'DELETE /admin/pairing') return send(res, 200, { ok: true, cancelled: pairing.cancel() });
    if (route === 'GET /admin/pcs') return send(res, 200, { pcs: pcsList() });
    const pc = /^\/admin\/pcs\/([A-Za-z0-9_-]{1,64})$/.exec(url.pathname);
    if (req.method === 'DELETE' && pc) {
      const removed = clients.unpair(pc[1], 'was unpaired on the Mac');
      if (!removed) return send(res, 404, { error: `No paired PC has the id ${pc[1]}.` });
      return send(res, 200, { ok: true, pc: clients.publicRecord(removed) });
    }
    if (route === 'POST /admin/token/revoke') return send(res, 200, { ok: true, revoked: clients.revokeShared() });
    return send(res, 404, { error: `No route ${route}` });
  } catch (err) {
    return send(res, err.status || 500, { error: err.message, ...(err.body || {}) });
  }
}
