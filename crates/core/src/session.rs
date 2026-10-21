//! The control connection (`/session`), kept open while a long-running command
//! or the window runs (`src/client/session.js`). Both sides send heartbeats, so a
//! lost connection is noticed within about 3 s.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{mpsc, watch};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::ws::{
    check_hello, connect_ws, pump, ConnectError, End, Hello, CLOSE_TAKEN_OVER, CLOSE_UNPAIRED,
    UNPAIRED_REASON,
};

/// How long to wait between attempts while the Mac is unreachable (`Reconnect::Immediately`).
const RETRY: Duration = Duration::from_millis(1000);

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
    /// It was online and the Mac stopped answering, or closed it with a code
    /// other than 4001 or 4003.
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
    /// - a 4001 close (this PC was unpaired on the Mac, or its token revoked):
    ///   its reason, or `ws::UNPAIRED_REASON` ("This PC was unpaired on the Mac.
    ///   Pair again: devbridge pair") if empty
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
        match self {
            SessionState::Connecting | SessionState::Online { .. } => None,
            SessionState::Offline(_) if was_online => {
                Some("Lost the connection to the Mac.".into())
            }
            SessionState::Offline(_) => Some(format!("Can't reach the Mac at {host}:{port}.")),
            SessionState::Refused(msg) => Some(msg.clone()),
        }
    }

    fn is_online(&self) -> bool {
        matches!(self, SessionState::Online { .. })
    }
}

/// An open control connection. Dropping it closes it.
pub struct Session {
    state: watch::Receiver<SessionState>,
    /// Set to true (or dropped) to stop the task.
    stop: Option<watch::Sender<bool>>,
    #[allow(dead_code)] // held for the session's lifetime, never joined
    task: tokio::task::JoinHandle<()>,
    /// Set by the task before it first reports Online.
    was_online: Arc<AtomicBool>,
}

impl Session {
    /// Starts connecting in the background on the current tokio runtime. The state
    /// starts as Connecting. With `Reconnect::Never`, the task ends at the first
    /// Offline or Refused.
    pub fn open(cfg: &Config, reconnect: Reconnect) -> Session {
        let (tx, state) = watch::channel(SessionState::Connecting);
        let (stop, stop_rx) = watch::channel(false);
        let was_online = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(run(
            cfg.clone(),
            reconnect,
            Reporter {
                tx,
                was_online: was_online.clone(),
            },
            stop_rx,
        ));
        Session {
            state,
            stop: Some(stop),
            task,
            was_online,
        }
    }

    /// Node's `holdSession`: opens with `Reconnect::Never` and resolves once online.
    /// If it goes Offline or Refused first, fails with the Node message
    /// ([`SessionState::node_message`]): `Error::Other` for offline
    /// ("Can't reach the Mac at h:p."), `Error::Refused` for refused.
    /// After that, use [`Session::lost`] to notice a loss.
    pub async fn hold(cfg: &Config) -> Result<Session> {
        let session = Session::open(cfg, Reconnect::Never);
        let mut rx = session.watch();
        loop {
            let state = rx.borrow_and_update().clone();
            match &state {
                SessionState::Online { .. } => return Ok(session),
                SessionState::Connecting => {}
                SessionState::Offline(_) => {
                    let msg = state.node_message(&cfg.host, cfg.port, false);
                    return Err(Error::Other(msg.unwrap_or_default()));
                }
                SessionState::Refused(msg) => return Err(Error::Refused(msg.clone())),
            }
            if rx.changed().await.is_err() {
                // The task ended without a final state (it can't, short of a panic).
                let msg =
                    SessionState::Offline(Offline::Lost).node_message(&cfg.host, cfg.port, false);
                return Err(Error::Other(msg.unwrap_or_default()));
            }
        }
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
        let mut rx = self.state.clone();
        loop {
            if self.stop.is_none() {
                return std::future::pending().await;
            }
            {
                let state = rx.borrow_and_update();
                let gone = matches!(*state, SessionState::Offline(_) | SessionState::Refused(_));
                if gone && self.was_online.load(Ordering::SeqCst) {
                    return state.clone();
                }
            }
            if rx.changed().await.is_err() {
                // The task is over and the last state was already looked at.
                return std::future::pending().await;
            }
        }
    }

    /// Closes the connection (a Close frame) and stops reconnecting. Idempotent;
    /// no state change is reported after it.
    pub fn close(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // The task sends the Close frame and ends by itself.
        self.close();
    }
}

/// Reports states to the watchers, skipping repeats (as the window suppresses
/// repeated offline messages).
struct Reporter {
    tx: watch::Sender<SessionState>,
    was_online: Arc<AtomicBool>,
}

