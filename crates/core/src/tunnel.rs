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
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};

use crate::client::encode_uri_component;
use crate::config::Config;
use crate::error::Result;
use crate::ws::{
    check_hello, connect_ws, pump, ConnectError, End, Hello, Message, CLOSE_GOING_AWAY,
    CLOSE_REPLACED, CLOSE_TAKEN_OVER, CLOSE_UNPAIRED, UNPAIRED_REASON,
};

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
pub const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Reconnect this long after the control connection is lost.
pub const RECONNECT_DELAY: Duration = Duration::from_secs(1);
/// Buffer sizes of `copy_bidirectional_with_sizes`, each way.
pub const COPY_BUFFER: usize = 64 * 1024;
/// [`connect_data`]: the TCP connect to the agent, and then its answer, each.
/// Within the agent's 5 s wait for the stream.
pub const DATA_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// The reason shown for a 4003 close without one.
pub const TAKEN_OVER_REASON: &str = "This Mac was paired with another PC.";
/// The reason shown for a 4009 close without one.
pub const REPLACED_REASON: &str = "Another tunnel from this PC replaced this one.";
/// [`TunnelState::Offline`] after the control connection was lost.
pub const LOST: &str = "Lost the connection to the Mac.";
/// [`TunnelState::Offline`] after a 1001 close.
pub const AGENT_STOPPED: &str = "The agent on the Mac stopped.";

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

impl PcMessage {
    /// The JSON text sent on `/tunnel`.
    pub fn to_text(&self) -> String {
        serde_json::to_string(self).expect("a PcMessage serializes")
    }
}

/// The tunnel as [`Tunnel::watch`] reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum TunnelState {
    /// Connecting (first time or again after a loss).
    Connecting,
    /// The control connection is up; the agent's last `ports` (empty until the
    /// agent's first `ports`).
    Online { ports: Vec<PortStatus> },
    /// Lost or unreachable; retrying after [`RECONNECT_DELAY`]. Why, for the
    /// helper's state file: [`LOST`], [`AGENT_STOPPED`], "Can't reach the Mac
    /// at {host}:{port} ({detail})." or a `load_cfg` error's text.
    Offline(String),
    /// Final: 401/403 on the upgrade (the `x-devbridge-error` text), a 404 on
    /// it (`ws::OLDER_AGENT`), a close with 4001 ([`UNPAIRED_REASON`] when it
    /// has no reason), 4003 ([`TAKEN_OVER_REASON`]) or 4009
    /// ([`REPLACED_REASON`]), or a protocol mismatch in the hello
    /// (`version::protocol_problem`). The task has stopped; the reason is shown
    /// as is.
    Refused(String),
}

impl TunnelState {
    /// "connecting", "online", "offline" or "refused", for `tunnel-state.json`.
    pub fn name(&self) -> &'static str {
        match self {
            TunnelState::Connecting => "connecting",
            TunnelState::Online { .. } => "online",
            TunnelState::Offline(_) => "offline",
            TunnelState::Refused(_) => "refused",
        }
    }

    /// The reason of Offline and Refused, else None.
    pub fn detail(&self) -> Option<&str> {
        match self {
            TunnelState::Offline(why) | TunnelState::Refused(why) => Some(why),
            _ => None,
        }
    }
}

/// The control connection, kept up by a background task.
#[derive(Debug)]
pub struct Tunnel {
    state: watch::Receiver<TunnelState>,
    /// Set to true (or dropped) to stop the task.
    stop: Option<watch::Sender<bool>>,
}

