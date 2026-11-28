// The pairing window (docs/protocol.md, "Pairing by code"), in memory:
// { codeHash, expiresAt, attemptsLeft, closedBecause, pairedPC }.
// - The code: crypto.randomInt(0, 1e6), zero-padded, compared in constant time
//   (only its hash is kept).
// - 2 minutes (SIMCAST_PAIRING_MS overrides it for tests), 3 tries, single use.
// - A wrong code: 403 { code: "wrong-code", attemptsLeft }; the third closes the
//   window: 403 { code: "pairing-locked" }. No window: 403 { code: "pairing-closed" }.
// - A right code while another PC is connected and !force: 409 { code: "in-use", by },
//   and the code is not used up and no try is counted.
// - Two PCs racing with the same code: the first wins, the second gets
//   pairing-closed (tryCode is synchronous, so one runs to the end first).
import crypto from 'node:crypto';
import * as clients from './clients.js';
import { HttpError } from './clients.js';

export const DEFAULT_SECONDS = 120;
export const MAX_SECONDS = 600;
export const ATTEMPTS = 3;

const CLOSED = 'Pairing isn\'t open on the Mac. Run simcast-host pair on the Mac.';
const LOCKED = 'Too many wrong codes, so the Mac closed pairing. Run simcast-host pair on the Mac for a new code.';
const log = (msg) => console.log(`[${new Date().toISOString()}] pairing: ${msg}`);

const hashCode = (code) => crypto.createHash('sha256').update(String(code)).digest();

let win = null; // { codeHash, expiresAt (ms), attemptsLeft, closedBecause, pairedPC }

// How long a window lasts, in ms.
function durationMs(seconds) {
  const fromEnv = Number(process.env.SIMCAST_PAIRING_MS);
  if (Number.isFinite(fromEnv) && fromEnv > 0) return fromEnv;
  const s = Number(seconds);
  return Math.round((Number.isFinite(s) && s > 0 ? Math.min(s, MAX_SECONDS) : DEFAULT_SECONDS) * 1000);
}

// Marks an open window whose time ran out as expired.
function expireIfDue() {
  if (win && !win.closedBecause && Date.now() >= win.expiresAt) {
    win.closedBecause = 'expired';
    win.codeHash = null;
    log('the code expired');
  }
}

const isOpen = () => {
  expireIfDue();
  return Boolean(win && !win.closedBecause);
};

function close(why, pc = null) {
  if (!win) return;
  win.closedBecause = why;
  win.codeHash = null;
  win.pairedPC = pc;
}

// Opens a window (replacing any open one): { code, expiresAt, attemptsLeft }.
export function open(seconds = DEFAULT_SECONDS) {
  const code = String(crypto.randomInt(0, 1e6)).padStart(6, '0');
  const expiresAt = Date.now() + durationMs(seconds);
  win = { codeHash: hashCode(code), expiresAt, attemptsLeft: ATTEMPTS, closedBecause: null, pairedPC: null };
  log(`a pairing window is open until ${new Date(expiresAt).toISOString()}`);
  return { code, expiresAt: new Date(expiresAt).toISOString(), attemptsLeft: ATTEMPTS };
}

// { open, expiresAt, attemptsLeft, closedBecause: "paired" | "expired" | "locked" | "cancelled" | null,
//   pairedPC: { id, name } | null }
export function status() {
  const isNowOpen = isOpen();
  if (!win) return { open: false, expiresAt: null, attemptsLeft: 0, closedBecause: null, pairedPC: null };
  return {
    open: isNowOpen,
    expiresAt: new Date(win.expiresAt).toISOString(),
    attemptsLeft: isNowOpen ? win.attemptsLeft : 0,
    closedBecause: win.closedBecause,
    pairedPC: win.pairedPC,
  };
}

// Closes the window (closedBecause: "cancelled"). True when one was open.
export function cancel() {
  if (!isOpen()) return false;
  close('cancelled');
  log('pairing was cancelled on the Mac');
  return true;
}

// POST /pair/code: checks `code` (spaces and dashes stripped) for `client`
// ({ id, name }). On success uses the code up, closes the window, makes the PC
// the active one with a new own token and returns { token, issuedAt, previous }.
// Otherwise throws an HttpError with `status` and `code` (see the top of this file).
export function tryCode(client, code, force = false) {
  if (!isOpen()) throw new HttpError(403, CLOSED, { code: 'pairing-closed' });
  const given = String(code ?? '').replace(/[\s-]/g, '');
  const right = /^\d{6}$/.test(given) && crypto.timingSafeEqual(hashCode(given), win.codeHash);
  if (!right) {
    win.attemptsLeft -= 1;
    if (win.attemptsLeft <= 0) {
      close('locked');
      log(`${client.name} sent a wrong code; pairing is closed after ${ATTEMPTS} wrong codes`);
      throw new HttpError(403, LOCKED, { code: 'pairing-locked' });
    }
    log(`${client.name} sent a wrong code (${win.attemptsLeft} tries left)`);
    const left = win.attemptsLeft;
    throw new HttpError(403, `That code is wrong. ${left} ${left === 1 ? 'try' : 'tries'} left.`, { code: 'wrong-code', attemptsLeft: left });
  }
  // The right code. Refusals from here on leave the window as it is.
  if (!clients.canPair(client.id)) {
    throw new HttpError(403, `This Mac already has ${clients.MAX_PCS} paired PCs. Unpair one on the Mac first: simcast-host pcs, then simcast-host unpair <name>.`, { code: 'too-many-pcs' });
  }
  const by = clients.inUseBy(client.id);
  if (by && !force) {
    throw new HttpError(409, `This Mac is in use by ${clients.holderName(by, client.name)} right now. Pair again with --force to take it over.`, { code: 'in-use', by });
  }
  close('paired', { id: client.id, name: client.name });
  log(`${client.name} paired with the code`);
  return clients.pairWithCode(client);
}

// For tests: forget the window.
export function reset() {
  win = null;
}
