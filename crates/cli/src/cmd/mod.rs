//! One module per command. Each `run` gets the words after the command name and
//! returns the exit code (`Ok(0)` success, `Ok(1)` a failure it already printed);
//! an `Err` is printed by main as "✗ {msg}" (plus the tail) and exits 1.
//! Options are parsed with `crate::args::parse` using Node's spec for the command.

pub mod devices;
pub mod doctor;
pub mod logs;
pub mod macs;
pub mod pair;
pub mod reverse;
pub mod run;
pub mod sim;
pub mod stream_test;
pub mod sync;
pub mod tunnel;
pub mod unpair;
pub mod view;
pub mod wake;

use std::future::Future;
use std::path::PathBuf;

use iosway_core::run_ios::{lost_lines, until_lost, RunLine, Sink, Style};
use iosway_core::session::Session;
use iosway_core::{Config, ConfigStore, Error, Result};

/// A port option as Node reads it with `Number(value || default)`: missing or
/// empty gives `default`; surrounding whitespace is fine. Where Node would go on
/// with NaN (or a port out of range) and fail later, this is a usage error.
pub(crate) fn port_arg(value: Option<&str>, name: &str, default: u16) -> Result<u16> {
    match value {
        None | Some("") => Ok(default),
        Some(v) => v.trim().parse::<u16>().map_err(|_| {
            Error::Usage(format!(
                "Invalid --{name} \"{v}\". Use a port number from 0 to 65535."
            ))
        }),
    }
}

/// `pairing::ensure_ready`, which every command that talks to the Mac calls
/// instead of `store.require()`: it re-finds a moved Mac, wakes a sleeping one
/// and rotates this PC's token when due. Its notes are printed dim.
pub(crate) async fn ready(store: &ConfigStore) -> Result<Config> {
    ready_with(store, &mut run::print).await
}

/// [`ready`] with its notes sent to `sink`.
pub(crate) async fn ready_with(store: &ConfigStore, sink: &mut Sink<'_>) -> Result<Config> {
    iosway_core::pairing::ensure_ready(store, |note| {
        sink(RunLine::new(Style::Dim, note.message()));
    })
    .await
}

/// [`ready_with`] for the saved Mac `mac` (its key), current or not: an app
/// session's Mac.
#[allow(dead_code)] // the mcp tools use it from plan 3 Task 3
pub(crate) async fn ready_for(
    store: &ConfigStore,
    mac: &str,
    sink: &mut Sink<'_>,
) -> Result<Config> {
    iosway_core::pairing::ensure_ready_for(store, store.find_mac(mac)?, |note| {
        sink(RunLine::new(Style::Dim, note.message()));
    })
    .await
}

/// The current directory, where the project is looked for.
pub(crate) fn cwd() -> Result<PathBuf> {
    Ok(std::env::current_dir()?)
}

/// Node's `stayConnected`: runs `work` while the session stays up. If the Mac
/// is lost first, prints red "\n✗ {msg}" and, with a hint, dim "  {hint}"
/// (both on stdout, as Node's console.log), and gives `Ok(None)`: the command
/// then exits 1. Otherwise `work`'s result.
///
/// A broken connection waits for the session as `run_ios::until_lost` says.
pub(crate) async fn while_connected<T, F>(
    session: &Session,
    cfg: &Config,
    hint: Option<&str>,
    work: F,
) -> Result<Option<T>>
where
    F: Future<Output = Result<T>>,
{
    match until_lost(session, work).await? {
        Ok(t) => Ok(Some(t)),
        Err(state) => {
            lost_lines(state, cfg, hint)
                .into_iter()
                .for_each(run::print);
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        assert_eq!(port_arg(None, "port", 7878).unwrap(), 7878);
        assert_eq!(port_arg(Some(""), "port", 7878).unwrap(), 7878);
        assert_eq!(port_arg(Some("9000"), "port", 7878).unwrap(), 9000);
        assert_eq!(port_arg(Some(" 9000 "), "port", 7878).unwrap(), 9000);
        assert_eq!(
            port_arg(Some("abc"), "metro-port", 8081)
                .unwrap_err()
                .to_string(),
            "Invalid --metro-port \"abc\". Use a port number from 0 to 65535."
        );
        assert!(port_arg(Some("70000"), "port", 7878).is_err());
    }
}
