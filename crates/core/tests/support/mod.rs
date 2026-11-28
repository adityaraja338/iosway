//! A small mock simcast agent for the core's integration tests: plain HTTP/1.1
//! on a tokio TCP listener, and `/session` WebSockets through tokio-tungstenite,
//! on one port like the real agent. Each test says how it should answer.

#![allow(dead_code)]

pub mod mdns;
pub mod tunnel;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use simcast_core::Config;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as WsRequest, Response as WsResponse,
};
use tokio_tungstenite::tungstenite::http;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;

pub const TOKEN: &str = "test-token";
pub const CLIENT_ID: &str = "client-id-12345";

/// A config pointing at `port` on this machine.
pub fn config(port: u16) -> Config {
    let mut cfg = Config::new("127.0.0.1", port, TOKEN, CLIENT_ID);
    cfg.client_name = "TEST-PC".into();
    cfg
}

/// A port with nothing listening on it.
pub fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// A port that takes connections and never answers, like an address the Mac
/// left: requests time out instead of being refused (a refusal means the Mac is
/// there and only the agent is stopped). Keep the listener while it's in use.
pub fn silent_port() -> (std::net::TcpListener, u16) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    (l, port)
}

/// An HTTP request the mock received.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// The path with its query.
    pub path: String,
    /// Names lowercased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// How the mock answers an HTTP request.
#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    /// Waits before the status line.
    pub delay: Duration,
    /// Body pieces, each written after its delay. With more than one piece the
    /// body has no length and ends when the mock closes the connection.
    pub chunks: Vec<(Duration, Vec<u8>)>,
}

impl Reply {
    pub fn json(status: u16, v: Value) -> Reply {
        Reply::bytes(status, "application/json", v.to_string().into_bytes())
    }

    pub fn text(status: u16, text: &str) -> Reply {
        Reply::bytes(status, "text/plain", text.as_bytes().to_vec())
    }

    pub fn bytes(status: u16, content_type: &'static str, body: Vec<u8>) -> Reply {
        Reply {
            status,
            content_type,
            delay: Duration::ZERO,
            chunks: vec![(Duration::ZERO, body)],
        }
    }

    /// A streamed body: (milliseconds to wait, piece).
    pub fn stream(content_type: &'static str, pieces: &[(u64, &str)]) -> Reply {
        Reply {
            status: 200,
            content_type,
            delay: Duration::ZERO,
            chunks: pieces
                .iter()
                .map(|(ms, s)| (Duration::from_millis(*ms), s.as_bytes().to_vec()))
                .collect(),
        }
    }

    pub fn delayed(mut self, d: Duration) -> Reply {
        self.delay = d;
        self
    }
}

/// What the mock does with a `/session` upgrade.
#[derive(Clone, Debug)]
pub enum SessionPlan {
    /// Accept, send this hello text, then `then`.
    Hello(Value, Then),
    /// Accept and close straight away with this code and reason, without a hello.
    Close(u16, String),
    /// Refuse the upgrade with a bare response and this `x-simcast-error` header (raw).
    Refuse(u16, Option<String>),
}

/// What the mock does after the hello.
#[derive(Clone, Debug)]
pub enum Then {
    /// Answer pings until the client goes.
    Serve,
    /// Never read again (so no pongs), keeping the TCP connection open.
    Silent,
    /// Serve for a while, then go silent.
    SilentAfter(Duration),
    /// Serve for a while, then close with this code and reason.
    CloseAfter(Duration, u16, String),
}

/// A hello like the real agent's.
pub fn hello(protocol: Option<i64>) -> Value {
    match protocol {
        Some(p) => serde_json::json!({ "t": "hello", "version": "9.9.9", "protocol": p }),
        None => serde_json::json!({ "t": "hello", "version": "0.3.0" }),
    }
}

type HttpFn = dyn Fn(&Request) -> Reply + Send + Sync;
type SessionFn = dyn Fn(usize) -> SessionPlan + Send + Sync;