impl Tunnel {
    /// Starts the task on the current tokio runtime. Before each attempt it
    /// calls `load_cfg` (the helper reloads config.json, so a rotated token or
    /// a moved Mac is picked up), connects with `ws::connect_ws(cfg, "/tunnel")`,
    /// checks the hello (`ws::check_hello`), sends `ports` (and again whenever
    /// `ports` changes), and runs `ws::pump` with an `out` channel; each `open`
    /// is served by [`serve_one`] on its own task, with the ports wanted at that
    /// moment as the allowlist, and a failed local connect is answered with
    /// `refused`. After a loss it waits [`RECONNECT_DELAY`] and tries again; it
    /// stops for good on [`TunnelState::Refused`] or [`Tunnel::stop`]. A
    /// `load_cfg` error is `Offline` (and retried).
    pub fn start(
        load_cfg: impl Fn() -> Result<Config> + Send + 'static,
        ports: watch::Receiver<Vec<PortSpec>>,
    ) -> Tunnel {
        let (tx, state) = watch::channel(TunnelState::Connecting);
        let (stop, stop_rx) = watch::channel(false);
        tokio::spawn(run(load_cfg, ports, tx, stop_rx));
        Tunnel {
            state,
            stop: Some(stop),
        }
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
    /// Idempotent; no state change is reported after it.
    pub fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sets the state, skipping repeats.
fn set(tx: &watch::Sender<TunnelState>, next: TunnelState) {
    tx.send_if_modified(|s| {
        if *s == next {
            false
        } else {
            *s = next;
            true
        }
    });
}

/// Resolves once the tunnel is asked to stop (or the Tunnel is gone).
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// How one connection attempt ended.
enum Next {
    Stop,
    Retry(String),
    Refused(String),
}

fn or_default(reason: String, default: &str) -> String {
    if reason.is_empty() {
        default.to_string()
    } else {
        reason
    }
}

fn after(end: End) -> Next {
    match end {
        End::Stopped => Next::Stop,
        End::Closed(CLOSE_UNPAIRED, r) => Next::Refused(or_default(r, UNPAIRED_REASON)),
        End::Closed(CLOSE_TAKEN_OVER, r) => Next::Refused(or_default(r, TAKEN_OVER_REASON)),
        End::Closed(CLOSE_REPLACED, r) => Next::Refused(or_default(r, REPLACED_REASON)),
        End::Closed(CLOSE_GOING_AWAY, _) => Next::Retry(AGENT_STOPPED.into()),
        End::Closed(..) | End::Lost => Next::Retry(LOST.into()),
    }
}

async fn run(
    load_cfg: impl Fn() -> Result<Config>,
    mut ports: watch::Receiver<Vec<PortSpec>>,
    tx: watch::Sender<TunnelState>,
    mut stop: watch::Receiver<bool>,
) {
    loop {
        if *stop.borrow() {
            return;
        }
        set(&tx, TunnelState::Connecting);
        let next = match load_cfg() {
            Ok(cfg) => connect_once(&cfg, &mut ports, &mut stop, &tx).await,
            Err(e) => Next::Retry(e.to_string()),
        };
        match next {
            Next::Stop => return,
            Next::Refused(why) => {
                set(&tx, TunnelState::Refused(why));
                return;
            }
            Next::Retry(why) => set(&tx, TunnelState::Offline(why)),
        }
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => return,
            _ = tokio::time::sleep(RECONNECT_DELAY) => {}
        }
    }
}

/// One control connection, from the connect to its end.
async fn connect_once(
    cfg: &Config,
    ports: &mut watch::Receiver<Vec<PortSpec>>,
    stop: &mut watch::Receiver<bool>,
    tx: &watch::Sender<TunnelState>,
) -> Next {
    let connected = tokio::select! {
        biased;
        _ = stopped(stop) => return Next::Stop,
        c = connect_ws(cfg, CONTROL_PATH) => c,
    };
    let mut ws = match connected {
        Ok(ws) => ws,
        Err(ConnectError::Refused(why) | ConnectError::Other(why)) => return Next::Refused(why),
        Err(ConnectError::Unreachable(detail)) => {
            return Next::Retry(format!(
                "Can't reach the Mac at {}:{} ({detail}).",
                cfg.host, cfg.port
            ))
        }
    };
    let hello = tokio::select! {
        biased;
        _ = stopped(stop) => {
            let _ = ws.close(None).await;
            return Next::Stop;
        }
        h = check_hello(&mut ws) => h,
    };
    match hello {
        Hello::Mismatch(why) => {
            let _ = ws.close(None).await;
            return Next::Refused(why);
        }
        Hello::Closed(code, reason) => return after(End::Closed(code, reason)),
        Hello::Compatible { .. } => {}
    }
    set(tx, TunnelState::Online { ports: Vec::new() });

    // `out` goes to the agent. Only `forward` holds its sender, so dropping it
    // (on stop) makes pump send a Close frame and end.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let (refused_tx, mut refused_rx) = mpsc::unbounded_channel::<String>();
    let wanted = PcMessage::Ports {
        ports: ports.borrow_and_update().clone(),
    };
    let _ = out_tx.send(wanted.to_text());

    let allow = ports.clone();
    let on_message = |m: Message| {
        let Message::Text(text) = m else { return };
        // Unknown `t` values and malformed messages are ignored.
        match serde_json::from_str::<AgentMessage>(&text) {
            Ok(AgentMessage::Ports { ports }) => set(tx, TunnelState::Online { ports }),
            Ok(AgentMessage::Open(open)) => {
                let allow = allow.borrow().clone();
                let cfg = cfg.clone();
                let refused = refused_tx.clone();
                tokio::spawn(async move {
                    if let Err(msg) = serve_one(&cfg, &open, &allow).await {
                        let id = open.id;
                        let _ = refused.send(PcMessage::Refused { id, msg }.to_text());
                    }
                });
            }
            Ok(AgentMessage::Hello { .. } | AgentMessage::Error { .. }) | Err(_) => {}
        }
    };

    let forward = async move {
        let mut ports_open = true;
        loop {
            tokio::select! {
                _ = stopped(stop) => break,
                changed = ports.changed(), if ports_open => match changed {
                    Ok(()) => {
                        let wanted = PcMessage::Ports { ports: ports.borrow_and_update().clone() };
                        let _ = out_tx.send(wanted.to_text());
                    }
                    // The CLI dropped its sender: the ports stay as they are.
                    Err(_) => ports_open = false,
                },
                Some(refused) = refused_rx.recv() => {
                    let _ = out_tx.send(refused);
                }
            }
        }
        drop(out_tx);
        std::future::pending::<()>().await
    };

    let end = tokio::select! {
        end = pump(ws, Some(&mut out_rx), on_message) => end,
        _ = forward => unreachable!("forward never finishes"),
    };
    after(end)
}

/// The `Host` header value for `host:port` (an IPv6 address in brackets).
fn host_header(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn find(buf: &[u8], needle: &[u8]) -> Option<usize> {
    buf.windows(needle.len()).position(|w| w == needle)
}

/// The data upgrade's request, with the config's 4 headers. A header value with
/// a line break (a hand-edited config) is refused rather than sent.
fn data_request(cfg: &Config, id: &str) -> io::Result<String> {
    let mut req = format!(
        "GET {DATA_PATH}?id={} HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: {DATA_UPGRADE}\r\n",
        encode_uri_component(id),
        host_header(&cfg.host, cfg.port)
    );
    for (name, value) in cfg.headers() {
        if value.contains(['\r', '\n']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("The {name} header has a line break in it; check config.json."),
            ));
        }
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    req.push_str("\r\n");
    Ok(req)
}

/// Reads an HTTP response head (up to `\r\n\r\n`, at most
/// [`MAX_RESPONSE_HEADER`]): the head's text and the bytes that came after it.
async fn read_head(sock: &mut TcpStream) -> io::Result<(String, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = vec![0u8; 4096];
    loop {
        if let Some(end) = find(&buf, b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            return Ok((head, buf[end + 4..].to_vec()));
        }
        if buf.len() >= MAX_RESPONSE_HEADER {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The Mac's answer to a tunnel stream had no end to its header.",
            ));
        }
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "The Mac closed the tunnel stream before answering.",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// Opens a data stream for `id`: a new TCP connection to the agent (nodelay),
/// `GET /tunnel/data?id=<id>` with `Connection: Upgrade`, `Upgrade:
/// devbridge-tcp` and the config's 4 headers, then reads the response up to
/// `\r\n\r\n` (at most [`MAX_RESPONSE_HEADER`]). Ok on `101`: the socket and
/// any bytes that came after the header (write them to the local socket first,
/// so none are lost). Any other status (404/410 for an unknown or expired id,
/// 401/403) is an error whose text has the status:
/// "The Mac answered HTTP {status}: {x-devbridge-error, decoded}" (or without
/// the colon part when there's no header). The connect and the answer each
/// time out after [`DATA_CONNECT_TIMEOUT`].
pub async fn connect_data(cfg: &Config, id: &str) -> io::Result<(TcpStream, Vec<u8>)> {
    let request = data_request(cfg, id)?;
    let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "The Mac didn't answer.");
    let connect = TcpStream::connect((cfg.host.as_str(), cfg.port));
    let mut sock = tokio::time::timeout(DATA_CONNECT_TIMEOUT, connect)
        .await
        .map_err(|_| timed_out())??;
    let _ = sock.set_nodelay(true);
    let answer = async {
        sock.write_all(request.as_bytes()).await?;
        read_head(&mut sock).await
    };
    let (head, rest) = tokio::time::timeout(DATA_CONNECT_TIMEOUT, answer)
        .await
        .map_err(|_| timed_out())??;
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if status == 101 {
        return Ok((sock, rest));
    }
    let why = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("x-devbridge-error"))
        .map(|(_, v)| crate::ws::decode(v.trim()))
        .filter(|v| !v.is_empty());
    let msg = match why {
        Some(why) => format!("The Mac answered HTTP {status}: {why}"),
        None => format!("The Mac answered HTTP {status}."),
    };
    Err(io::Error::other(msg))
}

