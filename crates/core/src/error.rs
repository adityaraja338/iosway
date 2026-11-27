//! The core's error type. `Display` gives the exact message the Node CLI prints
//! after "✗ " (bin/devbridge.js prints `✗ ${err.message}`, then `err.tail`).

use std::fmt;
use std::io;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum Error {
    /// No config, or one without a host or token (`requireConfig`).
    /// "Not paired with a Mac yet. Run: devbridge pair"
    NotPaired,
    /// The agent's port refused or didn't answer (`request` in http.js).
    /// "Can't reach the Mac agent at {host}:{port} ({code}). Is it running?"
    /// `code` is the Node errno name, from [`connect_code`].
    Unreachable {
        host: String,
        port: u16,
        code: &'static str,
    },
    /// A request went quiet for longer than its timeout.
    /// "Timed out talking to the Mac at {host}:{port}"
    Timeout { host: String, port: u16 },
    /// The agent answered with status >= 400 (`requestJson`). `message` is the
    /// body's `error`, or "HTTP {status}" when there is none (see [`Error::agent`]);
    /// `tail` is the body's `tail` (printed under the message); `code` is the
    /// body's `code` (e.g. "other-client" on a 403, or the pairing codes
    /// `wrong-code`, `pairing-locked`, `pairing-closed`, `in-use`); `details` is
    /// the whole JSON body (`Value::Null` when it wasn't JSON), for the extra
    /// fields some codes carry (`attemptsLeft` with `wrong-code`, `by` with
    /// `in-use`). Display: `message`.
    Agent {
        status: u16,
        message: String,
        tail: Vec<String>,
        code: Option<String>,
        details: serde_json::Value,
    },
    /// The agent speaks another protocol: `version::mac_too_old` or
    /// `version::pc_too_old`. Display: the message.
    Protocol(String),
    /// The Mac won't work with this PC: a bad token, or it's paired with another
    /// PC ("This Mac was paired with …"). Display: the message.
    Refused(String),
    /// No package.json here or above (`findProjectRoot`).
    /// "No package.json found here or in any parent folder. Run this inside your Expo project."
    NoProject,
    /// The /run stream ended without a `done` event.
    /// "The connection to the Mac closed before the run finished."
    RunLost,
    /// Bad command line (unknown option, missing argument, usage line).
    /// Display: the message, e.g. "Usage: devbridge pair <mac-ip> <token> [--port 7878] [--force]".
    Usage(String),
    /// A local file or socket error. Display: the io error.
    Io(io::Error),
    /// JSON that didn't parse. Display: serde_json's message.
    Json(serde_json::Error),
    /// Anything else, with its message as Display (e.g. "Upload failed: …",
    /// "Can't reach the Mac at h:p." from a session that never came up).
    Other(String),
}

impl Error {
    /// An agent error from a status and the body's `error`, using "HTTP {status}"
    /// when the body has none (as `requestJson` does).
    pub fn agent(
        status: u16,
        message: Option<String>,
        tail: Vec<String>,
        code: Option<String>,
    ) -> Error {
        let message = match message {
            Some(m) if !m.is_empty() => m,
            _ => format!("HTTP {status}"),
        };
        Error::Agent {
            status,
            message,
            tail,
            code,
            details: serde_json::Value::Null,
        }
    }

    /// The agent's `code` for [`Error::Agent`] (e.g. "wrong-code"), else None.
    pub fn code(&self) -> Option<&str> {
        match self {
            Error::Agent { code, .. } => code.as_deref(),
            _ => None,
        }
    }

    /// The agent's whole error body for [`Error::Agent`], else `Value::Null`.
    /// `err.details()["attemptsLeft"]` is the tries left after a wrong code.
    pub fn details(&self) -> &serde_json::Value {
        static NULL: serde_json::Value = serde_json::Value::Null;
        match self {
            Error::Agent { details, .. } => details,
            _ => &NULL,
        }
    }

    /// The error for a failed connection to the agent. Node turns ECONNREFUSED,
    /// EHOSTUNREACH and ETIMEDOUT into [`Error::Unreachable`] and passes every
    /// other socket error through as it is ([`Error::Io`]).
    pub fn from_connect(host: &str, port: u16, err: io::Error) -> Error {
        match connect_code(err.kind()) {
            Some(code) => Error::Unreachable {
                host: host.to_string(),
                port,
                code,
            },
            None => Error::Io(err),
        }
    }

