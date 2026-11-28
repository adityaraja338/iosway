//! WebSockets to the agent (`/session` and `/live`), moved from the window's
//! `desktop/src/net.rs` with the same behaviour and messages.

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::WebSocketStream;

pub use tokio_tungstenite::tungstenite::Message;

use crate::config::Config;
use crate::types::Health;
use crate::version::protocol_problem;

/// Ping every second...
pub const HEARTBEAT: Duration = Duration::from_millis(1000);
/// ...and give up after 20 s without hearing anything (`HEARTBEAT_TIMEOUT_MS` in
/// common.js): a Mac short on memory can freeze for seconds while it swaps.
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(20_000);
/// Test-only: overrides [`HEARTBEAT_TIMEOUT`] in milliseconds (the agent reads it too).
pub const HEARTBEAT_TIMEOUT_ENV: &str = "SIMCAST_HEARTBEAT_TIMEOUT_MS";

fn heartbeat_timeout() -> Duration {
    std::env::var(HEARTBEAT_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map_or(HEARTBEAT_TIMEOUT, Duration::from_millis)
}

/// For the TCP connect, the WebSocket handshake and the hello.
pub const CONNECT_TIMEOUT: Duration = Duration::from_millis(3000);

/// "The Mac runs an older simcast agent. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/simcast/releases/latest/download/install-host.sh | bash"
/// (a 404 on the upgrade: an agent from before WebSockets).
pub const OLDER_AGENT: &str = "The Mac runs an older simcast agent. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/simcast/releases/latest/download/install-host.sh | bash";

/// Close code: this PC was unpaired on the Mac, or its token was revoked. Final:
/// stop and show the reason (default [`UNPAIRED_REASON`]).
pub const CLOSE_UNPAIRED: u16 = 4001;
/// Close code: another PC took the Mac over. Final.
pub const CLOSE_TAKEN_OVER: u16 = 4003;
/// Close code on `/tunnel` only: replaced by a newer `/tunnel` from the same PC.
/// The helper that held it exits.
pub const CLOSE_REPLACED: u16 = 4009;
/// Close code: the agent is stopping. Reconnect.
pub const CLOSE_GOING_AWAY: u16 = 1001;

/// The reason shown for [`CLOSE_UNPAIRED`] when the close frame has none.
pub const UNPAIRED_REASON: &str = "This PC was unpaired on the Mac. Pair again: simcast pair";

const NO_ANSWER: &str = "no answer; is the Mac awake and on this network?";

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
    /// 401 or 403 on the upgrade: the `x-simcast-error` header, percent-decoded
    /// ([`decode`]), else "The Mac answered HTTP {status}."
    Refused(String),
    /// 404: [`OLDER_AGENT`]; any other status: the header or "The Mac answered HTTP {status}.";
    /// a bad URL or header value: its error text.
    Other(String),
}

/// Opens `ws://host:port<path>` with the config's headers: TCP connect (3 s,
/// nodelay), then the handshake (3 s).
pub async fn connect_ws(cfg: &Config, path: &str) -> Result<Ws, ConnectError> {
    use tokio_tungstenite::tungstenite::Error as WsError;

    let mut req = cfg
        .ws_url(path)
        .into_client_request()
        .map_err(|e| ConnectError::Other(e.to_string()))?;
    for (k, v) in cfg.headers() {
        let v = HeaderValue::from_str(&v).map_err(|e| ConnectError::Other(e.to_string()))?;
        req.headers_mut().insert(k, v);
    }
    let connect = TcpStream::connect((cfg.host.as_str(), cfg.port));
    let tcp = match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Err(_) => return Err(ConnectError::Unreachable(NO_ANSWER.into())),
        Ok(Err(e)) => {
            let why = match e.kind() {
                std::io::ErrorKind::ConnectionRefused => "the agent isn't running".to_string(),
                std::io::ErrorKind::TimedOut => NO_ANSWER.to_string(),
                _ => e.to_string(),
            };
            return Err(ConnectError::Unreachable(why));
        }
        Ok(Ok(tcp)) => tcp,
    };
    let _ = tcp.set_nodelay(true);
    match tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::client_async(req, tcp)).await {
        Err(_) => Err(ConnectError::Unreachable("no answer".into())),
        Ok(Ok((ws, _))) => Ok(ws),
        Ok(Err(WsError::Http(resp))) => {
            let status = resp.status().as_u16();
            let msg = resp
                .headers()
                .get("x-simcast-error")
                .and_then(|v| v.to_str().ok())
                .map(decode)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| format!("The Mac answered HTTP {status}."));
            match status {
                401 | 403 => Err(ConnectError::Refused(msg)),
                404 => Err(ConnectError::Other(OLDER_AGENT.into())),
                _ => Err(ConnectError::Other(msg)),
            }
        }
        Ok(Err(e)) => Err(ConnectError::Unreachable(e.to_string())),
    }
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

