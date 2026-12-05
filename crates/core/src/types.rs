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

/// `GET /health` (no auth): `{ ok, name, version, protocol, platform }`, and
/// from 0.7 also `{ protocolMin, protocolMax, agentId, macName, pairing }`.
/// Also the shape of the hellos of `/session` and `/tunnel`
/// (`{ t: "hello", version, protocol }`), so `version::protocol_problem` works on
/// all of them. `protocol` is the negotiated one (`min(x-iosway-protocol,
/// the agent's PROTOCOL)`, 1 without the header) and stays raw JSON: a missing
/// or non-integer protocol counts as 0 (`version::agent_protocol`).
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
    /// The oldest client protocol the agent serves (0.7: 1). None before 0.7.
    #[serde(
        rename = "protocolMin",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub protocol_min: Option<i64>,
    /// The agent's own newest protocol (0.7: 2). None before 0.7.
    #[serde(
        rename = "protocolMax",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub protocol_max: Option<i64>,
    /// The agent's identity (`agent.json` `agentId`: 16 random bytes, base64url).
    /// Stable across IP changes; discovery re-finds a Mac by it.
    #[serde(rename = "agentId", default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// `scutil --get ComputerName`, else the hostname without `.local`.
    #[serde(rename = "macName", default, skip_serializing_if = "Option::is_none")]
    pub mac_name: Option<String>,
    /// True while a pairing code window is open on the Mac.
    #[serde(default)]
    pub pairing: bool,
    /// From 0.8: what the agent can do beyond its protocol (`"doctor"`: `GET /doctor`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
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
    /// From 0.7: the agent's identity (as in [`Health::agent_id`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// From 0.7: the Mac's name (as in [`Health::mac_name`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_name: Option<String>,
    /// From 0.7: how many PCs are paired with the Mac.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcs: Option<u64>,
    /// From 0.7: the Wake-on-LAN details of the interface this request came in
    /// on, or None (JSON null) when the agent couldn't tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<WakeInfo>,
    /// From 0.7: this PC's tunnel, as `GET /tunnel/ports` reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<TunnelPorts>,
    /// From 0.7: whether the Mac advertises itself with Bonjour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonjour: Option<BonjourStatus>,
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

/// `POST /pair/code {code, force?}` (no token; client headers only) →
/// `{ ok, token, agentId, macName, previous, active: true }`. `token` is this
/// PC's own token, issued now; the Mac keeps only its hash. Errors are
/// `Error::Agent` with `code`: 403 `wrong-code` (with `attemptsLeft`),
/// 403 `pairing-locked`, 403 `pairing-closed`, 409 `in-use` (with `by`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodePairResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub mac_name: String,
    /// The PC that was active before, now disconnected (None when it was this one or none).
    #[serde(default)]
    pub previous: Option<String>,
    /// Always true: this PC is now the Mac's active PC.
    #[serde(default)]
    pub active: bool,
}

/// `POST /token/rotate` (token) → `{ token, agentId, macName, issuedAt }`.
/// A new token for this PC; the old one stays valid for 7 days.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotateResponse {
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub agent_id: String,
    #[serde(default)]
    pub mac_name: String,
    /// ISO time, saved as `tokenIssuedAt` (rotation is due after 30 days).
    #[serde(default)]
    pub issued_at: String,
}

/// One tunnel port as the Mac sees it, in `GET /tunnel/ports` and in the
/// `/tunnel` `ports` message. For a Metro port, `mac_port` is the host's pick,
/// the first free port from 18081 up (0 when none is free), so sessions never
/// collide; for a reverse port it is `port` plus the test-only
/// `IOSWAY_TUNNEL_PORT_OFFSET` (0 in real use).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortStatus {
    /// The port the PC asked for.
    pub port: u16,
    /// The port on the PC the Mac's connections go to.
    #[serde(default)]
    pub pc_port: u16,
    /// The port the Mac listens on (`127.0.0.1` and `::1`).
    #[serde(default)]
    pub mac_port: u16,
    #[serde(default)]
    pub listening: bool,
    /// Why it isn't listening: "Port 3000 is in use on the Mac." or
    /// "Ports below 1024 can't be used on the Mac."
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Connections waiting or open on it (only in `GET /tunnel/ports`).
    #[serde(default)]
    pub connections: u64,
}

