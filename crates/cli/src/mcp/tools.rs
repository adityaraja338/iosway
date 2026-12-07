//! The 27 tools of `iosway mcp` and the state they share: the link to the
//! iosway app and the session it attached, the Metro this server owns, and
//! the native log reader. Every tool but the session ones, `app_status` and
//! `list_devices` acts on the attached session's Mac and simulator.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use iosway_core::app_link::{describe, AppLink, Reply, SessionInfo, ToApp, APP_CLOSED};
use iosway_core::metro::{metro_running, reload};
use iosway_core::sync::{find_project_root, project_id};
use iosway_core::types::{
    CrashQuery, LogsQuery, SimRequest, UiAction, UiDescribe, UiIdle, UiScreen,
};
use iosway_core::{Client, ConfigStore, Error, Result};
use serde_json::{json, Value};
use tokio::sync::watch;

use super::app::{find_or_start, gone_text, pick, same_project, Attached, Pick, APP_WAIT};
use super::metro::{MetroState, OwnedMetro, Ring};
use crate::cmd::{ready_for, ready_with};
use iosway_core::run_ios::{RunLine, Style};

/// How `iosway mcp` opens the app when none answers. Tests never start the real one.
#[cfg(not(test))]
const START_APP: fn() -> Result<()> = super::app::start_app;
#[cfg(test)]
const START_APP: fn() -> Result<()> = || Err(Error::Other("Tests never start the app.".into()));

/// Lines `logs` returns per call; the rest wait for the next call.
const MAX_LINES: usize = 200;
/// Default screenshot width (`full: true` for the device's own).
const SCREENSHOT_WIDTH: u32 = 400;
/// How long `run_app` (and the relaunch after "not ready") waits for the app to settle.
const SETTLE_MS: u64 = 10_000;
/// Run output lines `run_app` returns.
const STEPS_SHOWN: usize = 30;
/// Labels Expo's loading screens start with while the JS bundle loads.
const LOADING: [&str; 2] = ["Bundling", "Loading from"];
/// How long `settled_screen` waits for the bundle, looking this often.
#[cfg(not(test))]
const BUNDLE_WAIT: (Duration, Duration) = (Duration::from_secs(90), Duration::from_millis(500));
#[cfg(test)]
const BUNDLE_WAIT: (Duration, Duration) = (Duration::from_millis(300), Duration::from_millis(20));
const THEIR_METRO: &str = "Metro was started outside iosway mcp; its output is in that terminal.";
/// The tools `--read-only` keeps: none of them changes the app or the simulator.
const READ_ONLY: [&str; 9] = [
    "list_sessions",
    "attach_session",
    "app_status",
    "list_devices",
    "screenshot",
    "describe_ui",
    "wait_for",
    "logs",
    "crashes",
];
/// What `simctl privacy grant` takes (the host's `PRIVACY_SERVICES`).
const SERVICES: [&str; 13] = [
    "all",
    "calendar",
    "contacts",
    "location",
    "location-always",
    "photos",
    "photos-add",
    "media-library",
    "microphone",
    "motion",
    "reminders",
    "siri",
    "camera",
];

/// The tools as `tools/list` gives them: all, or with `read_only` only [`READ_ONLY`].
pub(super) fn list(read_only: bool) -> Vec<Value> {
    all_tools()
        .into_iter()
        .filter(|t| !read_only || READ_ONLY.iter().any(|n| t["name"] == *n))
        .collect()
}

fn all_tools() -> Vec<Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let n = |d: &str| json!({ "type": "number", "description": d });
    let b = |d: &str| json!({ "type": "boolean", "description": d });
    vec![
        tool("list_sessions", "The iosway app's sessions (one Mac and one simulator each): id, Mac, simulator, project, Metro port, attached agents, and which one this server uses.", json!({}), &[]),
        tool("attach_session", "Use session id for every later call (from list_sessions).", json!({
            "id": n("The session's id."),
        }), &["id"]),
        tool("start_session", "Start a new session in the iosway app (a new tab) and use it: on mac (name, default the current Mac) with device (simulator name or UDID, default a free one).", json!({
            "mac": s("The Mac's name (default: the current Mac)."),
            "device": s("Simulator name or UDID (default: a free one)."),
        }), &[]),
        tool("app_status", "Where things stand: is the Mac reachable, does it have the agent tools and idb_companion, is Metro running (and started by this server), which project and simulator. Cheap; call it first.", json!({}), &[]),
        tool("run_app", "Get the app on the simulator: starts Metro if nothing runs on its port, syncs the project to the Mac, builds only if native code changed, installs, launches, then describes the screen. Call it before checking a change, and again after native changes.", json!({
            "device": s("Simulator name or UDID; it must be the session's (start_session for another)."),
            "rebuild": b("Force a native build."),
        }), &[]),
        tool("reload_app", "Reload the app's JavaScript (relaunches the app if Metro can't). Use it when Fast Refresh didn't pick a change up; returns the screen once it settles.", json!({}), &[]),
        tool("screenshot", "A PNG of the simulator screen, 400 px wide unless full. Use it to see layout, colours and images that describe_ui can't tell you.", json!({
            "full": b("Full resolution instead of 400 px wide."),
        }), &[]),
        tool("describe_ui", "The screen as JSON: each element's role, label, value, id (testID), frame in points and enabled. Interactable elements by default. errorScreen is set when the red error screen shows. Use it to check what's on screen and to find what to tap.", json!({
            "all": b("Every element, including static text and containers."),
            "match": s("Only elements whose label, value or id contains this text."),
        }), &[]),
        tool("tap", "Tap an element by label, id or text, or a point. Fails listing the elements if none or several match (then pass index).", json!({
            "label": s("The element's accessibility label (exact, else case-insensitive substring)."),
            "id": s("The element's accessibility identifier (testID)."),
            "text": s("Text the element's label or value contains."),
            "index": n("Which match to tap when several match (0-based)."),
            "x": n("X in points, with y, instead of an element."),
            "y": n("Y in points."),
        }), &[]),
        tool("type_text", "Type text with the keyboard into the focused field, or tap the field labelled label first.", json!({
            "text": s("What to type (US keyboard characters)."),
            "label": s("Tap the field with this label first."),
        }), &["text"]),
        tool("scroll", "Scroll the screen's content, e.g. down to reveal elements below the fold.", json!({
            "direction": { "type": "string", "enum": ["up", "down", "left", "right"], "description": "Which way the content moves into view: down shows what's below." },
            "amount": n("Fraction of the screen, 0.1 to 0.9 (default 0.5)."),
        }), &["direction"]),
        tool("swipe", "Swipe from one point to another (points, as in describe_ui frames): for gestures scroll doesn't cover, like dismissing a sheet.", json!({
            "x": n("Start x."), "y": n("Start y."), "x2": n("End x."), "y2": n("End y."),
        }), &["x", "y", "x2", "y2"]),
        tool("press_button", "Press a hardware button: home leaves the app, lock locks the screen.", json!({
            "button": { "type": "string", "enum": ["home", "lock"], "description": "Which button." },
        }), &["button"]),
        tool("wait_for", "Wait until an element with label or text appears (or is gone), or with neither until the UI is idle. Use it after an action before checking the result. Times out with what the screen showed.", json!({
            "label": s("Wait for an element with this label."),
            "text": s("Wait for an element whose label or value contains this text."),
            "gone": b("Wait until it's gone instead."),
            "timeout_ms": n("Up to this long (default 5000, max 30000)."),
        }), &[]),
        tool("logs", "New log lines since the last call (up to 200 at a time): metro has JS console output and bundling errors, native has the app's simulator log. Read them when something didn't work.", json!({
            "source": { "type": "string", "enum": ["metro", "native"], "description": "metro (JS) or native (the app process)." },
        }), &["source"]),
        tool("list_devices", "The Mac's simulators: name, udid, iOS version and whether each is booted. Use a name with start_session.", json!({}), &[]),
        tool("boot_device", "Boot the session's simulator (start_session for another).", json!({
            "device": s("Simulator name or UDID; it must be the session's."),
        }), &["device"]),
        tool("open_url", "Open a link in the simulator: a deep link (myapp://…) or a universal link, to check the app handles it.", json!({
            "url": s("The link to open."),
        }), &["url"]),
        tool("set_appearance", "Switch the simulator to dark or light mode, to check the app in both.", json!({
            "mode": { "type": "string", "enum": ["dark", "light"], "description": "dark or light." },
        }), &["mode"]),
        tool("set_location", "Set the simulator's GPS location to lat, lon, or clear it.", json!({
            "lat": n("Latitude, -90 to 90 (with lon)."),
            "lon": n("Longitude, -180 to 180 (with lat)."),
            "clear": b("Clear the location instead."),
        }), &[]),
        tool("send_push", "Send a push notification to the app under test (the one run_app launched).", json!({
            "payload": { "type": "object", "description": "The APNs JSON payload, e.g. {\"aps\":{\"alert\":\"Hi\"}}." },
        }), &["payload"]),
        tool("long_press", "Press and hold an element by label, id or text, or a point, e.g. for context menus. Fails listing the elements if none or several match (then pass index).", json!({
            "label": s("The element's accessibility label (exact, else case-insensitive substring)."),
            "id": s("The element's accessibility identifier (testID)."),
            "text": s("Text the element's label or value contains."),
            "index": n("Which match to press when several match (0-based)."),
            "x": n("X in points, with y, instead of an element."),
            "y": n("Y in points."),
            "seconds": n("How long to hold, 0.3 to 5 (default 1)."),
        }), &[]),
        tool("record_start", "Start recording the simulator screen as video; record_stop saves it.", json!({}), &[]),
        tool("record_stop", "Stop the recording and save the MP4 on this computer. Returns the file's path and size, not the video.", json!({
            "path": s("Where to save it (default: an iosway-recording-<time>.mp4 in the temp folder)."),
        }), &[]),
        tool("crashes", "The app's crash reports on the Mac, newest first (up to 5): exception, reason and the crashed thread's top frames. Read them when the app vanished or relaunched.", json!({
            "since": s("Only reports from this time on (ISO 8601, e.g. 2026-12-04T09:00:00Z)."),
        }), &[]),
        tool("grant_permission", "Grant the app under test a permission (camera, photos, location, …) so the system prompt doesn't show.", json!({
            "service": { "type": "string", "enum": SERVICES, "description": "Which permission; all grants every one." },
        }), &["service"]),
        tool("erase_device", "Wipes the simulator: every app and its data. Run run_app again afterwards.", json!({}), &[]),
    ]
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
    })
}