pub struct MockAgent {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<Request>>>,
    /// How many `/session` upgrades arrived (accepted or not).
    pub sessions: Arc<AtomicUsize>,
    /// How many Close frames clients sent on `/session`.
    pub client_closes: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockAgent {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockAgent {
    /// A mock that answers HTTP with `http` and the n-th (0-based) `/session`
    /// upgrade with `session(n)`.
    pub async fn start(
        http: impl Fn(&Request) -> Reply + Send + Sync + 'static,
        session: impl Fn(usize) -> SessionPlan + Send + Sync + 'static,
    ) -> MockAgent {
        MockAgent::start_at(0, http, session).await
    }

    /// [`MockAgent::start`] on a given port (0: any free one).
    pub async fn start_at(
        port: u16,
        http: impl Fn(&Request) -> Reply + Send + Sync + 'static,
        session: impl Fn(usize) -> SessionPlan + Send + Sync + 'static,
    ) -> MockAgent {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let sessions = Arc::new(AtomicUsize::new(0));
        let client_closes = Arc::new(AtomicUsize::new(0));
        let http: Arc<HttpFn> = Arc::new(http);
        let session: Arc<SessionFn> = Arc::new(session);
        let shared = (requests.clone(), sessions.clone(), client_closes.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (http, session) = (http.clone(), session.clone());
                let (requests, sessions, closes) = shared.clone();
                tokio::spawn(async move {
                    let _ = stream.set_nodelay(true);
                    handle(stream, http, session, requests, sessions, closes).await;
                });
            }
        });
        MockAgent {
            port,
            requests,
            sessions,
            client_closes,
            task,
        }
    }