/// `GET /tunnel/ports` (token) → `{ connected, ports }` for this PC: whether its
/// `/tunnel` control WebSocket is up, and its ports.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelPorts {
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub ports: Vec<PortStatus>,
}

/// The Wake-on-LAN details of the Mac's interface that a request came in on
/// (`GET /info` `wake`), saved in config.json as `wake` at pairing and
/// refreshed by `doctor` and `ensure_ready`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeInfo {
    /// The hardware address, "aa:bb:cc:dd:ee:ff".
    #[serde(default)]
    pub mac: String,
    /// The Mac's interface name, e.g. "en0".
    #[serde(default)]
    pub interface: String,
    /// The Mac's IPv4 address on it.
    #[serde(default)]
    pub address: String,
    /// Its netmask, e.g. "255.255.255.0" (for the directed broadcast).
    #[serde(default)]
    pub netmask: String,
}

/// `GET /info` `bonjour`: `{ state: "registered" | "failed" | "off", name }`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BonjourStatus {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub name: Option<String>,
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
}

/// `GET /screen?device=` → `{ device, points, stream }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    pub device: Device,
    #[serde(default)]
    pub points: Option<Points>,
    #[serde(default)]
    pub stream: Option<StreamInfo>,
}

/// An element's frame in points, inside [`Element`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One element of the screen, as the host's `/ui` routes describe it (protocol 3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Element {
    /// "button", "textField", "staticText", …
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    /// The accessibility identifier (`testID` in React Native).
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub frame: Frame,
    #[serde(default)]
    pub enabled: bool,
}

/// `POST /ui/describe` body. `None`/false fields are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UiDescribe {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Every element, not only interactable ones.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Only elements whose text matches (the wire's `match`).
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    pub matching: Option<String>,
}

/// The Expo red error screen, when it is showing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ErrorScreen {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub message: String,
}

/// `POST /ui/describe` → `{ device, elements, errorScreen, notReady? }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiScreen {
    /// The simulator's name (the host sends `dev.name`).
    pub device: String,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default)]
    pub error_screen: Option<ErrorScreen>,
    /// Set (with no elements) when the app was launched before accessibility
    /// was on: relaunch it.
    #[serde(default)]
    pub not_ready: Option<String>,
}

/// `POST /ui/action` body. `None` fields are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiAction {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// tap | longpress | type | scroll | swipe
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Which of several matches (the host refuses to guess without it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<f64>,
    /// How long a longpress holds (the host: default 1, 0.3 to 5; protocol 4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
}

/// `POST /ui/action` → `{ ok, element? }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UiActionResult {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub element: Option<Element>,
}

/// `POST /ui/idle` body: wait until the UI settles, or until `label`/`text`
/// appears (or is `gone`). `None`/false fields are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiIdle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// Host default 5000, max 30000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

/// `POST /ui/idle` → `{ ok, waitedMs, elements }` (`ok` false on timeout, with
/// what the screen showed instead).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiIdleResult {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub waited_ms: u64,
    #[serde(default)]
    pub elements: Vec<Element>,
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

/// Query of `GET /crashes` (protocol 4); `None` fields are left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CrashQuery {
    pub device: Option<String>,
    pub project: Option<String>,
    pub bundle_id: Option<String>,
    /// ISO 8601: older reports are left out.
    pub since: Option<String>,
}

/// One crash report's summary from `GET /crashes`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CrashReport {
    pub file: String,
    pub time: String,
    #[serde(default)]
    pub exception: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    /// The crashed thread's top frames.
    #[serde(default)]
    pub frames: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct CrashesResponse {
    pub crashes: Vec<CrashReport>,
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

/// `GET /doctor` (0.8 agents with `features: ["doctor"]`): the host's own checks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostDoctor {
    #[serde(default)]
    pub checks: Vec<HostCheck>,
}

/// One host check as `checks.publicResult` sends it. `fix` is
/// `{ commands: [[argv…]] | null, sudo, slow }` or null.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HostCheck {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// "ok" | "warn" | "fail" | "skipped".
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub fix: Option<Value>,
    #[serde(default)]
    pub manual: Option<String>,
}
