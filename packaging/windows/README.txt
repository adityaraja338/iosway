devbridge for Windows (x64)
===========================

devbridge lets this Windows PC use a Mac's iOS Simulator: it syncs your Expo
project to the Mac, builds and launches it there, and shows the simulator in a
window here. The Mac runs the devbridge agent (brew install, see the link below).

What is in this folder
----------------------
devbridge.exe        The command line tool: pair, doctor, sync, run ios,
                     view, sim, logs, reverse, tunnel, wake and the rest.
                     Run `devbridge --help`.
devbridge-view.exe   The simulator window. `devbridge view` starts it; you
                     don't need to run it yourself.
install.ps1          The installer (see below).
LICENSE              MIT.

Install
-------
Easiest, in PowerShell:

    irm https://github.com/adityaraja338/devbridge/releases/latest/download/install.ps1 | iex

It puts both exes in %LOCALAPPDATA%\Programs\devbridge and adds that folder to
the front of your user PATH. Run it again any time to upgrade.

Or by hand: put this folder anywhere you like and add it to your user PATH
(Settings > System > About > Advanced system settings > Environment Variables).

Pair with the Mac
-----------------
On the Mac, run `devbridge-agent pair`. It shows a 6-digit code that works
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
The older `devbridge` from npm (%APPDATA%\npm\devbridge.cmd) can stay
installed: install.ps1 puts devbridge.exe first on PATH in new terminals,
which `Get-Command devbridge` shows. If you set PATH by hand, put this folder
above %APPDATA%\npm. Pairing, settings and the sync cache are shared,
so there is no re-pairing and no full re-sync. To remove the old one:

    npm uninstall -g devbridge

Uninstall
---------
1. Run `devbridge tunnel stop`, which ends the background tunnel helper.
   Optional: `devbridge unpair`, so the Mac forgets this PC too.
2. Delete the folder (%LOCALAPPDATA%\Programs\devbridge if you used install.ps1).
3. Remove that folder from your user PATH (Environment Variables, as above).
4. Optional: delete %APPDATA%\devbridge to forget the pairing and caches
   (the Node CLI uses the same folder).

Links
-----
Project and docs:  https://github.com/adityaraja338/devbridge
Releases:          https://github.com/adityaraja338/devbridge/releases
Issues:            https://github.com/adityaraja338/devbridge/issues
