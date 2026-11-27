# Security policy

## How devbridge works, security-wise

The agent on the Mac accepts a project's source code from a paired PC, installs its dependencies, builds it and runs it. Anyone who has a valid token for the agent can make the Mac run code of their choice. Treat a PC's token (in `config.json`, in `%APPDATA%\devbridge` on Windows and `~/.config/devbridge` on macOS and Linux) like the password to your Mac user account.

**Pairing.** Since 0.7 a PC pairs with a 6-digit code that `devbridge-host pair` shows on the Mac. A code works once, for 2 minutes, and the third wrong code closes pairing. So someone guessing has 3 tries in 10⁶ per pairing window. Anyone on the network can use up those 3 tries; that only closes the window, and you open a new one. The code is compared in constant time, and the agent keeps only its hash.

**Tokens.** Each PC gets its own token (24 random bytes). The Mac stores only a SHA-256 hash of each one, in `~/.devbridge/clients.json`, readable only by you. `devbridge-host unpair` removes a PC and closes its connections. There is no shared token any more: 0.8 deletes one left in `~/.devbridge/agent.json` by 0.6 or 0.7 when the agent starts, and only accepts each PC's own token. The Mac-local admin API, which `devbridge-host pair`, `pcs` and `unpair` use, only answers on the Mac's loopback and needs a separate admin token from agent.json.

**Traffic.** Traffic between the PC and the Mac is plain HTTP and WebSocket, and stays so until encryption comes (M9). Anyone on the same network can read the pairing code as it's typed, the tokens, your source code, the tunnel's traffic and the simulator video. Use devbridge on a network you trust. To reach the Mac from elsewhere, use Tailscale or WireGuard; don't forward the agent's port on your router.

**Finding a Mac that moved.** When the Mac doesn't answer at its saved address, the PC looks for it with Bonjour and follows any answer that carries the Mac's id (which is public: the Mac advertises it). Nothing proves that answer comes from the real Mac until encryption comes (M9), so a device on your network could pose as the Mac while it's away and receive this PC's token. The PC says so when it happens ("The Mac moved to …; saved."); if you didn't expect it, run `devbridge-host unpair` for this PC on the Mac and pair again.

**The tunnel.** For Metro and `devbridge reverse`, the agent listens on the Mac's loopback only (`127.0.0.1` and `::1`), never on the network. But any program or other user logged in to the Mac can connect to those ports while the tunnel is up, and so reach Metro or your backend on the PC. On the PC, the tunnel helper only connects to `localhost` ports that this PC asked for (its allowlist in `tunnel.json`), so a Mac can't make the PC connect anywhere else.

These are known limits. If you have a concrete way to improve them, please open a normal issue or pull request.

## What is in scope

Please report these privately:

- Getting the agent to do anything without a valid token.
- Pairing without the code, guessing it with better odds than 3 in 10⁶, or using one PC's token as another PC.
- Reaching the admin API from another machine, or without the admin token.
- Making the PC's tunnel helper connect to a port it didn't ask for, or to another host.
- Reading or writing files outside the project folder on the Mac, for example through sync paths or archive extraction.
- A second PC taking over the Mac without a valid token, or getting around the one-PC-at-a-time rule.
- Command injection through device names, project names, URLs or other input that reaches a shell or tool on either machine.
- Bugs in the native window (`desktop/`) that a malicious agent or stream could use to attack the PC.

Out of scope: problems in Xcode, the iOS Simulator, idb_companion, CocoaPods or npm packages themselves (please report those upstream), attacks that already need a token or full control of either machine, and the known limits above (reading plaintext traffic on the LAN, using up the 3 tries of a pairing window, other users of the Mac reaching the tunnel's loopback ports).

## Supported versions

Only the latest release gets security fixes. Please check that the problem still happens on the latest version before reporting.

## Reporting a vulnerability

Please don't open a public issue for a security problem. Report it privately through GitHub:

1. Go to the repository's **Security** tab.
2. Click **Report a vulnerability**.
3. Fill in the form.

Useful things to include:

- The devbridge version on the PC and on the Mac (`devbridge --version`).
- Windows, macOS and Xcode versions, if they matter.
- What an attacker needs (same network, the token, a local account, and so on).
- Steps to reproduce, or a proof of concept.
- What happens, and what you expected to happen.
- A suggested fix, if you have one.

## What to expect

devbridge is a small project, so responses are best effort. The aim is to reply within a week, agree with you on the problem and the fix, and then publish the fix and an advisory together. You'll be credited in the advisory unless you'd rather not be.
