//! The help text: Node's commands plus the M3 ones (pairing with a code,
//! `unpair`, `reverse`, `tunnel`, `wake`, `run ios --direct`), without the
//! browser viewer's `--browser` and `--no-open` lines (decision Q1).

use iosway_core::VERSION;

/// The help text, ending in one newline (print it with `println!`, as Node's
/// `console.log(HELP)` adds a second).
pub fn help() -> String {
    format!(
        "iosway {VERSION} — use your Mac's iOS Simulator from Windows, macOS or Linux

On the Mac, install the host with:
  curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash

Run iosway with no command, in any folder: it opens the window (find and pair
a Mac, the simulator, Expo noticed) and keeps a small server in this terminal:
 i iOS · a Android · r reload · v window · d checks · l logs · ? keys · q quit
Metro keeps running in its own terminal.

On this computer (commands that run a project, inside it):
  iosway pair                      Find the Mac on this network and pair with the code that
                                    \"iosway-host pair\" shows on the Mac
  iosway pair <mac-ip>             The same, for the Mac at this address
      --code <digits>               Give the code here instead of typing it
      --force                       Take the Mac over even if another PC is using it
  iosway macs                      List the paired Macs (● the one in use)
  iosway macs use <name>           Use this Mac from now on
  iosway unpair [<name>]           Forget the Mac in use (or this one), on this PC and on the Mac
  iosway doctor                    Check the Mac, Metro and the network
  iosway devices                   List iOS simulators on the Mac
  iosway sync                      Copy changed project files to the Mac
  iosway run ios                   Sync, build if native code changed, install, launch
      --device <name|udid>          Pick a simulator (\"iPhone 17 Pro\", \"iPad\")
      --rebuild                     Force a native build
      --clean                       Clean prebuild and Xcode build folders
      --metro-port <port>           Metro port on this PC (default 8081)
      --direct                      The Mac reaches Metro on this PC's address, not through the tunnel
      --metro-host <ip>             Override the IP the Mac uses to reach Metro (implies --direct)
      --verbose                     Show the full build output
      --show-mac                    Also open Device Hub/Simulator on the Mac
  iosway run android               Run \"npx expo run:android\" on this PC
  iosway reverse <port>            Make localhost:<port> on the Mac reach this PC (your backend)
      --list | --remove <port> | --remove-all
  iosway tunnel [stop]             Show the background tunnel to the Mac, or stop it
  iosway wake                      Wake the Mac with Wake-on-LAN
  iosway sim <action> [value]      boot | shutdown | erase | show | dark | light |
                                    url <link> | location <lat,lon|clear> |
                                    push [payload.json] | screenshot [file.png]
  iosway logs [--all]              Stream the app's native logs from the simulator
  iosway mcp                       Serve the simulator to an AI agent (MCP over stdio)
      --read-only                   Only the tools that look (no taps, no changes)
  iosway stream-test [--device]    Check the live screen stream without the window
  iosway view [--device <name>]    Open a simulator window on this PC (one device per window).
                                    No device: brings the most recent window forward.
                                    A device that's open: brings its window forward.
                                    Otherwise asks: switch the most recent window, or a new one
      --new-window                  Open the device in a new window without asking
      --replace                     Switch the most recent window to it without asking
                                    (shuts down that window's simulator on the Mac)
      --quality <q>                 sharp | balanced (default) | light
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_browser_lines() {
        let h = help();
        assert!(h.starts_with(&format!("iosway {VERSION} — ")));
        assert!(!h.contains("--browser") && !h.contains("--no-open"));
        assert!(h.ends_with("light\n"));
    }

    #[test]
    fn the_session_keys() {
        assert!(help().contains(crate::cmd::session::HINT));
    }

    #[test]
    fn the_m3_commands() {
        let h = help();
        for cmd in [
            "iosway pair  ",
            "iosway pair <mac-ip>  ",
            "--code <digits>",
            "iosway unpair",
            "iosway reverse <port>",
            "iosway tunnel [stop]",
            "iosway wake",
            "--direct",
        ] {
            assert!(h.contains(cmd), "{cmd}");
        }
    }
}
