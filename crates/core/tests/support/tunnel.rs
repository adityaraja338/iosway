//! A mock agent with `/tunnel` and `/tunnel/data` (a stand-in for
//! src/agent/tunnel.js, see docs/protocol.md "Tunnel"), on one port:
//!
//! - `/tunnel`: says hello (protocol 2), records every PC message, and for
//!   each wanted port listens on `127.0.0.1:<ephemeral>` (the "Mac port"),
//!   answering with a `ports` message. Each connection accepted there is kept
//!   paused under a new id and announced with `open`.
//! - `/tunnel/data?id=`: an unknown id gets 404 with `x-devbridge-error`; a
//!   known one gets the 101, sent in one write together with whatever the
//!   Mac-side client already sent (so the PC sees bytes after the header), and
//!   then bytes are copied both ways.
//! - `refused` from the PC resets the Mac-side socket.
//!
//! The Mac listeners outlive control connections (like the agent's grace), so
//! a test can reconnect without losing them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use devbridge_core::Config;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as WsRequest, Response as WsResponse,
};
use tokio_tungstenite::tungstenite::Message;

use super::{bare, close, find, peek_head};

/// What the mock does with the n-th `/tunnel` upgrade.
#[derive(Clone, Debug)]
pub enum ControlPlan {
    /// Hello (protocol 2), then serve until the PC goes.
    Serve,
    /// Send this as the hello, then serve.
    Hello(Value),
    /// Serve, then close with this code and reason after a while.
    CloseAfter(Duration, u16, String),
    /// Serve, then drop the TCP connection (no Close frame) after a while.
    DropAfter(Duration),
    /// Refuse the upgrade with a bare response and this raw `x-devbridge-error`.
    Refuse(u16, Option<String>),
}

type PlanFn = dyn Fn(usize) -> ControlPlan + Send + Sync;

#[derive(Default)]
struct Shared {
    /// (control connection index, message) for every PC message.
    received: Mutex<Vec<(usize, Value)>>,
    /// pcPort → the Mac port listening for it.
    mac_ports: Mutex<HashMap<u16, u16>>,
    /// Paused Mac-side connections by id.
    pending: Mutex<HashMap<String, TcpStream>>,
    /// The current control connection's outbox.
    current: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// The headers of each data upgrade, names lowercased.
    data_requests: Mutex<Vec<Vec<(String, String)>>>,
    /// Background tasks (Mac listeners, streams) to stop with the mock.
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    controls: AtomicUsize,
    client_closes: AtomicUsize,
    next_id: AtomicUsize,
    /// Bytes sent together with a 101.
    bytes_with_101: AtomicUsize,
}

pub struct TunnelAgent {
    pub port: u16,
    shared: Arc<Shared>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TunnelAgent {
    fn drop(&mut self) {
        self.task.abort();
        for t in self.shared.tasks.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

impl TunnelAgent {
    /// A mock that handles the n-th (0-based) `/tunnel` upgrade with `plan(n)`.
    pub async fn start(plan: impl Fn(usize) -> ControlPlan + Send + Sync + 'static) -> TunnelAgent {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared::default());
        let plan: Arc<PlanFn> = Arc::new(plan);
        let s = shared.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let _ = stream.set_nodelay(true);
                let (s, plan) = (s.clone(), plan.clone());
                tokio::spawn(handle(stream, s, plan));
            }
        });
        TunnelAgent { port, shared, task }
    }

    pub fn config(&self) -> Config {
        super::config(self.port)
    }

    /// Every PC message so far, with the index of its control connection.
    pub fn received(&self) -> Vec<(usize, Value)> {
        self.shared.received.lock().unwrap().clone()
    }

    /// The PC messages with this `t`.
    pub fn received_of(&self, t: &str) -> Vec<(usize, Value)> {
        self.received()
            .into_iter()
            .filter(|(_, m)| m["t"] == t)
            .collect()
    }

    /// How many `/tunnel` upgrades arrived.
    pub fn controls(&self) -> usize {
        self.shared.controls.load(Ordering::SeqCst)
    }

