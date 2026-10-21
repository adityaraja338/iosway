// The Mac-local admin API, /admin/* (docs/protocol.md, "Mac-local admin API";
// not part of the client protocol). Used by `devbridge-agent pair`, `pcs`,
// `unpair` and `token --revoke` while the agent runs.
// - The socket must come from 127.0.0.1 or ::1 (else 403), and
//   `authorization: Bearer <adminToken>` (agent.json) must match (else 401).
// - POST /admin/pairing { seconds? } → { code, expiresAt, attemptsLeft }
// - GET /admin/pairing → pairing.status()
// - DELETE /admin/pairing → closes the window
// - GET /admin/pcs → { pcs: [{ ..., active, connected }] }
// - DELETE /admin/pcs/:id → unpairs one PC (4001, sockets destroyed, tunnel closed)
// - POST /admin/token/revoke → deletes the shared token
//
// W0 skeleton: the final exports. The server doesn't route /admin/* here yet; W1 does.

const LOOPBACK = new Set(['127.0.0.1', '::1', '::ffff:127.0.0.1']);

// Whether the request's socket comes from this Mac.
export function isLoopback(req) {
  return LOOPBACK.has(req.socket?.remoteAddress);
}

// Handles one /admin/* request: `url` is the parsed URL, `adminToken` the
// agent.json admin token. Writes the response itself.
export async function handle(req, res, { url, adminToken } = {}) {
  void url; void adminToken;
  res.writeHead(404, { 'content-type': 'application/json' });
  res.end(JSON.stringify({ error: `No route ${req.method} ${new URL(req.url, 'http://agent').pathname}` }));
}
