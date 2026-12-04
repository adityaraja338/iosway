//! The 24 tools of `iosway mcp` and the state they share: the Metro this
//! server owns, and the native log reader.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use iosway_core::metro::{metro_running, reload};
use iosway_core::sync::{find_project_root, project_id};
use iosway_core::types::{
    CrashQuery, LogsQuery, SimRequest, UiAction, UiDescribe, UiIdle, UiScreen,
};
use iosway_core::version::{
    agent_tools_2_supported, ui_supported, AGENT_TOOLS_2_HOST_TOO_OLD, UI_HOST_TOO_OLD,
};
use iosway_core::{Client, ConfigStore, Error, Result};
use serde_json::{json, Value};

use super::metro::{MetroState, OwnedMetro, Ring};
use crate::cmd::ready_with;
use crate::cmd::run::{run_ios_with, IosOptions, RunLine, Style};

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
const READ_ONLY: [&str; 7] = [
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
        tool("app_status", "Where things stand: is the Mac reachable, does it have the agent tools and idb_companion, is Metro running (and started by this server), which project and simulator. Cheap; call it first.", json!({}), &[]),
        tool("run_app", "Get the app on the simulator: starts Metro if nothing runs on its port, syncs the project to the Mac, builds only if native code changed, installs, launches, then describes the screen. Call it before checking a change, and again after native changes.", json!({
            "device": s("Simulator name or UDID, e.g. \"iPhone 17 Pro\" (default: the Mac's choice, then whatever was used last)."),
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
        tool("list_devices", "The Mac's simulators: name, udid, iOS version and whether each is booted. Use a name with boot_device or run_app.", json!({}), &[]),
        tool("boot_device", "Boot a simulator; later calls use it (as run_app's device does).", json!({
            "device": s("Simulator name or UDID, from list_devices."),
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
    device: Option<String>,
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
            device,
            metro_port,
            metro: None,
            metro_cursor: 0,
            native: None,
            read_only: false,
        }
    }

    /// The `tools/call` result for `name`, or None for an unknown tool. A
    /// failure is a result with `isError`, never an `Err`.
    pub(super) async fn call(&mut self, name: &str, args: &Value) -> Option<Value> {
        if self.read_only
            && !READ_ONLY.contains(&name)
            && all_tools().iter().any(|t| t["name"] == name)
        {
            let why = format!(
                "iosway mcp runs read-only (--read-only): {name} changes the app or the simulator."
            );
            return Some(result(why, true));
        }
        let r = match name {
            "app_status" => self.app_status().await,
            "run_app" => self.run_app(args).await,
            "reload_app" => self.reload_app().await,
            "screenshot" => self.screenshot(args).await,
            "describe_ui" => self.describe_ui(args).await,
            "tap" => self.act("tap", args).await,
            "type_text" => self.act("type", args).await,
            "scroll" => self.act("scroll", args).await,
            "swipe" => self.swipe(args).await,
            "press_button" => self.press_button(args).await,
            "wait_for" => self.wait_for(args).await,
            "logs" => self.logs(args).await,
            "list_devices" => self.list_devices().await,
            "boot_device" => self.boot_device(args).await,
            "open_url" => match str_arg(args, "url") {
                Some(url) => self.sim("url", Some(json!(url))).await,
                None => Err(Error::Other("open_url needs url.".into())),
            },
            "set_appearance" => match args["mode"].as_str() {
                Some(m @ ("dark" | "light")) => self.sim(m, None).await,
                _ => Err(Error::Other("mode must be \"dark\" or \"light\".".into())),
            },
            "set_location" => match location(args) {
                Ok(v) => self.sim("location", Some(json!(v))).await,
                Err(e) => Err(e),
            },
            "send_push" => match &args["payload"] {
                p @ Value::Object(_) => self.sim("push", Some(p.clone())).await,
                _ => Err(Error::Other(
                    "payload must be a JSON object, e.g. {\"aps\":{\"alert\":\"Hi\"}}.".into(),
                )),
            },
            "long_press" => self.act("longpress", args).await,
            "record_start" => self.record_start().await,
            "record_stop" => self.record_stop(args).await,
            "crashes" => self.crashes(args).await,
            "grant_permission" => match str_arg(args, "service") {
                Some(s) => self.sim("grant", Some(json!(s))).await,
                None => Err(Error::Other(format!(
                    "grant_permission needs service, one of: {}.",
                    SERVICES.join(", ")
                ))),
            },
            "erase_device" => self.sim("erase", None).await,
            _ => return None,
        };
        Some(r.unwrap_or_else(|e| result(message(&e), true)))
    }

    /// A client for the paired Mac (woken or re-found if need be), marking
    /// its calls as an agent's for the host's log.
    async fn client(&self) -> Result<Client> {
        let cfg = ready_with(&self.store, &mut to_stderr).await?;
        Ok(Client::new(cfg).with_caller("mcp"))
    }

    /// [`Tools::client`] for a host with protocol 4's routes (long press, grant, crashes).
    async fn tools_2_client(&self) -> Result<Client> {
        let client = self.client().await?;
        if !agent_tools_2_supported(&client.health().await?) {
            return Err(Error::Other(AGENT_TOOLS_2_HOST_TOO_OLD.into()));
        }
        Ok(client)
    }

    /// The project id, when the server runs inside a project (the host finds
    /// the app under test from it).
    fn project(&self) -> Option<String> {
        self.root().ok().map(|r| project_id(&r))
    }

    /// [`Tools::client`] for a host that has the `/ui` routes.
    async fn screen_client(&self) -> Result<Client> {
        let client = self.client().await?;
        if !ui_supported(&client.health().await?) {
            return Err(Error::Other(UI_HOST_TOO_OLD.into()));
        }
        Ok(client)
    }

    fn root(&self) -> Result<PathBuf> {
        find_project_root(&self.dir)
    }

    async fn app_status(&mut self) -> Result<Value> {
        let (mac, idb) = match self.mac_status().await {
            Ok(v) => v,
            Err(e) => (
                json!({ "reachable": false, "error": message(&e) }),
                Value::Null,
            ),
        };
        let running = metro_running(self.metro_port).await;
        let ours = running && matches!(self.metro, Some(MetroState::Ours(_)));
        let project = self.root().ok().map(|r| r.display().to_string());
        Ok(result(
            json!({
                "mac": mac,
                "idbCompanion": idb,
                "metro": { "running": running, "ours": ours, "port": self.metro_port },
                "app": { "project": project, "device": self.device },
            }),
            false,
        ))
    }

    async fn mac_status(&self) -> Result<(Value, Value)> {
        let client = self.client().await?;
        let health = client.health().await?;
        let idb = client.info().await.ok().and_then(|i| i.idb_companion);
        let mac = json!({
            "reachable": true,
            "name": client.config().mac_name,
            "version": health.version,
            "uiTools": ui_supported(&health),
        });
        Ok((mac, json!(idb)))
    }

    async fn run_app(&mut self, args: &Value) -> Result<Value> {
        let root = self.root()?;
        if let Some(d) = str_arg(args, "device") {
            self.use_device(d);
        }
        let ours = self.ensure_metro(&root).await?;
        let opts = IosOptions {
            device: self.device.clone(),
            rebuild: args["rebuild"] == true,
            metro_port: self.metro_port,
            ..IosOptions::default()
        };
        let mut lines = Vec::new();
        let run = run_ios_with(&root, opts, &mut |l: RunLine| lines.push(l)).await;
        let done = match run {
            Ok(Some((done, _))) => done,
            Ok(None) => return Ok(result(texts(&lines), true)), // the Mac was lost; the lines say so
            Err(e) => {
                let steps = texts(&lines);
                return Ok(result(format!("{steps}\n{}", message(&e)).trim(), true));
            }
        };
        self.start_native()?;
        let errors: Vec<String> = if done.ok {
            vec![]
        } else {
            done.error.iter().chain(&done.tail).cloned().collect()
        };
        let screen = if done.ok {
            match self.settled_screen(UiDescribe::default()).await {
                Ok(s) => serde_json::to_value(s)?,
                Err(e) => json!(message(&e)),
            }
        } else {
            Value::Null
        };
        Ok(result(
            json!({
                "ok": done.ok,
                "steps": steps(&lines),
                "errors": errors,
                "metro": if ours { "ours" } else { "yours" },
                "screen": screen,
            }),
            !done.ok,
        ))
    }

    /// Starts Metro unless one answers on the port (a dead owned one is
    /// replaced). Whether it's ours.
    async fn ensure_metro(&mut self, root: &Path) -> Result<bool> {
        if self.metro.is_none() || !metro_running(self.metro_port).await {
            if let Some(MetroState::Ours(dead)) = self.metro.take() {
                dead.stop();
            }
            self.metro = Some(OwnedMetro::ensure(root, self.metro_port).await?);
            self.metro_cursor = 0;
        }
        Ok(matches!(self.metro, Some(MetroState::Ours(_))))
    }

    /// Reloads, then waits for the screen to settle and returns it: read
    /// straight after a reload, the tree is empty while the app redraws.
    async fn reload_app(&mut self) -> Result<Value> {
        let how = if reload(self.metro_port).await.is_ok() {
            "Reloaded the JavaScript through Metro."
        } else {
            self.relaunch().await?;
            "Metro didn't answer the reload; relaunched the app."
        };
        let screen = match self.settled_screen(UiDescribe::default()).await {
            Ok(s) => serde_json::to_value(s)?,
            Err(e) => json!(message(&e)),
        };
        Ok(result(json!({ "reloaded": how, "screen": screen }), false))
    }

    /// `run ios` without the sync: launches the app again.
    async fn relaunch(&self) -> Result<()> {
        let opts = IosOptions {
            device: self.device.clone(),
            metro_port: self.metro_port,
            skip_sync: true,
            ..IosOptions::default()
        };
        let mut lines = Vec::new();
        match run_ios_with(&self.root()?, opts, &mut |l: RunLine| lines.push(l)).await? {
            Some((done, _)) if done.ok => Ok(()),
            _ => Err(Error::Other(format!(
                "Relaunching the app failed:\n{}",
                texts(&lines)
            ))),
        }
    }

    /// Waits for the UI to settle (up to 10 s) and the JS bundle to load (up
    /// to 90 s: the idle wait sees Expo's "Bundling 99%…" as quiet), then
    /// describes it.
    async fn settled_screen(&self, req: UiDescribe) -> Result<UiScreen> {
        let client = self.screen_client().await?;
        self.settle(&client).await;
        let (wait, every) = BUNDLE_WAIT;
        let end = Instant::now() + wait;
        let all = UiDescribe {
            all: true,
            ..UiDescribe::default()
        };
        loop {
            let mut screen = self.screen(&client, all.clone()).await?;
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
        self.screen(&client, req).await
    }

    async fn settle(&self, client: &Client) {
        let idle = UiIdle {
            device: self.device.clone(),
            timeout_ms: Some(SETTLE_MS),
            ..UiIdle::default()
        };
        let _ = client.ui_idle(&idle).await;
    }

    /// The screen; when the host says the app isn't readable yet (launched
    /// before accessibility was on), relaunches it once and looks again.
    async fn screen(&self, client: &Client, mut req: UiDescribe) -> Result<UiScreen> {
        req.device = self.device.clone();
        let first = client.ui_describe(&req).await?;
        let Some(why) = first.not_ready else {
            return Ok(first);
        };
        if let Err(e) = self.relaunch().await {
            return Err(Error::Other(format!("{why}\n{}", message(&e))));
        }
        self.settle(client).await;
        let again = client.ui_describe(&req).await?;
        match again.not_ready {
            Some(why) => Err(Error::Other(why)),
            None => Ok(again),
        }
    }

    async fn describe_ui(&self, args: &Value) -> Result<Value> {
        let client = self.screen_client().await?;
        let req = UiDescribe {
            device: None,
            all: args["all"] == true,
            matching: str_arg(args, "match"),
        };
        let screen = self.screen(&client, req).await?;
        Ok(result(serde_json::to_value(screen)?, false))
    }

    async fn screenshot(&self, args: &Value) -> Result<Value> {
        let client = self.screen_client().await?;
        let width = (args["full"] != true).then_some(SCREENSHOT_WIDTH);
        let png = client
            .screenshot_scaled(self.device.as_deref(), width)
            .await?;
        Ok(
            json!({ "content": [{ "type": "image", "data": base64(&png), "mimeType": "image/png" }] }),
        )
    }

    /// tap, type, scroll and longpress through `/ui/action`.
    async fn act(&self, action: &str, args: &Value) -> Result<Value> {
        let client = if action == "longpress" {
            self.tools_2_client().await?
        } else {
            self.screen_client().await?
        };
        let req = UiAction {
            device: self.device.clone(),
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
        Ok(result(serde_json::to_value(done)?, false))
    }

    /// A swipe between two points, through `/input` (which takes them as
    /// fractions of the screen).
    async fn swipe(&self, args: &Value) -> Result<Value> {
        let client = self.screen_client().await?;
        let [x, y, x2, y2] = ["x", "y", "x2", "y2"].map(|k| args[k].as_f64());
        let (Some(x), Some(y), Some(x2), Some(y2)) = (x, y, x2, y2) else {
            return Err(Error::Other("swipe needs x, y, x2 and y2 (points).".into()));
        };
        let dev = self.device.as_deref();
        let mut points = client.screen(dev).await?.points;
        if points.is_none() {
            // The host learns the size once idb_companion runs for the device.
            let _ = client.ui_describe(&UiDescribe::default()).await;
            points = client.screen(dev).await?.points;
        }
        let p = points.ok_or_else(|| {
            Error::Other("The simulator's screen size isn't known yet; try again.".into())
        })?;
        let ev = json!({ "kind": "swipe", "device": dev,
            "nx": x / p.width, "ny": y / p.height, "nx2": x2 / p.width, "ny2": y2 / p.height });
        client.input(&ev).await?;
        Ok(result(json!({ "ok": true }), false))
    }

    async fn press_button(&self, args: &Value) -> Result<Value> {
        let client = self.screen_client().await?;
        let button = str_arg(args, "button").unwrap_or_default();
        let ev = json!({ "kind": "button", "button": button, "device": self.device });
        client.input(&ev).await?;
        Ok(result(json!({ "ok": true }), false))
    }

    /// Later calls go to `device`; the native log reader of the old one stops.
    fn use_device(&mut self, device: String) {
        if self.device.as_ref() != Some(&device) {
            if let Some(n) = self.native.take() {
                n.task.abort(); // it reads the old simulator's log
            }
        }
        self.device = Some(device);
    }

    async fn list_devices(&self) -> Result<Value> {
        let devices = self.client().await?.devices(false).await?;
        let list: Vec<Value> = devices
            .iter()
            .map(|d| json!({ "name": d.name, "udid": d.udid, "os": d.runtime, "booted": d.state == "Booted" }))
            .collect();
        Ok(result(json!(list), false))
    }

    async fn boot_device(&mut self, args: &Value) -> Result<Value> {
        let Some(device) = str_arg(args, "device") else {
            return Err(Error::Other(
                "boot_device needs device (a name from list_devices).".into(),
            ));
        };
        let req = SimRequest {
            action: "boot".into(),
            value: None,
            device: Some(device.clone()),
            bundle_id: None,
            project: None,
        };
        let r = self.client().await?.sim(&req).await?;
        self.use_device(device);
        Ok(result(
            json!({ "ok": true, "device": r.device.name }),
            false,
        ))
    }

    /// A `POST /sim` action on the server's device, for the app under test.
    async fn sim(&self, action: &str, value: Option<Value>) -> Result<Value> {
        let client = if action == "grant" {
            self.tools_2_client().await?
        } else {
            self.client().await?
        };
        let req = SimRequest {
            action: action.into(),
            value,
            device: self.device.clone(),
            bundle_id: None,
            project: self.project(),
        };
        let r = client.sim(&req).await?;
        Ok(result(
            json!({ "ok": true, "device": r.device.name }),
            false,
        ))
    }

    async fn record_start(&self) -> Result<Value> {
        let device = self.device.as_deref().unwrap_or_default(); // "": the Mac's choice
        self.client().await?.record(device, true).await?;
        Ok(result(json!({ "ok": true, "recording": true }), false))
    }

    /// Saves the MP4 at `path` (default: the temp folder). If that can't be
    /// written, the temp folder still gets it rather than losing it.
    async fn record_stop(&self, args: &Value) -> Result<Value> {
        let device = self.device.as_deref().unwrap_or_default();
        let mp4 = self
            .client()
            .await?
            .record(device, false)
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

    async fn crashes(&self, args: &Value) -> Result<Value> {
        let q = CrashQuery {
            device: self.device.clone(),
            project: self.project(),
            bundle_id: None,
            since: str_arg(args, "since"),
        };
        let crashes = self.tools_2_client().await?.crashes(&q).await?;
        Ok(result(serde_json::to_value(crashes)?, false))
    }

    async fn wait_for(&self, args: &Value) -> Result<Value> {
        let client = self.screen_client().await?;
        let req = UiIdle {
            device: self.device.clone(),
            timeout_ms: args["timeout_ms"].as_u64(),
            label: str_arg(args, "label"),
            text: str_arg(args, "text"),
            gone: args["gone"] == true,
        };
        let r = client.ui_idle(&req).await?;
        Ok(result(serde_json::to_value(&r)?, !r.ok))
    }

    async fn logs(&mut self, args: &Value) -> Result<Value> {
        match args["source"].as_str() {
            Some("metro") => self.metro_logs().await,
            Some("native") => {
                self.start_native()?;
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

    async fn metro_logs(&mut self) -> Result<Value> {
        let text = match &self.metro {
            Some(MetroState::Ours(m)) => {
                let (lines, next) = m.lines_since(self.metro_cursor);
                let (text, cursor) = capped(lines, next);
                self.metro_cursor = cursor;
                text
            }
            Some(MetroState::Theirs) => THEIR_METRO.into(),
            None if metro_running(self.metro_port).await => THEIR_METRO.into(),
            None => "Metro isn't running; run_app starts it.".into(),
        };
        Ok(result(text, false))
    }

    /// Starts the native log reader unless it's running. Lines and the
    /// cursor survive a restart (after the stream ended).
    fn start_native(&mut self) -> Result<()> {
        if self.native.as_ref().is_some_and(|n| !n.task.is_finished()) {
            return Ok(());
        }
        let query = LogsQuery {
            project: project_id(&self.root()?),
            device: self.device.clone(),
            all: false,
        };
        let lines = match &self.native {
            Some(n) => Arc::clone(&n.lines),
            None => Arc::default(),
        };
        let task = tokio::spawn(read_native(self.store.clone(), query, Arc::clone(&lines)));
        match &mut self.native {
            Some(n) => n.task = task,
            None => {
                self.native = Some(NativeLogs {
                    lines,
                    task,
                    cursor: 0,
                })
            }
        }
        Ok(())
    }
}

/// Reads the app's native log into `ring` until the stream ends, then says why there.
async fn read_native(store: ConfigStore, query: LogsQuery, ring: Arc<Mutex<Ring>>) {
    let why = async {
        let cfg = ready_with(&store, &mut to_stderr).await?;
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

/// A tool result: text (a string as is, anything else as compact JSON).
fn result(v: impl Into<Value>, is_error: bool) -> Value {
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
    use iosway_core::client::RUN_APP_FIRST;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};

    /// A mock Mac agent on a free port: `answer(method, path)` gives the
    /// status and JSON body for each request.
    pub(in crate::mcp) fn mock_agent(answer: fn(&str, &str) -> (u16, Value)) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                std::thread::spawn(move || reply(s, answer));
            }
        });
        port
    }

    fn reply(mut s: TcpStream, answer: fn(&str, &str) -> (u16, Value)) {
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
        r.read_exact(&mut vec![0; len]).unwrap();
        let mut words = first.split(' ');
        let (method, path) = (words.next().unwrap(), words.next().unwrap());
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

    /// Tools paired (in a temp home) with the agent on `port`; keep the home.
    pub(in crate::mcp) fn paired(port: u16) -> (tempfile::TempDir, Tools) {
        let home = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(home.path());
        let mut cfg = iosway_core::Config::new("127.0.0.1", port, "test-token", "client-id");
        // Fresh, so no token rotation is attempted.
        cfg.token_issued_at = Some(iosway_core::time::iso_string(std::time::SystemTime::now()));
        store.save(&cfg).unwrap();
        let tools = Tools::new(store, home.path().into(), None, 8081);
        (home, tools)
    }

    fn text(r: &Value) -> &str {
        r["content"][0]["text"].as_str().unwrap()
    }

    #[tokio::test]
    async fn a_host_without_ui_routes_is_told_to_update() {
        fn old(_: &str, path: &str) -> (u16, Value) {
            match path {
                "/health" => (200, json!({ "ok": true, "protocol": 2 })),
                _ => (404, json!({ "error": "No route" })),
            }
        }
        let (_home, mut tools) = paired(mock_agent(old));
        let r = tools.call("tap", &json!({ "label": "x" })).await.unwrap();
        assert_eq!(r["isError"], true);
        assert_eq!(text(&r), UI_HOST_TOO_OLD);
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
        let (_home, tools) = paired(mock_agent(agent));
        let s = tools.settled_screen(UiDescribe::default()).await.unwrap();
        assert_eq!(s.not_ready, None);
        assert_eq!(s.elements[0].label.as_deref(), Some("Sign in"));
    }

    #[tokio::test]
    async fn settled_screen_says_when_the_bundle_never_loads() {
        fn agent(method: &str, path: &str) -> (u16, Value) {
            bundling(method, path, 0, |_| loading_screen())
        }
        let (_home, tools) = paired(mock_agent(agent));
        let s = tools.settled_screen(UiDescribe::default()).await.unwrap();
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
    async fn long_press_needs_a_new_host_and_lists_ambiguous_matches() {
        let (_home, mut tools) = paired(mock_agent(two_deletes));
        let r = tools
            .call("long_press", &json!({ "label": "Delete" }))
            .await
            .unwrap();
        assert_eq!(text(&r), AGENT_TOOLS_2_HOST_TOO_OLD);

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
                ("GET", "/crashes") => (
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
}