    /// How many Close frames the PC sent on `/tunnel`.
    pub fn client_closes(&self) -> usize {
        self.shared.client_closes.load(Ordering::SeqCst)
    }

    /// Bytes the mock sent in the same write as a 101.
    pub fn bytes_with_101(&self) -> usize {
        self.shared.bytes_with_101.load(Ordering::SeqCst)
    }

    /// The headers of every data upgrade.
    pub fn data_requests(&self) -> Vec<Vec<(String, String)>> {
        self.shared.data_requests.lock().unwrap().clone()
    }

    /// Sends a message on the current control connection.
    pub fn send(&self, v: Value) {
        if let Some(tx) = &*self.shared.current.lock().unwrap() {
            let _ = tx.send(v.to_string());
        }
    }

    /// The Mac port for `pc_port`, once the PC has asked for it (waits up to 5 s).
    pub async fn mac_port(&self, pc_port: u16) -> u16 {
        for _ in 0..500 {
            if let Some(p) = self.shared.mac_ports.lock().unwrap().get(&pc_port) {
                return *p;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the PC never asked for port {pc_port}");
    }

    /// Waits up to 5 s for `cond` on the received messages.
    pub async fn wait_for(&self, what: &str, cond: impl Fn(&[(usize, Value)]) -> bool) {
        for _ in 0..500 {
            if cond(&self.received()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "timed out waiting for {what}; received {:#?}",
            self.received()
        );
    }
}

async fn handle(stream: TcpStream, shared: Arc<Shared>, plan: Arc<PlanFn>) {
    let Some((head_len, head)) = peek_head(&stream).await else {
        return;
    };
    let target = head
        .split("\r\n")
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or_default()
        .to_string();
    if target.starts_with("/tunnel/data") {
        data(stream, head_len, &head, &target, shared).await;
    } else {
        let n = shared.controls.fetch_add(1, Ordering::SeqCst);
        control(stream, n, plan(n), shared).await;
    }
}

async fn data(
    mut stream: TcpStream,
    head_len: usize,
    head: &str,
    target: &str,
    shared: Arc<Shared>,
) {
    let mut skip = vec![0u8; head_len];
    if stream.read_exact(&mut skip).await.is_err() {
        return;
    }
    let headers: Vec<(String, String)> = head
        .split("\r\n")
        .skip(1)
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    shared.data_requests.lock().unwrap().push(headers);
    let id = target
        .split_once("id=")
        .map(|(_, id)| id.to_string())
        .unwrap_or_default();
    let mac = shared.pending.lock().unwrap().remove(&id);
    let Some(mut mac) = mac else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nx-devbridge-error: Unknown%20stream\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await;
        return;
    };
    // Whatever the Mac-side client sent already goes out with the 101.
    let mut early = vec![0u8; 64 * 1024];
    let n = match tokio::time::timeout(Duration::from_millis(150), mac.read(&mut early)).await {
        Ok(Ok(n)) => n,
        _ => 0,
    };
    let mut answer =
        b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: devbridge-tcp\r\n\r\n"
            .to_vec();
    answer.extend_from_slice(&early[..n]);
    shared.bytes_with_101.fetch_add(n, Ordering::SeqCst);
    if stream.write_all(&answer).await.is_err() {
        return;
    }
    if tokio::io::copy_bidirectional(&mut mac, &mut stream)
        .await
        .is_err()
    {
        let _ = mac.set_zero_linger();
        let _ = stream.set_zero_linger();
    }
}

#[allow(clippy::result_large_err)] // the ErrorResponse type is tungstenite's
async fn control(stream: TcpStream, n: usize, plan: ControlPlan, shared: Arc<Shared>) {
    let refuse = match &plan {
        ControlPlan::Refuse(status, header) => Some((*status, header.clone())),
        _ => None,
    };
    let callback = move |req: &WsRequest, resp: WsResponse| -> Result<WsResponse, ErrorResponse> {
        match (req.uri().path() == "/tunnel", refuse) {
            (true, None) => Ok(resp),
            (false, _) => Err(bare(404, None)),
            (true, Some((status, header))) => Err(bare(status, header)),
        }
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
        return;
    };
    let hello = match &plan {
        ControlPlan::Hello(h) => h.clone(),
        _ => json!({ "t": "hello", "version": "0.7.0", "protocol": 2 }),
    };
    if ws.send(Message::Text(hello.to_string())).await.is_err() {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    *shared.current.lock().unwrap() = Some(tx.clone());
    let (deadline, end) = match plan {
        ControlPlan::CloseAfter(d, code, reason) => (Some(d), Some((code, reason))),
        ControlPlan::DropAfter(d) => (Some(d), None),
        _ => (None, None),
    };
    let sleep = tokio::time::sleep(deadline.unwrap_or(Duration::from_secs(3600)));
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            m = ws.next() => match m {
                Some(Ok(Message::Text(text))) => {
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                    shared.received.lock().unwrap().push((n, v.clone()));
                    on_pc_message(&v, &shared, &tx).await;
                }
                Some(Ok(Message::Close(_))) => {
                    shared.client_closes.fetch_add(1, Ordering::SeqCst);
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return,
            },
            Some(out) = rx.recv() => {
                if ws.send(Message::Text(out)).await.is_err() {
                    return;
                }
            }
            _ = &mut sleep, if deadline.is_some() => {
                match end {
                    Some((code, reason)) => {
                        let _ = ws.send(close(code, &reason)).await;
                        // Read until the PC answers the close or goes.
                        let _ = tokio::time::timeout(Duration::from_secs(3), async {
                            while let Some(Ok(_)) = ws.next().await {}
                        })
                        .await;
                    }
                    None => drop(ws),
                }
                return;
            }
        }
    }
}

async fn on_pc_message(v: &Value, shared: &Arc<Shared>, tx: &mpsc::UnboundedSender<String>) {
    match v["t"].as_str() {
        Some("ports") => {
            let mut statuses = Vec::new();
            for p in v["ports"].as_array().cloned().unwrap_or_default() {
                let port = p["port"].as_u64().unwrap_or(0) as u16;
                let pc_port = p["pcPort"].as_u64().unwrap_or(0) as u16;
                let existing = shared.mac_ports.lock().unwrap().get(&pc_port).copied();
                let mac_port = match existing {
                    Some(m) => m,
                    None => listen(pc_port, shared).await,
                };
                statuses.push(json!({ "port": port, "pcPort": pc_port, "macPort": mac_port, "listening": true, "connections": 0 }));
            }
            let _ = tx.send(json!({ "t": "ports", "ports": statuses }).to_string());
        }
        Some("refused") => {
            let id = v["id"].as_str().unwrap_or_default();
            if let Some(mac) = shared.pending.lock().unwrap().remove(id) {
                let _ = mac.set_zero_linger();
            }
        }
        _ => {}
    }
}

/// Listens on a new Mac port for `pc_port`, announcing each connection with `open`.
async fn listen(pc_port: u16, shared: &Arc<Shared>) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mac_port = listener.local_addr().unwrap().port();
    shared.mac_ports.lock().unwrap().insert(pc_port, mac_port);
    let s = shared.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else {
                return;
            };
            let _ = sock.set_nodelay(true);
            let id = format!("stream-{}", s.next_id.fetch_add(1, Ordering::SeqCst));
            s.pending.lock().unwrap().insert(id.clone(), sock);
            let open = json!({ "t": "open", "id": id, "port": mac_port, "pcPort": pc_port });
            if let Some(tx) = &*s.current.lock().unwrap() {
                let _ = tx.send(open.to_string());
            }
        }
    });
    shared.tasks.lock().unwrap().push(task);
    mac_port
}

/// The value of a header in a recorded data upgrade.
pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Whether `haystack` contains `needle`.
pub fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    find(haystack, needle).is_some()
}