    /// A mock with only HTTP (upgrades get a 404, like an old agent).
    pub async fn http(http: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> MockAgent {
        MockAgent::start(http, |_| SessionPlan::Refuse(404, None)).await
    }

    /// A mock with only `/session` (HTTP gets a 404). Its clients give up after
    /// 3 s of silence rather than the real 20 s, so loss tests stay quick.
    pub async fn session(
        session: impl Fn(usize) -> SessionPlan + Send + Sync + 'static,
    ) -> MockAgent {
        std::env::set_var(simcast_core::ws::HEARTBEAT_TIMEOUT_ENV, "3000");
        MockAgent::start(not_found, session).await
    }

    pub fn config(&self) -> Config {
        config(self.port)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    pub fn last_request(&self) -> Request {
        self.requests().pop().expect("a request")
    }
}

pub fn not_found(req: &Request) -> Reply {
    Reply::json(
        404,
        serde_json::json!({ "error": format!("No route {} {}", req.method, req.path) }),
    )
}

fn find(buf: &[u8], needle: &[u8]) -> Option<usize> {
    buf.windows(needle.len()).position(|w| w == needle)
}

/// Waits until the request head is there without consuming it, so a WebSocket
/// upgrade can still be handed to tungstenite whole.
async fn peek_head(stream: &TcpStream) -> Option<(usize, String)> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = stream.peek(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        if let Some(end) = find(&buf[..n], b"\r\n\r\n") {
            return Some((end + 4, String::from_utf8_lossy(&buf[..end]).into_owned()));
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn handle(
    mut stream: TcpStream,
    http: Arc<HttpFn>,
    session: Arc<SessionFn>,
    requests: Arc<Mutex<Vec<Request>>>,
    sessions: Arc<AtomicUsize>,
    closes: Arc<AtomicUsize>,
) {
    let Some((head_len, head)) = peek_head(&stream).await else {
        return;
    };
    let mut lines = head.split("\r\n");
    let start: Vec<String> = lines
        .next()
        .unwrap_or_default()
        .split(' ')
        .map(str::to_string)
        .collect();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let is_upgrade = headers
        .iter()
        .any(|(k, v)| k == "upgrade" && v.eq_ignore_ascii_case("websocket"));
    if is_upgrade {
        let n = sessions.fetch_add(1, Ordering::SeqCst);
        return websocket(stream, session(n), closes).await;
    }

    let mut skip = vec![0u8; head_len];
    if stream.read_exact(&mut skip).await.is_err() {
        return;
    }
    let mut req = Request {
        method: start.first().cloned().unwrap_or_default(),
        path: start.get(1).cloned().unwrap_or_default(),
        headers,
        body: Vec::new(),
    };
    if let Some(len) = req
        .header("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        req.body = vec![0u8; len];
        if stream.read_exact(&mut req.body).await.is_err() {
            return;
        }
    } else if req
        .header("transfer-encoding")
        .is_some_and(|v| v.eq_ignore_ascii_case("chunked"))
    {
        req.body = read_chunked(&mut stream).await;
    }
    requests.lock().unwrap().push(req.clone());

    let reply = http(&req);
    tokio::time::sleep(reply.delay).await;
    let reason = match reply.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Status",
    };
    let mut out = format!(
        "HTTP/1.1 {} {reason}\r\ncontent-type: {}\r\nconnection: close\r\n",
        reply.status, reply.content_type
    );
    if let [(_, body)] = reply.chunks.as_slice() {
        out.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    out.push_str("\r\n");
    if stream.write_all(out.as_bytes()).await.is_err() {
        return;
    }
    for (wait, piece) in reply.chunks {
        tokio::time::sleep(wait).await;
        if stream.write_all(&piece).await.is_err() || stream.flush().await.is_err() {
            return;
        }
    }
    let _ = stream.shutdown().await;
}

/// A chunked request body (reqwest sends streamed bodies this way).
async fn read_chunked(stream: &mut TcpStream) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        if let Some(body) = dechunk(&raw) {
            return body;
        }
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return dechunk(&raw).unwrap_or_default(),
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
    }
}

/// The body once the last chunk has arrived.
fn dechunk(raw: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    let mut i = 0;
    loop {
        let line_end = i + find(&raw[i..], b"\r\n")?;
        let size_text = String::from_utf8_lossy(&raw[i..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        let data = line_end + 2;
        if size == 0 {
            return Some(body);
        }
        if raw.len() < data + size + 2 {
            return None;
        }
        body.extend_from_slice(&raw[data..data + size]);
        i = data + size + 2;
    }
}

#[allow(clippy::result_large_err)] // the ErrorResponse type is tungstenite's
async fn websocket(stream: TcpStream, plan: SessionPlan, closes: Arc<AtomicUsize>) {
    let refuse = match &plan {
        SessionPlan::Refuse(status, header) => Some((*status, header.clone())),
        _ => None,
    };
    let callback = move |req: &WsRequest, resp: WsResponse| -> Result<WsResponse, ErrorResponse> {
        let path_ok = req.uri().path() == "/session";
        match (path_ok, refuse) {
            (true, None) => Ok(resp),
            (false, _) => Err(bare(404, None)),
            (true, Some((status, header))) => Err(bare(status, header)),
        }
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
        return;
    };
    let then = match plan {
        SessionPlan::Refuse(..) => return,
        SessionPlan::Close(code, reason) => {
            let _ = ws.send(close(code, &reason)).await;
            drain(&mut ws, &closes, None).await;
            return;
        }
        SessionPlan::Hello(hello, then) => {
            if ws.send(Message::Text(hello.to_string())).await.is_err() {
                return;
            }
            then
        }
    };
    match then {
        Then::Serve => drain(&mut ws, &closes, None).await,
        Then::Silent => tokio::time::sleep(Duration::from_secs(60)).await,
        Then::SilentAfter(d) => {
            drain(&mut ws, &closes, Some(d)).await;
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
        Then::CloseAfter(d, code, reason) => {
            drain(&mut ws, &closes, Some(d)).await;
            let _ = ws.send(close(code, &reason)).await;
            drain(&mut ws, &closes, Some(Duration::from_secs(5))).await;
        }
    }
}

fn bare(status: u16, header: Option<String>) -> ErrorResponse {
    let mut b = http::Response::builder().status(status);
    if let Some(h) = header {
        b = b.header("x-simcast-error", h);
    }
    b.body(None).unwrap()
}

fn close(code: u16, reason: &str) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: reason.to_string().into(),
    }))
}

/// Reads (which answers pings) until the client goes or `for_how_long` passes,
/// counting the client's Close frames.
async fn drain(
    ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>,
    closes: &AtomicUsize,
    for_how_long: Option<Duration>,
) {
    let deadline = tokio::time::Instant::now() + for_how_long.unwrap_or(Duration::from_secs(3600));
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Err(_) => return,
            Ok(Some(Ok(Message::Close(_)))) => {
                closes.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(_)) | None) => return,
        }
    }
}
