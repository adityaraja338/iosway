# Security policy

## How devbridge works, security-wise

The agent on the Mac accepts a project's source code from a paired PC, installs its dependencies, builds it and runs it. Anyone who has the agent's token can make the Mac run code of their choice. Treat the token like the password to your Mac user account.

Traffic between the PC and the Mac is plain HTTP and WebSocket. It is not encrypted yet, so anyone on the same network can read the token, your source code and the simulator video. Use devbridge on a network you trust. To reach the Mac from elsewhere, use Tailscale or WireGuard; don't forward the agent's port on your router.

These are known limits. If you have a concrete way to improve them, please open a normal issue or pull request.

## What is in scope

Please report these privately:

- Getting the agent to do anything without a valid token.
- Reading or writing files outside the project folder on the Mac, for example through sync paths or archive extraction.
- Getting the local viewer server on the PC (bound to 127.0.0.1) to act for a page or process that shouldn't have access, or leaking the token to the browser window.
- A second PC taking over the Mac without the token, or getting around the one-PC-at-a-time rule.
- Command injection through device names, project names, URLs or other input that reaches a shell or tool on either machine.
- Bugs in the native window (`desktop/`) that a malicious agent or stream could use to attack the PC.

Out of scope: problems in Xcode, the iOS Simulator, idb_companion, AXe, CocoaPods or npm packages themselves (please report those upstream), and attacks that already need the token or full control of either machine.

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
