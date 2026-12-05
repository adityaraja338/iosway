# Install iosway on your computer

The client, `iosway`, runs on Windows, macOS and Linux. It syncs your project to the Mac, starts builds there, and opens the tunnel your app loads JavaScript through. Plain `iosway` (or `iwa`) opens the iosway app, where you find and pair Macs and use their simulators, one session per simulator.

It's a single native program: it doesn't need Node.js. Your project's own tools (Metro, Expo, your backend) still need whatever they need, usually Node.js 20 or newer.

Both machines must be on the same network (wired is best). For an Expo project, it must use `expo-dev-client`.

## Windows

In PowerShell (no admin rights needed):

```powershell
irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 | iex
```

It downloads `iosway-windows-x64.zip` from the latest release and checks its sha256. Then it puts `iosway.exe` and the simulator window, `iosway-agent.exe`, in `%LOCALAPPDATA%\Programs\iosway`, with `iwa.exe` as a short name for `iosway`, and adds that folder to the front of your user PATH.

Or do it by hand: download `iosway-windows-x64.zip` from the [latest release](https://github.com/adityaraja338/iosway/releases/latest), unzip it anywhere, and add that folder to your user PATH. The `README.txt` in the zip has the same steps.

Open a new terminal and check that the new command is the one that runs:

```powershell
Get-Command iosway
iosway --version
```

`Get-Command` should show `iosway.exe` in the install folder.

The exes aren't code-signed yet, so Windows SmartScreen may say "Windows protected your PC". Click "More info", then "Run anyway". Or unblock them in PowerShell, in the folder with the exes: `Get-ChildItem *.exe | Unblock-File`. install.ps1 does this for you after it checks the download.

## macOS and Linux

```bash
curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-client.sh | sh
```

It picks the download for your system (`iosway-macos-arm64.tar.gz`, `iosway-macos-x64.tar.gz` or `iosway-linux-x64.tar.gz`), checks its sha256, and puts `iosway` and `iosway-agent` in `~/.local/bin`, with `iwa` as a short name for `iosway`. If that folder isn't on your PATH, it says so and prints the line to add to your shell's profile.

Or download the tarball for your system from the [latest release](https://github.com/adityaraja338/iosway/releases/latest) and unpack it into any folder on your PATH.

A Mac can be a client too: use another Mac's simulator, or the same Mac's (see [one Mac as host and client](backend-ports.md#one-mac-as-host-and-client)).

## Upgrading

Run the installer again. On Windows it first closes a iosway window started from the install folder, because Windows can't replace a running exe.

Upgrading from 0.13.0 or earlier: pair again once (open `iosway` and pick the Mac, or `iosway pair`). The new version remembers several Macs and doesn't carry the old pairing over.

## Coming from the Node CLI

The Node client (`npm install -g iosway` from a checkout) is gone in 0.8. If you still have it, both commands are called `iosway`. Your pairing, settings and sync cache are shared, so you don't pair again, and the next sync sends only what changed. Remove the old one:

```bash
npm uninstall -g iosway
```

## Uninstalling

Run `iosway tunnel stop` to end the background tunnel helper, and `iosway unpair` if the Mac should forget this computer too. Then:

- Windows: delete `%LOCALAPPDATA%\Programs\iosway` and remove that folder from your user PATH (search the Start menu for "Edit environment variables for your account"). To also forget the pairing, delete `%APPDATA%\iosway`.
- macOS and Linux: delete `iosway`, `iwa` and `iosway-agent` from `~/.local/bin`. To also forget the pairing, delete `~/.config/iosway`.

Next: [pair with the Mac](pairing.md).
