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

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::ConfigStore;
use crate::error::{Error, Result};
use crate::tunnel::{PortSpec, PortStatus, MAX_PORTS};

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
    read_json(&tunnel_file(store)).unwrap_or_default()
}

/// Writes `tunnel.json` atomically.
pub fn save(store: &ConfigStore, file: &TunnelFile) -> Result<()> {
    write_atomic(&tunnel_file(store), &serde_json::to_string_pretty(file)?)
}

/// `tunnel-state.json`, or None when missing or unreadable.
pub fn load_state(store: &ConfigStore) -> Option<TunnelStateFile> {
    read_json(&state_file(store))
}

/// Writes `tunnel-state.json` atomically.
pub fn save_state(store: &ConfigStore, state: &TunnelStateFile) -> Result<()> {
    write_atomic(&state_file(store), &serde_json::to_string_pretty(state)?)
}

/// "At most 16 tunnel ports. Remove one first: devbridge reverse --remove <port>"
pub fn too_many_ports() -> String {
    format!("At most {MAX_PORTS} tunnel ports. Remove one first: devbridge reverse --remove <port>")
}

/// Adds or replaces (by `port`) a port for the Mac `agent_id`, after
/// [`reset_for`] (so a different Mac starts from no ports), clears `stop`, and
/// saves. At most `tunnel::MAX_PORTS`: one more is an `Error::Usage`
/// ([`too_many_ports`]).
pub fn add_port(store: &ConfigStore, agent_id: &str, spec: PortSpec) -> Result<TunnelFile> {
    let mut file = reset_for(store, agent_id)?;
    match file.ports.iter_mut().find(|p| p.port == spec.port) {
        Some(existing) => *existing = spec,
        None => {
            if file.ports.len() >= MAX_PORTS {
                return Err(Error::Usage(too_many_ports()));
            }
            file.ports.push(spec);
        }
    }
    file.stop = false;
    save(store, &file)?;
    Ok(file)
}

/// Removes `port` and saves. Removing a port that isn't there is fine (and
/// writes nothing).
pub fn remove_port(store: &ConfigStore, port: u16) -> Result<TunnelFile> {
    let mut file = load(store);
    let before = file.ports.len();
    file.ports.retain(|p| p.port != port);
    if file.ports.len() != before {
        save(store, &file)?;
    }
    Ok(file)
}

/// When `tunnel.json` is for another Mac than `agent_id` (or for none), clears
/// its ports and sets `agent_id` (and saves). Returns the file as it now is;
/// `stop` is left as it was.
pub fn reset_for(store: &ConfigStore, agent_id: &str) -> Result<TunnelFile> {
    let mut file = load(store);
    if file.agent_id.as_deref() != Some(agent_id) {
        file.agent_id = Some(agent_id.to_string());
        file.ports.clear();
        save(store, &file)?;
    }
    Ok(file)
}

/// A lock file this new and still without a pid (its owner is about to write
/// it) is taken as held rather than stale.
const LOCK_BEING_WRITTEN: Duration = Duration::from_secs(2);

/// Takes `tunnel.lock` for this process: Ok(None) when another live helper
/// holds it. A lock whose pid isn't alive (`pid_alive`, from the CLI's
/// platform code) is stale: it is removed and taken. A lock holding this
/// process's own pid is taken too.
pub fn lock(store: &ConfigStore, pid_alive: impl Fn(u32) -> bool) -> Result<Option<Lock>> {
    let path = lock_file(store);
    std::fs::create_dir_all(store.dir())?;
    let me = std::process::id();
    // Once, and once more after removing a stale lock.
    for _ in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                use std::io::Write;
                let lock = Lock { path: path.clone() };
                f.write_all(me.to_string().as_bytes())?;
                return Ok(Some(lock));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                match text.trim().parse::<u32>() {
                    Ok(pid) if pid != me && pid_alive(pid) => return Ok(None),
                    Ok(_) => {}
                    Err(_) => {
                        let fresh = std::fs::metadata(&path)
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age < LOCK_BEING_WRITTEN);
                        if fresh {
                            return Ok(None);
                        }
                    }
                }
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

