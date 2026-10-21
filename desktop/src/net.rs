// Talks to the devbridge agent on the Mac: the /session heartbeat, the /live
// H.264 + input WebSocket, the fallback MJPEG stream and a few HTTP calls.
// The connection work is devbridge-core's (client, ws, session, mjpeg); this file
// adapts it to the window: results go to the window as UiEvents, errors as the
// plain text the window shows.

use std::sync::mpsc::Sender;
use std::time::Duration;

use devbridge_core::client::{http_builder, WINDOW_JSON_TIMEOUT};
use devbridge_core::mjpeg::PartParser;
use devbridge_core::session::{Offline, Reconnect, Session, SessionState};
use devbridge_core::ws::{connect_ws, pump, ConnectError, End, Message};
use devbridge_core::{Client, Error};
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use crate::config::Config;
use crate::ui::{UiEvent, UiSink};
use crate::video::VideoCmd;

pub use devbridge_core::client::OLD_AGENT;
#[allow(unused_imports)]
pub use devbridge_core::types::Device;
#[allow(unused_imports)]
pub use devbridge_core::ws::{encode, HEARTBEAT, HEARTBEAT_TIMEOUT};

// Must match PROTOCOL in src/common.js. See docs/protocol.md.
#[allow(dead_code)]
pub const PROTOCOL: u64 = devbridge_core::PROTOCOL as u64;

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

// ---- HTTP ----------------------------------------------------------------------

// Idle connections are dropped before the agent's 5 s keep-alive closes them.
// The window also makes a new client whenever the Mac is lost, so nothing
// reuses a connection that died with the network.
pub fn http_client(cfg: &Config) -> reqwest::Client {
    http_builder(cfg).build().expect("http client")
}

// The core client over the window's reqwest client, with the window's 15 s timeout.
fn core(client: &reqwest::Client, cfg: &Config) -> Client {
    Client::from_http(cfg.clone(), client.clone()).with_json_timeout(WINDOW_JSON_TIMEOUT)
}

// The agent's own error text (its `error`), or what went wrong on the way.
fn text(e: Error) -> String {
    e.to_string()
}

// Like `text`, but a 404 (an agent from before the endpoint) is OLD_AGENT.
fn or_old_agent(e: Error) -> String {
    if e.status() == Some(404) {
        OLD_AGENT.into()
    } else {
        e.to_string()
    }
}

pub async fn get_devices(client: &reqwest::Client, cfg: &Config) -> Result<Vec<Device>, String> {
    core(client, cfg).devices(false).await.map_err(text)
}

// Errors are the agent's plain text: callers check for "Unknown action".
pub async fn post_json(client: &reqwest::Client, cfg: &Config, path: &str, body: Value) -> Result<(), String> {
    ignore_answer(core(client, cfg).post(path, &body).await).map_err(text)
}

// Success is the status alone, as before: an answer that isn't JSON still counts.
fn ignore_answer(r: Result<Value, Error>) -> Result<(), Error> {
    match r {
        Ok(_) | Err(Error::Json(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

pub async fn get_screenshot(client: &reqwest::Client, cfg: &Config, udid: &str) -> Result<Vec<u8>, String> {
    core(client, cfg).screenshot(Some(udid)).await.map_err(text)
}

// Starts a screen recording on the Mac (Ok(None)), or stops it and returns the MP4.
pub async fn record(client: &reqwest::Client, cfg: &Config, udid: &str, start: bool) -> Result<Option<Vec<u8>>, String> {
    core(client, cfg).record(udid, start).await.map_err(or_old_agent)
}

// The simulator's pasteboard text. Err(OLD_AGENT) from an agent without it.
pub async fn get_pasteboard(client: &reqwest::Client, cfg: &Config, udid: &str) -> Result<String, String> {
    core(client, cfg).pasteboard_get(udid).await.map_err(or_old_agent)
}

pub async fn set_pasteboard(client: &reqwest::Client, cfg: &Config, udid: &str, text: &str) -> Result<(), String> {
    core(client, cfg).pasteboard_set(udid, text).await.map_err(or_old_agent)
}

// ---- the session -----------------------------------------------------------------

// The control connection: tells the window within ~3 s when the Mac goes away,
// and keeps retrying until it's back. Only the first offline message is shown
// until the Mac is lost again; a refusal is final.
// When the Mac can't be reached and a Wake-on-LAN address is saved (pairing,
// doctor), the magic packet goes out once per loss, in the background: the
// session keeps retrying, and comes back by itself once the Mac is awake.
pub async fn session_task(cfg: Config, ui: UiSink) {
    let session = Session::open(&cfg, Reconnect::Immediately);
    let mut states = session.watch();
    let mut last_offline: Option<String> = None;
    let mut online = false;
    let mut woken = false;
    // The task ends after a final state (Refused), which has been seen by then.
    while states.changed().await.is_ok() {
        let state = states.borrow_and_update().clone();
        match state {
            SessionState::Connecting => {}
            SessionState::Online { .. } => {
                // The watch keeps only the latest state, so Online right after
                // Online means a quick loss and reconnect came in between: the
                // window still has to see the loss (it rebuilds its connections).
                if online {
                    let msg = "Lost the connection to the Mac.".to_string();
                    last_offline = Some(msg.clone());
                    ui.send(UiEvent::Mac(MacState::Offline(msg)));
                }
                online = true;
                woken = false;
                ui.send(UiEvent::Mac(MacState::Online));
            }
            SessionState::Offline(Offline::Lost) => {
                online = false;
                let msg = "Lost the connection to the Mac.".to_string();
                last_offline = Some(msg.clone());
                ui.send(UiEvent::Mac(MacState::Offline(msg)));
            }
            SessionState::Offline(Offline::Unreachable(e)) => {
                online = false;
                if !woken {
                    woken = true;
                    if let Some(info) = cfg.wake.clone() {
                        tokio::spawn(async move {
                            let _ = devbridge_core::wake::send(&info).await;
                        });
                    }
                }
                if last_offline.is_none() {
                    let msg = format!("Can't reach the Mac at {}: {e}.", cfg.host);
                    last_offline = Some(msg.clone());
                    ui.send(UiEvent::Mac(MacState::Offline(msg)));
                }
            }
            SessionState::Refused(msg) => {
                ui.send(UiEvent::Mac(MacState::Refused(msg)));
                return;
            }
        }
    }
}

// ---- the live view -----------------------------------------------------------------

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

// The agent's multipart/x-mixed-replace JPEG stream (simctl screenshots).
pub fn spawn_fallback(rt: &tokio::runtime::Handle, cfg: Config, client: reqwest::Client, udid: String, gen: u64, ui: UiSink, video: Sender<VideoCmd>) -> TaskHandle {
    TaskHandle(rt.spawn(async move {
        let client = core(&client, &cfg);
        loop {
            let msg = match client.stream(Some(&udid), 30).await {
                Ok(resp) => {
                    let mut stream = resp.bytes_stream();
                    let mut parts = PartParser::new();
                    let mut err = "Stream ended".to_string();
                    while let Some(chunk) = stream.next().await {
                        let Ok(chunk) = chunk else {
                            err = "Stream interrupted".into();
                            break;
                        };
                        for jpeg in parts.push(&chunk) {
                            let _ = video.send(VideoCmd::Jpeg { gen, data: jpeg });
                        }
                    }
                    err
                }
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
        let client = core(&client, &cfg);
        while let Some(ev) = rx.recv().await {
            if let Err(e) = ignore_answer(client.post("/input", &ev).await) {
                ui.toast(None, e.to_string(), true);
            }
        }
    });
    tx
}