/// The server's state between calls.
pub(super) struct Tools {
    store: ConfigStore,
    /// Where the project is looked for.
    dir: PathBuf,
    /// The agent's name (MCP's clientInfo), which the app shows.
    pub(super) client_name: String,
    /// The app, connected at the first call that needs it.
    link: Option<AppLink>,
    attached: Attached,
    /// The link's Stop count already answered with [`stopped_text`].
    stop_seen: u64,
    /// `--device`: only for a session this server starts.
    device: Option<String>,
    /// `--metro-port`: for a session that has no Metro yet.
    metro_port: u16,
    /// Set by `run_app`; an owned Metro is stopped when this is dropped.
    metro: Option<MetroState>,
    metro_cursor: usize,
    native: Option<NativeLogs>,
    /// `--read-only`: only [`READ_ONLY`] are listed and served.
    pub(super) read_only: bool,
}

/// The app's native log, read in the background from the first time it's wanted.
struct NativeLogs {
    /// The simulator it reads.
    udid: String,
    lines: Arc<Mutex<Ring>>,
    task: tokio::task::JoinHandle<()>,
    cursor: usize,
}

impl Drop for Tools {
    fn drop(&mut self) {
        if let Some(n) = &self.native {
            n.task.abort();
        }
    }
}

impl Tools {
    pub(super) fn new(
        store: ConfigStore,
        dir: PathBuf,
        device: Option<String>,
        metro_port: u16,
    ) -> Tools {
        Tools {
            store,
            dir,
            client_name: "An AI agent".into(),
            link: None,
            attached: Attached::None,
            stop_seen: 0,
            device,
            metro_port,
            metro: None,
            metro_cursor: 0,
            native: None,
            read_only: false,
        }
    }

    /// The link's Stop watch, if connected, with the Stops so far marked
    /// seen: it changes on the next one.
    pub(super) fn stops(&self) -> Option<watch::Receiver<(u64, String)>> {
        self.link.as_ref().map(|l| {
            let mut rx = l.stops();
            rx.borrow_and_update();
            rx
        })
    }

    /// The `tools/call` result for `name`, or None for an unknown tool. A
    /// failure is a result with `isError`, never an `Err`.
    pub(super) async fn call(&mut self, name: &str, args: &Value) -> Option<Value> {
        if !all_tools().iter().any(|t| t["name"] == name) {
            return None;
        }
        // A Stop since the last call: this call does nothing but say so, once.
        if let Some(rx) = self.stops() {
            let (n, at) = rx.borrow().clone();
            if n > self.stop_seen {
                self.stop_seen = n;
                return Some(result(stopped_text(&at), true));
            }
        }
        if self.read_only && !READ_ONLY.contains(&name) {
            let why = format!(
                "iosway mcp runs read-only (--read-only): {name} changes the app or the simulator."
            );
            return Some(result(why, true));
        }
        let r = match name {
            "list_sessions" => self.list_sessions().await,
            "attach_session" => self.attach_session(args).await,
            "start_session" => self.start_session(args).await,
            // These two never start a session.
            "app_status" => self.app_status().await,
            "list_devices" => self.list_devices().await,
            _ => match self.session().await {
                Ok(s) => {
                    // The app's banner shows while this runs.
                    let _busy = self.link.as_ref().map(|l| l.busy(s.id));
                    self.on_session(&s, name, args).await
                }
                Err(e) => Err(e),
            },
        };
        Some(r.unwrap_or_else(|e| result(message(&e), true)))
    }

    /// The tools that act on session `s`.
    async fn on_session(&mut self, s: &SessionInfo, name: &str, args: &Value) -> Result<Value> {
        match name {
            "run_app" => self.run_app(s, args).await,
            "reload_app" => self.reload_app(s).await,
            "screenshot" => self.screenshot(s, args).await,
            "describe_ui" => self.describe_ui(s, args).await,
            "tap" => self.act(s, "tap", args).await,
            "type_text" => self.act(s, "type", args).await,
            "scroll" => self.act(s, "scroll", args).await,
            "swipe" => self.swipe(s, args).await,
            "press_button" => self.press_button(s, args).await,
            "wait_for" => self.wait_for(s, args).await,
            "logs" => self.logs(s, args).await,
            "boot_device" => self.boot_device(s, args).await,
            "open_url" => match str_arg(args, "url") {
                Some(url) => self.sim(s, "url", Some(json!(url))).await,
                None => Err(Error::Other("open_url needs url.".into())),
            },
            "set_appearance" => match args["mode"].as_str() {
                Some(m @ ("dark" | "light")) => self.sim(s, m, None).await,
                _ => Err(Error::Other("mode must be \"dark\" or \"light\".".into())),
            },
            "set_location" => match location(args) {
                Ok(v) => self.sim(s, "location", Some(json!(v))).await,
                Err(e) => Err(e),
            },
            "send_push" => match &args["payload"] {
                p @ Value::Object(_) => self.sim(s, "push", Some(p.clone())).await,
                _ => Err(Error::Other(
                    "payload must be a JSON object, e.g. {\"aps\":{\"alert\":\"Hi\"}}.".into(),
                )),
            },
            "long_press" => self.act(s, "longpress", args).await,
            "record_start" => self.record_start(s).await,
            "record_stop" => self.record_stop(s, args).await,
            "crashes" => self.crashes(s, args).await,
            "grant_permission" => match str_arg(args, "service") {
                Some(v) => self.sim(s, "grant", Some(json!(v))).await,
                None => Err(Error::Other(format!(
                    "grant_permission needs service, one of: {}.",
                    SERVICES.join(", ")
                ))),
            },
            "erase_device" => self.sim(s, "erase", None).await,
            _ => unreachable!("{name} is in all_tools()"),
        }
    }

    /// The link to the app, (re)connected (or the app started) when there's
    /// none or it closed. A new app has new session ids, so the session this
    /// server was using is gone.
    async fn link(&mut self) -> Result<&AppLink> {
        if self.link.as_ref().is_none_or(AppLink::is_closed) {
            self.link = None;
            let link = find_or_start(&self.store, &self.client_name, APP_WAIT, START_APP).await?;
            if let Attached::To(was) = &self.attached {
                let now = link.request(ToApp::List).await?.sessions;
                let text = gone_text(was, "is gone: iosway was closed", &now.unwrap_or_default());
                self.attached = Attached::Gone(text);
            }
            self.link = Some(link);
            // A new link counts its Stops from 0.
            self.stop_seen = 0;
        }
        Ok(self.link.as_ref().expect("just connected"))
    }

