// Talks to the devbridge agent on the Mac: the /session heartbeat, the /live
// H.264 + input WebSocket, the fallback MJPEG stream and a few HTTP calls.
// Everything runs on a tokio runtime; results go to the window as UiEvents.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::WebSocketStream;

use crate::config::Config;
use crate::ui::{UiEvent, UiSink};
use crate::video::VideoCmd;

pub const HEARTBEAT: Duration = Duration::from_millis(1000);
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(3000);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(3000);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Deserialize)]
pub struct Device {
    pub udid: String,
    pub name: String,
    pub state: String,
    pub runtime: String,
}

#[derive(Clone, Debug)]
pub enum MacState {
    Online,
    Offline(String),
    // The Mac won't work with this PC (bad token, or paired with another PC).
    Refused(String),
}

#[derive(Debug)]
pub enum LiveEvent {
    Opened,
    Text(Value),
    // 4000: the Mac is unreachable; 4003: refused; anything else comes from the Mac.
    Closed { code: u16, reason: String },
}

// ---- helpers -----------------------------------------------------------------

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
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

pub fn http_client(cfg: &Config) -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    for (k, v) in cfg.headers() {
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&v) {
            headers.insert(k, v);
        }
    }
    // Idle connections are dropped before the agent's 5 s keep-alive closes them.
    // The window also makes a new client whenever the Mac is lost, so nothing
    // reuses a connection that died with the network.
    reqwest::Client::builder()
        .default_headers(headers)
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(Duration::from_secs(3))
        .tcp_nodelay(true)
        .build()
        .expect("http client")
}

async fn error_text(resp: reqwest::Response) -> String {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| format!("HTTP {status}"))
}

pub async fn get_devices(client: &reqwest::Client, cfg: &Config) -> Result<Vec<Device>, String> {
    let resp = client.get(format!("{}/devices", cfg.base_url())).timeout(REQUEST_TIMEOUT).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(error_text(resp).await);
    }
    let v: Value = resp.json().await.map_err(|e| e.to_string())?;
    serde_json::from_value(v["devices"].clone()).map_err(|e| e.to_string())
}

pub async fn post_json(client: &reqwest::Client, cfg: &Config, path: &str, body: Value) -> Result<(), String> {
    let resp = client.post(format!("{}{path}", cfg.base_url())).json(&body).timeout(REQUEST_TIMEOUT).send().await.map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(error_text(resp).await)
    }
}

pub async fn get_screenshot(client: &reqwest::Client, cfg: &Config, udid: &str) -> Result<Vec<u8>, String> {
    let url = format!("{}/screenshot?device={}", cfg.base_url(), encode(udid));
    let resp = client.get(url).timeout(REQUEST_TIMEOUT).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(error_text(resp).await);
    }
    resp.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
}

// Starts a screen recording on the Mac (Ok(None)), or stops it and returns the MP4.
pub async fn record(client: &reqwest::Client, cfg: &Config, udid: &str, start: bool) -> Result<Option<Vec<u8>>, String> {
    let body = serde_json::json!({ "action": if start { "start" } else { "stop" }, "device": udid });
    // Stopping finishes the file on the Mac and brings it over: give it longer.
    let timeout = if start { REQUEST_TIMEOUT } else { Duration::from_secs(180) };
    let resp = client.post(format!("{}/record", cfg.base_url())).json(&body).timeout(timeout).send().await.map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(OLD_AGENT.into());
    }
    if !resp.status().is_success() {
        return Err(error_text(resp).await);
    }
    if start {
        return Ok(None);
    }
    resp.bytes().await.map(|b| Some(b.to_vec())).map_err(|e| e.to_string())
}

// The simulator's pasteboard text. Err(OLD_AGENT) from an agent without it.
pub async fn get_pasteboard(client: &reqwest::Client, cfg: &Config, udid: &str) -> Result<String, String> {
    let url = format!("{}/pasteboard?device={}", cfg.base_url(), encode(udid));
    let resp = client.get(url).timeout(REQUEST_TIMEOUT).send().await.map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(OLD_AGENT.into());
    }
    if !resp.status().is_success() {
        return Err(error_text(resp).await);
    }
    let v: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(v["text"].as_str().unwrap_or_default().to_string())
}

