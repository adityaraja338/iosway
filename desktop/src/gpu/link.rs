// The link to the server (plain `iosway`, which starts this process with
// `--link`): one JSON object per line, the server's on stdin, ours on stdout
// (iosway_core::link). Nothing else is printed to stdout; logs go to stderr.

use std::io::{BufRead, Write};

use iosway_core::link::{decode_to_window, encode, ToServer};

use crate::core::ui::{UiEvent, UiSink};

// Reads the server's lines on a thread; stdin closing (the server gone) is UiEvent::LinkClosed.
pub fn listen(ui: UiSink) {
    let spawned = std::thread::Builder::new().name("iosway-link".into()).spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(m) = decode_to_window(&line) {
                ui.send(UiEvent::Link(m));
            }
        }
        ui.send(UiEvent::LinkClosed);
    });
    if let Err(e) = spawned {
        eprintln!("iosway-agent: couldn't read from the server: {e}");
    }
}

// A line to the server. Write errors mean it's gone (a broken pipe): ignored,
// stdin closing tells the window the same.
pub fn send(m: &ToServer) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(encode(m).as_bytes()).and_then(|_| out.flush());
}
