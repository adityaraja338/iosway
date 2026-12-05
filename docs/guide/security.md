# Security

The host can build and run code it receives, so treat a computer's pairing like a password to your Mac user account.

- **Pairing.** A pairing code works once, for 2 minutes, and three wrong codes close pairing.
- **Tokens.** Each computer has its own token, which the Mac stores only as a hash. You can unpair a computer on the Mac at any time (`iosway-host unpair`). On your computer the token is in `%APPDATA%\iosway\config.json` on Windows and `~/.config/iosway/config.json` on macOS and Linux.
- **What the host allows.** One native build at a time; other runs wait their turn. It rejects requests without a valid token and refuses file paths outside the project folder.
- **The tunnel.** It listens only on the Mac's own loopback, never on the network, but other users logged in to the Mac can reach those ports while it runs. Your computer's side only connects to `localhost` ports it asked for.
- **Traffic isn't encrypted yet.** Use iosway on a network you trust, such as your home network. To reach the Mac from elsewhere, put both machines on Tailscale or WireGuard rather than opening the port on your router.

The full threat model, what's in scope, and how to report a vulnerability privately are in [SECURITY.md](../../SECURITY.md).
