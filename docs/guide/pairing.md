# Pairing

Pairing gives your computer its own key to the Mac. You do it once per computer and Mac.

On the Mac:

```bash
iwh pair
```

It shows a 6-digit code. The code works once, for 2 minutes. Three wrong codes close pairing; run `iwh pair` again for a new code.

## In the window

Run `iosway` on your computer. The window's home screen lists the Macs Bonjour finds under **On this network**. Click **Pair ›** next to yours and type the code. When it's right, the Mac moves to **Paired** and its simulator opens. A wrong code says how many tries are left.

## In the terminal

```bash
iosway pair
```

It looks for Macs on your network with Bonjour, lets you pick one if it finds several, and asks for the code. You can also pass the code on the command line with `--code 482913`.

If it finds no Mac, it says how to install the host on the Mac with one line, and how to pair by address instead:

```bash
iosway pair 192.168.1.20
```

`iwh pair` prints the Mac's address too. Some networks, such as guest or office Wi-Fi, block the multicast that Bonjour uses; pairing by address works on those (in the terminal only).

There's no token to copy. Each computer gets its own token, and the Mac stores only a hash of it. If the Mac's address changes later, `iosway` finds it again by itself.

## Several Macs

A computer can pair with several Macs and uses one at a time: the one you last paired with or opened in the window. Every command uses that one.

| Command | What it does |
|---|---|
| `iosway macs` | List the paired Macs, the one in use first (●) |
| `iosway macs use Studio` | Use the Mac called Studio from now on |
| `iosway unpair` | Forget the Mac in use, here and on the Mac |
| `iosway unpair Studio` | Forget the Mac called Studio |

When two paired Macs have the same name, `iosway macs use` lists each with its address; use the address instead.

## Several computers on one Mac

A Mac works with every computer paired with it, at the same time: pairing another one never disconnects the first. Each can stream the simulator and run its apps. Native builds go one at a time: a run that has to wait says `Waiting for the build of <project> from <computer>` and goes on by itself when that build ends. Runs of the same project take turns. `iwh status` lists the computers connected right now.

`iwh pcs` on the Mac lists the paired computers, and `iwh unpair <name>` removes one. On your computer, `iosway unpair` forgets the Mac, there and on the Mac.

## When the connection drops

While a window, `run ios`, `logs` or `stream-test` runs, your computer and the Mac exchange a heartbeat every second. If either side stops answering (cable pulled, Wi-Fi dropped, the Mac asleep, the host stopped), the other notices within about 20 seconds.

- The window dims and says so, then reconnects by itself when the Mac is back.
- Single commands like `iosway run ios` stop with an error.

The Mac ends anything it was running for your computer, such as live views and log streams, but a native build in progress finishes and is cached.

## Check everything

```bash
iosway doctor
```

It runs this computer's checks (pairing, the connection, Metro, the tunnel), then the Mac's own checks, the same ones `iosway-host doctor` runs there. Press `d` in [iosway's terminal](daily-use.md#the-servers-keys) for the same thing.