fn close_parts(frame: Option<CloseFrame<'_>>) -> (u16, String) {
    frame
        .map(|f| (u16::from(f.code), f.reason.to_string()))
        .unwrap_or((1005, String::new()))
}

/// Pumps a WebSocket: heartbeats (ping every second, checked four times a
/// second, [`End::Lost`] after [`HEARTBEAT_TIMEOUT`] of silence; any incoming
/// message counts as life), outgoing text from `out`, and incoming messages to `on_message`.
pub async fn pump(
    ws: Ws,
    mut out: Option<&mut UnboundedReceiver<String>>,
    mut on_message: impl FnMut(Message),
) -> End {
    let (mut sink, mut stream) = ws.split();
    // Checked four times a second so a silent drop is noticed close to the timeout.
    let mut tick = tokio::time::interval(HEARTBEAT / 4);
    let timeout = heartbeat_timeout();
    let mut last_seen = Instant::now();
    let mut last_ping = Instant::now();
    loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = close_parts(frame);
                    return End::Closed(code, reason);
                }
                Some(Ok(m)) => {
                    last_seen = Instant::now();
                    on_message(m);
                }
                Some(Err(_)) | None => return End::Lost,
            },
            o = async {
                match out.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => match o {
                Some(text) => {
                    if sink.send(Message::Text(text)).await.is_err() {
                        return End::Lost;
                    }
                }
                None => {
                    let _ = sink.send(Message::Close(None)).await;
                    return End::Stopped;
                }
            },
            _ = tick.tick() => {
                if last_seen.elapsed() > timeout {
                    return End::Lost;
                }
                if last_ping.elapsed() >= HEARTBEAT {
                    last_ping = Instant::now();
                    if sink.send(Message::Ping(Vec::new())).await.is_err() {
                        return End::Lost;
                    }
                }
            }
        }
    }
}

/// The agent's first `/session` message.
#[derive(Clone, Debug, PartialEq)]
pub enum Hello {
    /// A hello whose protocol is in `[MIN_AGENT_PROTOCOL, PROTOCOL]`. Also when
    /// the first message isn't a hello, or nothing comes within 3 s (`version`
    /// None, `protocol` 0): that says nothing about the agent's protocol (every
    /// agent that has these endpoints says hello first, and the CLI has
    /// already checked `/health`), so it isn't refused; anything wrong is left
    /// for `pump` to notice. A hello *without* `protocol` is different: it is
    /// an agent from before versioning (protocol 0, dropped in 0.7), so a
    /// [`Hello::Mismatch`] with `version::mac_too_old`.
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
    let unknown = Hello::Compatible {
        version: None,
        protocol: 0,
    };
    let first = tokio::time::timeout(CONNECT_TIMEOUT, async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    return Ok(serde_json::from_str::<Value>(&text).ok())
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(frame))) => return Err(close_parts(frame)),
                _ => return Ok(None),
            }
        }
    })
    .await;
    let first = match first {
        Ok(Ok(Some(first))) => first,
        Ok(Err((code, reason))) => return Hello::Closed(code, reason),
        _ => return unknown,
    };
    if first["t"] != "hello" {
        return unknown;
    }
    let health = Health {
        ok: true,
        version: first["version"].as_str().map(str::to_string),
        protocol: first.get("protocol").cloned(),
        ..Health::default()
    };
    match protocol_problem(&health) {
        Some(problem) => Hello::Mismatch(problem),
        None => Hello::Compatible {
            protocol: crate::version::agent_protocol(&health),
            version: health.version,
        },
    }
}

/// Percent-encodes everything except `A-Za-z0-9-_.~` (as the window does for
/// `?device=`), e.g. "iPhone 17 Pro" → "iPhone%2017%20Pro".
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decodes (lossy UTF-8), leaving bad escapes as they are:
/// "100%" stays "100%". For the `x-simcast-error` header.
pub fn decode(s: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(hi << 4 | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_coding() {
        assert_eq!(encode("iPhone 17 Pro"), "iPhone%2017%20Pro");
        assert_eq!(encode("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(encode("x/y?z&=+!'()*"), "x%2Fy%3Fz%26%3D%2B%21%27%28%29%2A");
        assert_eq!(encode("Café"), "Caf%C3%A9");
        assert_eq!(
            decode("This%20Mac%20is%20paired%20with%20DESKTOP-1."),
            "This Mac is paired with DESKTOP-1."
        );
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("100%2"), "100%2");
        assert_eq!(decode("%zz%41"), "%zzA");
        assert_eq!(decode("%41"), "A");
        assert_eq!(decode("Caf%C3%A9"), "Café");
        assert_eq!(decode("bad%FF"), "bad\u{FFFD}");
        assert_eq!(decode(&encode("Ünïcødé 😀 & co")), "Ünïcødé 😀 & co");
        assert_eq!(decode(""), "");
    }
}