/// A JSON file, or None when it's missing or doesn't parse.
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes `text` to a temporary file next to `path`, then renames it over
/// `path`, so a reader never sees half a file. On Windows a rename onto a file
/// another process has open can fail for a moment; that is retried briefly.
fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    let mut tries = 0;
    loop {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::PortName;

    fn spec(port: u16, name: PortName) -> PortSpec {
        PortSpec {
            port,
            pc_port: port,
            name,
        }
    }

    fn store() -> (tempfile::TempDir, ConfigStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("client"));
        (dir, store)
    }

    #[test]
    fn missing_or_broken_files_read_as_defaults() {
        let (_dir, store) = store();
        assert_eq!(load(&store), TunnelFile::default());
        assert_eq!(load_state(&store), None);
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(tunnel_file(&store), "{ not json").unwrap();
        std::fs::write(state_file(&store), "[]").unwrap();
        assert_eq!(load(&store), TunnelFile::default());
        assert_eq!(load_state(&store), None);
    }

    #[test]
    fn saves_are_atomic_and_round_trip() {
        let (_dir, store) = store();
        let file = TunnelFile {
            agent_id: Some("mac-1".into()),
            ports: vec![spec(8081, PortName::Metro)],
            stop: false,
        };
        save(&store, &file).unwrap();
        let text = std::fs::read_to_string(tunnel_file(&store)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "agentId": "mac-1", "ports": [ { "port": 8081, "pcPort": 8081, "name": "metro" } ] })
        );
        assert_eq!(load(&store), file);
        // Overwriting works and leaves no temporary file behind.
        let stopped = TunnelFile {
            stop: true,
            ..file.clone()
        };
        save(&store, &stopped).unwrap();
        assert_eq!(load(&store), stopped);
        let names: Vec<String> = std::fs::read_dir(store.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["tunnel.json"]);

        let state = TunnelStateFile {
            pid: 42,
            started_at: "2026-10-21T10:00:00.000Z".into(),
            host: "192.168.1.20".into(),
            state: "online".into(),
            detail: None,
            ports: vec![],
        };
        save_state(&store, &state).unwrap();
        assert_eq!(load_state(&store), Some(state));
    }

    #[test]
    fn ports_are_added_replaced_removed_and_reset_for_another_mac() {
        let (_dir, store) = store();
        let f = add_port(&store, "mac-1", spec(8081, PortName::Metro)).unwrap();
        assert_eq!(f.agent_id.as_deref(), Some("mac-1"));
        let f = add_port(&store, "mac-1", spec(3000, PortName::Reverse)).unwrap();
        assert_eq!(f.ports.len(), 2);
        // The same port again: replaced, not added.
        let remapped = PortSpec {
            port: 3000,
            pc_port: 3001,
            name: PortName::Reverse,
        };
        let f = add_port(&store, "mac-1", remapped.clone()).unwrap();
        assert_eq!(f.ports, vec![spec(8081, PortName::Metro), remapped]);
        assert_eq!(load(&store), f);

        let f = remove_port(&store, 3000).unwrap();
        assert_eq!(f.ports, vec![spec(8081, PortName::Metro)]);
        let f = remove_port(&store, 9999).unwrap();
        assert_eq!(f.ports.len(), 1);

        // The same Mac: kept. Another Mac: cleared.
        assert_eq!(reset_for(&store, "mac-1").unwrap().ports.len(), 1);
        let f = reset_for(&store, "mac-2").unwrap();
        assert_eq!((f.agent_id.as_deref(), f.ports.len()), (Some("mac-2"), 0));
        assert_eq!(load(&store), f);

        // add_port clears stop and resets for the Mac it's given.
        save(
            &store,
            &TunnelFile {
                agent_id: Some("mac-2".into()),
                ports: vec![spec(4000, PortName::Reverse)],
                stop: true,
            },
        )
        .unwrap();
        let f = add_port(&store, "mac-3", spec(8081, PortName::Metro)).unwrap();
        assert_eq!(f.ports, vec![spec(8081, PortName::Metro)]);
        assert!(!f.stop);
    }

    #[test]
    fn at_most_16_ports() {
        let (_dir, store) = store();
        for p in 0..MAX_PORTS as u16 {
            add_port(&store, "mac", spec(3000 + p, PortName::Reverse)).unwrap();
        }
        let e = add_port(&store, "mac", spec(4000, PortName::Reverse)).unwrap_err();
        assert_eq!(e.to_string(), too_many_ports());
        assert!(matches!(e, Error::Usage(_)));
        // Replacing one of the 16 is still fine.
        add_port(&store, "mac", spec(3000, PortName::Metro)).unwrap();
        assert_eq!(load(&store).ports.len(), MAX_PORTS);
    }

    #[test]
    fn the_lock_is_single_instance_and_stale_locks_are_taken() {
        let (_dir, store) = store();
        let held = lock(&store, |_| true).unwrap().expect("the lock");
        assert_eq!(
            std::fs::read_to_string(lock_file(&store)).unwrap(),
            std::process::id().to_string()
        );
        drop(held);
        assert!(!lock_file(&store).exists());

        // Another live helper holds it.
        std::fs::write(lock_file(&store), "999999").unwrap();
        assert!(lock(&store, |pid| pid == 999_999).unwrap().is_none());
        // ...until it's dead: stale, taken over.
        let taken = lock(&store, |_| false)
            .unwrap()
            .expect("a stale lock is taken");
        assert_eq!(
            std::fs::read_to_string(lock_file(&store)).unwrap(),
            std::process::id().to_string()
        );
        drop(taken);

        // An empty lock file: fresh means its owner is writing it, old means stale.
        std::fs::write(lock_file(&store), "").unwrap();
        assert!(lock(&store, |_| false).unwrap().is_none());
        let old = std::time::SystemTime::now() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(lock_file(&store))
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(lock(&store, |_| false).unwrap().is_some());
    }
}
