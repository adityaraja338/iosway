//! The iosway app's local endpoint, and `app.json` that agents find it by.
//!
//! The app (`desktop/`) listens on `127.0.0.1:<port>` and writes the port, a
//! random token and its pid to `<config dir>/app.json` (0600 on Unix).
//! `iosway mcp` reads the file, connects, says hello with the token, and then
//! asks the app to list, attach, start and run sessions. One JSON object per
//! line each way; requests carry an `id` that their reply repeats, and the app
//! can send a `stop` at any time (the person pressed Stop in its banner).

use std::collections::HashMap;
use std::future::Future;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};

use crate::config::{write_private, ConfigStore};
use crate::run_ios::{RunLine, RunOutcome};
use crate::{Error, Result};

pub const APP_FILE: &str = "app.json";
/// The server waits this long for the hello; the client this long for the welcome.
pub const HELLO_WAIT: Duration = Duration::from_secs(5);
pub const APP_CLOSED: &str = "iosway was closed.";

/// What `app.json` holds: where the app listens, the token it wants, and its pid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFile {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

/// `<store.dir()>/app.json`
pub fn app_file(store: &ConfigStore) -> PathBuf {
    store.dir().join(APP_FILE)
}

pub fn write_app_file(store: &ConfigStore, f: &AppFile) -> Result<()> {
    write_private(&app_file(store), &serde_json::to_string(f)?)
}

/// None when the file is missing or unreadable.
pub fn read_app_file(store: &ConfigStore) -> Option<AppFile> {
    let text = std::fs::read_to_string(app_file(store)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Removes the file only when it is `pid`'s, so an app quitting late never
/// removes the file of one that started after it.
pub fn remove_app_file(store: &ConfigStore, pid: u32) {
    if read_app_file(store).is_some_and(|f| f.pid == pid) {
        let _ = std::fs::remove_file(app_file(store));
    }
}

/// A session as the agent sees it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: u64,
    /// The Mac's `config::key`.
    pub mac: String,
    pub mac_name: String,
    pub udid: String,
    pub simulator: String,
    pub project: Option<PathBuf>,
    pub metro_port: Option<u16>,
    pub mac_port: Option<u16>,
    /// The names of the agents attached to it.
    pub agents: Vec<String>,
}

/// From the agent to the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ToApp {
    Hello {
        token: String,
        client: String,
    },
    List,
    Attach {
        session: u64,
    },
    Start {
        /// A Mac's name or key; None: the current Mac.
        mac: Option<String>,
        device: Option<String>,
    },
    /// Hands the agent's Metro to the session, before it starts.
    Metro {
        session: u64,
        port: u16,
        root: PathBuf,
    },
    Run {
        session: u64,
        rebuild: bool,
        relaunch: bool,
    },
    /// Where the agent acted, in points, for the tap dot. No reply.
    Action {
        session: u64,
        kind: String,
        x: Option<f64>,
        y: Option<f64>,
    },
    /// A tool call on `session` started (true) or ended (false), for the
    /// banner. No reply.
    Busy {
        session: u64,
        busy: bool,
    },
}

/// A line from the agent: a request carries an id, Hello, Action and Busy don't.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(flatten)]
    pub msg: ToApp,
}

/// From the app to the agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
// A few hundred bytes per message on a loopback link; boxing would only make matching clumsier.
#[allow(clippy::large_enum_variant)]
pub enum ToAgent {
    Welcome,
    Reply(Reply),
    /// The person pressed Stop at `at` ("14:02").
    Stop {
        session: u64,
        at: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<SessionInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunReply>,
}

/// How the app's run ended, and what it printed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunReply {
    pub ok: bool,
    /// The Mac was lost on the way.
    pub lost: bool,
    pub error: Option<String>,
    pub tail: Vec<String>,
    pub mac_port: Option<u16>,
    pub lines: Vec<RunLine>,
}

/// A run's result as a reply; `lines` is left empty for the caller to fill.
pub fn run_reply(r: &Result<Option<RunOutcome>>) -> RunReply {
    match r {
        Ok(Some(o)) => RunReply {
            ok: o.done.ok,
            error: o.done.error.clone(),
            tail: o.done.tail.clone(),
            mac_port: o.mac_port,
            ..Default::default()
        },
        Ok(None) => RunReply {
            lost: true,
            ..Default::default()
        },
        Err(e) => RunReply {
            error: Some(e.to_string()),
            tail: e.tail(),
            ..Default::default()
        },
    }
}

