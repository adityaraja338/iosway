//! The PC-side tunnel files in the config folder, one set per Mac (by its
//! `agentId`), so sessions on two Macs can each tunnel a Metro. The CLI, the
//! app and the background helper (`iosway tunnel serve --mac <agentId>`) share
//! one definition:
//!
//! - `tunnel-<agentId>.json` belongs to whoever wants ports (`run ios`,
//!   `reverse`, `tunnel stop`, the app): `{ ports: [PortSpec], stop?: true }`.
//!   That Mac's helper reads it every 500 ms. Ports are kept until removed.
//! - `tunnel-<agentId>-state.json` belongs to the helper:
//!   `{ pid, startedAt, host, state, detail, ports: [PortStatus] }`, written on
//!   each state change.
//! - `tunnel-<agentId>.lock` makes the helper single-instance per Mac: created
//!   with `create_new` and holding its pid; a lock whose pid is dead is stale
//!   and taken over.
//! - `tunnel-<agentId>.log`: the helper's log, truncated at 1 MB.
//!
//! Saves are atomic (a temporary file, then rename).
//!
//! Starting the helper and checking pids are per binary (the core has no
//! Windows crates), so [`ensure_helper`] and [`wait_for_port`] take a
//! [`HelperProcess`].

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::client::Client;
use crate::config::{Config, ConfigStore};
use crate::error::{Error, Result};
use crate::tunnel::{PortSpec, PortStatus, MAX_PORTS};

/// `tunnel-<agentId>.json`: the ports wanted on that Mac.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelFile {
    #[serde(default)]
    pub ports: Vec<PortSpec>,
    /// Set by `iosway tunnel stop` and `unpair`: the helper exits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop: bool,
}

/// `tunnel-<agentId>-state.json`: what the helper is doing.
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

/// The helper's hold on its lock file; dropping it removes the file.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The agent id as it goes into a file name. Ids come from the Mac, so
/// anything but letters, digits, `-` and `_` becomes `_` and never reaches
/// another folder.
fn file_id(agent_id: &str) -> String {
    agent_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `<config dir>/tunnel-<agentId>.json`
pub fn tunnel_file(store: &ConfigStore, agent_id: &str) -> PathBuf {
    store
        .dir()
        .join(format!("tunnel-{}.json", file_id(agent_id)))
}

/// `<config dir>/tunnel-<agentId>-state.json`
pub fn state_file(store: &ConfigStore, agent_id: &str) -> PathBuf {
    store
        .dir()
        .join(format!("tunnel-{}-state.json", file_id(agent_id)))
}

/// `<config dir>/tunnel-<agentId>.lock`
pub fn lock_file(store: &ConfigStore, agent_id: &str) -> PathBuf {
    store
        .dir()
        .join(format!("tunnel-{}.lock", file_id(agent_id)))
}

/// `<config dir>/tunnel-<agentId>.log`
pub fn log_file(store: &ConfigStore, agent_id: &str) -> PathBuf {
    store
        .dir()
        .join(format!("tunnel-{}.log", file_id(agent_id)))
}

/// That Mac's tunnel file, or the default (no ports) when it's missing or
/// unreadable.
pub fn load(store: &ConfigStore, agent_id: &str) -> TunnelFile {
    read_json(&tunnel_file(store, agent_id)).unwrap_or_default()
}

/// Writes that Mac's tunnel file atomically.
pub fn save(store: &ConfigStore, agent_id: &str, file: &TunnelFile) -> Result<()> {
    write_atomic(
        &tunnel_file(store, agent_id),
        &serde_json::to_string_pretty(file)?,
    )
}

/// That Mac's state file, or None when missing or unreadable.
pub fn load_state(store: &ConfigStore, agent_id: &str) -> Option<TunnelStateFile> {
    read_json(&state_file(store, agent_id))
}

/// Writes that Mac's state file atomically.
pub fn save_state(store: &ConfigStore, agent_id: &str, state: &TunnelStateFile) -> Result<()> {
    write_atomic(
        &state_file(store, agent_id),
        &serde_json::to_string_pretty(state)?,
    )
}

/// The Macs with a tunnel file (their agent ids as in the file names), sorted.
pub fn helper_macs(store: &ConfigStore) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(store.dir()) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_prefix("tunnel-")?.strip_suffix(".json")?;
            (!id.is_empty() && !id.ends_with("-state")).then(|| id.to_string())
        })
        .collect();
    ids.sort();
    ids
}

/// "At most 16 tunnel ports. Remove one first: iosway reverse --remove <port>"
pub fn too_many_ports() -> String {
    format!("At most {MAX_PORTS} tunnel ports. Remove one first: iosway reverse --remove <port>")
}

