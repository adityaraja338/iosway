# Pairing

Pairing gives your computer its own key to the Mac. You do it once per computer.

On the Mac:

```bash
devbridge-host pair
```

It shows a 6-digit code. The code works once, for 2 minutes. Then, on your computer:

```bash
devbridge pair
```

It looks for Macs on your network with Bonjour, lets you pick one if it finds several, and asks for the code. You can also pass the code on the command line with `--code 482913`. Three wrong codes close pairing; run `devbridge-host pair` again for a new code.

If it finds no Mac, it says how to install the host on the Mac with one line, and how to pair by address instead:

```bash
devbridge pair 192.168.1.20
```

`devbridge-host pair` prints the Mac's address too. Some networks, such as guest or office Wi-Fi, block the multicast that Bonjour uses; pairing by address works on those.

There's no token to copy. Each computer gets its own token, and the Mac stores only a hash of it. If the Mac's address changes later, `devbridge` finds it again by itself.

## One computer at a time

The Mac works with one computer at a time, the active one. Another computer paired with a code becomes the active one by itself when the active one isn't connected. If it is connected, `devbridge pair` asks whether to take the Mac over (`--force` answers yes), and the other computer is disconnected with a message.

`devbridge-host pcs` on the Mac lists the paired computers, and `devbridge-host unpair <name>` removes one. On your computer, `devbridge unpair` forgets the Mac, there and on the Mac.

## When the connection drops

While `devbridge` (the interactive session), `devbridge view`, `run ios`, `logs` or `stream-test` runs, your computer and the Mac exchange a heartbeat every second. If either side stops answering (cable pulled, Wi-Fi dropped, the Mac asleep, the host stopped), the other notices within about 3 seconds.

- The window dims and says so, then reconnects by itself when the Mac is back.
- The interactive session says the Mac stopped answering, keeps taking keys, and reconnects by itself.
- Single commands like `devbridge run ios` stop with an error.

The Mac ends anything it was running for your computer, such as live views and log streams, but a native build in progress finishes and is cached.

## Check everything

```bash
devbridge doctor
```

It runs this computer's checks (pairing, the connection, Metro, the tunnel), then the Mac's own checks, the same ones `devbridge-host doctor` runs there. Press `d` in the [interactive session](daily-use.md) for the same thing.

A Mac with a host older than 0.8 can't report its checks; `devbridge doctor` says so in one line and tells you how to update it.