/// One line per session: "1: iPhone 17 on Mac mini (my-app, Metro :8081, used by claude-code)".
pub fn describe(sessions: &[SessionInfo]) -> String {
    if sessions.is_empty() {
        return "(no sessions)".into();
    }
    let line = |s: &SessionInfo| {
        let mut extra = Vec::new();
        if let Some(name) = s.project.as_deref().and_then(|p| p.file_name()) {
            extra.push(name.to_string_lossy().into_owned());
        }
        if let Some(port) = s.metro_port {
            extra.push(format!("Metro :{port}"));
        }
        if !s.agents.is_empty() {
            extra.push(format!("used by {}", s.agents.join(", ")));
        }
        let extra = if extra.is_empty() {
            String::new()
        } else {
            format!(" ({})", extra.join(", "))
        };
        format!("{}: {} on {}{extra}", s.id, s.simulator, s.mac_name)
    };
    sessions.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// Writes `msg` as one JSON line.
async fn write_line(
    w: &mut (impl AsyncWrite + Unpin),
    msg: &impl Serialize,
) -> std::io::Result<()> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    w.write_all(line.as_bytes()).await
}

/// Writes what `rx` gets until it closes, a write fails, or `done` ends.
fn spawn_writer<T: Serialize + Send + Sync + 'static>(
    mut w: impl AsyncWrite + Unpin + Send + 'static,
    mut rx: mpsc::UnboundedReceiver<T>,
    done: impl Future<Output: Send> + Send + 'static,
) {
    tokio::spawn(async move {
        tokio::pin!(done);
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Some(m) if write_line(&mut w, &m).await.is_ok() => {}
                    _ => return,
                },
                _ = &mut done => return,
            }
        }
    });
}

// The app's side.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentId(pub u64);
pub type AgentTx = mpsc::UnboundedSender<ToAgent>;

#[derive(Debug)]
pub enum ServerEvent {
    Joined {
        agent: AgentId,
        client: String,
        tx: AgentTx,
    },
    /// Never a Hello.
    Message {
        agent: AgentId,
        id: Option<u64>,
        msg: ToApp,
    },
    Left {
        agent: AgentId,
    },
}

/// The app's endpoint: `127.0.0.1` on a free port, nothing else.
pub async fn bind() -> std::io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await
}

/// Accepts agents until the listener fails. A connection must send a Hello with `token` within
/// HELLO_WAIT, else it's closed with nothing written. A bad line after the hello also closes it.
/// Joined is sent before the agent can read its Welcome; Left when the connection ends (only after a Joined).
pub async fn serve(
    listener: TcpListener,
    token: String,
    on: impl Fn(ServerEvent) + Send + Sync + 'static,
) {
    serve_within(listener, token, HELLO_WAIT, on).await
}

async fn serve_within(
    listener: TcpListener,
    token: String,
    wait: Duration,
    on: impl Fn(ServerEvent) + Send + Sync + 'static,
) {
    let on = Arc::new(on);
    let token = Arc::new(token);
    let mut next = 0;
    while let Ok((stream, _)) = listener.accept().await {
        next += 1;
        let (agent, on, token) = (AgentId(next), on.clone(), token.clone());
        tokio::spawn(async move { agent_conn(stream, agent, &token, wait, &*on).await });
    }
}

