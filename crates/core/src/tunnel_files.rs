//! The PC-side tunnel files in the config folder, so the CLI and the background
//! helper (`devbridge tunnel serve`) share one definition:
//!
//! - `tunnel.json` belongs to the CLI (`run ios`, `reverse`, `tunnel stop`):
//!   `{ agentId, ports: [PortSpec], stop?: true }`. The helper reads it every
//!   500 ms. Ports are kept until removed or until the Mac changes ([`reset_for`]).
//! - `tunnel-state.json` belongs to the helper:
//!   `{ pid, startedAt, host, state, detail, ports: [PortStatus] }`, written on
//!   each state change.
//! - `tunnel.lock` makes the helper single-instance: created with `create_new`
//!   and holding its pid; a lock whose pid is dead is stale and taken over.
//! - `tunnel.log`: the helper's log, truncated at 1 MB.
//!
//! Saves are atomic (a temporary file, then rename).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::ConfigStore;
use crate::error::Result;
use crate::tunnel::{PortSpec, PortStatus};

/// `tunnel.json`: what the CLI wants the helper to do.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelFile {
    /// The Mac these ports are for (config.json `agentId`).
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub ports: Vec<PortSpec>,
    /// Set by `devbridge tunnel stop`: the helper exits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop: bool,
}

/// `tunnel-state.json`: what the helper is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStateFile {
    pub pid: u32,
    /// ISO time.
    #[serde(default)]
    pub started_at: String,
    /// The Mac's host it connects to.
    #[serde(default)]
    pub host: String,
    /// "connecting" | "online" | "offline" | "refused" (from `TunnelState`).
    #[serde(default)]
    pub state: String,
    /// The reason for offline or refused.
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub ports: Vec<PortStatus>,
}

/// The helper's hold on `tunnel.lock`; dropping it removes the file.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `<config dir>/tunnel.json`
pub fn tunnel_file(store: &ConfigStore) -> PathBuf {
    store.dir().join("tunnel.json")
}

/// `<config dir>/tunnel-state.json`
pub fn state_file(store: &ConfigStore) -> PathBuf {
    store.dir().join("tunnel-state.json")
}

/// `<config dir>/tunnel.lock`
pub fn lock_file(store: &ConfigStore) -> PathBuf {
    store.dir().join("tunnel.lock")
}

/// `<config dir>/tunnel.log`
pub fn log_file(store: &ConfigStore) -> PathBuf {
    store.dir().join("tunnel.log")
}

/// `tunnel.json`, or the default (no ports) when it's missing or unreadable.
pub fn load(store: &ConfigStore) -> TunnelFile {
    let _ = store;
    todo!("W4")
}

/// Writes `tunnel.json` atomically.
pub fn save(store: &ConfigStore, file: &TunnelFile) -> Result<()> {
    let _ = (store, file);
    todo!("W4")
}

/// `tunnel-state.json`, or None when missing or unreadable.
pub fn load_state(store: &ConfigStore) -> Option<TunnelStateFile> {
    let _ = store;
    todo!("W4")
}

/// Writes `tunnel-state.json` atomically.
pub fn save_state(store: &ConfigStore, state: &TunnelStateFile) -> Result<()> {
    let _ = (store, state);
    todo!("W4")
}

/// Adds or replaces (by `port`) a port for the Mac `agent_id`, after
/// [`reset_for`] (so a different Mac starts from no ports), clears `stop`, and
/// saves. At most `tunnel::MAX_PORTS`: one more is an `Error::Usage`.
pub fn add_port(store: &ConfigStore, agent_id: &str, spec: PortSpec) -> Result<TunnelFile> {
    let _ = (store, agent_id, spec);
    todo!("W4")
}

/// Removes `port` and saves. Removing a port that isn't there is fine.
pub fn remove_port(store: &ConfigStore, port: u16) -> Result<TunnelFile> {
    let _ = (store, port);
    todo!("W4")
}

/// When `tunnel.json` is for another Mac than `agent_id`, clears its ports and
/// sets `agent_id` (and saves). Returns the file as it now is.
pub fn reset_for(store: &ConfigStore, agent_id: &str) -> Result<TunnelFile> {
    let _ = (store, agent_id);
    todo!("W4")
}

/// Takes `tunnel.lock` for this process: Ok(None) when another live helper
/// holds it. A lock whose pid isn't alive (`pid_alive`, from the CLI's
/// platform code) is stale: it is removed and taken.
pub fn lock(store: &ConfigStore, pid_alive: impl Fn(u32) -> bool) -> Result<Option<Lock>> {
    let _ = (store, pid_alive);
    todo!("W4")
}
