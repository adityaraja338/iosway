//! HTTP calls to the agent (`src/client/http.js` plus the calls in cli.js and
//! the window's net.rs).
//!
//! Error rules, as in Node:
//! - connect failures: [`Error::from_connect`] (ECONNREFUSED / EHOSTUNREACH /
//!   ETIMEDOUT become [`Error::Unreachable`]); the 3 s connect timeout counts as ETIMEDOUT
//! - a request that outlives its timeout: [`Error::Timeout`]
//! - status >= 400 on a JSON call: [`Error::Agent`], from the body's `{ error, tail, code }`
//!   (a body that isn't JSON becomes the message: Node's `data = { error: text }`)

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::run::{RunRequest, RunStream};
use crate::types::{
    CodePairResponse, CrashQuery, CrashReport, CrashesResponse, Device, DevicesResponse, Health,
    Info, LogsQuery, ManifestRequest, ManifestResponse, PairResponse, Pasteboard, Probe,
    RotateResponse, Screen, SimRequest, SimResponse, TunnelPorts, UiAction, UiActionResult,
    UiDescribe, UiIdle, UiIdleResult, UiScreen, UploadResponse,
};
use crate::version::{PROTOCOL, PROTOCOL_HEADER};

/// The CLI's timeout for JSON calls (Node's `requestJson` default, 120 s).
pub const CLI_JSON_TIMEOUT: Duration = Duration::from_secs(120);
/// The window's timeout for JSON calls.
pub const WINDOW_JSON_TIMEOUT: Duration = Duration::from_secs(15);
/// Stopping a recording finishes the file on the Mac and brings it over.
pub const RECORD_STOP_TIMEOUT: Duration = Duration::from_secs(180);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Idle pooled connections are dropped after this, before the agent's 5 s
/// keep-alive closes them.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(3);

/// The window's HTTP settings, with the config's headers as defaults:
/// 3 s connect timeout, idle connections dropped after 3 s (before the agent's
/// 5 s keep-alive closes them), TCP_NODELAY. Build a new client after the Mac is
/// lost, so nothing reuses a connection that died with the network.
pub fn http_builder(cfg: &Config) -> reqwest::ClientBuilder {
    let mut headers = HeaderMap::new();
    for (k, v) in cfg.headers() {
        // A value that can't be a header (control characters in a hand-edited
        // token) is left out, as the window does; the agent then says why.
        if let Ok(v) = HeaderValue::from_str(&v) {
            headers.insert(k, v);
        }
    }
    reqwest::Client::builder()
        .default_headers(headers)
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .tcp_nodelay(true)
        // Node's http.request never uses a proxy; the Mac is on the LAN.
        .no_proxy()
}

/// A connection to one paired agent. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Client {
    cfg: Config,
    http: reqwest::Client,
    json_timeout: Duration,
    /// Sent as `x-iosway-caller` ([`Client::with_caller`]).
    caller: Option<&'static str>,
}

/// What the host's 409 `no-app` (no app run yet, so no bundle id) becomes.
pub const RUN_APP_FIRST: &str = "Run the app first (iosway run ios, or run_app from an AI agent), so iosway knows which app this is.";

/// A request body for [`Client::request`].
#[derive(Debug)]
pub enum Body {
    None,
    /// Sent with `content-type: application/json`.
    Json(Value),
    /// A streamed body with its content type (the sync upload's gzip tar).
    Stream {
        content_type: &'static str,
        body: reqwest::Body,
    },
}

impl Client {
    /// A client for `cfg`, built with [`http_builder`], JSON timeout [`CLI_JSON_TIMEOUT`].
    pub fn new(cfg: Config) -> Client {
        let http = http_builder(&cfg).build().expect("http client");
        Client {
            cfg,
            http,
            json_timeout: CLI_JSON_TIMEOUT,
            caller: None,
        }
    }

    /// A client over an existing reqwest client (one built from [`http_builder`]),
    /// so its connection pool is shared. The window keeps one and rebuilds it
    /// after the Mac is lost. JSON timeout [`CLI_JSON_TIMEOUT`].
    pub fn from_http(cfg: Config, http: reqwest::Client) -> Client {
        Client {
            cfg,
            http,
            json_timeout: CLI_JSON_TIMEOUT,
            caller: None,
        }
    }