async fn agent_conn(
    stream: TcpStream,
    agent: AgentId,
    token: &str,
    wait: Duration,
    on: &(impl Fn(ServerEvent) + ?Sized),
) {
    let (r, w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let Ok(Ok(Some(first))) = tokio::time::timeout(wait, lines.next_line()).await else {
        return;
    };
    let client = match serde_json::from_str::<Envelope>(&first) {
        // ponytail: plain compare; the endpoint is loopback-only and the file is 0600
        Ok(Envelope {
            msg: ToApp::Hello { token: t, client },
            ..
        }) if t == token => client,
        _ => return,
    };
    let (tx, rx) = mpsc::unbounded_channel();
    // Dropped when the reader ends, which stops the writer and closes the socket
    // even while the app still holds a tx.
    let (_done, done_rx) = oneshot::channel::<()>();
    // The Welcome goes first in the queue, and the app hears Joined before the
    // agent can see it, so the app always knows an agent that's talking to it.
    let _ = tx.send(ToAgent::Welcome);
    spawn_writer(w, rx, done_rx);
    on(ServerEvent::Joined { agent, client, tx });
    while let Ok(Some(line)) = lines.next_line().await {
        match serde_json::from_str::<Envelope>(&line) {
            Ok(Envelope {
                msg: ToApp::Hello { .. },
                ..
            })
            | Err(_) => break,
            Ok(Envelope { id, msg }) => on(ServerEvent::Message { agent, id, msg }),
        }
    }
    on(ServerEvent::Left { agent });
}

// The agent's side.

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>;

/// The agent's connection to the app.
pub struct AppLink {
    tx: mpsc::UnboundedSender<Envelope>,
    pending: Pending,
    next: AtomicU64,
    stops: watch::Receiver<(u64, String)>,
    closed: Arc<AtomicBool>,
}

impl AppLink {
    /// None when no app answers: no app.json, its pid not alive, the port refusing,
    /// or no Welcome within HELLO_WAIT (a wrong token is closed by the app).
    pub async fn connect(
        store: &ConfigStore,
        client: &str,
        pid_alive: impl Fn(u32) -> bool,
    ) -> Option<AppLink> {
        let f = read_app_file(store)?;
        if !pid_alive(f.pid) {
            return None;
        }
        let hello = async {
            let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, f.port))
                .await
                .ok()?;
            let (r, mut w) = stream.into_split();
            let hello = Envelope {
                id: None,
                msg: ToApp::Hello {
                    token: f.token.clone(),
                    client: client.to_string(),
                },
            };
            write_line(&mut w, &hello).await.ok()?;
            let mut lines = BufReader::new(r).lines();
            let first = lines.next_line().await.ok()??;
            let welcome = serde_json::from_str::<ToAgent>(&first).ok()? == ToAgent::Welcome;
            welcome.then_some((lines, w))
        };
        let (mut lines, w) = tokio::time::timeout(HELLO_WAIT, hello).await.ok()??;

        let (tx, rx) = mpsc::unbounded_channel();
        // The writer ends when the AppLink (its tx) is dropped.
        spawn_writer(w, rx, std::future::pending::<()>());

        let pending: Pending = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (stop_tx, stops) = watch::channel((0, String::new()));
        let (p, c) = (pending.clone(), closed.clone());
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                match serde_json::from_str::<ToAgent>(&line) {
                    Ok(ToAgent::Reply(r)) => {
                        if let Some(s) = p.lock().unwrap().remove(&r.id) {
                            let _ = s.send(r);
                        }
                    }
                    Ok(ToAgent::Stop { at, .. }) => stop_tx.send_modify(|(n, a)| {
                        *n += 1;
                        *a = at;
                    }),
                    _ => {}
                }
            }
            // Under the lock, so a request either sees closed or gets its sender dropped.
            let mut p = p.lock().unwrap();
            c.store(true, Ordering::SeqCst);
            p.clear();
        });
        Some(AppLink {
            tx,
            pending,
            next: AtomicU64::new(0),
            stops,
            closed,
        })
    }

    /// Sends `msg` and waits for its reply. Err(APP_CLOSED) once the app is gone.
    pub async fn request(&self, msg: ToApp) -> Result<Reply> {
        let closed = || Error::Other(APP_CLOSED.into());
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = oneshot::channel();
        {
            let mut p = self.pending.lock().unwrap();
            if self.is_closed() {
                return Err(closed());
            }
            p.insert(id, tx);
        }
        let _ = self.tx.send(Envelope { id: Some(id), msg });
        rx.await.map_err(|_| closed())
    }

    /// Fire and forget (Action, Busy).
    pub fn send(&self, msg: ToApp) {
        let _ = self.tx.send(Envelope { id: None, msg });
    }

    /// Sends Busy true for `session` now, and Busy false when the guard is
    /// dropped: however the call ends (done, failed, or dropped by Stop).
    pub fn busy(&self, session: u64) -> BusyGuard {
        self.send(ToApp::Busy {
            session,
            busy: true,
        });
        BusyGuard {
            tx: self.tx.clone(),
            session,
        }
    }

    /// (count, at) of Stops received so far; starts at (0, "").
    pub fn stops(&self) -> watch::Receiver<(u64, String)> {
        self.stops.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// From [`AppLink::busy`]: Busy false on drop.
pub struct BusyGuard {
    tx: mpsc::UnboundedSender<Envelope>,
    session: u64,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(Envelope {
            id: None,
            msg: ToApp::Busy {
                session: self.session,
                busy: false,
            },
        });
    }
}

