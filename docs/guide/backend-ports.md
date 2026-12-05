# Your backend and other ports

## How the app reaches your dev server

The app in the simulator loads its JavaScript from your dev server (Metro, on port 8081). On the Mac, the host gives that Metro its own port, from `18081` up (the next free one when another session or program holds it), listens there on its own loopback, and passes each connection through a tunnel that your computer opens. The Mac never connects to your computer, so you don't need a firewall rule for Metro.

The tunnel starts with the first iOS run and stays up in a small background helper after the run ends. `iosway tunnel` shows it and its ports, and `iosway tunnel stop` ends it.

If Metro runs on another port, pass it: `iosway run ios --metro-port 8082`.

## Your backend

`localhost` inside the iOS simulator means the Mac, not your computer. To reach a backend running on your computer, send its port through the tunnel:

```bash
iosway reverse 3000
```

Now `http://localhost:3000` in the app on the Mac reaches port 3000 on your computer, with no firewall rule. The port stays in the tunnel until you remove it (`iosway reverse --remove 3000`, or `--remove-all`), and `iosway reverse --list` shows the ports. The same port must be free on the Mac.

On the Android emulator, use `http://10.0.2.2:3000` or `adb reverse tcp:3000 tcp:3000`.

## Direct mode

With `iosway run ios --direct` (or `IOSWAY_NETWORK=direct`), the Mac connects to Metro on your computer's address instead of using the tunnel. `--metro-host <ip>` picks that address and also means direct mode. iosway uses direct mode by itself against a Mac host older than 0.7.

Direct mode needs your computer to accept connections on port 8081. On Windows, in PowerShell as administrator:

```powershell
New-NetFirewallRule -DisplayName "Metro 8081" -Direction Inbound -Protocol TCP -LocalPort 8081 -Action Allow -Profile Private
```

and make sure your network is set to Private in Windows settings. On macOS and Linux, allow incoming connections on 8081 in your firewall if you run one.

In direct mode, macOS's Local Network privacy can keep the host off your network ("The Mac can't reach Metro (EHOSTUNREACH)" while the app itself loads). On the Mac, turn on **node** in System Settings › Privacy & Security › Local Network. The tunnel doesn't need it.

## One Mac as host and client

One Mac can be both: the host runs the simulator and builds, and `iosway` runs in your project on the same Mac. Pair with `iosway pair 127.0.0.1`. Metro needs nothing more: the host's tunnel gives each Metro its own port from `18081` up, so it never collides with Metro on `8081`, and runs tell the app to use that port.

A port from `iosway reverse` listens on the same port on the Mac, so it would collide with your backend on that port. To reverse ports on one Mac, give the host's listeners an offset:

```bash
IOSWAY_TUNNEL_PORT_OFFSET=10000 iosway-host install
```

This puts the offset in the host's LaunchAgent and restarts it. `iosway reverse 3000` then listens on `13000` on the Mac.
