// The pairing window (docs/protocol.md, "Pairing by code"), in memory:
// { codeHash, expiresAt, attemptsLeft, closedBecause, pairedPC }.
// - The code: crypto.randomInt(0, 1e6), zero-padded, compared in constant time.
// - 2 minutes (DEVBRIDGE_PAIRING_MS overrides it for tests), 3 tries, single use.
// - A wrong code: 403 { code: "wrong-code", attemptsLeft }; the third closes the
//   window: 403 { code: "pairing-locked" }. No window: 403 { code: "pairing-closed" }.
// - A right code while another PC is connected and !force: 409 { code: "in-use", by },
//   and the code is not used up and no try is counted.
// - Two PCs racing with the same code: the first wins, the second gets pairing-closed.
//
// W0 skeleton: the final exports. Nothing calls them yet; W1 writes them.

export const DEFAULT_SECONDS = 120;
export const ATTEMPTS = 3;

function notYet() {
  const err = new Error('Pairing with a code is not available on this agent yet.');
  err.status = 501;
  return err;
}

// Opens a window (replacing any open one): { code, expiresAt, attemptsLeft }.
export function open(seconds = DEFAULT_SECONDS) {
  void seconds;
  throw notYet();
}

// { open, expiresAt, attemptsLeft, closedBecause: "paired" | "expired" | "locked" | "cancelled" | null,
//   pairedPC: { id, name } | null }
export function status() {
  return { open: false, expiresAt: null, attemptsLeft: 0, closedBecause: null, pairedPC: null };
}

// Closes the window (closedBecause: "cancelled").
export function cancel() {}

// POST /pair/code: checks `code` (spaces and dashes stripped) for `client`
// ({ id, name }). On success uses the code up, closes the window and returns
// what clients.issueToken gives ({ token, previous, ... }). Otherwise throws an
// error with `status` and `code` (see the top of this file).
export function tryCode(client, code, force = false) {
  void client; void code; void force;
  throw notYet();
}
