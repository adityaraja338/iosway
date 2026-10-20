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
use std::time::Duration;

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::run::{RunRequest, RunStream};
use crate::types::{
    Device, Health, Info, LogsQuery, ManifestResponse, PairResponse, Probe, Screen, SimRequest,
    SimResponse, UploadResponse,
};

/// The CLI's timeout for JSON calls (Node's `requestJson` default, 120 s).
pub const CLI_JSON_TIMEOUT: Duration = Duration::from_secs(120);
/// The window's timeout for JSON calls.
pub const WINDOW_JSON_TIMEOUT: Duration = Duration::from_secs(15);
/// Stopping a recording finishes the file on the Mac and brings it over.
pub const RECORD_STOP_TIMEOUT: Duration = Duration::from_secs(180);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// What an agent from before rotation, recording and the shared clipboard
/// answers (404), explained. The window shows it as is.
pub const OLD_AGENT: &str = "The devbridge agent on the Mac is too old for this. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent";

/// The window's HTTP settings, with the config's headers as defaults:
/// 3 s connect timeout, idle connections dropped after 3 s (before the agent's
/// 5 s keep-alive closes them), TCP_NODELAY. Build a new client after the Mac is
/// lost, so nothing reuses a connection that died with the network.
pub fn http_builder(cfg: &Config) -> reqwest::ClientBuilder {
    todo!()
}

/// A connection to one paired agent. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Client {
    cfg: Config,
    http: reqwest::Client,
    json_timeout: Duration,
}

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
        todo!()
    }

    /// Changes the timeout of JSON calls (the window uses [`WINDOW_JSON_TIMEOUT`]).
    pub fn with_json_timeout(self, timeout: Duration) -> Client {
        todo!()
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
        todo!()
    }

    /// A JSON call like Node's `requestJson`: the JSON timeout, status >= 400 becomes
    /// [`Error::Agent`] (via [`agent_error`]), and the body parses as `T`.
    pub async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T> {
        todo!()
    }

    /// `GET /health` (no auth needed).
    pub async fn health(&self) -> Result<Health> {
        todo!()
    }

    /// `POST /pair {force}`. A 404 comes back as `Error::Agent{status: 404}`;
    /// `pairing::pair` turns it into `mac_too_old`.
    pub async fn pair(&self, force: bool) -> Result<PairResponse> {
        todo!()
    }

    /// `GET /info`
    pub async fn info(&self) -> Result<Info> {
        todo!()
    }

    /// `GET /devices` (`?all=1` with `all`) → the `devices` list.
    pub async fn devices(&self, all: bool) -> Result<Vec<Device>> {
        todo!()
    }

    /// `GET /probe?url=<url, percent-encoded like encodeURIComponent>`
    pub async fn probe(&self, url: &str) -> Result<Probe> {
        todo!()
    }

    /// `POST /sim`
    pub async fn sim(&self, req: &SimRequest) -> Result<SimResponse> {
        todo!()
    }

    /// `GET /screenshot[?device=]` → PNG bytes. Status >= 400 is an [`Error::Agent`]
    /// from the JSON body. JSON timeout.
    pub async fn screenshot(&self, device: Option<&str>) -> Result<Vec<u8>> {
        todo!()
    }

    /// `GET /screen?<device=…>`. Node sends `/screen?` with an empty query when
    /// there's no device; either works.
    pub async fn screen(&self, device: Option<&str>) -> Result<Screen> {
        todo!()
    }

    /// `GET /stream?[device=…&]fps=<fps>`: the multipart MJPEG stream, status
    /// checked (Node: `error || "HTTP <status>"`), no timeout. Read it with
    /// `mjpeg::PartParser`.
    pub async fn stream(&self, device: Option<&str>, fps: u32) -> Result<reqwest::Response> {
        todo!()
    }

    /// `GET /logs?project=…[&device=…][&all=1]`: the log text as a byte stream,
    /// status checked, no timeout. Query order and encoding as `URLSearchParams`.
    pub async fn logs(&self, query: &LogsQuery) -> Result<reqwest::Response> {
        todo!()
    }

    /// `POST /run` with Node's body keys. Status >= 400: `Error::Agent` with
    /// `error || "HTTP <status>"`. No timeout: builds take minutes.
    pub async fn run(&self, req: &RunRequest) -> Result<RunStream> {
        todo!()
    }

    /// `POST /sync/manifest {project, files}`
    pub async fn sync_manifest(
        &self,
        project: &str,
        files: &BTreeMap<String, String>,
    ) -> Result<ManifestResponse> {
        todo!()
    }

    /// `POST /sync/upload?project=<id>` with a gzip tar (`content-type:
    /// application/gzip`), no timeout. On status >= 400 the error is
    /// "Upload failed: <error, or the status number>" ([`Error::Other`]).
    pub async fn sync_upload(&self, project: &str, body: reqwest::Body) -> Result<UploadResponse> {
        todo!()
    }

    /// `POST /record {action: "start"|"stop", device}`. Start → Ok(None); stop →
    /// the MP4 (timeout [`RECORD_STOP_TIMEOUT`]). A 404 is `Error::Agent{status: 404}`
    /// (the window shows [`OLD_AGENT`]).
    pub async fn record(&self, device: &str, start: bool) -> Result<Option<Vec<u8>>> {
        todo!()
    }

    /// `GET /pasteboard?device=` → the text. 404 as in [`Client::record`].
    pub async fn pasteboard_get(&self, device: &str) -> Result<String> {
        todo!()
    }

    /// `POST /pasteboard {device, text}`. 404 as in [`Client::record`].
    pub async fn pasteboard_set(&self, device: &str, text: &str) -> Result<()> {
        todo!()
    }

    /// `POST /input <event>` (fallback-mode touches and keys).
    pub async fn input(&self, event: &Value) -> Result<()> {
        todo!()
    }

    /// `POST <path> <body>` with the JSON timeout, returning the answer's JSON
    /// (Value::Null for an empty body). For the window's `post_json`, which wants
    /// the agent's plain error text: that's `Error::Agent`'s message.
    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        todo!()
    }
}

/// The [`Error::Agent`] for a response with status >= 400, from its
/// `{ error, tail, code }` body (non-JSON text becomes the message; an empty
/// message becomes "HTTP <status>").
pub async fn agent_error(resp: reqwest::Response) -> Error {
    todo!()
}

/// Percent-encodes like JS `encodeURIComponent` (keeps `A-Za-z0-9-_.!~*'()`).
/// Use it for every query value, so URLs match what Node sends.
pub fn encode_uri_component(s: &str) -> String {
    todo!()
}
