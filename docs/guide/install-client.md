# Install devbridge on your computer

The client, `devbridge`, runs on Windows, macOS and Linux. It syncs your project to the Mac, starts builds there, opens the tunnel your app loads JavaScript through, and opens the simulator window. `db` is a short name for it.

It's a single native program: it doesn't need Node.js. Your project's own tools (Metro, Expo, your backend) still need whatever they need, usually Node.js 20 or newer.

Both machines must be on the same network (wired is best). For an Expo project, it must use `expo-dev-client`.

## Windows

In PowerShell (no admin rights needed):

```powershell
irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex
```

It downloads `devbridge-windows-x64.zip` from the latest release and checks its sha256. Then it puts `devbridge.exe`, `db.exe` and the simulator window, `devbridge-view.exe`, in `%LOCALAPPDATA%\Programs\devbridge`, and adds that folder to the front of your user PATH.

Or do it by hand: download `devbridge-windows-x64.zip` from the [latest release](https://github.com/adityaraja338/devbridge/releases/latest), unzip it anywhere, and add that folder to your user PATH. The `README.txt` in the zip has the same steps.

Open a new terminal and check that the new command is the one that runs:

```powershell
Get-Command devbridge
devbridge --version
```

`Get-Command` should show `devbridge.exe` in the install folder.

The exes aren't code-signed yet, so Windows SmartScreen may say "Windows protected your PC". Click "More info", then "Run anyway". Or unblock them in PowerShell, in the folder with the exes: `Get-ChildItem *.exe | Unblock-File`. install.ps1 does this for you after it checks the download.

## macOS and Linux

```bash
curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-client.sh | sh
```

It picks the download for your system (`devbridge-macos-arm64.tar.gz`, `devbridge-macos-x64.tar.gz` or `devbridge-linux-x64.tar.gz`), checks its sha256, and puts `devbridge`, `db` and `devbridge-view` in `~/.local/bin`. If that folder isn't on your PATH, it says so and prints the line to add to your shell's profile.

Or download the tarball for your system from the [latest release](https://github.com/adityaraja338/devbridge/releases/latest) and unpack it into any folder on your PATH.

A Mac can be a client too: use another Mac's simulator, or the same Mac's (see [one Mac as host and client](backend-ports.md#one-mac-as-host-and-client)).

## Upgrading

Run the installer again. On Windows it first closes a devbridge window started from the install folder, because Windows can't replace a running exe.

## Coming from the Node CLI

The Node client (`npm install -g devbridge` from a checkout) is gone in 0.8. If you still have it, both commands are called `devbridge`. Your pairing, settings and sync cache are shared, so you don't pair again, and the next sync sends only what changed. Remove the old one:

```bash
npm uninstall -g devbridge
```

## Uninstalling

Run `devbridge tunnel stop` to end the background tunnel helper, and `devbridge unpair` if the Mac should forget this computer too. Then:

- Windows: delete `%LOCALAPPDATA%\Programs\devbridge` and remove that folder from your user PATH (search the Start menu for "Edit environment variables for your account"). To also forget the pairing, delete `%APPDATA%\devbridge`.
- macOS and Linux: delete `devbridge`, `db` and `devbridge-view` from `~/.local/bin`. To also forget the pairing, delete `~/.config/devbridge`.

Next: [pair with the Mac](pairing.md).