/// Adds or replaces (by `port`) a port on the Mac `agent_id`, clears `stop`,
/// and saves. Other Macs' files are left alone. At most `tunnel::MAX_PORTS`
/// per Mac: one more is an `Error::Usage` ([`too_many_ports`]).
pub fn add_port(store: &ConfigStore, agent_id: &str, spec: PortSpec) -> Result<TunnelFile> {
    let mut file = load(store, agent_id);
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
    save(store, agent_id, &file)?;
    Ok(file)
}

/// Removes `port` from that Mac's file and saves. Removing a port that isn't
/// there is fine (and writes nothing).
pub fn remove_port(store: &ConfigStore, agent_id: &str, port: u16) -> Result<TunnelFile> {
    let mut file = load(store, agent_id);
    let before = file.ports.len();
    file.ports.retain(|p| p.port != port);
    if file.ports.len() != before {
        save(store, agent_id, &file)?;
    }
    Ok(file)
}

/// A lock file this new and still without a pid (its owner is about to write
/// it) is taken as held rather than stale.
const LOCK_BEING_WRITTEN: Duration = Duration::from_secs(2);

/// Takes that Mac's lock for this process: Ok(None) when another live helper
/// holds it. A lock whose pid isn't alive (`pid_alive`, from the binary's
/// platform code) is stale: it is removed and taken. A lock holding this
/// process's own pid is taken too.
pub fn lock(
    store: &ConfigStore,
    agent_id: &str,
    pid_alive: impl Fn(u32) -> bool,
) -> Result<Option<Lock>> {
    let path = lock_file(store, agent_id);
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

// ---------------------------------------------------------------------------
// The helper, for run ios, reverse and the app
// ---------------------------------------------------------------------------

/// What differs per binary: pid checks and starting the helper detached.
pub trait HelperProcess: Sync {
    fn alive(&self, pid: u32) -> bool;
    /// Starts `iosway tunnel serve --mac <agent_id>` detached, in `store.dir()`.
    fn spawn(&self, store: &ConfigStore, agent_id: &str) -> io::Result<u32>;
}

/// The helper a command relies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Helper {
    pub pid: u32,
    /// Started by this command (so it says it runs in the background).
    pub started: bool,
}

/// The pid of that Mac's running helper: its lock's, when that process is
/// alive.
pub fn helper_pid(store: &ConfigStore, agent_id: &str, p: &dyn HelperProcess) -> Option<u32> {
    let text = std::fs::read_to_string(lock_file(store, agent_id)).ok()?;
    let pid = text.trim().parse().ok()?;
    p.alive(pid).then_some(pid)
}

/// Starts that Mac's helper unless one runs.
pub fn ensure_helper(store: &ConfigStore, agent_id: &str, p: &dyn HelperProcess) -> Result<Helper> {
    if let Some(pid) = helper_pid(store, agent_id, p) {
        return Ok(Helper {
            pid,
            started: false,
        });
    }
    std::fs::create_dir_all(store.dir())?;
    let pid = p
        .spawn(store, agent_id)
        .map_err(|e| Error::Other(format!("Couldn't start the tunnel helper: {e}")))?;
    Ok(Helper { pid, started: true })
}

/// How waiting for a port went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortWait {
    /// It listens on the Mac (its status, with the Mac port).
    Listening(PortStatus),
    /// The Mac couldn't listen on it (its status; `error` is "Port 8081 is
    /// in use on the Mac." …).
    Failed(PortStatus),
    /// No answer in time; why, as far as the helper says.
    TimedOut(String),
}

/// How long a command waits for its port to listen on the Mac.
pub const PORT_WAIT: Duration = Duration::from_secs(5);