    /// The link as it is, for calls made after `session()` connected it.
    fn app(&self) -> Result<&AppLink> {
        self.link
            .as_ref()
            .ok_or_else(|| Error::Other(APP_CLOSED.into()))
    }

    /// Asks the app; its `error` is an Err.
    async fn ask(&mut self, msg: ToApp) -> Result<Reply> {
        let r = self.link().await?.request(msg).await?;
        match r.error {
            Some(e) => Err(Error::Other(e)),
            None => Ok(r),
        }
    }

    async fn sessions(&mut self) -> Result<Vec<SessionInfo>> {
        Ok(self.ask(ToApp::List).await?.sessions.unwrap_or_default())
    }

    /// The attached session, fresh from the app (its Metro and ports
    /// change), or None when none is attached yet. A stopped or gone
    /// session errors until attach_session or start_session.
    async fn attached(&mut self) -> Result<Option<SessionInfo>> {
        self.link().await?;
        let was = match &self.attached {
            Attached::None => return Ok(None),
            Attached::Gone(text) => return Err(Error::Other(text.clone())),
            Attached::To(was) => was.clone(),
        };
        let r = self.ask(ToApp::Attach { session: was.id }).await?;
        match r.session {
            Some(s) => {
                self.attached = Attached::To(s.clone());
                Ok(Some(s))
            }
            None => {
                let now = r.sessions.unwrap_or_default();
                let text = gone_text(&was, "was stopped in iosway", &now);
                self.attached = Attached::Gone(text.clone());
                Err(Error::Other(text))
            }
        }
    }

    /// The session for this call: the attached one, else the only one, else
    /// a new one (never under --read-only); several are an error that lists them.
    async fn session(&mut self) -> Result<SessionInfo> {
        if let Some(s) = self.attached().await? {
            return Ok(s);
        }
        let sessions = self.sessions().await?;
        match pick(&sessions, !self.read_only) {
            Pick::Use(id) => self.attach(id).await,
            Pick::Start => self.start(None, self.device.clone()).await,
            Pick::Error(text) => Err(Error::Other(text)),
        }
    }

    async fn attach(&mut self, id: u64) -> Result<SessionInfo> {
        let r = self.ask(ToApp::Attach { session: id }).await?;
        let s = r.session.ok_or_else(|| {
            let now = r.sessions.unwrap_or_default();
            Error::Other(format!(
                "iosway has no session {id}. Sessions now:\n{}",
                describe(&now)
            ))
        })?;
        self.attached = Attached::To(s.clone());
        Ok(s)
    }

    async fn start(&mut self, mac: Option<String>, device: Option<String>) -> Result<SessionInfo> {
        let r = self.ask(ToApp::Start { mac, device }).await?;
        let s = r
            .session
            .ok_or_else(|| Error::Other("iosway didn't start the session.".into()))?;
        self.attached = Attached::To(s.clone());
        Ok(s)
    }

    async fn list_sessions(&mut self) -> Result<Value> {
        // Refreshed first, so a stopped one shows as not attached.
        let attached = self.attached().await.ok().flatten().map(|s| s.id);
        let sessions = self.sessions().await?;
        Ok(result(
            json!({ "sessions": sessions, "attached": attached }),
            false,
        ))
    }

    async fn attach_session(&mut self, args: &Value) -> Result<Value> {
        let Some(id) = args["id"].as_u64() else {
            return Err(Error::Other(
                "attach_session needs id (a number from list_sessions).".into(),
            ));
        };
        let s = self.attach(id).await?;
        Ok(result(serde_json::to_value(s)?, false))
    }

    async fn start_session(&mut self, args: &Value) -> Result<Value> {
        let s = self
            .start(str_arg(args, "mac"), str_arg(args, "device"))
            .await?;
        Ok(result(serde_json::to_value(s)?, false))
    }

    /// A client for the Mac of `s` (else the current Mac), woken or re-found
    /// if need be, marking its calls as an agent's for the host's log.
    async fn mac_client(&self, s: Option<&SessionInfo>) -> Result<Client> {
        let cfg = match s {
            Some(s) => ready_for(&self.store, &s.mac, &mut to_stderr).await?,
            None => ready_with(&self.store, &mut to_stderr).await?,
        };
        Ok(Client::new(cfg).with_caller("mcp"))
    }

    async fn client_for(&self, s: &SessionInfo) -> Result<Client> {
        self.mac_client(Some(s)).await
    }

    /// The project id, when the server runs inside a project (the host finds
    /// the app under test from it).
    fn project(&self) -> Option<String> {
        self.root().ok().map(|r| project_id(&r))
    }

    fn root(&self) -> Result<PathBuf> {
        find_project_root(&self.dir)
    }

    /// The session's Metro port, else `--metro-port`.
    fn metro_port_of(&self, s: &SessionInfo) -> u16 {
        s.metro_port.unwrap_or(self.metro_port)
    }

    async fn app_status(&mut self) -> Result<Value> {
        self.link().await?;
        let session = self.attached().await.ok().flatten();
        let _busy = session.as_ref().and_then(|s| Some(self.link.as_ref()?.busy(s.id)));
        let count = self.sessions().await?.len();
        let (mac, idb) = match self.mac_status(session.as_ref()).await {
            Ok(v) => v,
            Err(e) => (
                json!({ "reachable": false, "error": message(&e) }),
                Value::Null,
            ),
        };
        let port = match &session {
            Some(s) => self.metro_port_of(s),
            None => self.metro_port,
        };
        let running = metro_running(port).await;
        let ours = running && matches!(&self.metro, Some(MetroState::Ours(m)) if m.port() == port);
        let project = self.root().ok().map(|r| r.display().to_string());
        Ok(result(
            json!({
                "mac": mac,
                "idbCompanion": idb,
                "metro": { "running": running, "ours": ours, "port": port },
                "app": { "project": project },
                "session": session,
                "sessions": count,
            }),
            false,
        ))
    }

    async fn mac_status(&self, s: Option<&SessionInfo>) -> Result<(Value, Value)> {
        let client = self.mac_client(s).await?;
        let health = client.health().await?;
        let idb = client.info().await.ok().and_then(|i| i.idb_companion);
        let mac = json!({
            "reachable": true,
            "name": client.config().mac_name,
            "version": health.version,
        });
        Ok((mac, json!(idb)))
    }

    /// Hands the Metro to the session (before it starts, so the app never
    /// asks about it), refuses another project's session, then runs through
    /// the app, so its output panel and Metro state stay right.
    async fn run_app(&mut self, s: &SessionInfo, args: &Value) -> Result<Value> {
        if let Some(d) = str_arg(args, "device") {
            same_device(s, &d)?;
        }
        let root = self.root()?;
        let port = self.metro_port_of(s);
        let handed = ToApp::Metro {
            session: s.id,
            port,
            root: root.clone(),
        };
        let m = self
            .ask(handed)
            .await?
            .session
            .ok_or_else(|| Error::Other(format!("Session {} is gone.", s.id)))?;
        let port = m.metro_port.unwrap_or(port);
        if !m.project.as_deref().is_some_and(|p| same_project(p, &root)) {
            let theirs = m.project.clone().unwrap_or_default();
            return Err(Error::Other(format!(
                "This session runs {} (Metro :{port}), not {}. Use start_session for a new session, \
                 or attach_session to one with this project; iosway never replaces another project's Metro.",
                theirs.display(),
                root.display()
            )));
        }
        let ours = self.ensure_metro(&root, port).await?;
        let run = ToApp::Run {
            session: s.id,
            rebuild: args["rebuild"] == true,
            relaunch: false,
        };
        let run = self.ask(run).await?.run.unwrap_or_default();
        if run.lost {
            return Ok(result(texts(&run.lines), true)); // the lines say so
        }
        self.start_native(&m)?;
        let errors: Vec<String> = if run.ok {
            vec![]
        } else {
            run.error.iter().chain(&run.tail).cloned().collect()
        };
        let screen = if run.ok {
            match self.settled_screen(&m, UiDescribe::default()).await {
                Ok(s) => serde_json::to_value(s)?,
                Err(e) => json!(message(&e)),
            }
        } else {
            Value::Null
        };
        Ok(result(
            json!({
                "ok": run.ok,
                "steps": steps(&run.lines),
                "errors": errors,
                "metro": if ours { "ours" } else { "yours" },
                "screen": screen,
                "session": s.id,
            }),
            !run.ok,
        ))
    }

