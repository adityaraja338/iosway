// The tunnel (docs/protocol.md, "Tunnel"): each PC holds one /tunnel control
// WebSocket; the agent listens on the Mac's 127.0.0.1 and ::1 for the PC's
// ports, and every accepted TCP connection becomes one PC-opened
// GET /tunnel/data?id= upgraded to a raw TCP stream (Upgrade: devbridge-tcp).
// The agent never opens a connection to the PC.
//
// W0 skeleton: every export exists with its final signature, and none of them
// does anything yet (a /tunnel upgrade is closed, a data upgrade gets 501), so
// the agent behaves as 0.6.2. W2 writes the real thing.

// Limits (plan 2.6).
export const MAX_PORTS = 16;
export const MAX_CONNECTIONS = 256; // waiting or open, per PC
export const PENDING_MS = 5000; // an accepted connection waits this long for its data stream
export const GRACE_MS = 10000; // listeners stay up this long after the control connection is lost
// Test-only: macPort = port + offset (0 in real use).
export const portOffset = () => Number(process.env.DEVBRIDGE_TUNNEL_PORT_OFFSET) || 0;

// A PC's /tunnel control WebSocket, after the upgrade passed the auth checks.
// `client` is { id, name }; `protocol` is the negotiated protocol for the hello
// ({ t: "hello", version, protocol }). A newer /tunnel from the same PC closes
// this one with 4009. Heartbeat as /session.
export function attachControl(ws, client, { protocol } = {}) {
  void client; void protocol;
  try { ws.close(1011, 'The tunnel is not available on this agent yet'); } catch { /* closing */ }
}

// GET /tunnel/data?id=<id> with Upgrade: devbridge-tcp, after the auth checks
// (`client` is the PC; the id must belong to a pending connection of that PC,
// else 404, or 410 once it expired). Answers 101 and joins `socket` (with
// `head` written first) to the waiting Mac-side connection. Never goes through
// the WebSocket server.
export function handleData(req, socket, head, client) {
  void req; void head; void client;
  socket.write('HTTP/1.1 501 Not Implemented\r\nConnection: close\r\n\r\n');
  socket.destroy();
}

// GET /tunnel/ports for one PC: { connected, ports: [{ port, pcPort, macPort,
// listening, error?, connections }] }.
export function portsFor(clientId) {
  void clientId;
  return { connected: false, ports: [] };
}

// Whether a Mac port is listening for any PC's tunnel (the recipe's
// ctx.tunnel.listening(port), for the Metro warning).
export function listening(port) {
  void port;
  return false;
}

// Closes one PC's tunnel at once: the control WebSocket with `code` and
// `reason` (4001 unpaired, 4003 taken over), its listeners, its pending and
// open data streams.
export function closeFor(clientId, code, reason) {
  void clientId; void code; void reason;
}

// Agent shutdown: closes every listener and stream (1001 to the control sockets).
export function stopAll() {}