    /// The agent's status for [`Error::Agent`], else None. Pairing uses it to
    /// turn a 404 from /pair into `mac_too_old`.
    pub fn status(&self) -> Option<u16> {
        match self {
            Error::Agent { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// Lines to print under the message: the build tail of an agent error, or
    /// the fix for an error raised here, so the user doesn't have to look it up.
    pub fn tail(&self) -> Vec<String> {
        let fix = match self {
            Error::Agent { tail, .. } => return tail.clone(),
            Error::Unreachable { .. } => UNREACHABLE_FIX,
            Error::Timeout { .. } => TIMEOUT_FIX,
            Error::NoProject => NO_PROJECT_FIX,
            Error::RunLost => RUN_LOST_FIX,
            _ => return vec![],
        };
        vec![fix.to_string()]
    }
}

pub const UNREACHABLE_FIX: &str = "  On the Mac, check that the host runs: devbridge-host status (start it with devbridge-host setup). Keep the Mac logged in.";
pub const TIMEOUT_FIX: &str = "  The Mac may be asleep or on another network. devbridge wake wakes it; devbridge doctor checks the connection.";
pub const NO_PROJECT_FIX: &str =
    "  cd into your app's folder (the one with package.json) and run it again.";
pub const RUN_LOST_FIX: &str = "  A native build in progress still finishes and is cached on the Mac. Run the same command again.";

/// The Node errno name for the connect failures that Node reports as
/// "Can't reach the Mac agent": ECONNREFUSED, EHOSTUNREACH and ETIMEDOUT.
/// A connect timeout from our own timer counts as ETIMEDOUT.
pub fn connect_code(kind: io::ErrorKind) -> Option<&'static str> {
    match kind {
        io::ErrorKind::ConnectionRefused => Some("ECONNREFUSED"),
        io::ErrorKind::HostUnreachable => Some("EHOSTUNREACH"),
        io::ErrorKind::TimedOut => Some("ETIMEDOUT"),
        _ => None,
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotPaired => f.write_str("Not paired with a Mac yet. Run: devbridge pair"),
            Error::Unreachable { host, port, code } => write!(f, "Can't reach the Mac agent at {host}:{port} ({code}). Is it running?"),
            Error::Timeout { host, port } => write!(f, "Timed out talking to the Mac at {host}:{port}"),
            Error::Agent { message, .. } => f.write_str(message),
            Error::Protocol(m) | Error::Refused(m) | Error::Usage(m) | Error::Other(m) => f.write_str(m),
            Error::NoProject => f.write_str("No package.json found here or in any parent folder. Run this inside your Expo project."),
            Error::RunLost => f.write_str("The connection to the Mac closed before the run finished."),
            Error::Io(e) => write!(f, "{e}"),
            Error::Json(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Error {
        Error::Json(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_strings_match_node() {
        let host = || "192.168.1.20".to_string();
        assert_eq!(
            Error::NotPaired.to_string(),
            "Not paired with a Mac yet. Run: devbridge pair"
        );
        assert_eq!(
            Error::Unreachable {
                host: host(),
                port: 7878,
                code: "ECONNREFUSED"
            }
            .to_string(),
            "Can't reach the Mac agent at 192.168.1.20:7878 (ECONNREFUSED). Is it running?"
        );
        assert_eq!(
            Error::Timeout {
                host: host(),
                port: 7878
            }
            .to_string(),
            "Timed out talking to the Mac at 192.168.1.20:7878"
        );
        assert_eq!(
            Error::NoProject.to_string(),
            "No package.json found here or in any parent folder. Run this inside your Expo project."
        );
        assert_eq!(
            Error::RunLost.to_string(),
            "The connection to the Mac closed before the run finished."
        );
        assert_eq!(Error::Protocol("p".into()).to_string(), "p");
        assert_eq!(
            Error::Refused("This Mac was paired with DESKTOP-1".into()).to_string(),
            "This Mac was paired with DESKTOP-1"
        );
        assert_eq!(Error::Usage("Usage: x".into()).to_string(), "Usage: x");
        assert_eq!(Error::Other("o".into()).to_string(), "o");
    }

    #[test]
    fn agent_errors() {
        let e = Error::agent(500, None, vec![], None);
        assert_eq!(e.to_string(), "HTTP 500");
        assert_eq!(e.status(), Some(500));
        let e = Error::agent(409, Some(String::new()), vec![], None);
        assert_eq!(e.to_string(), "HTTP 409");
        let e = Error::agent(
            400,
            Some("Project has not been synced yet".into()),
            vec!["a".into()],
            None,
        );
        assert_eq!(e.to_string(), "Project has not been synced yet");
        assert_eq!(e.tail(), ["a".to_string()]);
        assert!(Error::NotPaired.tail().is_empty());
    }

    #[test]
    fn errors_print_their_fix() {
        let unreachable = Error::Unreachable {
            host: "mac".into(),
            port: 7878,
            code: "ECONNREFUSED",
        };
        assert_eq!(unreachable.tail(), [UNREACHABLE_FIX]);
        assert_eq!(
            UNREACHABLE_FIX,
            "  On the Mac, check that the host runs: devbridge-host status (start it with devbridge-host setup). Keep the Mac logged in."
        );
        let timeout = Error::Timeout {
            host: "mac".into(),
            port: 7878,
        };
        assert_eq!(timeout.tail(), [TIMEOUT_FIX]);
        assert_eq!(
            TIMEOUT_FIX,
            "  The Mac may be asleep or on another network. devbridge wake wakes it; devbridge doctor checks the connection."
        );
        assert_eq!(Error::NoProject.tail(), [NO_PROJECT_FIX]);
        assert_eq!(
            NO_PROJECT_FIX,
            "  cd into your app's folder (the one with package.json) and run it again."
        );
        assert_eq!(Error::RunLost.tail(), [RUN_LOST_FIX]);
        assert_eq!(
            RUN_LOST_FIX,
            "  A native build in progress still finishes and is cached on the Mac. Run the same command again."
        );
        // An agent error's tail is the agent's own lines, nothing added.
        let agent = Error::agent(500, None, vec!["build line".into()], None);
        assert_eq!(agent.tail(), ["build line"]);
    }

    #[test]
    fn connect_errors() {
        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        assert_eq!(
            Error::from_connect("mac", 7878, refused).to_string(),
            "Can't reach the Mac agent at mac:7878 (ECONNREFUSED). Is it running?"
        );
        let timed = io::Error::from(io::ErrorKind::TimedOut);
        assert!(Error::from_connect("mac", 1, timed)
            .to_string()
            .contains("(ETIMEDOUT)"));
        let other = io::Error::other("boom");
        assert!(matches!(Error::from_connect("mac", 1, other), Error::Io(_)));
    }
}