impl Reporter {
    fn set(&self, next: SessionState) {
        if next.is_online() {
            self.was_online.store(true, Ordering::SeqCst);
        }
        self.tx.send_if_modified(|s| {
            if *s == next {
                false
            } else {
                *s = next;
                true
            }
        });
    }
}

/// Resolves once the session is asked to stop (or the Session is gone).
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// The Refused state for a 4001 close (unpaired on the Mac).
fn unpaired(reason: String) -> SessionState {
    SessionState::Refused(if reason.is_empty() {
        UNPAIRED_REASON.into()
    } else {
        reason
    })
}

fn paired_elsewhere(reason: String) -> SessionState {
    SessionState::Refused(if reason.is_empty() {
        "This Mac was paired with another PC.".into()
    } else {
        reason
    })
}

/// The session task: the window's `session_task` retry policy, reporting
/// through `report`, ending at once when `stop` fires.
async fn run(cfg: Config, reconnect: Reconnect, report: Reporter, mut stop: watch::Receiver<bool>) {
    loop {
        let connected = tokio::select! {
            biased;
            _ = stopped(&mut stop) => return,
            c = connect_ws(&cfg, "/session") => c,
        };
        match connected {
            Ok(mut ws) => {
                let hello = tokio::select! {
                    biased;
                    _ = stopped(&mut stop) => {
                        let _ = ws.close(None).await;
                        return;
                    }
                    h = check_hello(&mut ws) => h,
                };
                let ended = match hello {
                    Hello::Mismatch(msg) => {
                        let _ = ws.close(None).await;
                        report.set(SessionState::Refused(msg));
                        return;
                    }
                    Hello::Closed(code, reason) => End::Closed(code, reason),
                    Hello::Compatible { version, protocol } => {
                        report.set(SessionState::Online { version, protocol });
                        // Dropping `out_tx` makes pump send a Close frame and stop.
                        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
                        let stopper = async {
                            stopped(&mut stop).await;
                            drop(out_tx);
                            std::future::pending::<()>().await
                        };
                        tokio::select! {
                            end = pump(ws, Some(&mut out_rx), |_| {}) => end,
                            _ = stopper => unreachable!("the stopper never finishes"),
                        }
                    }
                };
                match ended {
                    End::Stopped => return,
                    End::Closed(CLOSE_TAKEN_OVER, reason) => {
                        report.set(paired_elsewhere(reason));
                        return;
                    }
                    End::Closed(CLOSE_UNPAIRED, reason) => {
                        report.set(unpaired(reason));
                        return;
                    }
                    End::Closed(..) | End::Lost => {
                        report.set(SessionState::Offline(Offline::Lost));
                        if reconnect == Reconnect::Never {
                            return;
                        }
                        // Try again straight away.
                        continue;
                    }
                }
            }
            Err(ConnectError::Refused(msg)) | Err(ConnectError::Other(msg)) => {
                report.set(SessionState::Refused(msg));
                return;
            }
            Err(ConnectError::Unreachable(detail)) => {
                report.set(SessionState::Offline(Offline::Unreachable(detail)));
                if reconnect == Reconnect::Never {
                    return;
                }
            }
        }
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => return,
            _ = tokio::time::sleep(RETRY) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_messages() {
        let lost = SessionState::Offline(Offline::Lost);
        assert_eq!(
            lost.node_message("10.0.0.5", 7878, true).unwrap(),
            "Lost the connection to the Mac."
        );
        assert_eq!(
            SessionState::Offline(Offline::Unreachable("x".into()))
                .node_message("10.0.0.5", 7878, false)
                .unwrap(),
            "Can't reach the Mac at 10.0.0.5:7878."
        );
        assert_eq!(
            SessionState::Refused("This Mac was paired with B".into())
                .node_message("h", 1, true)
                .unwrap(),
            "This Mac was paired with B"
        );
        assert_eq!(SessionState::Connecting.node_message("h", 1, false), None);
        let online = SessionState::Online {
            version: None,
            protocol: 0,
        };
        assert_eq!(online.node_message("h", 1, true), None);
        assert_eq!(
            paired_elsewhere(String::new()),
            SessionState::Refused("This Mac was paired with another PC.".into())
        );
        assert_eq!(
            unpaired(String::new()),
            SessionState::Refused(
                "This PC was unpaired on the Mac. Pair again: devbridge pair".into()
            )
        );
        assert_eq!(
            unpaired("Unpaired by the Mac.".into()),
            SessionState::Refused("Unpaired by the Mac.".into())
        );
    }
}