    /// Marks every request with `x-iosway-caller: <caller>` (`iosway mcp`
    /// sends `mcp`, and the host logs those actions).
    pub fn with_caller(self, caller: &'static str) -> Client {
        Client {
            caller: Some(caller),
            ..self
        }
    }

    /// Changes the timeout of JSON calls (the window uses [`WINDOW_JSON_TIMEOUT`]).
    pub fn with_json_timeout(self, timeout: Duration) -> Client {
        Client {
            json_timeout: timeout,
            ..self
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// The underlying reqwest client (with the config's headers).
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// A raw request to `base_url + path` (path includes any query), with no
    /// timeout and no status check, like Node's `request`. Only connection
    /// errors are errors.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        body: Body,
    ) -> Result<reqwest::Response> {
        self.send(method, path, body, None).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Body,
        timeout: Option<Duration>,
    ) -> Result<reqwest::Response> {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.cfg.base_url()));
        if let Some(t) = timeout {
            req = req.timeout(t);
        }
        if let Some(c) = self.caller {
            req = req.header("x-iosway-caller", c);
        }
        req = match body {
            Body::None => req,
            Body::Json(v) => req.json(&v),
            Body::Stream { content_type, body } => {
                req.header(CONTENT_TYPE, content_type).body(body)
            }
        };
        req.send().await.map_err(|e| self.map_err(e))
    }

    /// A reqwest error as Node words it (see the module docs).
    fn map_err(&self, e: reqwest::Error) -> Error {
        map_reqwest_error(&self.cfg.host, self.cfg.port, e)
    }

    /// The whole body, with errors mapped.
    async fn bytes(&self, resp: reqwest::Response) -> Result<Vec<u8>> {
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| self.map_err(e))
    }

    /// A call with a timeout that checks the status (>= 400 is
    /// [`Error::Agent`]) and returns the body.
    async fn checked(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        timeout: Duration,
    ) -> Result<Vec<u8>> {
        let body = body.map_or(Body::None, Body::Json);
        let resp = self.send(method, path, body, Some(timeout)).await?;
        let status = resp.status().as_u16();
        let bytes = self.bytes(resp).await?;
        if status >= 400 {
            return Err(error_from_body(status, &bytes));
        }
        Ok(bytes)
    }

    /// A JSON call like Node's `requestJson`: the JSON timeout, status >= 400 becomes
    /// [`Error::Agent`] (via [`agent_error`]), and the body parses as `T`.
    pub async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T> {
        let bytes = self.checked(method, path, body, self.json_timeout).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// `GET /health` (no auth needed).
    pub async fn health(&self) -> Result<Health> {
        self.json(Method::GET, "/health", None).await
    }

    /// `POST /pair {force}` with this PC's own token: makes it the active PC
    /// (`pair --force` takes the Mac over).
    pub async fn pair(&self, force: bool) -> Result<PairResponse> {
        self.json(Method::POST, "/pair", Some(json!({ "force": force })))
            .await
    }

    /// `GET /health` of a Mac that isn't paired yet (a discovery candidate, or
    /// `iosway pair <ip>`): no token or client headers, but with
    /// `x-iosway-protocol`, so the answer has the protocol this PC and that
    /// agent agree on. Connect failures and `timeout` as for any JSON call.
    pub async fn probe_health(host: &str, port: u16, timeout: Duration) -> Result<Health> {
        let http = reqwest::Client::builder()
            .connect_timeout(timeout.min(CONNECT_TIMEOUT))
            .tcp_nodelay(true)
            .no_proxy()
            .build()
            .expect("http client");
        let resp = http
            .get(format!("http://{host}:{port}/health"))
            .header(PROTOCOL_HEADER, PROTOCOL.to_string())
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| map_reqwest_error(host, port, e))?;
        let status = resp.status().as_u16();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| map_reqwest_error(host, port, e))?;
        if status >= 400 {
            return Err(error_from_body(status, &bytes));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// `POST /pair/code {code, force}` (64 KiB limit; the agent strips spaces and
    /// dashes, so "482 913" works). Needs no token: the config only has to carry
    /// the host, port and client id. Errors are [`Error::Agent`] with
    /// [`Error::code`] `wrong-code` (403, `details()["attemptsLeft"]`),
    /// `pairing-locked` (403), `pairing-closed` (403), `in-use` (409,
    /// `details()["by"]`; resend with `force`).
    pub async fn pair_code(&self, code: &str, force: bool) -> Result<CodePairResponse> {
        let body = json!({ "code": code, "force": force });
        self.json(Method::POST, "/pair/code", Some(body)).await
    }

    /// `POST /token/rotate`: a new token for this PC (the old one stays valid
    /// for 7 days). The caller saves it with `tokenKind: pc`.
    pub async fn rotate_token(&self) -> Result<RotateResponse> {
        self.json(Method::POST, "/token/rotate", None).await
    }

    /// `DELETE /pair`: the Mac forgets this PC (its record and token) and closes
    /// its connections with 4001.
    pub async fn unpair_self(&self) -> Result<()> {
        self.checked(Method::DELETE, "/pair", None, self.json_timeout)
            .await
            .map(drop)
    }

    /// `GET /tunnel/ports`: whether this PC's `/tunnel` is connected, and its ports.
    pub async fn tunnel_ports(&self) -> Result<TunnelPorts> {
        self.json(Method::GET, "/tunnel/ports", None).await
    }

    /// `GET /info`
    pub async fn info(&self) -> Result<Info> {
        self.json(Method::GET, "/info", None).await
    }

    /// `GET /devices` (`?all=1` with `all`) → the `devices` list.
    pub async fn devices(&self, all: bool) -> Result<Vec<Device>> {
        let path = if all { "/devices?all=1" } else { "/devices" };
        let r: DevicesResponse = self.json(Method::GET, path, None).await?;
        Ok(r.devices)
    }

    /// `GET /probe?url=<url, percent-encoded like encodeURIComponent>`
    pub async fn probe(&self, url: &str) -> Result<Probe> {
        let path = format!("/probe?url={}", encode_uri_component(url));
        self.json(Method::GET, &path, None).await
    }

    /// `POST /sim`
    pub async fn sim(&self, req: &SimRequest) -> Result<SimResponse> {
        self.json(Method::POST, "/sim", Some(serde_json::to_value(req)?))
            .await
    }

    /// `GET /crashes` (protocol 4: check `version::agent_tools_2_supported`
    /// first): the app's crash reports, newest first. Query order and encoding
    /// as `URLSearchParams`.
    pub async fn crashes(&self, q: &CrashQuery) -> Result<Vec<CrashReport>> {
        let params = [
            ("device", &q.device),
            ("project", &q.project),
            ("bundleId", &q.bundle_id),
            ("since", &q.since),
        ];
        let query: Vec<String> = params
            .iter()
            .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", form_encode(v))))
            .collect();
        let path = if query.is_empty() {
            "/crashes".to_string()
        } else {
            format!("/crashes?{}", query.join("&"))
        };
        let r: CrashesResponse = self.json(Method::GET, &path, None).await?;
        Ok(r.crashes)
    }

    /// `GET /screenshot[?device=]` → PNG bytes. Status >= 400 is an [`Error::Agent`]
    /// from the JSON body. JSON timeout.
    pub async fn screenshot(&self, device: Option<&str>) -> Result<Vec<u8>> {
        self.screenshot_scaled(device, None).await
    }

    /// [`Client::screenshot`] scaled on the Mac to at most `width` px
    /// (`&width=N`, protocol 3; older hosts ignore it).
    pub async fn screenshot_scaled(
        &self,
        device: Option<&str>,
        width: Option<u32>,
    ) -> Result<Vec<u8>> {
        let mut q = vec![];
        if let Some(d) = device {
            q.push(format!("device={}", encode_uri_component(d)));
        }
        if let Some(w) = width {
            q.push(format!("width={w}"));
        }
        let path = if q.is_empty() {
            "/screenshot".to_string()
        } else {
            format!("/screenshot?{}", q.join("&"))
        };
        self.checked(Method::GET, &path, None, self.json_timeout)
            .await
    }

    /// `POST /ui/describe` (protocol 3: check `version::ui_supported` first).
    pub async fn ui_describe(&self, req: &UiDescribe) -> Result<UiScreen> {
        self.json(
            Method::POST,
            "/ui/describe",
            Some(serde_json::to_value(req)?),
        )
        .await
    }

    /// `POST /ui/action` (protocol 3). Not found (404 `not-found`) and
    /// ambiguous (409 `ambiguous`) become [`Error::Other`] with the host's
    /// message, which already lists the visible elements or the matches.
    pub async fn ui_action(&self, req: &UiAction) -> Result<UiActionResult> {
        let body = Some(serde_json::to_value(req)?);
        match self.json(Method::POST, "/ui/action", body).await {
            Err(Error::Agent {
                message,
                code: Some(code),
                ..
            }) if code == "not-found" || code == "ambiguous" => Err(Error::Other(message)),
            r => r,
        }
    }

    /// `POST /ui/idle` (protocol 3). Waits up to the request's timeout on the
    /// Mac, so the call's own timeout is at least that plus 5 s.
    pub async fn ui_idle(&self, req: &UiIdle) -> Result<UiIdleResult> {
        let wait = Duration::from_millis(req.timeout_ms.unwrap_or(5000) + 5000);
        let body = Some(serde_json::to_value(req)?);
        let bytes = self
            .checked(Method::POST, "/ui/idle", body, self.json_timeout.max(wait))
            .await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// `GET /screen?<device=…>`. Node sends `/screen?` with an empty query when
    /// there's no device; either works.
    pub async fn screen(&self, device: Option<&str>) -> Result<Screen> {
        self.json(
            Method::GET,
            &format!("/screen?{}", device_query(device)),
            None,
        )
        .await
    }

    /// `GET /stream?[device=…&]fps=<fps>`: the multipart MJPEG stream, status
    /// checked (Node: `error || "HTTP <status>"`), no timeout. Read it with
    /// `mjpeg::PartParser`.
    pub async fn stream(&self, device: Option<&str>, fps: u32) -> Result<reqwest::Response> {
        let q = device_query(device);
        let path = format!(
            "/stream?{q}{}fps={fps}",
            if q.is_empty() { "" } else { "&" }
        );
        self.streaming(Method::GET, &path, Body::None).await
    }

    /// `GET /logs?project=…[&device=…][&all=1]`: the log text as a byte stream,
    /// status checked, no timeout. Query order and encoding as `URLSearchParams`.
    pub async fn logs(&self, query: &LogsQuery) -> Result<reqwest::Response> {
        let mut q = format!("project={}", form_encode(&query.project));
        if let Some(d) = &query.device {
            q.push_str(&format!("&device={}", form_encode(d)));
        }
        if query.all {
            q.push_str("&all=1");
        }
        self.streaming(Method::GET, &format!("/logs?{q}"), Body::None)
            .await
    }

    /// A request with no timeout whose status is checked; the body is left to
    /// the caller.
    async fn streaming(&self, method: Method, path: &str, body: Body) -> Result<reqwest::Response> {
        let resp = self.request(method, path, body).await?;
        if resp.status().as_u16() >= 400 {
            return Err(agent_error(resp).await);
        }
        Ok(resp)
    }

    /// `POST /run` with Node's body keys. Status >= 400: `Error::Agent` with
    /// `error || "HTTP <status>"`. No timeout: builds take minutes.
    pub async fn run(&self, req: &RunRequest) -> Result<RunStream> {
        let body = Body::Json(serde_json::to_value(req)?);
        let resp = self.streaming(Method::POST, "/run", body).await?;
        Ok(RunStream::new(resp))
    }

    /// `POST /sync/manifest {project, files}`
    pub async fn sync_manifest(
        &self,
        project: &str,
        files: &BTreeMap<String, String>,
    ) -> Result<ManifestResponse> {
        let body = ManifestRequest {
            project: project.to_string(),
            files: files.clone(),
        };
        self.json(
            Method::POST,
            "/sync/manifest",
            Some(serde_json::to_value(&body)?),
        )
        .await
    }

    /// `POST /sync/upload?project=<id>` with a gzip tar (`content-type:
    /// application/gzip`), no timeout. On status >= 400 the error is
    /// "Upload failed: <error, or the status number>" ([`Error::Other`]).
    pub async fn sync_upload(&self, project: &str, body: reqwest::Body) -> Result<UploadResponse> {
        let path = format!("/sync/upload?project={}", encode_uri_component(project));
        let body = Body::Stream {
            content_type: "application/gzip",
            body,
        };
        let resp = self.request(Method::POST, &path, body).await?;
        let status = resp.status().as_u16();
        let bytes = self.bytes(resp).await?;
        if status >= 400 {
            let error = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| {
                    v["error"]
                        .as_str()
                        .filter(|e| !e.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| status.to_string());
            return Err(Error::Other(format!("Upload failed: {error}")));
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(UploadResponse::default());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// `POST /record {action: "start"|"stop", device}`. Start → Ok(None); stop →
    /// the MP4 (timeout [`RECORD_STOP_TIMEOUT`]).
    pub async fn record(&self, device: &str, start: bool) -> Result<Option<Vec<u8>>> {
        let body = json!({ "action": if start { "start" } else { "stop" }, "device": device });
        let timeout = if start {
            self.json_timeout
        } else {
            RECORD_STOP_TIMEOUT
        };
        let bytes = self
            .checked(Method::POST, "/record", Some(body), timeout)
            .await?;
        Ok(if start { None } else { Some(bytes) })
    }

    /// `GET /pasteboard?device=` → the text.
    pub async fn pasteboard_get(&self, device: &str) -> Result<String> {
        let path = format!("/pasteboard?device={}", encode_uri_component(device));
        let p: Pasteboard = self.json(Method::GET, &path, None).await?;
        Ok(p.text)
    }

    /// `POST /pasteboard {device, text}`.
    pub async fn pasteboard_set(&self, device: &str, text: &str) -> Result<()> {
        self.post("/pasteboard", &json!({ "device": device, "text": text }))
            .await
            .map(drop)
    }

    /// `POST /input <event>` (fallback-mode touches and keys).
    pub async fn input(&self, event: &Value) -> Result<()> {
        self.post("/input", event).await.map(drop)
    }

    /// `POST <path> <body>` with the JSON timeout, returning the answer's JSON
    /// (Value::Null for an empty body). For the window's `post_json`, which wants
    /// the agent's plain error text: that's `Error::Agent`'s message.
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        let bytes = self
            .checked(Method::POST, path, Some(body.clone()), self.json_timeout)
            .await?;
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

/// `device=<encoded>`, or "" without a device.
fn device_query(device: Option<&str>) -> String {
    device.map_or_else(String::new, |d| {
        format!("device={}", encode_uri_component(d))
    })
}

/// A reqwest error as Node words it: connect failures through
/// [`Error::from_connect`] (our connect timeout is ETIMEDOUT), timeouts as
/// [`Error::Timeout`], other socket errors as [`Error::Io`].
pub fn map_reqwest_error(host: &str, port: u16, e: reqwest::Error) -> Error {
    let io_err = find_io_error(&e);
    if e.is_connect() {
        return match io_err {
            Some(err) => {
                Error::from_connect(host, port, io::Error::new(err.kind(), err.to_string()))
            }
            None if e.is_timeout() => {
                Error::from_connect(host, port, io::ErrorKind::TimedOut.into())
            }
            None => Error::Io(io::Error::other(innermost(&e))),
        };
    }
    if e.is_timeout() {
        return Error::Timeout {
            host: host.to_string(),
            port,
        };
    }
    match io_err {
        Some(err) => Error::Io(io::Error::new(err.kind(), err.to_string())),
        None => Error::Other(innermost(&e)),
    }
}

fn find_io_error(e: &reqwest::Error) -> Option<&io::Error> {
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        if let Some(io) = s.downcast_ref::<io::Error>() {
            return Some(io);
        }
        source = s.source();
    }
    None
}

/// The deepest cause's message (reqwest's own says only "error sending request").
fn innermost(e: &reqwest::Error) -> String {
    let mut msg = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        msg = s.to_string();
        source = s.source();
    }
    msg
}

/// The [`Error::Agent`] for a response with status >= 400, from its
/// `{ error, tail, code }` body (non-JSON text becomes the message; an empty
/// message becomes "HTTP <status>").
pub async fn agent_error(resp: reqwest::Response) -> Error {
    let status = resp.status().as_u16();
    let bytes = resp.bytes().await.unwrap_or_default();
    error_from_body(status, &bytes)
}

/// [`agent_error`] for a body already read. A 409 `no-app` is
/// [`Error::Other`]\([`RUN_APP_FIRST`]).
fn error_from_body(status: u16, body: &[u8]) -> Error {
    let text = String::from_utf8_lossy(body);
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        // Node: `data = { error: text }`
        return Error::agent(status, Some(text.into_owned()), vec![], None);
    };
    if status == 409 && v["code"] == "no-app" {
        return Error::Other(RUN_APP_FIRST.to_string());
    }
    let message = v["error"].as_str().map(str::to_string);
    let tail = v["tail"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| l.as_str().map_or_else(|| l.to_string(), str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let code = v["code"].as_str().map(str::to_string);
    match Error::agent(status, message, tail, code) {
        Error::Agent {
            status,
            message,
            tail,
            code,
            ..
        } => Error::Agent {
            status,
            message,
            tail,
            code,
            details: v,
        },
        e => e,
    }
}

/// Percent-encodes like JS `encodeURIComponent` (keeps `A-Za-z0-9-_.!~*'()`).
/// Use it for every query value, so URLs match what Node sends.
pub fn encode_uri_component(s: &str) -> String {
    percent_encode(s, b"-_.!~*'()", false)
}

/// `URLSearchParams` value encoding (application/x-www-form-urlencoded): keeps
/// `A-Za-z0-9*-._`, a space becomes `+`.
pub fn form_encode(s: &str) -> String {
    percent_encode(s, b"*-._", true)
}

fn percent_encode(s: &str, keep: &[u8], plus_for_space: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.contains(&b) {
            out.push(b as char);
        } else if b == b' ' && plus_for_space {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_component_encoding_matches_js() {
        // encodeURIComponent(x)
        assert_eq!(encode_uri_component("iPhone 16 Pro"), "iPhone%2016%20Pro");
        assert_eq!(
            encode_uri_component("http://192.168.1.5:8081/status"),
            "http%3A%2F%2F192.168.1.5%3A8081%2Fstatus"
        );
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
        assert_eq!(
            encode_uri_component("a+b&c=d?#[]@$,;"),
            "a%2Bb%26c%3Dd%3F%23%5B%5D%40%24%2C%3B"
        );
        assert_eq!(encode_uri_component("Café 😀"), "Caf%C3%A9%20%F0%9F%98%80");
        assert_eq!(encode_uri_component(""), "");
    }

    #[test]
    fn form_encoding_matches_url_search_params() {
        // new URLSearchParams({ q: x }).toString()
        assert_eq!(form_encode("my app-1a2b3c4d"), "my+app-1a2b3c4d");
        assert_eq!(form_encode("a*b-c._~!'()"), "a*b-c._%7E%21%27%28%29");
        assert_eq!(form_encode("é+&="), "%C3%A9%2B%26%3D");
    }

    #[test]
    fn error_bodies() {
        let e = error_from_body(
            409,
            br#"{"error":"The Mac is busy (sync). Try again when it finishes."}"#,
        );
        assert_eq!(
            e.to_string(),
            "The Mac is busy (sync). Try again when it finishes."
        );
        assert_eq!(e.status(), Some(409));
        let e = error_from_body(
            500,
            br#"{"error":"Build failed","tail":["a",2],"code":"x"}"#,
        );
        match e {
            Error::Agent {
                status,
                message,
                tail,
                code,
                details,
            } => {
                assert_eq!((status, message.as_str()), (500, "Build failed"));
                assert_eq!(details["code"], "x");
                assert_eq!(tail, vec!["a".to_string(), "2".to_string()]);
                assert_eq!(code.as_deref(), Some("x"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            error_from_body(502, b"Bad Gateway").to_string(),
            "Bad Gateway"
        );
        assert_eq!(error_from_body(500, b"").to_string(), "HTTP 500");
        assert_eq!(error_from_body(404, b"{}").to_string(), "HTTP 404");
        assert_eq!(error_from_body(400, b"[1]").to_string(), "HTTP 400");
    }
}
