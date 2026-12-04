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
pub mod session;
pub mod sim;
pub mod stream_test;
pub mod sync;
pub mod tunnel;
pub mod unpair;
pub mod view;
pub mod wake;

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use iosway_core::session::{Session, SessionState};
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
pub(crate) async fn ready_with(store: &ConfigStore, sink: &mut run::Sink<'_>) -> Result<Config> {
    iosway_core::pairing::ensure_ready(store, |note| {
        sink(run::RunLine::new(run::Style::Dim, note.message()));
    })
    .await
}

/// The current directory, where the project is looked for.
pub(crate) fn cwd() -> Result<PathBuf> {
    Ok(std::env::current_dir()?)
}

/// How long a command whose connection to the Mac just broke waits for the
/// session to say whether the Mac is gone. When the agent dies, its HTTP
/// responses and the session's WebSocket break at the same moment, and either
/// can be seen first.
pub(crate) const LOSS_GRACE: Duration = Duration::from_millis(1500);

/// Node's `stayConnected`: runs `work` while the session stays up. If the Mac
/// is lost first, prints red "\n✗ {msg}" and, with a hint, dim "  {hint}"
/// (both on stdout, as Node's console.log), and gives `Ok(None)`: the command
/// then exits 1. Otherwise `work`'s result.
///
/// When `work` fails with a connection error (not an answer from the agent),
/// the session gets [`LOSS_GRACE`] to report a loss, which then wins: a killed
/// agent gives "Lost the connection to the Mac." and the hint, not "The
/// connection to the Mac closed before the run finished." (In Node, the
/// session's `process.exit` usually wins the same race.)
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

/// [`while_connected`] without the printing: `work`'s result, or `Err` with
/// the session's state when the Mac was lost first.
pub(crate) async fn until_lost<T, F>(
    session: &Session,
    work: F,
) -> Result<std::result::Result<T, SessionState>>
where
    F: Future<Output = Result<T>>,
{
    tokio::select! {
        r = work => match r {
            Err(e) if is_connection_error(&e) => {
                match tokio::time::timeout(LOSS_GRACE, session.lost()).await {
                    Ok(state) => Ok(Err(state)),
                    Err(_) => Err(e),
                }
            }
            r => r.map(Ok),
        },
        state = session.lost() => Ok(Err(state)),
    }
}

/// What [`while_connected`] says on a loss: red "\n✗ {msg}", then dim "  {hint}".
pub(crate) fn lost_lines(
    state: SessionState,
    cfg: &Config,
    hint: Option<&str>,
) -> Vec<run::RunLine> {
    let msg = state
        .node_message(&cfg.host, cfg.port, true)
        .unwrap_or_default();
    let mut lines = vec![run::RunLine::new(run::Style::Red, format!("\n✗ {msg}"))];
    if let Some(hint) = hint {
        lines.push(run::RunLine::new(run::Style::Dim, format!("  {hint}")));
    }
    lines
}

/// Errors that can come from a broken connection, rather than from the agent
/// or this PC.
fn is_connection_error(e: &Error) -> bool {
    !matches!(
        e,
        Error::Agent { .. }
            | Error::Usage(_)
            | Error::NoProject
            | Error::NotPaired
            | Error::Protocol(_)
            | Error::Refused(_)
    )
}

/// An agent error without its tail lines, for the calls where Node reads only
/// the body's `error` (screenshot, the start of /run, /logs and /stream).
pub(crate) fn without_tail(e: Error) -> Error {
    match e {
        Error::Agent {
            status,
            message,
            code,
            details,
            ..
        } => Error::Agent {
            status,
            message,
            tail: vec![],
            code,
            details,
        },
        e => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tails_are_dropped() {
        let e = without_tail(Error::agent(500, Some("x".into()), vec!["t".into()], None));
        assert!(e.tail().is_empty());
        assert_eq!(e.to_string(), "x");
        assert_eq!(e.status(), Some(500));
    }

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