    /// Starts Metro unless one answers on `port` (a dead owned one, or an
    /// owned one on another port, is replaced). Whether it's ours.
    async fn ensure_metro(&mut self, root: &Path, port: u16) -> Result<bool> {
        let elsewhere = matches!(&self.metro, Some(MetroState::Ours(m)) if m.port() != port);
        if elsewhere || self.metro.is_none() || !metro_running(port).await {
            if let Some(MetroState::Ours(old)) = self.metro.take() {
                old.stop();
            }
            self.metro = Some(OwnedMetro::ensure(root, port).await?);
            self.metro_cursor = 0;
        }
        Ok(matches!(self.metro, Some(MetroState::Ours(_))))
    }

    /// Reloads, then waits for the screen to settle and returns it: read
    /// straight after a reload, the tree is empty while the app redraws.
    async fn reload_app(&mut self, s: &SessionInfo) -> Result<Value> {
        let how = if reload(self.metro_port_of(s)).await.is_ok() {
            "Reloaded the JavaScript through Metro."
        } else {
            self.relaunch(s).await?;
            "Metro didn't answer the reload; relaunched the app."
        };
        let screen = match self.settled_screen(s, UiDescribe::default()).await {
            Ok(s) => serde_json::to_value(s)?,
            Err(e) => json!(message(&e)),
        };
        Ok(result(json!({ "reloaded": how, "screen": screen }), false))
    }

    /// The app's run without the sync: launches the app again.
    async fn relaunch(&self, s: &SessionInfo) -> Result<()> {
        let again = ToApp::Run {
            session: s.id,
            rebuild: false,
            relaunch: true,
        };
        let r = self.app()?.request(again).await?;
        let run = r.run.unwrap_or_default();
        if r.error.is_none() && run.ok {
            return Ok(());
        }
        let why = r.error.into_iter().chain(run.error).chain(run.tail);
        let all: Vec<String> = run.lines.into_iter().map(|l| l.text).chain(why).collect();
        Err(Error::Other(format!(
            "Relaunching the app failed:\n{}",
            all.join("\n")
        )))
    }

    /// Waits for the UI to settle (up to 10 s) and the JS bundle to load (up
    /// to 90 s: the idle wait sees Expo's "Bundling 99%…" as quiet), then
    /// describes it.
    async fn settled_screen(&self, s: &SessionInfo, req: UiDescribe) -> Result<UiScreen> {
        let client = self.client_for(s).await?;
        self.settle(&client, s).await;
        let (wait, every) = BUNDLE_WAIT;
        let end = Instant::now() + wait;
        let all = UiDescribe {
            all: true,
            ..UiDescribe::default()
        };
        loop {
            let mut screen = self.screen(&client, s, all.clone()).await?;
            let Some(label) = loading_label(&screen) else {
                break;
            };
            if Instant::now() >= end {
                screen.not_ready =
                    Some(format!("The JavaScript bundle is still loading ({label})."));
                return Ok(screen);
            }
            tokio::time::sleep(every).await;
        }
        self.screen(&client, s, req).await
    }

    async fn settle(&self, client: &Client, s: &SessionInfo) {
        let idle = UiIdle {
            device: Some(s.udid.clone()),
            timeout_ms: Some(SETTLE_MS),
            ..UiIdle::default()
        };
        let _ = client.ui_idle(&idle).await;
    }

    /// The screen; when the host says the app isn't readable yet (launched
    /// before accessibility was on), relaunches it once and looks again.
    async fn screen(
        &self,
        client: &Client,
        s: &SessionInfo,
        mut req: UiDescribe,
    ) -> Result<UiScreen> {
        req.device = Some(s.udid.clone());
        let first = client.ui_describe(&req).await?;
        let Some(why) = first.not_ready else {
            return Ok(first);
        };
        if let Err(e) = self.relaunch(s).await {
            return Err(Error::Other(format!("{why}\n{}", message(&e))));
        }
        self.settle(client, s).await;
        let again = client.ui_describe(&req).await?;
        match again.not_ready {
            Some(why) => Err(Error::Other(why)),
            None => Ok(again),
        }
    }

    async fn describe_ui(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let client = self.client_for(s).await?;
        let req = UiDescribe {
            device: None,
            all: args["all"] == true,
            matching: str_arg(args, "match"),
        };
        let screen = self.screen(&client, s, req).await?;
        Ok(result(serde_json::to_value(screen)?, false))
    }

    async fn screenshot(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let client = self.client_for(s).await?;
        let width = (args["full"] != true).then_some(SCREENSHOT_WIDTH);
        let png = client.screenshot_scaled(Some(&s.udid), width).await?;
        Ok(
            json!({ "content": [{ "type": "image", "data": base64(&png), "mimeType": "image/png" }] }),
        )
    }

    /// Tells the app what the agent did and where (points), for its tap dot.
    fn acted(&self, s: &SessionInfo, kind: &str, at: Option<(f64, f64)>) {
        if let Some(link) = &self.link {
            link.send(ToApp::Action {
                session: s.id,
                kind: kind.into(),
                x: at.map(|p| p.0),
                y: at.map(|p| p.1),
            });
        }
    }

    /// tap, type, scroll and longpress through `/ui/action`.
    async fn act(&self, s: &SessionInfo, action: &str, args: &Value) -> Result<Value> {
        let client = self.client_for(s).await?;
        let req = UiAction {
            device: Some(s.udid.clone()),
            action: action.into(),
            label: str_arg(args, "label"),
            id: str_arg(args, "id"),
            text: str_arg(args, "text"),
            index: args["index"].as_u64().map(|i| i as u32),
            x: args["x"].as_f64(),
            y: args["y"].as_f64(),
            value: None,
            direction: str_arg(args, "direction"),
            amount: args["amount"].as_f64(),
            seconds: args["seconds"].as_f64(),
        };
        let done = client.ui_action(&req).await?;
        // A tap or press lands at the point given, else the element's centre.
        let at = match (req.x, req.y, &done.element) {
            _ if !matches!(action, "tap" | "longpress") => None,
            (Some(x), Some(y), _) => Some((x, y)),
            (_, _, Some(e)) => Some((
                e.frame.x + e.frame.width / 2.0,
                e.frame.y + e.frame.height / 2.0,
            )),
            _ => None,
        };
        self.acted(s, action, at);
        Ok(result(serde_json::to_value(done)?, false))
    }

    /// A swipe between two points, through `/input` (which takes them as
    /// fractions of the screen).
    async fn swipe(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let [x, y, x2, y2] = ["x", "y", "x2", "y2"].map(|k| args[k].as_f64());
        let (Some(x), Some(y), Some(x2), Some(y2)) = (x, y, x2, y2) else {
            return Err(Error::Other("swipe needs x, y, x2 and y2 (points).".into()));
        };
        let client = self.client_for(s).await?;
        let dev = Some(s.udid.as_str());
        let mut points = client.screen(dev).await?.points;
        if points.is_none() {
            // The host learns the size once idb_companion runs for the device.
            let describe = UiDescribe {
                device: Some(s.udid.clone()),
                ..UiDescribe::default()
            };
            let _ = client.ui_describe(&describe).await;
            points = client.screen(dev).await?.points;
        }
        let p = points.ok_or_else(|| {
            Error::Other("The simulator's screen size isn't known yet; try again.".into())
        })?;
        let ev = json!({ "kind": "swipe", "device": dev,
            "nx": x / p.width, "ny": y / p.height, "nx2": x2 / p.width, "ny2": y2 / p.height });
        client.input(&ev).await?;
        self.acted(s, "swipe", Some((x, y)));
        Ok(result(json!({ "ok": true }), false))
    }

    async fn press_button(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let client = self.client_for(s).await?;
        let button = str_arg(args, "button").unwrap_or_default();
        let ev = json!({ "kind": "button", "button": button, "device": s.udid });
        client.input(&ev).await?;
        self.acted(s, "button", None);
        Ok(result(json!({ "ok": true }), false))
    }

    async fn list_devices(&self) -> Result<Value> {
        // The attached session's Mac as last seen, else the current one:
        // this never opens the app or starts a session.
        let s = match &self.attached {
            Attached::To(s) => Some(s),
            _ => None,
        };
        let devices = self.mac_client(s).await?.devices(false).await?;
        let list: Vec<Value> = devices
            .iter()
            .map(|d| json!({ "name": d.name, "udid": d.udid, "os": d.runtime, "booted": d.state == "Booted" }))
            .collect();
        Ok(result(json!(list), false))
    }

