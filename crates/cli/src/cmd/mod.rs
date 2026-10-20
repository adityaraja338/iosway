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

use std::future::Future;
use std::path::PathBuf;

use devbridge_core::session::Session;
use devbridge_core::{Config, Error, Result};

use crate::out;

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

/// The current directory, where the project is looked for.
pub(crate) fn cwd() -> Result<PathBuf> {
    Ok(std::env::current_dir()?)
}

/// Node's `stayConnected`: runs `work` while the session stays up. If the Mac
/// is lost first, prints red "\n✗ {msg}" and, with a hint, dim "  {hint}"
/// (both on stdout, as Node's console.log), and gives `Ok(None)`: the command
/// then exits 1. Otherwise `work`'s result.
pub(crate) async fn while_connected<T, F>(
    session: &Session,
    cfg: &Config,
    hint: Option<&str>,
    work: F,
) -> Result<Option<T>>
where
    F: Future<Output = Result<T>>,
{
    tokio::select! {
        r = work => r.map(Some),
        state = session.lost() => {
            let msg = state.node_message(&cfg.host, cfg.port, true).unwrap_or_default();
            println!("{}", out::red(format!("\n✗ {msg}")));
            if let Some(hint) = hint {
                println!("{}", out::dim(format!("  {hint}")));
            }
            Ok(None)
        }
    }
}

/// An agent error without its tail lines, for the calls where Node reads only
/// the body's `error` (screenshot, the start of /run, /logs and /stream).
pub(crate) fn without_tail(e: Error) -> Error {
    match e {
        Error::Agent {
            status,
            message,
            code,
            ..
        } => Error::Agent {
            status,
            message,
            tail: vec![],
            code,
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
