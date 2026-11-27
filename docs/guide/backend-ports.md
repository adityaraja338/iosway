# Your backend and other ports

## How the app reaches your dev server

The app in the simulator loads its JavaScript from your dev server (Metro, on port 8081) at `localhost:8081`. On the Mac, the host listens on that port, on its own loopback, and passes each connection through a tunnel that your computer opens. The Mac never connects to your computer, so you don't need a firewall rule for Metro.

The tunnel starts with the first iOS run and stays up in a small background helper after the run ends. `devbridge tunnel` shows it and its ports, and `devbridge tunnel stop` ends it.

If Metro runs on another port, pass it: `devbridge run ios --metro-port 8082`.

## Your backend

`localhost` inside the iOS simulator means the Mac, not your computer. To reach a backend running on your computer, send its port through the tunnel:

```bash
devbridge reverse 3000
```

Now `http://localhost:3000` in the app on the Mac reaches port 3000 on your computer, with no firewall rule. The port stays in the tunnel until you remove it (`devbridge reverse --remove 3000`, or `--remove-all`), and `devbridge reverse --list` shows the ports. The same port must be free on the Mac.

On the Android emulator, use `http://10.0.2.2:3000` or `adb reverse tcp:3000 tcp:3000`.

## Direct mode

With `devbridge run ios --direct` (or `DEVBRIDGE_NETWORK=direct`), the Mac connects to Metro on your computer's address instead of using the tunnel. `--metro-host <ip>` picks that address and also means direct mode. devbridge uses direct mode by itself against a Mac host older than 0.7.

Direct mode needs your computer to accept connections on port 8081. On Windows, in PowerShell as administrator:

```powershell
New-NetFirewallRule -DisplayName "Metro 8081" -Direction Inbound -Protocol TCP -LocalPort 8081 -Action Allow -Profile Private
```

and make sure your network is set to Private in Windows settings. On macOS and Linux, allow incoming connections on 8081 in your firewall if you run one.

In direct mode, macOS's Local Network privacy can keep the host off your network ("The Mac can't reach Metro (EHOSTUNREACH)" while the app itself loads). On the Mac, turn on **node** in System Settings › Privacy & Security › Local Network. The tunnel doesn't need it.

## One Mac as host and client

One Mac can be both: the host runs the simulator and builds, and `devbridge` runs in your project on the same Mac. Metro on `8081` and the host's tunnel listener on `localhost:8081` would collide, so give the host's listener an offset:

```bash
DEVBRIDGE_TUNNEL_PORT_OFFSET=10000 devbridge-host install
```

This puts the offset in the host's LaunchAgent and restarts it. The host then listens on `18081`, and runs tell the app to use that port. Then pair with `devbridge pair 127.0.0.1`.
