iosway for Windows (x64)
===========================

iosway lets this Windows PC use a Mac's iOS Simulator: it syncs your Expo
project to the Mac, builds and launches it there, and shows the simulator in a
window here. The Mac runs iosway-host. Install it on the Mac with:

    curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash

or, with Node.js 20 or newer: npm i -g iosway-host && iosway-host setup

What is in this folder
----------------------
iosway.exe          The command line tool: pair, doctor, sync, run ios,
                     view, sim, logs, reverse, tunnel, wake and the rest.
                     Run `iosway --help`. The installer adds iwa.exe,
                     a short name for it (`iwa doctor`).
iosway-agent.exe     The simulator window. `iosway view` starts it; you
                     don't need to run it yourself.
install.ps1          The installer (see below).
LICENSE              MIT.

Install
-------
Easiest, in PowerShell:

    irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 | iex

It puts the exes in %LOCALAPPDATA%\Programs\iosway and adds that folder to
the front of your user PATH. Run it again any time to upgrade.

Or by hand: put this folder anywhere you like and add it to your user PATH
(Settings > System > About > Advanced system settings > Environment Variables).

Pair with the Mac
-----------------
On the Mac, run `iosway-host pair`. It shows a 6-digit code that works
once, for 2 minutes. Then, in a new terminal on this PC:

    iosway pair

It finds the Mac on your network and asks for the code. If it doesn't find
the Mac, give its address: iosway pair <mac-ip>. Then check everything:

    iosway doctor

No Windows Firewall rule is needed: the app on the Mac reaches Metro on this
PC through a tunnel that this PC opens. Only `iosway run ios --direct`
needs Metro's port 8081 open in the firewall (see "Direct mode" in the
project's README).

Windows SmartScreen
-------------------
The exes are not code-signed yet, so Windows may say "Windows protected your
PC". Click "More info", then "Run anyway". Or, in PowerShell, in this folder:

    Get-ChildItem *.exe | Unblock-File

install.ps1 does that for you after checking the download's sha256.

Uninstall
---------
1. Run `iosway tunnel stop`, which ends the background tunnel helper.
   Optional: `iosway unpair`, so the Mac forgets this PC too.
2. Delete the folder (%LOCALAPPDATA%\Programs\iosway if you used install.ps1).
3. Remove that folder from your user PATH (Environment Variables, as above).
4. Optional: delete %APPDATA%\iosway to forget the pairing and caches.

Links
-----
Project and docs:  https://github.com/adityaraja338/iosway
Releases:          https://github.com/adityaraja338/iosway/releases
Issues:            https://github.com/adityaraja338/iosway/issues