    async fn boot_device(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let Some(device) = str_arg(args, "device") else {
            return Err(Error::Other(
                "boot_device needs device (a name from list_devices).".into(),
            ));
        };
        same_device(s, &device)?;
        let req = SimRequest {
            action: "boot".into(),
            value: None,
            device: Some(s.udid.clone()),
            bundle_id: None,
            project: None,
        };
        let r = self.client_for(s).await?.sim(&req).await?;
        Ok(result(
            json!({ "ok": true, "device": r.device.name }),
            false,
        ))
    }

    /// A `POST /sim` action on the session's simulator, for the app under test.
    async fn sim(&self, s: &SessionInfo, action: &str, value: Option<Value>) -> Result<Value> {
        let client = self.client_for(s).await?;
        let req = SimRequest {
            action: action.into(),
            value,
            device: Some(s.udid.clone()),
            bundle_id: None,
            project: self.project(),
        };
        let r = client.sim(&req).await?;
        Ok(result(
            json!({ "ok": true, "device": r.device.name }),
            false,
        ))
    }

    async fn record_start(&self, s: &SessionInfo) -> Result<Value> {
        self.client_for(s).await?.record(&s.udid, true).await?;
        Ok(result(json!({ "ok": true, "recording": true }), false))
    }

    /// Saves the MP4 at `path` (default: the temp folder). If that can't be
    /// written, the temp folder still gets it rather than losing it.
    async fn record_stop(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let mp4 = self
            .client_for(s)
            .await?
            .record(&s.udid, false)
            .await?
            .unwrap_or_default();
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut note = None;
        if let Some(p) = str_arg(args, "path") {
            let p = std::path::absolute(&p)?;
            match std::fs::write(&p, &mp4) {
                Ok(()) => {
                    return Ok(result(
                        json!({ "path": p.display().to_string(), "bytes": mp4.len() }),
                        false,
                    ))
                }
                Err(e) => note = Some(format!("Couldn't write {}: {e}", p.display())),
            }
        }
        let path = std::env::temp_dir().join(format!("iosway-recording-{secs}.mp4"));
        std::fs::write(&path, &mp4)?;
        let mut v = json!({ "path": path.display().to_string(), "bytes": mp4.len() });
        if let Some(n) = note {
            v["note"] = json!(n);
        }
        Ok(result(v, false))
    }

    async fn crashes(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let q = CrashQuery {
            device: Some(s.udid.clone()),
            project: self.project(),
            bundle_id: None,
            since: str_arg(args, "since"),
        };
        let crashes = self.client_for(s).await?.crashes(&q).await?;
        Ok(result(serde_json::to_value(crashes)?, false))
    }

    async fn wait_for(&self, s: &SessionInfo, args: &Value) -> Result<Value> {
        let client = self.client_for(s).await?;
        let req = UiIdle {
            device: Some(s.udid.clone()),
            timeout_ms: args["timeout_ms"].as_u64(),
            label: str_arg(args, "label"),
            text: str_arg(args, "text"),
            gone: args["gone"] == true,
        };
        let r = client.ui_idle(&req).await?;
        Ok(result(serde_json::to_value(&r)?, !r.ok))
    }

    async fn logs(&mut self, s: &SessionInfo, args: &Value) -> Result<Value> {
        match args["source"].as_str() {
            Some("metro") => self.metro_logs(s).await,
            Some("native") => {
                self.start_native(s)?;
                let n = self.native.as_mut().expect("just started");
                let (lines, next) = n.lines.lock().unwrap().since(n.cursor);
                let (text, cursor) = capped(lines, next);
                n.cursor = cursor;
                Ok(result(text, false))
            }
            _ => Err(Error::Other(
                "source must be \"metro\" or \"native\".".into(),
            )),
        }
    }

    async fn metro_logs(&mut self, s: &SessionInfo) -> Result<Value> {
        let port = self.metro_port_of(s);
        let text = match &self.metro {
            Some(MetroState::Ours(m)) if m.port() == port => {
                let (lines, next) = m.lines_since(self.metro_cursor);
                let (text, cursor) = capped(lines, next);
                self.metro_cursor = cursor;
                text
            }
            _ if metro_running(port).await => THEIR_METRO.into(),
            _ => "Metro isn't running; run_app starts it.".into(),
        };
        Ok(result(text, false))
    }

    /// Starts the native log reader of `s`'s simulator unless it's running.
    /// Lines and the cursor survive a restart (after the stream ended), but
    /// not a change of simulator.
    fn start_native(&mut self, s: &SessionInfo) -> Result<()> {
        if self.native.as_ref().is_some_and(|n| n.udid != s.udid) {
            if let Some(n) = self.native.take() {
                n.task.abort(); // it reads the old simulator's log
            }
        }
        if self.native.as_ref().is_some_and(|n| !n.task.is_finished()) {
            return Ok(());
        }
        let query = LogsQuery {
            project: project_id(&self.root()?),
            device: Some(s.udid.clone()),
            all: false,
        };
        let lines = match &self.native {
            Some(n) => Arc::clone(&n.lines),
            None => Arc::default(),
        };
        let read = read_native(self.store.clone(), s.mac.clone(), query, Arc::clone(&lines));
        let task = tokio::spawn(read);
        match &mut self.native {
            Some(n) => n.task = task,
            None => {
                self.native = Some(NativeLogs {
                    udid: s.udid.clone(),
                    lines,
                    task,
                    cursor: 0,
                })
            }
        }
        Ok(())
    }
}

/// Whether `device` (a UDID or a name, any case) is the session's simulator.
fn device_is(s: &SessionInfo, device: &str) -> bool {
    device.eq_ignore_ascii_case(&s.udid) || device.eq_ignore_ascii_case(&s.simulator)
}

/// A session's simulator never changes: another one is a new session.
fn same_device(s: &SessionInfo, device: &str) -> Result<()> {
    if device_is(s, device) {
        return Ok(());
    }
    Err(Error::Other(format!(
        "This session uses {}. To work on {device}, call start_session {{\"device\": {}}}.",
        s.simulator,
        json!(device)
    )))
}

/// Reads the app's native log (on Mac `mac`, its key) into `ring` until the
/// stream ends, then says why there.
async fn read_native(store: ConfigStore, mac: String, query: LogsQuery, ring: Arc<Mutex<Ring>>) {
    let why = async {
        let cfg = ready_for(&store, &mac, &mut to_stderr).await?;
        let mut resp = Client::new(cfg).logs(&query).await?;
        let mut partial = Vec::new();
        while let Ok(Some(chunk)) = resp.chunk().await {
            partial.extend_from_slice(&chunk);
            while let Some(i) = partial.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = partial.drain(..=i).collect();
                let line = String::from_utf8_lossy(&line).trim_end().to_string();
                ring.lock().unwrap().push(line);
            }
        }
        Ok::<_, Error>("the log stream ended".to_string())
    }
    .await
    .unwrap_or_else(|e| message(&e));
    ring.lock().unwrap().push(format!(
        "[iosway: native logs stopped ({why}); the next logs call restarts them]"
    ));
}

/// At most [`MAX_LINES`] of `lines` (which end at cursor `next`), with a note
/// when more are waiting; and the cursor for next time.
fn capped(lines: Vec<String>, next: usize) -> (String, usize) {
    if lines.is_empty() {
        return ("(no new lines)".into(), next);
    }
    let more = lines.len().saturating_sub(MAX_LINES);
    let mut text = lines[..lines.len() - more].join("\n");
    if more > 0 {
        text.push_str(&format!("\n({more} more; call logs again for them)"));
    }
    (text, next - more)
}

/// The next call's answer after the person pressed Stop at `at`.
pub(super) fn stopped_text(at: &str) -> String {
    format!("The user pressed Stop in iosway at {at} and may be using the simulator. Nothing was done. Check with them or look at the screen (describe_ui) before you continue.")
}

/// The answer to the call in flight when the person pressed Stop at `at`.
pub(super) fn cancelled_text(at: &str) -> String {
    format!("The user pressed Stop in iosway at {at}, so this call was stopped. A sync or build already running on the Mac finishes on its own.")
}

/// A tool result: text (a string as is, anything else as compact JSON).
pub(super) fn result(v: impl Into<Value>, is_error: bool) -> Value {
    let text = match v.into() {
        Value::String(s) => s,
        v => v.to_string(),
    };
    let mut r = json!({ "content": [{ "type": "text", "text": text }] });
    if is_error {
        r["isError"] = json!(true);
    }
    r
}