/// Waits up to [`PORT_WAIT`] for `GET /tunnel/ports` on `cfg`'s Mac to show
/// `port` listening (or failing) on a connected tunnel.
pub async fn wait_for_port(
    store: &ConfigStore,
    cfg: &Config,
    helper: Helper,
    port: u16,
    p: &dyn HelperProcess,
) -> PortWait {
    let agent_id = cfg.agent_id.clone().unwrap_or_default();
    let client = Client::new(cfg.clone()).with_json_timeout(Duration::from_secs(2));
    let deadline = Instant::now() + PORT_WAIT;
    loop {
        if let Ok(tp) = client.tunnel_ports().await {
            if let Some(s) = tp.ports.iter().find(|s| s.port == port) {
                if tp.connected && s.listening {
                    return PortWait::Listening(s.clone());
                }
                if s.error.as_ref().is_some_and(|e| !e.is_empty()) {
                    return PortWait::Failed(s.clone());
                }
            }
        }
        let gone = !p.alive(helper.pid);
        if gone || Instant::now() >= deadline {
            return PortWait::TimedOut(why_not_up(store, &agent_id, helper, p));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Why the helper's tunnel isn't up, from its state file.
fn why_not_up(
    store: &ConfigStore,
    agent_id: &str,
    helper: Helper,
    p: &dyn HelperProcess,
) -> String {
    let alive = p.alive(helper.pid);
    let stopped = || {
        format!(
            "the helper stopped; see {}",
            log_file(store, agent_id).display()
        )
    };
    match load_state(store, agent_id).filter(|s| s.pid == helper.pid) {
        Some(s) => match s.detail.filter(|d| !d.is_empty()) {
            Some(d) => d,
            None if alive => format!("still {}", s.state),
            None => stopped(),
        },
        None if alive => "the helper didn't answer yet".into(),
        None => stopped(),
    }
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

    fn metro(port: u16) -> PortSpec {
        spec(port, PortName::Metro)
    }

    fn store() -> (tempfile::TempDir, ConfigStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("client"));
        (dir, store)
    }

    #[test]
    fn missing_or_broken_files_read_as_defaults() {
        let (_dir, store) = store();
        assert_eq!(load(&store, "mac-1"), TunnelFile::default());
        assert_eq!(load_state(&store, "mac-1"), None);
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(tunnel_file(&store, "mac-1"), "{ not json").unwrap();
        std::fs::write(state_file(&store, "mac-1"), "[]").unwrap();
        assert_eq!(load(&store, "mac-1"), TunnelFile::default());
        assert_eq!(load_state(&store, "mac-1"), None);
    }

    #[test]
    fn saves_are_atomic_and_round_trip() {
        let (_dir, store) = store();
        let file = TunnelFile {
            ports: vec![metro(8081)],
            stop: false,
        };
        save(&store, "mac-1", &file).unwrap();
        let text = std::fs::read_to_string(tunnel_file(&store, "mac-1")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "ports": [ { "port": 8081, "pcPort": 8081, "name": "metro" } ] })
        );
        assert_eq!(load(&store, "mac-1"), file);
        // Overwriting works and leaves no temporary file behind.
        let stopped = TunnelFile {
            stop: true,
            ..file.clone()
        };
        save(&store, "mac-1", &stopped).unwrap();
        assert_eq!(load(&store, "mac-1"), stopped);
        let names: Vec<String> = std::fs::read_dir(store.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["tunnel-mac-1.json"]);

        let state = TunnelStateFile {
            pid: 42,
            started_at: "2026-10-21T10:00:00.000Z".into(),
            host: "192.168.1.20".into(),
            state: "online".into(),
            detail: None,
            ports: vec![],
        };
        save_state(&store, "mac-1", &state).unwrap();
        assert_eq!(load_state(&store, "mac-1"), Some(state));
        assert_eq!(load_state(&store, "mac-2"), None);
    }

    #[test]
    fn file_names_carry_the_agent_id() {
        let (_dir, s) = store();
        assert!(tunnel_file(&s, "111111111").ends_with("tunnel-111111111.json"));
        assert!(state_file(&s, "111111111").ends_with("tunnel-111111111-state.json"));
        assert!(lock_file(&s, "111111111").ends_with("tunnel-111111111.lock"));
        assert!(log_file(&s, "111111111").ends_with("tunnel-111111111.log"));
        // An id from the Mac never leaves the config folder.
        assert_eq!(
            tunnel_file(&s, "../../x").parent(),
            Some(s.dir()),
            "{}",
            tunnel_file(&s, "../../x").display()
        );
    }

    #[test]
    fn ports_are_kept_per_mac() {
        let (_dir, store) = store();
        add_port(&store, "111111111", metro(8081)).unwrap();
        add_port(&store, "222222222", metro(8081)).unwrap();
        assert_eq!(load(&store, "111111111").ports, vec![metro(8081)]);
        remove_port(&store, "222222222", 8081).unwrap();
        assert_eq!(load(&store, "111111111").ports, vec![metro(8081)]); // untouched
        assert!(load(&store, "222222222").ports.is_empty());
    }

    #[test]
    fn ports_are_added_replaced_and_removed() {
        let (_dir, store) = store();
        add_port(&store, "mac-1", metro(8081)).unwrap();
        let f = add_port(&store, "mac-1", spec(3000, PortName::Reverse)).unwrap();
        assert_eq!(f.ports.len(), 2);
        // The same port again: replaced, not added.
        let remapped = PortSpec {
            port: 3000,
            pc_port: 3001,
            name: PortName::Reverse,
        };
        let f = add_port(&store, "mac-1", remapped.clone()).unwrap();
        assert_eq!(f.ports, vec![metro(8081), remapped]);
        assert_eq!(load(&store, "mac-1"), f);

        let f = remove_port(&store, "mac-1", 3000).unwrap();
        assert_eq!(f.ports, vec![metro(8081)]);
        let f = remove_port(&store, "mac-1", 9999).unwrap();
        assert_eq!(f.ports.len(), 1);

        // add_port clears stop.
        save(
            &store,
            "mac-2",
            &TunnelFile {
                ports: vec![spec(4000, PortName::Reverse)],
                stop: true,
            },
        )
        .unwrap();
        let f = add_port(&store, "mac-2", metro(8081)).unwrap();
        assert_eq!(f.ports, vec![spec(4000, PortName::Reverse), metro(8081)]);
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
        // Replacing one of the 16 is still fine, and another Mac has its own 16.
        add_port(&store, "mac", spec(3000, PortName::Metro)).unwrap();
        assert_eq!(load(&store, "mac").ports.len(), MAX_PORTS);
        add_port(&store, "other", spec(4000, PortName::Reverse)).unwrap();
    }

    #[test]
    fn helper_macs_lists_each_file() {
        let (_dir, store) = store();
        assert!(helper_macs(&store).is_empty());
        add_port(&store, "222222222", metro(8081)).unwrap();
        add_port(&store, "111111111", metro(8081)).unwrap();
        // State, lock and log files aren't Macs of their own.
        save_state(&store, "111111111", &TunnelStateFile::default()).unwrap();
        let _held = lock(&store, "333333333", |_| true).unwrap();
        std::fs::write(log_file(&store, "111111111"), "").unwrap();
        assert_eq!(helper_macs(&store), ["111111111", "222222222"]);
    }

    #[test]
    fn locks_are_per_mac() {
        let (_dir, store) = store();
        let one = lock(&store, "1", |_| true).unwrap();
        let two = lock(&store, "2", |_| true).unwrap();
        assert!(one.is_some() && two.is_some());
        // Another live helper holds "1".
        std::fs::write(lock_file(&store, "1"), "999999").unwrap();
        assert!(lock(&store, "1", |_| true).unwrap().is_none());
        drop(two);
        assert!(!lock_file(&store, "2").exists());
    }

    #[test]
    fn the_lock_is_single_instance_and_stale_locks_are_taken() {
        let (_dir, store) = store();
        let held = lock(&store, "m", |_| true).unwrap().expect("the lock");
        assert_eq!(
            std::fs::read_to_string(lock_file(&store, "m")).unwrap(),
            std::process::id().to_string()
        );
        drop(held);
        assert!(!lock_file(&store, "m").exists());

        // Another live helper holds it.
        std::fs::write(lock_file(&store, "m"), "999999").unwrap();
        assert!(lock(&store, "m", |pid| pid == 999_999).unwrap().is_none());
        // ...until it's dead: stale, taken over.
        let taken = lock(&store, "m", |_| false)
            .unwrap()
            .expect("a stale lock is taken");
        assert_eq!(
            std::fs::read_to_string(lock_file(&store, "m")).unwrap(),
            std::process::id().to_string()
        );
        drop(taken);

        // An empty lock file: fresh means its owner is writing it, old means stale.
        std::fs::write(lock_file(&store, "m"), "").unwrap();
        assert!(lock(&store, "m", |_| false).unwrap().is_none());
        let old = std::time::SystemTime::now() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(lock_file(&store, "m"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(lock(&store, "m", |_| false).unwrap().is_some());
    }

    /// A fake binary: these pids are alive, spawning gives pid 4242.
    struct Fake(Vec<u32>, std::sync::Mutex<Vec<String>>);
    impl HelperProcess for Fake {
        fn alive(&self, pid: u32) -> bool {
            self.0.contains(&pid)
        }
        fn spawn(&self, _store: &ConfigStore, agent_id: &str) -> io::Result<u32> {
            self.1.lock().unwrap().push(agent_id.to_string());
            Ok(4242)
        }
    }

    #[test]
    fn ensure_helper_starts_one_per_mac() {
        let (_dir, store) = store();
        let p = Fake(vec![77], Default::default());
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(lock_file(&store, "mac-1"), "77").unwrap();
        assert_eq!(helper_pid(&store, "mac-1", &p), Some(77));
        let h = ensure_helper(&store, "mac-1", &p).unwrap();
        assert_eq!(
            h,
            Helper {
                pid: 77,
                started: false
            }
        );
        let h = ensure_helper(&store, "mac-2", &p).unwrap();
        assert_eq!(
            h,
            Helper {
                pid: 4242,
                started: true
            }
        );
        assert_eq!(*p.1.lock().unwrap(), ["mac-2"]);
    }
}