/// `127.0.0.1:port`, then `[::1]:port`, [`LOCAL_CONNECT_TIMEOUT`] each. The
/// IPv4 error is the one reported.
async fn connect_local(port: u16) -> io::Result<TcpStream> {
    let attempt = |addr: SocketAddr| async move {
        match tokio::time::timeout(LOCAL_CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(r) => r,
            Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "no answer")),
        }
    };
    match attempt(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await {
        Ok(s) => Ok(s),
        Err(v4) => attempt(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))
            .await
            .map_err(|_| v4),
    }
}

/// Drops a socket with a reset (linger 0) instead of a FIN.
fn reset(sock: TcpStream) {
    let _ = sock.set_zero_linger();
    drop(sock);
}

/// Why [`serve_one`]'s two connects failed.
enum Fail {
    Local(String),
    Data,
}

/// The local connect and the data upgrade at the same time. The first failure
/// ends it: the other connect is dropped, and a socket it already has is reset,
/// so the agent resets the Mac side too.
async fn connect_both(
    cfg: &Config,
    open: &OpenStream,
) -> std::result::Result<(TcpStream, (TcpStream, Vec<u8>)), Fail> {
    let local = connect_local(open.pc_port);
    let data = connect_data(cfg, &open.id);
    tokio::pin!(local, data);
    let mut got_local: Option<TcpStream> = None;
    let mut got_data: Option<(TcpStream, Vec<u8>)> = None;
    loop {
        tokio::select! {
            r = &mut local, if got_local.is_none() => match r {
                Ok(sock) => got_local = Some(sock),
                Err(e) => {
                    if let Some((sock, _)) = got_data.take() {
                        reset(sock);
                    }
                    return Err(Fail::Local(local_refused(open.pc_port, &e)));
                }
            },
            r = &mut data, if got_data.is_none() => match r {
                Ok(both) => got_data = Some(both),
                Err(_) => {
                    if let Some(sock) = got_local.take() {
                        reset(sock);
                    }
                    return Err(Fail::Data);
                }
            },
        }
        if let (Some(_), Some(_)) = (&got_local, &got_data) {
            return Ok((got_local.take().unwrap(), got_data.take().unwrap()));
        }
    }
}

