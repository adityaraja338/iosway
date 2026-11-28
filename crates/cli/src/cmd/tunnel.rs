//! `simcast tunnel` (status), `tunnel stop`, and the hidden `tunnel serve`:
//! the background helper that keeps the tunnel up after `run ios` exits.
//!
//! The helper (docs/plans/m3-connect.md section 5):
//! - is single-instance through `tunnel.lock`
//! - logs to `<config dir>/tunnel.log`, truncated at 1 MB
//! - reads `tunnel.json` every 500 ms and feeds the wanted ports to the tunnel
//! - writes `tunnel-state.json` on each state change
//! - exits on a refusal, on `stop`, when this PC is unpaired or paired with
//!   another Mac, and when no ports are left (`reverse --remove`)
//!
//! `run ios` and `reverse` share [`ensure_helper`] and [`wait_for_port`].

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use simcast_core::time::iso_string;
use simcast_core::tunnel::{PortName, PortSpec, PortStatus, Tunnel, TunnelState};
use simcast_core::tunnel_files::{self, TunnelFile, TunnelStateFile};
use simcast_core::{Client, Config, ConfigStore, Error, Result};
use tokio::sync::watch;

use crate::args;
use crate::{out, platform};

const USAGE: &str = "Usage: simcast tunnel [stop]";

/// How often the helper reads `tunnel.json` and config.json.
const POLL: Duration = Duration::from_millis(500);
/// `tunnel.log` is emptied when it grows past this.
const LOG_LIMIT: u64 = 1024 * 1024;
/// `tunnel stop` waits this long for the helper to exit by itself.
const STOP_WAIT: Duration = Duration::from_secs(3);
/// `run ios` and `reverse` wait this long for their port to listen on the Mac.
pub(crate) const PORT_WAIT: Duration = Duration::from_secs(5);

pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, &[], true)?;
    let store = ConfigStore::from_env();
    match p.positionals.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {
            status(&store);
            Ok(0)
        }
        ["stop"] => {
            if stop_helper(&store).await? {
                println!("Stopped the tunnel.");
            } else {
                println!("The tunnel isn't running.");
            }
            Ok(0)
        }
        ["serve"] => serve(&store).await,
        _ => Err(Error::Usage(USAGE.into())),
    }
}

// ---------------------------------------------------------------------------
// For run ios and reverse
// ---------------------------------------------------------------------------

/// The pid of the running helper: `tunnel.lock`'s, when that process is alive.
pub(crate) fn helper_pid(store: &ConfigStore) -> Option<u32> {
    let text = std::fs::read_to_string(tunnel_files::lock_file(store)).ok()?;
    let pid = text.trim().parse().ok()?;
    platform::pid_alive(pid).then_some(pid)
}

/// The helper `run ios` or `reverse` relies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Helper {
    pub pid: u32,
    /// Started by this command (so it says it runs in the background).
    pub started: bool,
}

/// Starts the helper (`simcast tunnel serve`, detached, in the config
/// folder) unless one runs.
pub(crate) fn ensure_helper(store: &ConfigStore) -> Result<Helper> {
    if let Some(pid) = helper_pid(store) {
        return Ok(Helper {
            pid,
            started: false,
        });
    }
    std::fs::create_dir_all(store.dir())?;
    let exe = std::env::current_exe()?;
    let pid = platform::spawn_detached(&exe, &["tunnel", "serve"], Some(store.dir()))
        .map_err(|e| Error::Other(format!("Couldn't start the tunnel helper: {e}")))?;
    Ok(Helper { pid, started: true })
}

/// How waiting for a port went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PortWait {
    /// It listens on the Mac (its status, with the Mac port).
    Listening(PortStatus),
    /// The Mac couldn't listen on it (its status; `error` is "Port 8081 is
    /// in use on the Mac." …).
    Failed(PortStatus),
    /// No answer in time; why, as far as the helper says.
    TimedOut(String),
}

