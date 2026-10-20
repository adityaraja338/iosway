//! The control connection (`/session`), kept open while a long-running command
//! or the window runs (`src/client/session.js`). Both sides send heartbeats, so a
//! lost connection is noticed within about 3 s.

use serde::Serialize;
use tokio::sync::watch;

use crate::config::Config;
use crate::error::Result;

/// What to do when the connection drops or can't be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reconnect {
    /// Stay offline (the CLI).
    Never,
    /// Retry right away after a loss, then every second while unreachable (the window).
    Immediately,
}

/// Why the session is offline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Offline {
    /// It was online and the Mac stopped answering, or closed it with a code other than 4003.
    Lost,
    /// It couldn't connect; the detail is `ws::ConnectError::Unreachable`'s.
    Unreachable(String),
}

/// The session's state. Each consumer words it itself; Node's wording is in
/// [`SessionState::node_message`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum SessionState {
    Connecting,
    /// Connected and the hello was compatible (`version` None, `protocol` 0 for an
    /// agent from before versioning).
    Online {
        version: Option<String>,
        protocol: i64,
    },
    Offline(Offline),
    /// The Mac won't talk to this PC; final, no retries. The message is:
    /// - a 401/403 on the upgrade: the `x-devbridge-error` text
    /// - a 404: `ws::OLDER_AGENT`
    /// - a hello with another protocol: `version::protocol_problem`
    /// - a 4003 close: its reason, or "This Mac was paired with another PC." if empty
    Refused(String),
}

impl SessionState {
    /// The message Node's `openSession` gives for this state, or None for
    /// Connecting and Online:
    /// - Offline after being online: "Lost the connection to the Mac."
    /// - Offline before: "Can't reach the Mac at {host}:{port}."
    /// - Refused: its message
    ///
    /// `was_online` says whether the session had been online.
    pub fn node_message(&self, host: &str, port: u16, was_online: bool) -> Option<String> {
        todo!()
    }
}

/// An open control connection. Dropping it closes it.
pub struct Session {
    state: watch::Receiver<SessionState>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl Session {
    /// Starts connecting in the background on the current tokio runtime. The state
    /// starts as Connecting. With `Reconnect::Never`, the task ends at the first
    /// Offline or Refused.
    pub fn open(cfg: &Config, reconnect: Reconnect) -> Session {
        todo!()
    }

    /// Node's `holdSession`: opens with `Reconnect::Never` and resolves once online.
    /// If it goes Offline or Refused first, fails with the Node message
    /// ([`SessionState::node_message`]): `Error::Other` for offline
    /// ("Can't reach the Mac at h:p."), `Error::Refused` for refused.
    /// After that, use [`Session::lost`] to notice a loss.
    pub async fn hold(cfg: &Config) -> Result<Session> {
        todo!()
    }

    /// The current state.
    pub fn state(&self) -> SessionState {
        self.state.borrow().clone()
    }

    /// A receiver that sees every state change.
    pub fn watch(&self) -> watch::Receiver<SessionState> {
        self.state.clone()
    }

    /// Resolves when the session stops being Online after having been online
    /// (Offline or Refused), with that state; pending forever while online and
    /// after `close`. For `tokio::select!` against the command's own work. The
    /// CLI prints red "\n✗ {node_message}" and its dim hint, then exits 1.
    pub async fn lost(&self) -> SessionState {
        todo!()
    }

    /// Closes the connection (a Close frame) and stops reconnecting. Idempotent;
    /// no state change is reported after it.
    pub fn close(&mut self) {
        todo!()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}
