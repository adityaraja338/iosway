//! The help text: Node's `HELP` in src/cli.js word for word, without the browser
//! viewer's `--browser` and `--no-open` lines (decision Q1). Keep the two in step.

use devbridge_core::VERSION;

/// The help text, ending in one newline (print it with `println!`, as Node's
/// `console.log(HELP)` adds a second).
pub fn help() -> String {
    format!(
        "devbridge {VERSION} — use your Mac's iOS Simulator from Windows

On the Mac, install the agent with: brew install adityaraja338/devbridge/devbridge-agent (see README)

On Windows (inside your Expo project):
  devbridge pair <mac-ip> <token>   Connect this PC to the Mac (the Mac works with one PC)
      --force                       Take the Mac over even if another PC is using it
  devbridge doctor                  Check the Mac, Metro and the network
  devbridge devices                 List iOS simulators on the Mac
  devbridge sync                    Copy changed project files to the Mac
  devbridge run ios                 Sync, build if native code changed, install, launch
      --device <name|udid>          Pick a simulator (\"iPhone 17 Pro\", \"iPad\")
      --rebuild                     Force a native build
      --clean                       Clean prebuild and Xcode build folders
      --metro-port <port>           Metro port on this PC (default 8081)
      --metro-host <ip>             Override the IP the Mac uses to reach Metro
      --verbose                     Show the full build output
      --show-mac                    Also open Device Hub/Simulator on the Mac
  devbridge run android             Run \"npx expo run:android\" on this PC
  devbridge sim <action> [value]    boot | shutdown | erase | show | dark | light |
                                    url <link> | location <lat,lon|clear> |
                                    push [payload.json] | screenshot [file.png]
  devbridge logs [--all]            Stream the app's native logs from the simulator
  devbridge stream-test [--device]  Check the live screen stream without the window
  devbridge view [--device <name>]  Open a simulator window on this PC (one device per window).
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
        assert!(h.starts_with(&format!("devbridge {VERSION} — ")));
        assert!(!h.contains("--browser") && !h.contains("--no-open"));
        assert!(h.ends_with("light\n"));
    }
}