/// Tests of the CLI (unit and e2e) talk to this instead of the real app.
#[doc(hidden)]
pub mod fake {
    use super::*;
    use crate::run_ios::Style;

    pub type RunFn = Arc<
        dyn Fn(
                SessionInfo,
                bool, /*rebuild*/
                bool, /*relaunch*/
            ) -> Pin<Box<dyn Future<Output = RunReply> + Send>>
            + Send
            + Sync,
    >;

    #[derive(Default)]
    struct State {
        sessions: Vec<SessionInfo>,
        seen: Vec<ToApp>,
        agents: HashMap<AgentId, (String, AgentTx)>,
        attached: HashMap<AgentId, u64>,
        /// The store's current Mac (key, name), for Start with no sessions yet.
        current: (String, String),
    }

    impl State {
        /// Moves `agent` to `session`; a session that's gone leaves it where it was.
        fn attach(&mut self, agent: AgentId, session: u64) {
            if self.session(session).is_none() {
                return;
            }
            self.detach(agent);
            let client = self
                .agents
                .get(&agent)
                .map(|a| a.0.clone())
                .unwrap_or_default();
            if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session) {
                s.agents.push(client);
                self.attached.insert(agent, session);
            }
        }

        fn detach(&mut self, agent: AgentId) {
            let Some(was) = self.attached.remove(&agent) else {
                return;
            };
            let client = self
                .agents
                .get(&agent)
                .map(|a| a.0.clone())
                .unwrap_or_default();
            if let Some(s) = self.sessions.iter_mut().find(|s| s.id == was) {
                if let Some(i) = s.agents.iter().position(|c| *c == client) {
                    s.agents.remove(i);
                }
            }
        }

