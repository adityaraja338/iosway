//! The 12 tools of `iosway mcp` and the state they share: the Metro this
//! server owns, and the native log reader.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iosway_core::metro::{metro_running, reload};
use iosway_core::sync::{find_project_root, project_id};
use iosway_core::types::{LogsQuery, UiAction, UiDescribe, UiIdle, UiScreen};
use iosway_core::version::{ui_supported, UI_HOST_TOO_OLD};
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

/// The tools as `tools/list` gives them.
pub(super) fn list() -> Vec<Value> {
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
        }
    }

    /// The `tools/call` result for `name`, or None for an unknown tool. A
    /// failure is a result with `isError`, never an `Err`.
    pub(super) async fn call(&mut self, name: &str, args: &Value) -> Option<Value> {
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
            _ => return None,
        };
        Some(r.unwrap_or_else(|e| result(message(&e), true)))
    }

    /// A client for the paired Mac (woken or re-found if need be).
    async fn client(&self) -> Result<Client> {
        Ok(Client::new(ready_with(&self.store, &mut to_stderr).await?))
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
            if self.device.as_ref() != Some(&d) {
                if let Some(n) = self.native.take() {
                    n.task.abort(); // it reads the old simulator's log
                }
            }
            self.device = Some(d);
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

    /// tap, type and scroll through `/ui/action`.
    async fn act(&self, action: &str, args: &Value) -> Result<Value> {
        let client = self.screen_client().await?;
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
            seconds: None,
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
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap() == 0 || h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
        }
        r.read_exact(&mut vec![0; len]).unwrap();
        let mut words = first.split(' ');
        let (method, path) = (words.next().unwrap(), words.next().unwrap());
        let (status, body) = answer(method, path);
        let body = body.to_string();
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
