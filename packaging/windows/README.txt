devbridge for Windows (x64)
===========================

devbridge lets this Windows PC use a Mac's iOS Simulator: it syncs your Expo
project to the Mac, builds and launches it there, and shows the simulator in a
window here. The Mac runs devbridge-host. Install it on the Mac with:

    curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash

or, with Node.js 20 or newer: npm i -g devbridge-host && devbridge-host setup

What is in this folder
----------------------
devbridge.exe        The command line tool: pair, doctor, sync, run ios,
                     view, sim, logs, reverse, tunnel, wake and the rest.
                     Run `devbridge --help`.
db.exe               The same tool under a shorter name.
devbridge-view.exe   The simulator window. `devbridge view` starts it; you
                     don't need to run it yourself.
install.ps1          The installer (see below).
LICENSE              MIT.

Install
-------
Easiest, in PowerShell:

    irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex

It puts the exes in %LOCALAPPDATA%\Programs\devbridge and adds that folder to
the front of your user PATH. Run it again any time to upgrade.

Or by hand: put this folder anywhere you like and add it to your user PATH
(Settings > System > About > Advanced system settings > Environment Variables).

Pair with the Mac
-----------------
On the Mac, run `devbridge-host pair`. It shows a 6-digit code that works
once, for 2 minutes. Then, in a new terminal on this PC:

    devbridge pair

It finds the Mac on your network and asks for the code. If it doesn't find
the Mac, give its address: devbridge pair <mac-ip>. Then check everything:

    devbridge doctor

No Windows Firewall rule is needed: the app on the Mac reaches Metro on this
PC through a tunnel that this PC opens. Only `devbridge run ios --direct`
needs Metro's port 8081 open in the firewall (see "Direct mode" in the
project's README).

Windows SmartScreen
-------------------
The exes are not code-signed yet, so Windows may say "Windows protected your
PC". Click "More info", then "Run anyway". Or, in PowerShell, in this folder:

    Get-ChildItem *.exe | Unblock-File

install.ps1 does that for you after checking the download's sha256.

If you used the Node CLI before
-------------------------------
The Node CLI was removed in 0.8. devbridge.exe keeps its config in the same
folder (%APPDATA%\devbridge), so there is no re-pairing. Remove the old one
with: npm uninstall -g devbridge

Uninstall
---------
1. Run `devbridge tunnel stop`, which ends the background tunnel helper.
   Optional: `devbridge unpair`, so the Mac forgets this PC too.
2. Delete the folder (%LOCALAPPDATA%\Programs\devbridge if you used install.ps1).
3. Remove that folder from your user PATH (Environment Variables, as above).
4. Optional: delete %APPDATA%\devbridge to forget the pairing and caches.

Links
-----
Project and docs:  https://github.com/adityaraja338/devbridge
Releases:          https://github.com/adityaraja338/devbridge/releases
Issues:            https://github.com/adityaraja338/devbridge/issues