/// Waits up to [`PORT_WAIT`] for `GET /tunnel/ports` to show `port` listening
/// (or failing) on a connected tunnel.
pub(crate) async fn wait_for_port(
    store: &ConfigStore,
    cfg: &Config,
    helper: Helper,
    port: u16,
) -> PortWait {
    let client = Client::new(cfg.clone()).with_json_timeout(Duration::from_secs(2));
    let deadline = Instant::now() + PORT_WAIT;
    loop {
        if let Ok(tp) = client.tunnel_ports().await {
            if let Some(p) = tp.ports.iter().find(|p| p.port == port) {
                if tp.connected && p.listening {
                    return PortWait::Listening(p.clone());
                }
                if p.error.as_ref().is_some_and(|e| !e.is_empty()) {
                    return PortWait::Failed(p.clone());
                }
            }
        }
        let gone = !platform::pid_alive(helper.pid);
        if gone || Instant::now() >= deadline {
            return PortWait::TimedOut(why_not_up(store, helper));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Why the helper's tunnel isn't up, from its state file.
fn why_not_up(store: &ConfigStore, helper: Helper) -> String {
    let alive = platform::pid_alive(helper.pid);
    match tunnel_files::load_state(store).filter(|s| s.pid == helper.pid) {
        Some(s) => match s.detail.filter(|d| !d.is_empty()) {
            Some(d) => d,
            None if alive => format!("still {}", s.state),
            None => format!("the helper stopped; see {}", log_path(store).display()),
        },
        None if alive => "the helper didn't answer yet".into(),
        None => format!("the helper stopped; see {}", log_path(store).display()),
    }
}

fn log_path(store: &ConfigStore) -> PathBuf {
    tunnel_files::log_file(store)
}

/// `simcast tunnel stop` (also after `unpair`): sets `stop` in
/// `tunnel.json`, waits [`STOP_WAIT`] for the helper to exit, then ends it.
/// Whether a helper was running.
pub(crate) async fn stop_helper(store: &ConfigStore) -> Result<bool> {
    let pid = helper_pid(store);
    if pid.is_some() || tunnel_files::tunnel_file(store).exists() {
        let mut file = tunnel_files::load(store);
        if !file.stop {
            file.stop = true;
            tunnel_files::save(store, &file)?;
        }
    }
    let Some(pid) = pid else {
        return Ok(false);
    };
    let deadline = Instant::now() + STOP_WAIT;
    while platform::pid_alive(pid) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if platform::pid_alive(pid) {
        let _ = platform::kill(pid);
        let deadline = Instant::now() + Duration::from_secs(2);
        while platform::pid_alive(pid) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    Ok(true)
}

/// "  8081 → 8081  listening", "  3000 → 3000  ✗ Port 3000 is in use on the
/// Mac." or "  3000 → 3000  not listening": the Mac port, then this PC's.
pub(crate) fn port_line(p: &PortStatus) -> String {
    let mac = if p.mac_port != 0 { p.mac_port } else { p.port };
    let pc = if p.pc_port != 0 { p.pc_port } else { p.port };
    let what = match p.error.as_deref().filter(|e| !e.is_empty()) {
        Some(e) => format!("{} {e}", out::red("✗")),
        None if p.listening => out::green("listening"),
        None => out::dim("not listening"),
    };
    out::marks(format!("  {mac} → {pc}  {what}"))
}

/// A wanted port the Mac hasn't reported on: "  3000 → 3000  {what}".
pub(crate) fn wanted_line(spec: &PortSpec, what: &str) -> String {
    out::marks(format!(
        "  {} → {}  {}",
        spec.port,
        spec.pc_port,
        out::dim(what)
    ))
}

/// " (Metro)" after a Metro port.
pub(crate) fn name_suffix(name: Option<PortName>) -> String {
    match name {
        Some(PortName::Metro) => out::dim(" (Metro)"),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// simcast tunnel
// ---------------------------------------------------------------------------

fn status(store: &ConfigStore) {
    let state = tunnel_files::load_state(store);
    let Some(pid) = helper_pid(store) else {
        println!("Tunnel: not running (simcast run ios or simcast reverse starts it)");
        if let Some(s) = state.filter(|s| s.state == "refused") {
            if let Some(d) = s.detail {
                println!("{}", out::dim(format!("  It stopped: {d}")));
            }
        }
        return;
    };
    let state = state.filter(|s| s.pid == pid);
    let cfg = store.load();
    let mac = cfg
        .as_ref()
        .and_then(|c| c.mac_name.clone())
        .filter(|n| !n.is_empty());
    let host = state
        .as_ref()
        .map(|s| s.host.clone())
        .filter(|h| !h.is_empty())
        .or_else(|| cfg.as_ref().map(|c| c.host.clone()))
        .unwrap_or_default();
    let what = state.as_ref().map_or("starting", |s| s.state.as_str());
    let to = match mac {
        Some(m) => format!("{m} ({host})"),
        None => host,
    };
    println!("Tunnel: {what} to {to}, pid {pid}");
    if let Some(d) = state.as_ref().and_then(|s| s.detail.clone()) {
        println!("{}", out::dim(format!("  {d}")));
    }
    let file = tunnel_files::load(store);
    let reported = state.map(|s| s.ports).unwrap_or_default();
    for spec in &file.ports {
        match reported.iter().find(|p| p.port == spec.port) {
            Some(p) => println!("{}{}", port_line(p), name_suffix(Some(spec.name))),
            None => println!(
                "{}{}",
                wanted_line(spec, "waiting"),
                name_suffix(Some(spec.name))
            ),
        }
    }
}

// ---------------------------------------------------------------------------
// simcast tunnel serve
// ---------------------------------------------------------------------------

/// `tunnel.log`, emptied when it grows past [`LOG_LIMIT`].
struct Log {
    path: PathBuf,
}

impl Log {
    fn line(&self, msg: &str) {
        let too_big = std::fs::metadata(&self.path).is_ok_and(|m| m.len() > LOG_LIMIT);
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(!too_big)
            .write(true)
            .truncate(too_big)
            .open(&self.path);
        if let Ok(mut f) = file {
            let _ = writeln!(
                f,
                "{} [{}] {msg}",
                iso_string(SystemTime::now()),
                std::process::id()
            );
        }
    }
}

/// The ports wanted for the Mac `agent_id`: none when `tunnel.json` is for
/// another Mac.
fn wanted(file: &TunnelFile, agent_id: &Option<String>) -> Vec<PortSpec> {
    if &file.agent_id == agent_id {
        file.ports.clone()
    } else {
        Vec::new()
    }
}

/// Why the helper should stop, given the config it started with and the
/// files now; None to keep going.
fn reason_to_stop(first: &Config, now: Option<&Config>, file: &TunnelFile) -> Option<&'static str> {
    if file.stop {
        return Some("stopped (simcast tunnel stop)");
    }
    let Some(now) = now.filter(|c| !c.host.is_empty() && !c.token.is_empty()) else {
        return Some("this PC isn't paired any more");
    };
    let other_mac = match (&first.agent_id, &now.agent_id) {
        (Some(a), Some(b)) => a != b,
        (None, None) => first.host != now.host || first.port != now.port,
        _ => true,
    };
    if other_mac {
        return Some("this PC is paired with another Mac now");
    }
    if wanted(file, &first.agent_id).is_empty() {
        return Some("no tunnel ports left");
    }
    None
}

async fn serve(store: &ConfigStore) -> Result<i32> {
    std::fs::create_dir_all(store.dir())?;
    let Some(_lock) = tunnel_files::lock(store, platform::pid_alive)? else {
        // Another helper runs.
        return Ok(0);
    };
    let log = Log {
        path: log_path(store),
    };
    let first = match store.require() {
        Ok(c) => c,
        Err(e) => {
            log.line(&format!("not starting: {e}"));
            return Ok(1);
        }
    };
    let file = tunnel_files::load(store);
    if let Some(why) = reason_to_stop(&first, Some(&first), &file) {
        log.line(&format!("not starting: {why}"));
        return Ok(0);
    }
    log.line(&format!(
        "started for {}:{} ({} ports)",
        first.host,
        first.port,
        file.ports.len()
    ));

    let started_at = iso_string(SystemTime::now());
    let write_state = |state: &TunnelState, host: &str| {
        let ports = match state {
            TunnelState::Online { ports } => ports.clone(),
            _ => Vec::new(),
        };
        let s = TunnelStateFile {
            pid: std::process::id(),
            started_at: started_at.clone(),
            host: host.to_string(),
            state: state.name().to_string(),
            detail: state.detail().map(str::to_string),
            ports,
        };
        if let Err(e) = tunnel_files::save_state(store, &s) {
            log.line(&format!("couldn't write the state file: {e}"));
        }
    };

    let (ports_tx, ports_rx) = watch::channel(wanted(&file, &first.agent_id));
    let cfg_store = store.clone();
    let mut tunnel = Tunnel::start(move || cfg_store.require(), ports_rx);
    let mut states = tunnel.watch();
    let mut host = first.host.clone();
    write_state(&tunnel.state(), &host);
    let mut tick = tokio::time::interval(POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let (last, why) = loop {
        tokio::select! {
            changed = states.changed() => {
                let state = states.borrow_and_update().clone();
                if changed.is_err() {
                    break (state, "the tunnel task ended".to_string());
                }
                log.line(&describe(&state));
                write_state(&state, &host);
                if let TunnelState::Refused(why) = &state {
                    break (state.clone(), format!("refused: {why}"));
                }
            }
            _ = tick.tick() => {
                let file = tunnel_files::load(store);
                let now = store.load();
                if let Some(why) = reason_to_stop(&first, now.as_ref(), &file) {
                    break (tunnel.state(), why.to_string());
                }
                if let Some(c) = &now {
                    if c.host != host {
                        log.line(&format!("the Mac is at {} now", c.host));
                        host = c.host.clone();
                    }
                }
                let ports = wanted(&file, &first.agent_id);
                ports_tx.send_if_modified(|p| {
                    if *p == ports {
                        false
                    } else {
                        *p = ports;
                        true
                    }
                });
            }
        }
    };
    tunnel.stop();
    // Lets the Close frame go out.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let end = match last {
        TunnelState::Refused(_) => last,
        _ => TunnelState::Offline(why.clone()),
    };
    let mut s = TunnelStateFile {
        pid: std::process::id(),
        started_at: started_at.clone(),
        host,
        state: if matches!(end, TunnelState::Refused(_)) {
            "refused".into()
        } else {
            "stopped".into()
        },
        detail: end.detail().map(str::to_string),
        ports: Vec::new(),
    };
    if s.detail.is_none() {
        s.detail = Some(why.clone());
    }
    let _ = tunnel_files::save_state(store, &s);
    log.line(&format!("exiting: {why}"));
    Ok(0)
}

/// A state change for the log.
fn describe(state: &TunnelState) -> String {
    match state {
        TunnelState::Online { ports } if !ports.is_empty() => {
            let ports: Vec<String> = ports
                .iter()
                .map(|p| {
                    let what = match &p.error {
                        Some(e) => e.clone(),
                        None if p.listening => "listening".into(),
                        None => "not listening".into(),
                    };
                    format!("{}→{} {what}", p.mac_port, p.pc_port)
                })
                .collect();
            format!("online: {}", ports.join(", "))
        }
        s => match s.detail() {
            Some(d) => format!("{}: {d}", s.name()),
            None => s.name().to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(host: &str, agent: Option<&str>) -> Config {
        let mut c = Config::new(host.to_string(), 7878, "tok", "id".to_string());
        c.agent_id = agent.map(str::to_string);
        c
    }

    fn file(agent: Option<&str>, ports: &[u16], stop: bool) -> TunnelFile {
        TunnelFile {
            agent_id: agent.map(str::to_string),
            ports: ports
                .iter()
                .map(|&p| PortSpec {
                    port: p,
                    pc_port: p,
                    name: PortName::Reverse,
                })
                .collect(),
            stop,
        }
    }

    #[test]
    fn when_the_helper_stops() {
        let first = cfg("10.0.0.2", Some("mac-1"));
        let f = file(Some("mac-1"), &[8081], false);
        assert_eq!(reason_to_stop(&first, Some(&first), &f), None);
        // A moved Mac (same id) keeps it going.
        let moved = cfg("10.0.0.9", Some("mac-1"));
        assert_eq!(reason_to_stop(&first, Some(&moved), &f), None);
        assert_eq!(
            reason_to_stop(&first, Some(&first), &file(Some("mac-1"), &[8081], true)),
            Some("stopped (simcast tunnel stop)")
        );
        assert_eq!(
            reason_to_stop(&first, None, &f),
            Some("this PC isn't paired any more")
        );
        assert_eq!(
            reason_to_stop(&first, Some(&cfg("", None)), &f),
            Some("this PC isn't paired any more")
        );
        assert_eq!(
            reason_to_stop(&first, Some(&cfg("10.0.0.2", Some("mac-2"))), &f),
            Some("this PC is paired with another Mac now")
        );
        assert_eq!(
            reason_to_stop(&first, Some(&first), &file(Some("mac-1"), &[], false)),
            Some("no tunnel ports left")
        );
        assert_eq!(
            reason_to_stop(&first, Some(&first), &file(Some("mac-2"), &[8081], false)),
            Some("no tunnel ports left")
        );
    }

    #[test]
    fn port_lines() {
        let mut p = PortStatus {
            port: 3000,
            pc_port: 3000,
            mac_port: 3000,
            listening: true,
            error: None,
            connections: 0,
        };
        assert_eq!(port_line(&p), "  3000 → 3000  listening");
        p.listening = false;
        p.error = Some("Port 3000 is in use on the Mac.".into());
        assert_eq!(
            port_line(&p),
            "  3000 → 3000  ✗ Port 3000 is in use on the Mac."
        );
        p.error = None;
        p.mac_port = 23000;
        assert_eq!(port_line(&p), "  23000 → 3000  not listening");
        let spec = PortSpec {
            port: 8081,
            pc_port: 8081,
            name: PortName::Metro,
        };
        assert_eq!(
            format!(
                "{}{}",
                wanted_line(&spec, "waiting"),
                name_suffix(Some(spec.name))
            ),
            "  8081 → 8081  waiting (Metro)"
        );
    }
}