pub async fn set_pasteboard(client: &reqwest::Client, cfg: &Config, udid: &str, text: &str) -> Result<(), String> {
    let body = serde_json::json!({ "device": udid, "text": text });
    let resp = client.post(format!("{}/pasteboard", cfg.base_url())).json(&body).timeout(REQUEST_TIMEOUT).send().await.map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(OLD_AGENT.into());
    }
    if !resp.status().is_success() {
        return Err(error_text(resp).await);
    }
    Ok(())
}

// What an agent from before rotation, recording and the shared clipboard says to them, explained.
pub const OLD_AGENT: &str = "The devbridge agent on the Mac is too old for this. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent";

// ---- WebSockets ----------------------------------------------------------------

type Ws = WebSocketStream<TcpStream>;

enum ConnectError {
    Unreachable(String),
    Refused(String),
    Other(String),
}

async fn connect_ws(cfg: &Config, path: &str) -> Result<Ws, ConnectError> {
    let mut req = cfg.ws_url(path).into_client_request().map_err(|e| ConnectError::Other(e.to_string()))?;
    for (k, v) in cfg.headers() {
        let v = HeaderValue::from_str(&v).map_err(|e| ConnectError::Other(e.to_string()))?;
        req.headers_mut().insert(k, v);
    }
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let tcp = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr)).await {
        Err(_) => return Err(ConnectError::Unreachable("no answer; is the Mac awake and on this network?".into())),
        Ok(Err(e)) => {
            let why = match e.kind() {
                std::io::ErrorKind::ConnectionRefused => "the agent isn't running".to_string(),
                std::io::ErrorKind::TimedOut => "no answer; is the Mac awake and on this network?".to_string(),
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
        Ok(Err(tungstenite::Error::Http(resp))) => {
            let status = resp.status().as_u16();
            let msg = resp
                .headers()
                .get("x-devbridge-error")
                .and_then(|v| v.to_str().ok())
                .map(decode)
                .unwrap_or_else(|| format!("The Mac answered HTTP {status}."));
            match status {
                401 | 403 => Err(ConnectError::Refused(msg)),
                404 => Err(ConnectError::Other("The Mac runs an older devbridge agent. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent".into())),
                _ => Err(ConnectError::Other(msg)),
            }
        }
        Ok(Err(e)) => Err(ConnectError::Unreachable(e.to_string())),
    }
}

enum End {
    Closed(u16, String),
    Lost,
    Stopped,
}

// Pumps a WebSocket: heartbeats (ping every second, give up after 3 s of silence),
// outgoing text from `out`, and incoming messages to `on_message`.
async fn pump(ws: Ws, mut out: Option<&mut UnboundedReceiver<String>>, mut on_message: impl FnMut(Message)) -> End {
    let (mut sink, mut stream) = ws.split();
    // Checked four times a second so a silent drop is noticed close to 3 s.
    let mut tick = tokio::time::interval(HEARTBEAT / 4);
    let mut last_seen = Instant::now();
    let mut last_ping = Instant::now();
    loop {
        tokio::select! {
            m = stream.next() => match m {
                Some(Ok(Message::Close(frame))) => {
                    let (code, reason) = frame.map(|f| (u16::from(f.code), f.reason.to_string())).unwrap_or((1005, String::new()));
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
                if last_seen.elapsed() > HEARTBEAT_TIMEOUT {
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

// Must match PROTOCOL in src/common.js. See docs/protocol.md.
pub const PROTOCOL: u64 = 1;

enum Hello {
    Compatible,
    // Why this window can't work with the agent.
    Mismatch(String),
    // The agent closed the session before saying hello (4003: paired with another PC).
    Closed(u16, String),
}

// The agent's first /session message is { t: "hello", version, protocol }.
// Agents from before versioning send no protocol (0) and are still used for
// what they support. Anything unexpected is left for pump to notice.
async fn check_hello(ws: &mut Ws) -> Hello {
    let first = tokio::time::timeout(CONNECT_TIMEOUT, async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => return Ok(serde_json::from_str::<Value>(&text).ok()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(frame))) => {
                    return Err(frame.map(|f| (u16::from(f.code), f.reason.to_string())).unwrap_or((1005, String::new())));
                }
                _ => return Ok(None),
            }
        }
    })
    .await;
    let first = match first {
        Ok(Ok(Some(first))) => first,
        Ok(Err((code, reason))) => return Hello::Closed(code, reason),
        _ => return Hello::Compatible,
    };
    if first["t"] != "hello" {
        return Hello::Compatible;
    }
    let theirs = first["protocol"].as_u64().unwrap_or(0);
    let version = first["version"].as_str().unwrap_or("?");
    let mine = env!("CARGO_PKG_VERSION");
    if theirs == PROTOCOL || theirs == 0 {
        Hello::Compatible
    } else if theirs < PROTOCOL {
        Hello::Mismatch(format!("The Mac runs devbridge {version} (protocol {theirs}). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent"))
    } else {
        Hello::Mismatch(format!("This PC runs devbridge {mine} but the Mac expects protocol {theirs}. Update devbridge on this PC."))
    }
}

fn paired_elsewhere(reason: String) -> MacState {
    MacState::Refused(if reason.is_empty() { "This Mac was paired with another PC.".into() } else { reason })
}

// The control connection: tells the window within ~3 s when the Mac goes away,
// and keeps retrying until it's back.
pub async fn session_task(cfg: Config, ui: UiSink) {
    let mut last_offline: Option<String> = None;
    loop {
        match connect_ws(&cfg, "/session").await {
            Ok(mut ws) => {
                let ended = match check_hello(&mut ws).await {
                    Hello::Mismatch(msg) => {
                        let _ = ws.close(None).await;
                        ui.send(UiEvent::Mac(MacState::Refused(msg)));
                        return;
                    }
                    Hello::Closed(code, reason) => End::Closed(code, reason),
                    Hello::Compatible => {
                        ui.send(UiEvent::Mac(MacState::Online));
                        pump(ws, None, |_| {}).await
                    }
                };
                match ended {
                    End::Closed(4003, reason) => {
                        ui.send(UiEvent::Mac(paired_elsewhere(reason)));
                        return;
                    }
                    _ => {
                        let msg = "Lost the connection to the Mac.".to_string();
                        last_offline = Some(msg.clone());
                        ui.send(UiEvent::Mac(MacState::Offline(msg)));
                        continue; // try again straight away
                    }
                }
            }
            Err(ConnectError::Refused(msg)) | Err(ConnectError::Other(msg)) => {
                ui.send(UiEvent::Mac(MacState::Refused(msg)));
                return;
            }
            Err(ConnectError::Unreachable(e)) => {
                if last_offline.is_none() {
                    let msg = format!("Can't reach the Mac at {}: {e}.", cfg.host);
                    last_offline = Some(msg.clone());
                    ui.send(UiEvent::Mac(MacState::Offline(msg)));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
}

// A running live view. Dropping it stops the connection.
pub struct LiveHandle {
    pub tx: UnboundedSender<String>,
    task: tokio::task::JoinHandle<()>,
}

impl LiveHandle {
    pub fn send(&self, msg: &Value) {
        let _ = self.tx.send(msg.to_string());
    }
}

impl Drop for LiveHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub fn spawn_live(rt: &tokio::runtime::Handle, cfg: Config, udid: String, quality: String, gen: u64, ui: UiSink, video: Sender<VideoCmd>) -> LiveHandle {
    let (tx, mut rx) = unbounded_channel::<String>();
    let task = rt.spawn(async move {
        let path = format!("/live?device={}&quality={}", encode(&udid), encode(&quality));
        let live = |ev| UiEvent::Live { gen, ev };
        let ws = match connect_ws(&cfg, &path).await {
            Ok(ws) => ws,
            Err(ConnectError::Refused(msg)) => return ui.send(live(LiveEvent::Closed { code: 4003, reason: msg })),
            Err(ConnectError::Unreachable(msg)) => return ui.send(live(LiveEvent::Closed { code: 4000, reason: msg })),
            Err(ConnectError::Other(msg)) => {
                ui.send(live(LiveEvent::Text(serde_json::json!({ "t": "fatal", "msg": msg }))));
                return ui.send(live(LiveEvent::Closed { code: 1011, reason: String::new() }));
            }
        };
        ui.send(live(LiveEvent::Opened));
        let end = pump(ws, Some(&mut rx), |m| match m {
            Message::Binary(data) if !data.is_empty() => {
                let _ = video.send(VideoCmd::Frame { gen, data });
            }
            Message::Text(text) => {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    ui.send(live(LiveEvent::Text(v)));
                }
            }
            _ => {}
        })
        .await;
        match end {
            End::Closed(code, reason) => ui.send(live(LiveEvent::Closed { code, reason })),
            End::Lost => ui.send(live(LiveEvent::Closed { code: 4000, reason: "The Mac stopped answering.".into() })),
            End::Stopped => {}
        }
    });
    LiveHandle { tx, task }
}

// ---- fallback view ---------------------------------------------------------------

pub struct TaskHandle(tokio::task::JoinHandle<()>);

impl Drop for TaskHandle {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn find(buf: &[u8], needle: &[u8]) -> Option<usize> {
    buf.windows(needle.len()).position(|w| w == needle)
}

// The agent's multipart/x-mixed-replace JPEG stream (AXe or simctl screenshots).
pub fn spawn_fallback(rt: &tokio::runtime::Handle, cfg: Config, client: reqwest::Client, udid: String, gen: u64, ui: UiSink, video: Sender<VideoCmd>) -> TaskHandle {
    TaskHandle(rt.spawn(async move {
        loop {
            let url = format!("{}/stream?device={}&fps=30", cfg.base_url(), encode(&udid));
            let msg = match client.get(url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let mut stream = resp.bytes_stream();
                    let mut buf: Vec<u8> = Vec::new();
                    let mut err = "Stream ended".to_string();
                    while let Some(chunk) = stream.next().await {
                        let Ok(chunk) = chunk else {
                            err = "Stream interrupted".into();
                            break;
                        };
                        buf.extend_from_slice(&chunk);
                        loop {
                            let Some(h) = find(&buf, b"\r\n\r\n") else {
                                if buf.len() > 65536 {
                                    buf.clear();
                                }
                                break;
                            };
                            let head = String::from_utf8_lossy(&buf[..h]).to_ascii_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok());
                            let Some(len) = len else {
                                buf.drain(..h + 4);
                                continue;
                            };
                            if buf.len() < h + 4 + len {
                                break;
                            }
                            let jpeg = buf[h + 4..h + 4 + len].to_vec();
                            buf.drain(..h + 4 + len);
                            let _ = video.send(VideoCmd::Jpeg { gen, data: jpeg });
                        }
                    }
                    err
                }
                Ok(resp) => error_text(resp).await,
                Err(e) => e.to_string(),
            };
            ui.send(UiEvent::FallbackError { gen, msg });
            tokio::time::sleep(Duration::from_millis(2000)).await;
        }
    }))
}

// Fallback-mode input goes to POST /input one event at a time, in order.
pub fn spawn_input_poster(rt: &tokio::runtime::Handle, cfg: Config, client: reqwest::Client, ui: UiSink) -> UnboundedSender<Value> {
    let (tx, mut rx) = unbounded_channel::<Value>();
    rt.spawn(async move {
        while let Some(ev) = rx.recv().await {
            if let Err(e) = post_json(&client, &cfg, "/input", ev).await {
                ui.toast(None, e, true);
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_coding() {
        assert_eq!(encode("iPhone 17 Pro"), "iPhone%2017%20Pro");
        assert_eq!(decode("This%20Mac%20is%20paired%20with%20DESKTOP-1."), "This Mac is paired with DESKTOP-1.");
        assert_eq!(decode("100%"), "100%");
    }
}
