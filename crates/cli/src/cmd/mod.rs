//! One module per command. Each `run` gets the words after the command name and
//! returns the exit code (`Ok(0)` success, `Ok(1)` a failure it already printed);
//! an `Err` is printed by main as "✗ {msg}" (plus the tail) and exits 1.
//! Options are parsed with `crate::args::parse` using Node's spec for the command.

pub mod devices;
pub mod doctor;
pub mod logs;
pub mod mac;
pub mod pair;
pub mod run;
pub mod sim;
pub mod stream_test;
pub mod sync;
pub mod view;

use devbridge_core::Error;

/// The error a command gives until its wave fills it in.
pub(crate) fn not_yet(cmd: &str) -> Error {
    Error::Other(format!(
        "\"devbridge {cmd}\" is not implemented yet in devbridge.exe. Use the Node CLI for now."
    ))
}
