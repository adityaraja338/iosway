//! WebSockets to the agent (`/session` and `/live`), moved from the window's
//! `desktop/src/net.rs` with the same behaviour and messages.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::WebSocketStream;

pub use tokio_tungstenite::tungstenite::Message;

use crate::config::Config;

/// Ping every second...
pub const HEARTBEAT: Duration = Duration::from_millis(1000);
/// ...and give up after 3 s without hearing anything (`HEARTBEAT_TIMEOUT_MS` in common.js).
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(3000);
/// For the TCP connect, the WebSocket handshake and the hello.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(3000);

/// "The Mac runs an older devbridge agent. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent"
/// (a 404 on the upgrade: an agent from before WebSockets).
pub const OLDER_AGENT: &str = "The Mac runs an older devbridge agent. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent";

pub type Ws = WebSocketStream<TcpStream>;

/// Why [`connect_ws`] failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectError {
    /// Nothing answered. The detail, as the window words it:
    /// - connect timeout or `TimedOut`: "no answer; is the Mac awake and on this network?"
    /// - `ConnectionRefused`: "the agent isn't running"
    /// - handshake timeout: "no answer"
    /// - anything else: the error's text
    Unreachable(String),
    /// 401 or 403 on the upgrade: the `x-devbridge-error` header, percent-decoded
    /// ([`decode`]), else "The Mac answered HTTP {status}."
    Refused(String),
    /// 404: [`OLDER_AGENT`]; any other status: the header or "The Mac answered HTTP {status}.";
    /// a bad URL or header value: its error text.
    Other(String),
}

/// Opens `ws://host:port<path>` with the config's headers: TCP connect (3 s,
/// nodelay), then the handshake (3 s).
pub async fn connect_ws(cfg: &Config, path: &str) -> Result<Ws, ConnectError> {
    todo!()
}

/// How [`pump`] ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The agent closed it, with this code and reason (1005 and "" without a frame).
    Closed(u16, String),
    /// A read or write failed, or 3 s passed without a sign of life.
    Lost,
    /// `out` was closed by us: a Close frame was sent.
    Stopped,
}

/// Pumps a WebSocket: heartbeats (ping every second, checked four times a
/// second, [`End::Lost`] after 3 s of silence; any incoming message counts as
/// life), outgoing text from `out`, and incoming messages to `on_message`.
pub async fn pump(
    ws: Ws,
    out: Option<&mut UnboundedReceiver<String>>,
    on_message: impl FnMut(Message),
) -> End {
    todo!()
}

/// The agent's first `/session` message.
#[derive(Clone, Debug, PartialEq)]
pub enum Hello {
    /// Same protocol, or 0 (an agent from before versioning, used for what it
    /// supports). Also when the first message isn't a hello or doesn't come within
    /// 3 s (`version` None, `protocol` 0): anything wrong is left for `pump` to notice.
    Compatible {
        version: Option<String>,
        protocol: i64,
    },
    /// Why this client can't work with the agent: `version::protocol_problem`.
    Mismatch(String),
    /// The agent closed the session before saying hello (4003: paired with another PC).
    Closed(u16, String),
}

/// Reads the hello (`{ t: "hello", version, protocol }`), skipping pings and pongs.
pub async fn check_hello(ws: &mut Ws) -> Hello {
    todo!()
}

/// Percent-encodes everything except `A-Za-z0-9-_.~` (as the window does for
/// `?device=`), e.g. "iPhone 17 Pro" → "iPhone%2017%20Pro".
pub fn encode(s: &str) -> String {
    todo!()
}

/// Percent-decodes (lossy UTF-8), leaving bad escapes as they are:
/// "100%" stays "100%". For the `x-devbridge-error` header.
pub fn decode(s: &str) -> String {
    todo!()
}
