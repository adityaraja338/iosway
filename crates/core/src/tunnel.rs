//! The PC's side of the tunnel (docs/protocol.md, "Tunnel"): Metro and
//! `devbridge reverse` ports reach `localhost` on the Mac without the Mac ever
//! connecting to the PC.
//!
//! - **Control:** one `/tunnel` WebSocket per PC ([`Tunnel`]). The agent says
//!   `hello`, the PC sends its wanted [`PortSpec`]s (`ports`), the agent
//!   answers with their [`PortStatus`] (`ports`) and, for each TCP connection
//!   accepted on the Mac's loopback, `open`.
//! - **Data:** for each `open`, the PC connects to `127.0.0.1:pcPort` (then
//!   `[::1]:pcPort`) and opens `GET /tunnel/data?id=<id>` with
//!   `Upgrade: devbridge-tcp` ([`connect_data`]) at the same time, then copies
//!   bytes both ways ([`serve_one`]). If the local port doesn't answer, the PC
//!   sends `refused`.
//! - Only ports in the PC's own allowlist (`tunnel.json`) are ever connected
//!   to, and only on loopback: an agent can't make the PC connect anywhere else.

use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::config::Config;
use crate::error::Result;

pub use crate::types::PortStatus;

/// The control WebSocket's path.
pub const CONTROL_PATH: &str = "/tunnel";
/// The data upgrade's path (`?id=<id>` follows).
pub const DATA_PATH: &str = "/tunnel/data";
/// The `Upgrade` token of a data stream.
pub const DATA_UPGRADE: &str = "devbridge-tcp";
/// At most this many ports for each PC.
pub const MAX_PORTS: usize = 16;
/// The response header of a data upgrade is read up to `\r\n\r\n`, at most this much.
pub const MAX_RESPONSE_HEADER: usize = 8 * 1024;
/// The local connect to `pcPort` (each of 127.0.0.1 and ::1).
pub const LOCAL_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
/// Reconnect this long after the control connection is lost.
pub const RECONNECT_DELAY: std::time::Duration = std::time::Duration::from_secs(1);
/// Buffer sizes of `copy_bidirectional_with_sizes`, each way.
pub const COPY_BUFFER: usize = 64 * 1024;

/// What a port is for, which `devbridge tunnel` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortName {
    /// The Metro port of `devbridge run ios`.
    Metro,
    /// A port from `devbridge reverse`.
    Reverse,
}

/// A port the PC wants on the Mac (`tunnel.json` and the PC's `ports` message):
/// `localhost:<port>` on the Mac reaches `localhost:<pc_port>` on this PC. The
/// Mac port equals `port` (plus the test-only offset); `pc_port` differs from
/// `port` only with `reverse <port>:<pc-port>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortSpec {
    pub port: u16,
    pub pc_port: u16,
    pub name: PortName,
}

/// The agent's `open`: a connection was accepted on `127.0.0.1:<port>` (or
/// `[::1]`) on the Mac and waits, paused, for the data stream with this `id`
/// (16 random bytes, base64url) for up to 5 s.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenStream {
    pub id: String,
    /// The Mac port it arrived on.
    pub port: u16,
    /// The PC port it is for.
    pub pc_port: u16,
}

/// Agent → PC on `/tunnel` (JSON text, tagged by `t`). Unknown `t` values
/// should be ignored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum AgentMessage {
    /// First message: `{ t: "hello", version, protocol }` (checked with `ws::check_hello`).
    Hello {
        #[serde(default)]
        version: Option<String>,
        #[serde(default)]
        protocol: Option<Value>,
    },
    /// The state of every port of this PC, after each change.
    Ports { ports: Vec<PortStatus> },
    /// A connection to serve.
    Open(OpenStream),
    /// A message from the PC was bad.
    Error { msg: String },
}