/// "Port {p} isn't one of this PC's tunnel ports."
pub fn not_allowed(pc_port: u16) -> String {
    format!("Port {pc_port} isn't one of this PC's tunnel ports.")
}

/// "Nothing answers on port {p} on this PC ({error})."
pub fn local_refused(pc_port: u16, error: &io::Error) -> String {
    format!("Nothing answers on port {pc_port} on this PC ({error}).")
}

/// Serves one `open`: refuses ports that aren't in `allow` (by `pc_port`),
/// connects to `127.0.0.1:pc_port` then `[::1]:pc_port`
/// ([`LOCAL_CONNECT_TIMEOUT`] each) at the same time as [`connect_data`], and if
/// either fails cleans up both. Then nodelay on both sockets and
/// `copy_bidirectional_with_sizes(COPY_BUFFER, COPY_BUFFER)`: a FIN on one side
/// is a shutdown on the other (half-close kept), an error or reset on one side
/// resets the other (linger 0, then drop).
///
/// `Err(msg)` when the local port didn't answer ([`local_refused`]) or isn't
/// allowed ([`not_allowed`]): the caller sends `{ t: "refused", id, msg }`. A
/// failed data upgrade, and errors after the streams were joined, are not
/// reported (Ok).
pub async fn serve_one(
    cfg: &Config,
    open: &OpenStream,
    allow: &[PortSpec],
) -> std::result::Result<(), String> {
    let pc_port = open.pc_port;
    if !allow.iter().any(|p| p.pc_port == pc_port) {
        return Err(not_allowed(pc_port));
    }
    let (mut local, (mut data, head)) = match connect_both(cfg, open).await {
        Ok(both) => both,
        Err(Fail::Local(msg)) => return Err(msg),
        Err(Fail::Data) => return Ok(()),
    };
    let _ = local.set_nodelay(true);
    let _ = data.set_nodelay(true);
    if !head.is_empty() && local.write_all(&head).await.is_err() {
        reset(local);
        reset(data);
        return Ok(());
    }
    let copied =
        tokio::io::copy_bidirectional_with_sizes(&mut local, &mut data, COPY_BUFFER, COPY_BUFFER)
            .await;
    if copied.is_err() {
        reset(local);
        reset(data);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_on_the_wire() {
        let ports = PcMessage::Ports {
            ports: vec![PortSpec {
                port: 8081,
                pc_port: 8081,
                name: PortName::Metro,
            }],
        };
        assert_eq!(
            serde_json::from_str::<Value>(&ports.to_text()).unwrap(),
            json!({ "t": "ports", "ports": [ { "port": 8081, "pcPort": 8081, "name": "metro" } ] })
        );
        let refused = PcMessage::Refused {
            id: "abc".into(),
            msg: "no".into(),
        };
        assert_eq!(
            serde_json::from_str::<Value>(&refused.to_text()).unwrap(),
            json!({ "t": "refused", "id": "abc", "msg": "no" })
        );
        let open: AgentMessage = serde_json::from_value(
            json!({ "t": "open", "id": "x", "port": 28081, "pcPort": 8081 }),
        )
        .unwrap();
        assert_eq!(
            open,
            AgentMessage::Open(OpenStream {
                id: "x".into(),
                port: 28081,
                pc_port: 8081
            })
        );
        let ports: AgentMessage = serde_json::from_value(json!({ "t": "ports", "ports": [
            { "port": 8081, "pcPort": 8081, "macPort": 8081, "listening": true, "connections": 2 },
            { "port": 3000, "pcPort": 3000, "macPort": 3000, "listening": false, "error": "Port 3000 is in use on the Mac." }
        ] }))
        .unwrap();
        let AgentMessage::Ports { ports } = ports else {
            panic!("{ports:?}")
        };
        assert!(ports[0].listening && ports[0].connections == 2);
        assert_eq!(
            ports[1].error.as_deref(),
            Some("Port 3000 is in use on the Mac.")
        );
        assert!(serde_json::from_value::<AgentMessage>(json!({ "t": "later" })).is_err());
    }

    #[test]
    fn data_requests() {
        let mut cfg = Config::new("192.168.1.20", 7878, "tok", "client-1");
        cfg.client_name = "PC".into();
        let req = data_request(&cfg, "a+b/c").unwrap();
        assert_eq!(
            req,
            format!("GET /tunnel/data?id=a%2Bb%2Fc HTTP/1.1\r\nHost: 192.168.1.20:7878\r\nConnection: Upgrade\r\nUpgrade: devbridge-tcp\r\nauthorization: Bearer tok\r\nx-devbridge-client: client-1\r\nx-devbridge-client-name: PC\r\nx-devbridge-protocol: {}\r\n\r\n", crate::PROTOCOL)
        );
        assert_eq!(host_header("fe80::1", 7878), "[fe80::1]:7878");
        cfg.token = "tok\r\nx-evil: 1".into();
        assert_eq!(
            data_request(&cfg, "x").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn state_names() {
        assert_eq!(TunnelState::Connecting.name(), "connecting");
        assert_eq!(TunnelState::Online { ports: vec![] }.name(), "online");
        assert_eq!(TunnelState::Offline("x".into()).detail(), Some("x"));
        assert_eq!(TunnelState::Refused("y".into()).name(), "refused");
        assert_eq!(TunnelState::Connecting.detail(), None);
    }
}