/// An error as the agent should read it: the message, then the tail.
fn message(e: &Error) -> String {
    std::iter::once(e.to_string())
        .chain(e.tail().iter().map(|l| format!("  {l}")))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The label of an Expo loading screen's text, while one shows.
fn loading_label(screen: &UiScreen) -> Option<String> {
    screen
        .elements
        .iter()
        .filter_map(|e| e.label.as_deref())
        .find(|l| LOADING.iter().any(|p| l.starts_with(p)))
        .map(str::to_string)
}

/// The last run lines a person reads as structure (steps, info, results),
/// without the build output (`Style::Plain`: xcodebuild's excerpts).
fn steps(lines: &[RunLine]) -> Vec<&str> {
    let kept: Vec<&str> = lines
        .iter()
        .filter(|l| l.style != Style::Plain)
        .map(|l| l.text.trim())
        .collect();
    kept[kept.len().saturating_sub(STEPS_SHOWN)..].to_vec()
}

fn texts(lines: &[RunLine]) -> String {
    lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `set_location`'s host value: "lat,lon" or "clear", checked before any call.
fn location(args: &Value) -> Result<String> {
    if args["clear"] == true {
        return Ok("clear".into());
    }
    match (args["lat"].as_f64(), args["lon"].as_f64()) {
        (Some(lat), Some(lon))
            if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) =>
        {
            Ok(format!("{lat},{lon}"))
        }
        _ => Err(Error::Other(
            "set_location needs lat (-90 to 90) and lon (-180 to 180) as numbers, or clear: true."
                .into(),
        )),
    }
}

fn str_arg(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().map(str::to_string)
}

/// Notes from waking or re-finding the Mac: stderr, never stdout.
fn to_stderr(line: RunLine) {
    eprintln!("{}", line.text);
}

/// Standard base64 with padding (for the screenshot).
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() {
                ABC[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use iosway_core::app_link::fake::FakeApp;
    use iosway_core::client::RUN_APP_FIRST;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};

    /// What a mock agent was asked: method, path and JSON body (Null if none).
    pub(in crate::mcp) type Asked = Arc<Mutex<Vec<(String, String, Value)>>>;

    /// A mock Mac agent on a free port: `answer(method, path)` gives the
    /// status and JSON body for each request.
    pub(in crate::mcp) fn mock_agent(answer: fn(&str, &str) -> (u16, Value)) -> u16 {
        mock_asked(answer).0
    }

    /// [`mock_agent`], also keeping what it was asked.
    pub(in crate::mcp) fn mock_asked(answer: fn(&str, &str) -> (u16, Value)) -> (u16, Asked) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let asked = Asked::default();
        let a = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let a = a.clone();
                std::thread::spawn(move || reply(s, answer, &a));
            }
        });
        (port, asked)
    }

    fn reply(mut s: TcpStream, answer: fn(&str, &str) -> (u16, Value), asked: &Asked) {
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut first = String::new();
        r.read_line(&mut first).unwrap();
        let mut len = 0;
        let mut marked = false;
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap() == 0 || h.trim().is_empty() {
                break;
            }
            let h = h.to_ascii_lowercase();
            if let Some(v) = h.strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
            marked |= h.trim() == "x-iosway-caller: mcp";
        }
        if !marked {
            // Every request iosway mcp makes is marked for the host's log.
            let _ = write!(
                s,
                "HTTP/1.1 400 X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            return;
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        let mut words = first.split(' ');
        let (method, path) = (words.next().unwrap(), words.next().unwrap());
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        asked
            .lock()
            .unwrap()
            .push((method.into(), path.into(), body));
        let (status, body) = answer(method, path);
        // A string body goes as is (the MP4 of /record stop).
        let body = match body {
            Value::String(s) => s,
            v => v.to_string(),
        };
        let _ = write!(
            s,
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
    }

    /// A Mac on protocol 3 whose screen has two "Delete" buttons.
    pub(in crate::mcp) fn two_deletes(method: &str, path: &str) -> (u16, Value) {
        match (method, path) {
            ("GET", "/health") => (
                200,
                json!({ "ok": true, "name": "iosway-host", "version": "0.11.0", "protocol": 3 }),
            ),
            ("POST", "/ui/action") => (
                409,
                json!({
                    "error": "2 elements labelled 'Delete': 'Delete' (button at 300,120 60x44), 'Delete' (button at 300,180.5 60x44). Pass index (0-1) to pick one.",
                    "code": "ambiguous",
                    "matches": [],
                }),
            ),
            _ => (404, json!({ "error": format!("No route {method} {path}") })),
        }
    }

    /// A temp home and the fake iosway app serving from it; keep it for the test.
    pub(in crate::mcp) struct Home {
        dir: tempfile::TempDir,
        pub app: FakeApp,
    }

    impl Home {
        pub(in crate::mcp) fn path(&self) -> &Path {
            self.dir.path()
        }
    }

    /// Saves (and makes current) the agent on `port` in `store`.
    fn pair(store: &ConfigStore, port: u16) {
        let mut cfg = iosway_core::Config::new("127.0.0.1", port, "test-token", "client-id");
        // Fresh, so no token rotation is attempted.
        cfg.token_issued_at = Some(iosway_core::time::iso_string(std::time::SystemTime::now()));
        store.save(&cfg).unwrap();
    }

    /// Session `id` on the Mac at `port` (its key, as `pair` saves it).
    fn on(port: u16, id: u64) -> SessionInfo {
        SessionInfo {
            id,
            mac: format!("127.0.0.1:{port}"),
            mac_name: "Test Mac".into(),
            udid: format!("UDID-{id}"),
            simulator: "iPhone 17".into(),
            ..Default::default()
        }
    }

    /// Tools paired (in a temp home) with the agent on `port`, and the app
    /// with one session on that Mac.
    pub(in crate::mcp) fn paired(port: u16) -> (Home, Tools) {
        paired_with(port, vec![on(port, 1)])
    }

    fn paired_with(port: u16, sessions: Vec<SessionInfo>) -> (Home, Tools) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        pair(&store, port);
        let app = FakeApp::start(&store, sessions, None);
        let tools = Tools::new(store, dir.path().into(), None, 8081);
        (Home { dir, app }, tools)
    }

    fn text(r: &Value) -> &str {
        r["content"][0]["text"].as_str().unwrap()
    }

    #[tokio::test]
    async fn bad_arguments_are_tool_errors() {
        let (_home, mut tools) = paired(mock_agent(two_deletes));
        let r = tools.call("logs", &json!({ "source": "x" })).await.unwrap();
        assert_eq!(r["isError"], true);
        let r = tools.call("swipe", &json!({ "x": 1 })).await.unwrap();
        assert!(text(&r).contains("x2"), "{r}");
        assert!(tools.call("no_such_tool", &json!({})).await.is_none());
        // Outside a project: run_app says so instead of starting anything.
        let r = tools.call("run_app", &json!({})).await.unwrap();
        assert_eq!(r["isError"], true);
        assert!(tools.metro.is_none());
    }

    /// A protocol 3 Mac whose describe answers `screens(n)` for the nth call.
    fn bundling(method: &str, path: &str, n: usize, screen: fn(usize) -> Value) -> (u16, Value) {
        match (method, path) {
            ("GET", "/health") => (200, json!({ "ok": true, "protocol": 3 })),
            ("POST", "/ui/idle") => (200, json!({ "ok": true })),
            ("POST", "/ui/describe") => (200, screen(n)),
            _ => (404, json!({ "error": "No route" })),
        }
    }

    fn loading_screen() -> Value {
        json!({ "device": "iPhone", "elements": [
            { "role": "application", "label": "Application" },
            { "role": "staticText", "label": "Bundling 99%…" },
        ]})
    }

    #[tokio::test]
    async fn settled_screen_waits_for_the_bundle() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn agent(method: &str, path: &str) -> (u16, Value) {
            let n = if path == "/ui/describe" {
                CALLS.fetch_add(1, Ordering::SeqCst)
            } else {
                0
            };
            bundling(method, path, n, |n| match n {
                0 | 1 => loading_screen(),
                _ => {
                    json!({ "device": "iPhone", "elements": [{ "role": "button", "label": "Sign in" }] })
                }
            })
        }
        let (home, tools) = paired(mock_agent(agent));
        let session = &home.app.sessions()[0];
        let s = tools
            .settled_screen(session, UiDescribe::default())
            .await
            .unwrap();
        assert_eq!(s.not_ready, None);
        assert_eq!(s.elements[0].label.as_deref(), Some("Sign in"));
    }

    #[tokio::test]
    async fn settled_screen_says_when_the_bundle_never_loads() {
        fn agent(method: &str, path: &str) -> (u16, Value) {
            bundling(method, path, 0, |_| loading_screen())
        }
        let (home, tools) = paired(mock_agent(agent));
        let session = &home.app.sessions()[0];
        let s = tools
            .settled_screen(session, UiDescribe::default())
            .await
            .unwrap();
        assert_eq!(
            s.not_ready.as_deref(),
            Some("The JavaScript bundle is still loading (Bundling 99%…).")
        );
    }

    /// A Mac on protocol 4 where no app has run yet, nothing is recording,
    /// and the screen has two "Delete" buttons.
    pub(in crate::mcp) fn four(method: &str, path: &str) -> (u16, Value) {
        match (method, path) {
            ("GET", "/health") => (200, json!({ "ok": true, "protocol": 4 })),
            ("POST", "/sim") => (
                409,
                json!({ "error": "Run the app first, so iosway knows which app this is.", "code": "no-app" }),
            ),
            ("POST", "/record") => (500, json!({ "error": "This simulator isn't recording" })),
            _ => two_deletes(method, path),
        }
    }

    #[tokio::test]
    async fn long_press_lists_ambiguous_matches() {
        let (_home, mut tools) = paired(mock_agent(four));
        let r = tools
            .call("long_press", &json!({ "label": "Delete", "seconds": 2 }))
            .await
            .unwrap();
        assert_eq!(r["isError"], true);
        assert!(
            text(&r).contains("at 300,120 ") && text(&r).contains("at 300,180.5 "),
            "{r}"
        );
    }

    #[tokio::test]
    async fn send_push_before_run_app_says_run_first() {
        let (_home, mut tools) = paired(mock_agent(four));
        let push = json!({ "payload": { "aps": { "alert": "hi" } } });
        let r = tools.call("send_push", &push).await.unwrap();
        assert_eq!(r["isError"], true);
        assert_eq!(text(&r), RUN_APP_FIRST);
        let r = tools
            .call("send_push", &json!({ "payload": "hi" }))
            .await
            .unwrap();
        assert!(text(&r).contains("payload"), "{r}");
        let r = tools
            .call("grant_permission", &json!({ "service": "camera" }))
            .await
            .unwrap();
        assert_eq!(text(&r), RUN_APP_FIRST);
    }

    #[tokio::test]
    async fn set_location_checks_its_arguments_before_asking_the_mac() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn agent(method: &str, path: &str) -> (u16, Value) {
            CALLS.fetch_add(1, Ordering::SeqCst);
            four(method, path)
        }
        let (_home, mut tools) = paired(mock_agent(agent));
        for args in [
            json!({ "lat": 91, "lon": 0 }),
            json!({ "lat": 0, "lon": -180.5 }),
            json!({ "lat": 10 }),
            json!({ "lat": "10", "lon": "20" }),
            json!({}),
        ] {
            let r = tools.call("set_location", &args).await.unwrap();
            assert_eq!(r["isError"], true, "{args}");
            assert!(text(&r).contains("lat"), "{r}");
        }
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn record_stop_writes_the_video_and_returns_only_the_path() {
        fn agent(method: &str, path: &str) -> (u16, Value) {
            match (method, path) {
                ("POST", "/record") => (200, json!("MP4DATA")),
                _ => four(method, path),
            }
        }
        let (home, mut tools) = paired(mock_agent(agent));
        let file = home.path().join("clip.mp4");
        let r = tools
            .call("record_stop", &json!({ "path": file.to_str().unwrap() }))
            .await
            .unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        assert!(!text(&r).contains("MP4DATA"), "{r}");
        let v: Value = serde_json::from_str(text(&r)).unwrap();
        assert_eq!(v["path"], file.to_str().unwrap());
        assert_eq!(v["bytes"], 7);
        assert_eq!(std::fs::read(&file).unwrap(), b"MP4DATA");
    }

    #[tokio::test]
    async fn crashes_and_devices_come_back_as_json() {
        fn agent(method: &str, path: &str) -> (u16, Value) {
            match (method, path) {
                // The session's simulator rides in the query.
                ("GET", p) if p.starts_with("/crashes?") => (
                    200,
                    json!({ "crashes": [{ "file": "a.ips", "time": "2026-12-04T09:10:02.000Z", "exception": "EXC_CRASH (SIGABRT)", "frames": ["abort"] }] }),
                ),
                ("GET", "/devices") => (
                    200,
                    json!({ "devices": [{ "udid": "U1", "name": "iPhone 17", "state": "Booted", "runtime": "iOS 26.1" }] }),
                ),
                _ => four(method, path),
            }
        }
        let (_home, mut tools) = paired(mock_agent(agent));
        let r = tools.call("crashes", &json!({})).await.unwrap();
        let v: Value = serde_json::from_str(text(&r)).unwrap();
        assert_eq!(v[0]["exception"], "EXC_CRASH (SIGABRT)", "{r}");
        let r = tools.call("list_devices", &json!({})).await.unwrap();
        let v: Value = serde_json::from_str(text(&r)).unwrap();
        assert_eq!(
            v,
            json!([{ "name": "iPhone 17", "udid": "U1", "os": "iOS 26.1", "booted": true }])
        );
    }

    #[test]
    fn steps_leave_out_build_output() {
        let lines = vec![
            RunLine::new(Style::Cyan, "▸ Building with xcodebuild"),
            RunLine::new(Style::Plain, "    19 | \"Redirect is not allowed…\""),
            RunLine::new(Style::Plain, "    17 | NSError *error,"),
            RunLine::new(Style::Dim, "  iPhone 17 Pro"),
            RunLine::new(Style::Green, "✓ Running on the simulator (3.0s)."),
        ];
        assert_eq!(
            steps(&lines),
            [
                "▸ Building with xcodebuild",
                "iPhone 17 Pro",
                "✓ Running on the simulator (3.0s)."
            ]
        );
    }

    #[test]
    fn logs_are_capped_and_the_rest_waits() {
        let lines: Vec<String> = (0..250).map(|i| i.to_string()).collect();
        let (text, cursor) = capped(lines, 1250);
        assert!(text.starts_with("0\n1\n"));
        assert!(
            text.ends_with("199\n(50 more; call logs again for them)"),
            "{text}"
        );
        assert_eq!(cursor, 1200);
        assert_eq!(capped(vec![], 7), ("(no new lines)".into(), 7));
    }

    #[test]
    fn base64_matches_the_standard() {
        for (raw, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
        ] {
            assert_eq!(base64(raw.as_bytes()), want);
        }
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    /// A Mac whose screen has one "Go" button, which actions find.
    fn acts(method: &str, path: &str) -> (u16, Value) {
        match (method, path) {
            ("POST", "/ui/action") => (
                200,
                json!({ "ok": true, "element": { "role": "button", "label": "Go", "frame": { "x": 10, "y": 20, "width": 100, "height": 40 }, "enabled": true } }),
            ),
            ("POST", "/ui/idle") => (200, json!({ "ok": true })),
            ("POST", "/ui/describe") => (
                200,
                json!({ "device": "iPhone", "elements": [{ "role": "button", "label": "Go" }] }),
            ),
            _ => four(method, path),
        }
    }

    /// The `device` of each request to `path` the mock was asked.
    fn devices_at(asked: &Asked, path: &str) -> Vec<Value> {
        asked
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p, _)| p == path)
            .map(|(_, _, b)| b["device"].clone())
            .collect()
    }

    /// Something answering as Metro on a free port.
    fn fake_metro() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0; 4096];
                let _ = s.read(&mut buf);
                let body = "packager-status:running";
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        port
    }

    #[tokio::test]
    async fn the_first_call_attaches_the_only_session() {
        let (home, mut tools) = paired(mock_agent(four));
        tools.call("describe_ui", &json!({})).await;
        assert_eq!(
            home.app.seen()[..2],
            [ToApp::List, ToApp::Attach { session: 1 }]
        );
    }

    #[tokio::test]
    async fn several_sessions_need_attach_session() {
        let (port, asked) = mock_asked(acts);
        let (_home, mut tools) = paired_with(port, vec![on(port, 1), on(port, 2)]);
        let r = tools.call("tap", &json!({ "x": 1, "y": 2 })).await.unwrap();
        assert_eq!(r["isError"], true);
        assert!(
            text(&r).contains("attach_session")
                && text(&r).contains("\n1: iPhone 17 on Test Mac")
                && text(&r).contains("\n2: iPhone 17 on Test Mac"),
            "{r}"
        );
        assert!(asked.lock().unwrap().is_empty());
        let r = tools
            .call("attach_session", &json!({ "id": 2 }))
            .await
            .unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        let r = tools.call("tap", &json!({ "x": 1, "y": 2 })).await.unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        assert_eq!(devices_at(&asked, "/ui/action"), [json!("UDID-2")]);

        let r = tools.call("list_sessions", &json!({})).await.unwrap();
        let v: Value = serde_json::from_str(text(&r)).unwrap();
        assert_eq!(v["attached"], 2, "{v}");
        assert_eq!(v["sessions"].as_array().unwrap().len(), 2, "{v}");
    }

    #[tokio::test]
    async fn no_sessions_starts_one_on_the_current_mac() {
        let (port, asked) = mock_asked(acts);
        let (home, mut tools) = paired_with(port, vec![]);
        tools.device = Some("iPad Air".into());
        let r = tools.call("describe_ui", &json!({})).await.unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        assert!(home.app.seen().contains(&ToApp::Start {
            mac: None,
            device: Some("iPad Air".into())
        }));
        assert_eq!(devices_at(&asked, "/ui/describe"), [json!("UDID-1")]);
    }

    #[tokio::test]
    async fn read_only_never_starts_a_session() {
        let (home, mut tools) = paired_with(mock_agent(acts), vec![]);
        tools.read_only = true;
        let r = tools.call("describe_ui", &json!({})).await.unwrap();
        assert_eq!(r["isError"], true);
        assert!(text(&r).contains("--read-only"), "{r}");
        assert!(!home
            .app
            .seen()
            .iter()
            .any(|m| matches!(m, ToApp::Start { .. })));
    }

    #[tokio::test]
    async fn a_stopped_session_is_never_silently_replaced() {
        let port = mock_agent(acts);
        let (home, mut tools) = paired_with(port, vec![on(port, 1), on(port, 2)]);
        let r = tools
            .call("attach_session", &json!({ "id": 1 }))
            .await
            .unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        home.app.remove_session(1);
        for _ in 0..2 {
            let r = tools.call("describe_ui", &json!({})).await.unwrap();
            assert_eq!(r["isError"], true);
            assert_eq!(
                text(&r),
                "The session you were using (iPhone 17 on Test Mac) was stopped in iosway. Sessions now:\n\
                 2: iPhone 17 on Test Mac\n\
                 Call attach_session {id} or start_session."
            );
        }
        assert!(!home.app.seen().contains(&ToApp::Attach { session: 2 }));
        tools
            .call("attach_session", &json!({ "id": 2 }))
            .await
            .unwrap();
        let r = tools.call("describe_ui", &json!({})).await.unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
    }

    #[tokio::test]
    async fn a_closed_app_makes_the_session_gone() {
        let port = mock_agent(acts);
        let (mut home, mut tools) = paired(port);
        tools.call("describe_ui", &json!({})).await.unwrap();
        // Quit and opened again: session ids start over.
        home.app = FakeApp::start(&tools.store, vec![on(port, 1)], None);
        let link = tools.link.as_ref().unwrap();
        while !link.is_closed() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for _ in 0..2 {
            let r = tools.call("describe_ui", &json!({})).await.unwrap();
            assert_eq!(r["isError"], true);
            assert!(
                text(&r).contains("is gone: iosway was closed. Sessions now:\n1: "),
                "{r}"
            );
        }
    }

    #[tokio::test]
    async fn tools_use_the_sessions_mac_and_simulator() {
        let (b, asked) = mock_asked(acts);
        let a = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (home, mut tools) = paired_with(b, vec![on(b, 1)]);
        pair(&tools.store, a); // current, and down
        let r = tools.call("describe_ui", &json!({})).await.unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        assert_eq!(devices_at(&asked, "/ui/describe"), [json!("UDID-1")]);
        drop(home);
    }

    #[tokio::test]
    async fn run_app_hands_the_metro_then_runs_through_the_app() {
        let (home, mut tools) = paired(mock_agent(acts));
        std::fs::write(home.path().join("package.json"), "{}").unwrap();
        let metro = fake_metro();
        tools.metro_port = metro;
        let r = tools.call("run_app", &json!({})).await.unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        let v: Value = serde_json::from_str(text(&r)).unwrap();
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["metro"], "yours", "{v}");
        assert_eq!(v["session"], 1, "{v}");
        assert!(v["steps"].to_string().contains("Launching"), "{v}");
        let seen = home.app.seen();
        let tail = &seen[seen.len() - 2..];
        assert_eq!(
            tail,
            [
                ToApp::Metro {
                    session: 1,
                    port: metro,
                    root: tools.root().unwrap()
                },
                ToApp::Run {
                    session: 1,
                    rebuild: false,
                    relaunch: false
                }
            ]
        );
    }

    #[tokio::test]
    async fn run_app_refuses_another_projects_session() {
        let port = mock_agent(acts);
        let mut s = on(port, 1);
        s.project = Some("/other".into());
        s.metro_port = Some(8090);
        let (home, mut tools) = paired_with(port, vec![s]);
        std::fs::write(home.path().join("package.json"), "{}").unwrap();
        let r = tools.call("run_app", &json!({})).await.unwrap();
        assert_eq!(r["isError"], true);
        assert_eq!(
            text(&r),
            format!(
                "This session runs /other (Metro :8090), not {}. Use start_session for a new session, \
                 or attach_session to one with this project; iosway never replaces another project's Metro.",
                tools.root().unwrap().display()
            )
        );
        assert!(!home
            .app
            .seen()
            .iter()
            .any(|m| matches!(m, ToApp::Run { .. })));
        assert!(tools.metro.is_none());
    }

    #[tokio::test]
    async fn taps_tell_the_app_where() {
        let (home, mut tools) = paired(mock_agent(acts));
        let action = |kind: &str, x: Option<f64>, y: Option<f64>| ToApp::Action {
            session: 1,
            kind: kind.into(),
            x,
            y,
        };
        for (tool, args) in [
            ("tap", json!({ "x": 10, "y": 20 })),
            ("tap", json!({ "label": "Go" })),
            ("long_press", json!({ "label": "Go" })),
            ("type_text", json!({ "text": "hi" })),
        ] {
            let r = tools.call(tool, &args).await.unwrap();
            assert_eq!(r.get("isError"), None, "{tool}: {r}");
        }
        // A round trip, so the app has read every action before it.
        tools.call("list_sessions", &json!({})).await.unwrap();
        let acted: Vec<ToApp> = home
            .app
            .seen()
            .into_iter()
            .filter(|m| matches!(m, ToApp::Action { .. }))
            .collect();
        assert_eq!(
            acted,
            [
                action("tap", Some(10.), Some(20.)),
                action("tap", Some(60.), Some(40.)),
                action("longpress", Some(60.), Some(40.)),
                action("type", None, None),
            ]
        );
    }

    #[tokio::test]
    async fn a_device_other_than_the_sessions_points_to_start_session() {
        let (_home, mut tools) = paired(mock_agent(acts));
        let r = tools
            .call("boot_device", &json!({ "device": "iPad" }))
            .await
            .unwrap();
        assert_eq!(r["isError"], true);
        assert_eq!(
            text(&r),
            "This session uses iPhone 17. To work on iPad, call start_session {\"device\": \"iPad\"}."
        );
        assert!(device_is(&on(1, 1), "iphone 17") && device_is(&on(1, 1), "UDID-1"));
    }

    #[tokio::test]
    async fn start_session_starts_and_attaches() {
        let (home, mut tools) = paired(mock_agent(acts));
        let r = tools
            .call("start_session", &json!({ "device": "iPad Air" }))
            .await
            .unwrap();
        assert_eq!(r.get("isError"), None, "{r}");
        let v: Value = serde_json::from_str(text(&r)).unwrap();
        assert_eq!(
            (v["id"].clone(), v["simulator"].clone()),
            (json!(2), json!("iPad Air"))
        );
        assert!(home.app.seen().contains(&ToApp::Start {
            mac: None,
            device: Some("iPad Air".into())
        }));
        assert_eq!(home.app.sessions()[1].agents, ["An AI agent"]);
    }
}