/// PC → agent on `/tunnel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum PcMessage {
    /// The whole wanted set, after the hello and after every change. The agent
    /// opens new ports and closes removed ones (open connections keep going).
    Ports { ports: Vec<PortSpec> },
    /// The local port for `id` didn't answer; the agent resets the Mac's socket.
    Refused { id: String, msg: String },
}

/// The tunnel as [`Tunnel::watch`] reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum TunnelState {
    /// Connecting (first time or again after a loss).
    Connecting,
    /// The control connection is up; the agent's last `ports`.
    Online { ports: Vec<PortStatus> },
    /// Lost or unreachable; retrying after [`RECONNECT_DELAY`]. Why, for the
    /// helper's state file.
    Offline(String),
    /// Final: 401/403 on the upgrade, a close with 4001, 4003 or 4009, or a
    /// protocol mismatch. The task has stopped; the reason is shown as is.
    Refused(String),
}

/// The control connection, kept up by a background task.
#[derive(Debug)]
pub struct Tunnel {
    state: watch::Receiver<TunnelState>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Tunnel {
    /// Starts the task. Before each attempt it calls `load_cfg` (the helper
    /// reloads config.json, so a rotated token or a moved Mac is picked up),
    /// connects with `ws::connect_ws(cfg, "/tunnel")`, checks the hello
    /// (`ws::check_hello`), sends `ports` (and again whenever `ports` changes),
    /// and runs `ws::pump` with an `out` channel; each `open` is served by
    /// [`serve_one`] on its own task, and clones of the `out` sender carry the
    /// `refused` messages. After a loss it waits [`RECONNECT_DELAY`] and tries
    /// again; it stops for good on [`TunnelState::Refused`] or [`Tunnel::stop`].
    /// A `load_cfg` error is `Offline` (and retried).
    pub fn start(
        load_cfg: impl Fn() -> Result<Config> + Send + 'static,
        ports: watch::Receiver<Vec<PortSpec>>,
    ) -> Tunnel {
        let _ = (load_cfg, ports);
        todo!("W4")
    }

    /// The current state.
    pub fn state(&self) -> TunnelState {
        self.state.borrow().clone()
    }

    /// Every state change.
    pub fn watch(&self) -> watch::Receiver<TunnelState> {
        self.state.clone()
    }

    /// Closes the control connection (a Close frame) and ends the task. Data
    /// streams already open keep going until either side closes them.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Opens a data stream for `id`: a new TCP connection to the agent (nodelay),
/// `GET /tunnel/data?id=<id>` with `Connection: Upgrade`, `Upgrade:
/// devbridge-tcp` and the config's 4 headers, then reads the response up to
/// `\r\n\r\n` (at most [`MAX_RESPONSE_HEADER`]). Ok on `101`: the socket and
/// any bytes that came after the header (write them to the local socket first,
/// so none are lost). Any other status (404/410 for an unknown or expired id,
/// 401/403) is an error whose text has the status.
pub async fn connect_data(cfg: &Config, id: &str) -> io::Result<(TcpStream, Vec<u8>)> {
    let _ = (cfg, id);
    todo!("W4")
}

/// Serves one `open`: refuses ports that aren't in `allow` (by `pc_port`),
/// connects to `127.0.0.1:pc_port` then `[::1]:pc_port`
/// ([`LOCAL_CONNECT_TIMEOUT`] each) at the same time as [`connect_data`], and if
/// either fails cleans up both. Then nodelay on both sockets and
/// `copy_bidirectional_with_sizes(COPY_BUFFER, COPY_BUFFER)`: a FIN on one side
/// is a shutdown on the other (half-close kept), an error or reset on one side
/// resets the other (linger 0, then drop).
///
/// `Err(msg)` when the local port didn't answer or isn't allowed: the caller
/// sends `{ t: "refused", id, msg }`. Errors after the streams were joined are
/// not reported.
pub async fn serve_one(
    cfg: &Config,
    open: &OpenStream,
    allow: &[PortSpec],
) -> std::result::Result<(), String> {
    let _ = (cfg, open, allow);
    todo!("W4")
}