        fn session(&self, id: u64) -> Option<SessionInfo> {
            self.sessions.iter().find(|s| s.id == id).cloned()
        }
    }

    pub struct FakeApp {
        pub port: u16,
        state: Arc<Mutex<State>>,
        rt: Option<tokio::runtime::Runtime>,
    }

    impl FakeApp {
        /// Serves on its own runtime, and writes app.json (this process's pid) in `store`.
        /// List/Attach/Start/Metro/Run are answered as the app does (Metro sets only when the session has none;
        /// Start adds id max+1 on `mac` or the first session's Mac, simulator = device or "iPhone 17").
        /// Run: `run` or a default ok reply with one line "▸ Launching".
        pub fn start(
            store: &ConfigStore,
            sessions: Vec<SessionInfo>,
            run: Option<RunFn>,
        ) -> FakeApp {
            let current = store
                .load()
                .map(|c| {
                    (
                        crate::config::key(&c),
                        c.mac_name.clone().unwrap_or_default(),
                    )
                })
                .unwrap_or_default();
            let state = Arc::new(Mutex::new(State {
                sessions,
                current,
                ..Default::default()
            }));
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("a runtime");
            let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
            let port = l.local_addr().unwrap().port();
            l.set_nonblocking(true).unwrap();
            let l = {
                let _g = rt.enter();
                TcpListener::from_std(l).unwrap()
            };
            let token = crate::config::new_client_id();
            let st = state.clone();
            rt.spawn(serve(l, token.clone(), move |ev| handle(&st, &run, ev)));
            let f = AppFile {
                port,
                token,
                pid: std::process::id(),
            };
            write_app_file(store, &f).expect("app.json written");
            FakeApp {
                port,
                state,
                rt: Some(rt),
            }
        }

        /// Every message after the hellos, in order.
        pub fn seen(&self) -> Vec<ToApp> {
            self.state.lock().unwrap().seen.clone()
        }

        pub fn sessions(&self) -> Vec<SessionInfo> {
            self.state.lock().unwrap().sessions.clone()
        }

        /// As the banner's Stop: to the agents attached to `session`.
        pub fn press_stop(&self, session: u64, at: &str) {
            let st = self.state.lock().unwrap();
            for (agent, s) in &st.attached {
                if *s == session {
                    if let Some((_, tx)) = st.agents.get(agent) {
                        let _ = tx.send(ToAgent::Stop {
                            session,
                            at: at.to_string(),
                        });
                    }
                }
            }
        }

        /// As Stop session.
        pub fn remove_session(&self, id: u64) {
            let mut st = self.state.lock().unwrap();
            st.sessions.retain(|s| s.id != id);
            st.attached.retain(|_, s| *s != id);
        }
    }

    impl Drop for FakeApp {
        fn drop(&mut self) {
            // Closes every connection, as quitting the app does. Doesn't block,
            // so it's fine inside an async test too.
            if let Some(rt) = self.rt.take() {
                rt.shutdown_background();
            }
        }
    }

    fn handle(state: &Arc<Mutex<State>>, run: &Option<RunFn>, ev: ServerEvent) {
        let mut st = state.lock().unwrap();
        let (agent, id, msg) = match ev {
            ServerEvent::Joined { agent, client, tx } => {
                st.agents.insert(agent, (client, tx));
                return;
            }
            ServerEvent::Left { agent } => {
                st.detach(agent);
                st.agents.remove(&agent);
                return;
            }
            ServerEvent::Message { agent, id, msg } => (agent, id, msg),
        };
        st.seen.push(msg.clone());
        let Some(id) = id else { return };
        let Some(tx) = st.agents.get(&agent).map(|a| a.1.clone()) else {
            return;
        };
        let mut reply = Reply {
            id,
            ..Default::default()
        };
        match msg {
            ToApp::List => reply.sessions = Some(st.sessions.clone()),
            ToApp::Attach { session } => {
                st.attach(agent, session);
                match st.session(session) {
                    Some(s) => reply.session = Some(s),
                    None => reply.sessions = Some(st.sessions.clone()),
                }
            }
            ToApp::Start { mac, device } => {
                let on = st
                    .sessions
                    .iter()
                    .find(|s| mac.as_ref().is_none_or(|m| s.mac == *m || s.mac_name == *m))
                    .map(|s| (s.mac.clone(), s.mac_name.clone()));
                let (mac, mac_name) = match (on, mac) {
                    (Some(found), _) => found,
                    (None, Some(m)) => (m.clone(), m),
                    (None, None) => st.current.clone(),
                };
                let id = st.sessions.iter().map(|s| s.id).max().unwrap_or(0) + 1;
                st.sessions.push(SessionInfo {
                    id,
                    mac,
                    mac_name,
                    udid: format!("UDID-{id}"),
                    simulator: device.unwrap_or_else(|| "iPhone 17".into()),
                    ..Default::default()
                });
                st.attach(agent, id);
                reply.session = st.session(id);
            }
            ToApp::Metro {
                session,
                port,
                root,
            } => {
                if let Some(s) = st.sessions.iter_mut().find(|s| s.id == session) {
                    if s.metro_port.is_none() {
                        s.metro_port = Some(port);
                        s.project = Some(root);
                    }
                }
                match st.session(session) {
                    Some(s) => reply.session = Some(s),
                    None => reply.error = Some(gone(session)),
                }
            }
            ToApp::Run {
                session,
                rebuild,
                relaunch,
            } => {
                let Some(s) = st.session(session) else {
                    reply.error = Some(gone(session));
                    let _ = tx.send(ToAgent::Reply(reply));
                    return;
                };
                let run = run.clone();
                tokio::spawn(async move {
                    reply.run = Some(match run {
                        Some(run) => run(s, rebuild, relaunch).await,
                        None => RunReply {
                            ok: true,
                            lines: vec![RunLine::new(Style::Cyan, "▸ Launching")],
                            ..Default::default()
                        },
                    });
                    let _ = tx.send(ToAgent::Reply(reply));
                });
                return;
            }
            ToApp::Hello { .. } | ToApp::Action { .. } | ToApp::Busy { .. } => return,
        }
        let _ = tx.send(ToAgent::Reply(reply));
    }

    fn gone(session: u64) -> String {
        format!("Session {session} is gone.")
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeApp;
    use super::*;
    use crate::run::{Recent, RunDone};
    use crate::run_ios::{RunOutcome, Style};
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn temp_store() -> (tempfile::TempDir, ConfigStore) {
        let d = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(d.path());
        (d, store)
    }

    #[cfg(unix)]
    fn mode(p: PathBuf) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode()
    }

    fn info(id: u64) -> SessionInfo {
        SessionInfo {
            id,
            mac: "mac-1".into(),
            mac_name: "Mac mini".into(),
            udid: format!("UDID-{id}"),
            simulator: "iPhone 17".into(),
            ..Default::default()
        }
    }

    fn closed_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// A server on its own runtime, so a test can drop the app's side.
    fn serve_apart(
        token: &str,
        on: impl Fn(ServerEvent) + Send + Sync + 'static,
    ) -> (tokio::runtime::Runtime, u16) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        l.set_nonblocking(true).unwrap();
        let l = {
            let _g = rt.enter();
            tokio::net::TcpListener::from_std(l).unwrap()
        };
        rt.spawn(serve(l, token.to_string(), on));
        (rt, port)
    }

    #[test]
    fn app_file_is_private_and_round_trips() {
        let (_d, store) = temp_store();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(app_file(&store), "{}").unwrap();
            std::fs::set_permissions(app_file(&store), std::fs::Permissions::from_mode(0o644))
                .unwrap();
        }
        let f = AppFile {
            port: 50123,
            token: "t0k".into(),
            pid: 42,
        };
        write_app_file(&store, &f).unwrap();
        assert_eq!(read_app_file(&store), Some(f));
        #[cfg(unix)]
        assert_eq!(mode(app_file(&store)) & 0o777, 0o600);
    }

    #[test]
    fn remove_app_file_leaves_another_apps_file() {
        let (_d, store) = temp_store();
        let f = AppFile {
            port: 1,
            token: "t".into(),
            pid: 42,
        };
        write_app_file(&store, &f).unwrap();
        remove_app_file(&store, 7);
        assert_eq!(read_app_file(&store), Some(f));
        remove_app_file(&store, 42);
        assert!(!app_file(&store).exists());
    }

    #[test]
    fn wire_shapes() {
        fn both<T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
            v: T,
            text: &str,
        ) {
            assert_eq!(serde_json::to_string(&v).unwrap(), text);
            assert_eq!(serde_json::from_str::<T>(text).unwrap(), v);
        }
        let env = |id: Option<u64>, msg| Envelope { id, msg };
        let full = SessionInfo {
            id: 1,
            mac: "k".into(),
            mac_name: "Mac mini".into(),
            udid: "UDID-1".into(),
            simulator: "iPhone 17".into(),
            project: Some("/p/app".into()),
            metro_port: Some(8081),
            mac_port: Some(18081),
            agents: vec!["claude-code".into()],
        };
        let full_text = r#"{"id":1,"mac":"k","macName":"Mac mini","udid":"UDID-1","simulator":"iPhone 17","project":"/p/app","metroPort":8081,"macPort":18081,"agents":["claude-code"]}"#;

        both(
            env(
                None,
                ToApp::Hello {
                    token: "x".into(),
                    client: "claude-code".into(),
                },
            ),
            r#"{"t":"hello","token":"x","client":"claude-code"}"#,
        );
        both(ToAgent::Welcome, r#"{"t":"welcome"}"#);
        both(env(Some(1), ToApp::List), r#"{"id":1,"t":"list"}"#);
        both(
            ToAgent::Reply(Reply {
                id: 1,
                sessions: Some(vec![full.clone()]),
                ..Default::default()
            }),
            &format!(r#"{{"t":"reply","id":1,"sessions":[{full_text}]}}"#),
        );
        both(
            env(Some(2), ToApp::Attach { session: 3 }),
            r#"{"id":2,"t":"attach","session":3}"#,
        );
        both(
            ToAgent::Reply(Reply {
                id: 2,
                session: Some(full.clone()),
                ..Default::default()
            }),
            &format!(r#"{{"t":"reply","id":2,"session":{full_text}}}"#),
        );
        both(
            env(
                Some(3),
                ToApp::Start {
                    mac: None,
                    device: Some("iPad Air".into()),
                },
            ),
            r#"{"id":3,"t":"start","mac":null,"device":"iPad Air"}"#,
        );
        both(
            ToAgent::Reply(Reply {
                id: 3,
                error: Some("No simulator matches \"iPad Air\".".into()),
                ..Default::default()
            }),
            r#"{"t":"reply","id":3,"error":"No simulator matches \"iPad Air\"."}"#,
        );
        both(
            env(
                Some(4),
                ToApp::Metro {
                    session: 3,
                    port: 8081,
                    root: "/p/app".into(),
                },
            ),
            r#"{"id":4,"t":"metro","session":3,"port":8081,"root":"/p/app"}"#,
        );
        both(
            env(
                Some(5),
                ToApp::Run {
                    session: 3,
                    rebuild: false,
                    relaunch: false,
                },
            ),
            r#"{"id":5,"t":"run","session":3,"rebuild":false,"relaunch":false}"#,
        );
        both(
            ToAgent::Reply(Reply {
                id: 5,
                run: Some(RunReply {
                    ok: true,
                    mac_port: Some(18081),
                    lines: vec![RunLine::new(Style::Cyan, "▸ Syncing")],
                    ..Default::default()
                }),
                ..Default::default()
            }),
            r#"{"t":"reply","id":5,"run":{"ok":true,"lost":false,"error":null,"tail":[],"macPort":18081,"lines":[{"style":"cyan","text":"▸ Syncing"}]}}"#,
        );
        both(
            env(
                None,
                ToApp::Action {
                    session: 3,
                    kind: "tap".into(),
                    x: Some(120.5),
                    y: Some(300.0),
                },
            ),
            r#"{"t":"action","session":3,"kind":"tap","x":120.5,"y":300.0}"#,
        );
        both(
            env(
                None,
                ToApp::Busy {
                    session: 3,
                    busy: true,
                },
            ),
            r#"{"t":"busy","session":3,"busy":true}"#,
        );
        both(
            ToAgent::Stop {
                session: 3,
                at: "14:02".into(),
            },
            r#"{"t":"stop","session":3,"at":"14:02"}"#,
        );
    }

    #[tokio::test]
    async fn endpoint_binds_loopback_only() {
        let l = bind().await.unwrap();
        assert_eq!(l.local_addr().unwrap().ip(), Ipv4Addr::LOCALHOST);
    }

    #[tokio::test]
    async fn wrong_token_is_closed_without_a_reply() {
        let seen = Arc::new(Mutex::new(0));
        let l = bind().await.unwrap();
        let port = l.local_addr().unwrap().port();
        let s = seen.clone();
        let wait = Duration::from_millis(200);
        tokio::spawn(serve_within(l, "right".into(), wait, move |_| {
            *s.lock().unwrap() += 1
        }));
        for first in [
            Some(r#"{"t":"hello","token":"wrong","client":"x"}"#),
            Some(r#"{"id":1,"t":"list"}"#),
            None, // silence: closed after the wait
        ] {
            let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            if let Some(line) = first {
                c.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            }
            let mut got = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(3), c.read_to_end(&mut got));
            read.await.expect("closed").unwrap();
            assert!(got.is_empty(), "{first:?} got {got:?}");
        }
        assert_eq!(*seen.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn requests_get_their_replies_and_stops_arrive() {
        let (_d, store) = temp_store();
        let tx: Arc<Mutex<Option<AgentTx>>> = Arc::default();
        let joined: Arc<Mutex<Vec<String>>> = Arc::default();
        let (t, j) = (tx.clone(), joined.clone());
        let (rt, port) = serve_apart("tok", move |ev| match ev {
            ServerEvent::Joined { client, tx, .. } => {
                j.lock().unwrap().push(client);
                *t.lock().unwrap() = Some(tx);
            }
            ServerEvent::Message {
                id: Some(n),
                msg: ToApp::List,
                ..
            } => {
                let reply = Reply {
                    id: n,
                    sessions: Some(vec![info(n)]),
                    ..Default::default()
                };
                let _ = t
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .send(ToAgent::Reply(reply));
            }
            _ => {}
        });
        let f = AppFile {
            port,
            token: "tok".into(),
            pid: std::process::id(),
        };
        write_app_file(&store, &f).unwrap();
        let link = AppLink::connect(&store, "claude-code", |_| true)
            .await
            .expect("connects");
        assert_eq!(*joined.lock().unwrap(), vec!["claude-code".to_string()]);

        let (a, b) = tokio::join!(link.request(ToApp::List), link.request(ToApp::List));
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_ne!(a.id, b.id);
        assert_eq!(a.sessions.unwrap()[0].id, a.id);
        assert_eq!(b.sessions.unwrap()[0].id, b.id);

        let mut stops = link.stops();
        assert_eq!(*stops.borrow(), (0, String::new()));
        let stop = ToAgent::Stop {
            session: 1,
            at: "14:02".into(),
        };
        tx.lock().unwrap().as_ref().unwrap().send(stop).unwrap();
        stops.changed().await.unwrap();
        assert_eq!(*stops.borrow(), (1, "14:02".to_string()));

        rt.shutdown_background();
        let e = link.request(ToApp::List).await.unwrap_err();
        assert_eq!(e.to_string(), APP_CLOSED);
        assert!(link.is_closed());
    }

    #[tokio::test]
    async fn a_stale_app_file_counts_as_no_app() {
        let (_d, store) = temp_store();
        assert!(AppLink::connect(&store, "x", |_| true).await.is_none());
        let (rt, port) = serve_apart("tok", |_| {});
        let mut f = AppFile {
            port,
            token: "tok".into(),
            pid: 42,
        };
        write_app_file(&store, &f).unwrap();
        assert!(AppLink::connect(&store, "x", |_| false).await.is_none());
        assert!(AppLink::connect(&store, "x", |_| true).await.is_some());
        f.port = closed_port();
        write_app_file(&store, &f).unwrap();
        assert!(AppLink::connect(&store, "x", |_| true).await.is_none());
        rt.shutdown_background();
    }

    #[test]
    fn run_reply_from_each_outcome() {
        let done = RunDone {
            ok: true,
            ..Default::default()
        };
        let ok = run_reply(&Ok(Some(RunOutcome {
            done,
            recent: Recent::default(),
            mac_port: Some(18081),
        })));
        assert!(ok.ok && !ok.lost);
        assert_eq!(ok.mac_port, Some(18081));
        let lost = run_reply(&Ok(None));
        assert!(!lost.ok && lost.lost);
        let err = run_reply(&Err(Error::Other("boom".into())));
        assert!(!err.ok && !err.lost);
        assert_eq!(err.error.as_deref(), Some("boom"));
    }

    #[test]
    fn describe_lists_each_session() {
        let mut a = info(1);
        a.project = Some("/p/my-app".into());
        a.metro_port = Some(8081);
        a.agents = vec!["claude-code".into()];
        let mut b = info(2);
        b.simulator = "iPad Air".into();
        assert_eq!(
            describe(&[a, b]),
            "1: iPhone 17 on Mac mini (my-app, Metro :8081, used by claude-code)\n2: iPad Air on Mac mini"
        );
        assert_eq!(describe(&[]), "(no sessions)");
    }

    #[tokio::test]
    async fn fake_app_answers_as_the_app_does() {
        let (_d, store) = temp_store();
        let app = FakeApp::start(&store, vec![info(1)], None);
        let a = AppLink::connect(&store, "claude-code", |_| true)
            .await
            .unwrap();
        let b = AppLink::connect(&store, "cursor", |_| true).await.unwrap();

        let r = a.request(ToApp::List).await.unwrap();
        assert_eq!(r.sessions.unwrap().len(), 1);
        let start = ToApp::Start {
            mac: None,
            device: Some("iPad Air".into()),
        };
        let s = b.request(start).await.unwrap().session.unwrap();
        assert_eq!((s.id, s.mac.as_str()), (2, "mac-1"));
        assert_eq!(s.simulator, "iPad Air");
        assert_eq!(s.agents, vec!["cursor".to_string()]);

        let s = a.request(ToApp::Attach { session: 1 }).await.unwrap();
        assert_eq!(s.session.unwrap().agents, vec!["claude-code".to_string()]);
        let gone = a.request(ToApp::Attach { session: 9 }).await.unwrap();
        assert!(gone.session.is_none());
        assert_eq!(gone.sessions.unwrap().len(), 2);

        let metro = |root: &str| ToApp::Metro {
            session: 1,
            port: 8081,
            root: root.into(),
        };
        let s = a.request(metro("/p/one")).await.unwrap().session.unwrap();
        assert_eq!(
            (s.metro_port, s.project.clone()),
            (Some(8081), Some("/p/one".into()))
        );
        let s = a.request(metro("/p/two")).await.unwrap().session.unwrap();
        assert_eq!(s.project, Some("/p/one".into()));

        let run = ToApp::Run {
            session: 1,
            rebuild: false,
            relaunch: false,
        };
        let r = a.request(run).await.unwrap().run.unwrap();
        assert!(r.ok);
        assert_eq!(r.lines, vec![RunLine::new(Style::Cyan, "▸ Launching")]);

        let (mut sa, sb) = (a.stops(), b.stops());
        app.press_stop(1, "14:02");
        sa.changed().await.unwrap();
        assert_eq!(*sa.borrow(), (1, "14:02".to_string()));
        // b is on session 2: a round trip later it still saw no Stop.
        b.request(ToApp::List).await.unwrap();
        assert_eq!(sb.borrow().0, 0);

        app.remove_session(1);
        assert_eq!(app.sessions().len(), 1);
        assert!(app.seen().contains(&ToApp::List));
    }
}
