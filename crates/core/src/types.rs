//! What the agent sends and receives (see docs/protocol.md and
//! src/agent/server.js). Field names follow the wire (camelCase). Optional and
//! newer fields are `Option` or `#[serde(default)]` so older agents still parse.
//! Unknown fields are ignored, except in [`Info`], which keeps them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A simulator, from `GET /devices` and inside other answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub udid: String,
    pub name: String,
    /// "Booted", "Shutdown", …
    pub state: String,
    /// e.g. "iOS 18.2"
    pub runtime: String,
    /// Newer runtimes rank higher; the agent sorts by it. Missing from old agents.
    #[serde(default)]
    pub rank: i64,
}

/// `GET /devices` → `{ devices }`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DevicesResponse {
    pub devices: Vec<Device>,
}

/// `GET /health` (no auth): `{ ok, name, version, protocol, platform }`.
/// Also the shape of the session's hello (`{ t: "hello", version, protocol }`),
/// so `version::protocol_problem` works on both. `protocol` stays raw JSON:
/// a missing or non-integer protocol counts as 0 (`version::agent_protocol`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Health {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub protocol: Option<Value>,
    #[serde(default)]
    pub platform: Option<String>,
}

/// `GET /info`: what the Mac has. Numbers are f64 because the agent sends JS
/// numbers (`freeMemoryGB` is fractional); print them as JS does (16, not 16.0).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub macos: Option<String>,
    /// e.g. "Xcode 16.2"; None when Xcode isn't installed.
    #[serde(default)]
    pub xcode: Option<String>,
    #[serde(default)]
    pub developer_dir: Option<String>,
    #[serde(default)]
    pub device_hub: bool,
    #[serde(default)]
    pub cocoapods: Option<String>,
    #[serde(default)]
    pub axe: Option<String>,
    #[serde(default)]
    pub idb_companion: Option<String>,
    /// "Device Hub" or "Simulator" when one is open on the Mac.
    #[serde(default)]
    pub host_app: Option<String>,
    #[serde(default)]
    pub paired_with: Option<String>,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default, rename = "memoryGB")]
    pub memory_gb: f64,
    #[serde(default, rename = "freeMemoryGB")]
    pub free_memory_gb: f64,
    /// None when the agent couldn't tell (JSON null).
    #[serde(default, rename = "freeDiskGB")]
    pub free_disk_gb: Option<f64>,
    /// Everything else (`live`, `awake`, …), kept as it came.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `POST /pair` → `{ ok, previous }`: the PC that was paired before, now disconnected.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PairResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub previous: Option<String>,
}

/// `GET /probe?url=` → whether the Mac can fetch a URL (used for Metro):
/// `{ ok, status, body }` or `{ ok: false, error }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    pub ok: bool,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub body: Option<String>,
    /// e.g. "ECONNREFUSED"
    #[serde(default)]
    pub error: Option<String>,
}

/// `POST /sim` body. `None` fields are left out, as `JSON.stringify` drops `undefined`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimRequest {
    /// boot | shutdown | erase | show | dark | light | url | location | push | rotate-left | rotate-right
    pub action: String,
    /// The URL, "lat,lon" or "clear", or the push payload (JSON).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    /// The project id when run inside a project (the agent finds the last bundle id from it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// `POST /sim` → `{ ok, device, rotation? }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimResponse {
    #[serde(default)]
    pub ok: bool,
    pub device: Device,
    #[serde(default)]
    pub rotation: Option<Value>,
}

/// The screen size in points, inside [`Screen`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Points {
    pub width: f64,
    pub height: f64,
}

/// The agent's MJPEG hub for a device, inside [`Screen`] (`hubInfo` in screen.js).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamInfo {
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub frames: u64,
    #[serde(default)]
    pub viewers: u64,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub size: Option<Value>,
    #[serde(default)]
    pub axe_failures: u64,
}

/// `GET /screen?device=` → `{ device, points, stream, axe }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    pub device: Device,
    #[serde(default)]
    pub points: Option<Points>,
    #[serde(default)]
    pub stream: Option<StreamInfo>,
    #[serde(default)]
    pub axe: Option<String>,
}

/// `POST /sync/manifest` body: `{ project, files: { rel: sha1 } }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ManifestRequest {
    pub project: String,
    pub files: BTreeMap<String, String>,
}

/// `POST /sync/manifest` → the files the Mac needs, and how many it removed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ManifestResponse {
    pub need: Vec<String>,
    pub deleted: u64,
}

/// `POST /sync/upload?project=` → `{ ok, files }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UploadResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub files: u64,
}

/// `GET /pasteboard?device=` → `{ text }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pasteboard {
    #[serde(default)]
    pub text: String,
}

/// Query of `GET /logs`: `project` always (Node sends it), `device` and `all=1` when given.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogsQuery {
    pub project: String,
    pub device: Option<String>,
    pub all: bool,
}

/// The agent's error body for status >= 400: `{ error, tail?, code? }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub tail: Option<Vec<String>>,
    #[serde(default)]
    pub code: Option<String>,
}
