//! `iosway tunnel` (status), `tunnel stop`, and the hidden
//! `tunnel serve --mac <agentId>`: the background helper that keeps one Mac's
//! tunnel up after `run ios` exits. Each paired Mac gets its own helper.
//!
//! The helper (docs/plans/m3-connect.md section 5), for its Mac:
//! - is single-instance through `tunnel-<agentId>.lock`
//! - logs to `<config dir>/tunnel-<agentId>.log`, truncated at 1 MB
//! - reads `tunnel-<agentId>.json` every 500 ms and feeds the wanted ports to
//!   the tunnel
//! - writes `tunnel-<agentId>-state.json` on each state change
//! - exits on a refusal, on `stop`, when its Mac is unpaired, and when no
//!   ports are left (`reverse --remove`)
//!
//! `run ios` and `reverse` use `tunnel_files::ensure_helper` and
//! `tunnel_files::wait_for_port` with [`CliHelpers`].

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use iosway_core::time::iso_string;
use iosway_core::tunnel::{PortName, PortSpec, PortStatus, Tunnel, TunnelState};
use iosway_core::tunnel_files::{self, HelperProcess, TunnelFile, TunnelStateFile};
use iosway_core::{Config, ConfigStore, Error, Result};
use tokio::sync::watch;

use crate::args::{self, value};
use crate::{out, platform};

const USAGE: &str = "Usage: iosway tunnel [stop]";

/// How often the helper reads its tunnel file and config.json.
const POLL: Duration = Duration::from_millis(500);
/// `tunnel.log` is emptied when it grows past this.
const LOG_LIMIT: u64 = 1024 * 1024;
/// `tunnel stop` waits this long for the helper to exit by itself.
const STOP_WAIT: Duration = Duration::from_secs(3);

pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, &[value("mac")], true)?;
    let store = ConfigStore::from_env();
    match (
        &p.positionals.iter().map(String::as_str).collect::<Vec<_>>()[..],
        p.value("mac"),
    ) {
        ([], None) => {
            status(&store);
            Ok(0)
        }
        (["stop"], None) => {
            // Every Mac's helper.
            let mut any = false;
            for id in tunnel_files::helper_macs(&store) {
                any |= stop_helper(&store, &id).await?;
            }
            if any {
                println!("Stopped the tunnel.");
            } else {
                println!("The tunnel isn't running.");
            }
            Ok(0)
        }
        (["serve"], Some(id)) if !id.is_empty() => serve(&store, id).await,
        _ => Err(Error::Usage(USAGE.into())),
    }
}

// ---------------------------------------------------------------------------
// For run ios, reverse and unpair
// ---------------------------------------------------------------------------

/// This binary's pid checks and detached start of `iosway tunnel serve --mac`.
pub(crate) struct CliHelpers;

impl HelperProcess for CliHelpers {
    fn alive(&self, pid: u32) -> bool {
        platform::pid_alive(pid)
    }

    fn spawn(&self, store: &ConfigStore, agent_id: &str) -> std::io::Result<u32> {
        let exe = std::env::current_exe()?;
        platform::spawn_detached(
            &exe,
            &["tunnel", "serve", "--mac", agent_id],
            Some(store.dir()),
        )
    }
}

/// Sets `stop` in that Mac's tunnel file, waits [`STOP_WAIT`] for its helper
/// to exit, then ends it. Whether a helper was running.
pub(crate) async fn stop_helper(store: &ConfigStore, agent_id: &str) -> Result<bool> {
    let pid = tunnel_files::helper_pid(store, agent_id, &CliHelpers);
    if pid.is_some() || tunnel_files::tunnel_file(store, agent_id).exists() {
        let mut file = tunnel_files::load(store, agent_id);
        if !file.stop {
            file.stop = true;
            tunnel_files::save(store, agent_id, &file)?;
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

/// The paired Mac with this agent id.
fn paired_mac(store: &ConfigStore, agent_id: &str) -> Option<Config> {
    store
        .macs()
        .into_iter()
        .find(|c| c.agent_id.as_deref() == Some(agent_id))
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
// iosway tunnel
// ---------------------------------------------------------------------------

fn status(store: &ConfigStore) {
    let macs = tunnel_files::helper_macs(store);
    let running: Vec<(String, u32)> = macs
        .iter()
        .filter_map(|id| {
            Some((
                id.clone(),
                tunnel_files::helper_pid(store, id, &CliHelpers)?,
            ))
        })
        .collect();
    if running.is_empty() {
        println!("Tunnel: not running (iosway run ios or iosway reverse starts it)");
        for id in &macs {
            let state = tunnel_files::load_state(store, id).filter(|s| s.state == "refused");
            if let Some(d) = state.and_then(|s| s.detail) {
                println!("{}", out::dim(format!("  It stopped: {d}")));
            }
        }
        return;
    }
    // One block per Mac, headed by its name.
    for (id, pid) in running {
        let state = tunnel_files::load_state(store, &id).filter(|s| s.pid == pid);
        let cfg = paired_mac(store, &id);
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
        let file = tunnel_files::load(store, &id);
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
}

// ---------------------------------------------------------------------------
// iosway tunnel serve
// ---------------------------------------------------------------------------

/// The helper's log, emptied when it grows past [`LOG_LIMIT`].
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

/// Why the helper should stop, given its Mac's saved pairing (None once
/// unpaired) and its tunnel file; None to keep going. Which Mac is current
/// doesn't matter: each Mac has its own helper.
fn reason_to_stop(paired: Option<&Config>, file: &TunnelFile) -> Option<&'static str> {
    if file.stop {
        return Some("stopped (iosway tunnel stop)");
    }
    if paired
        .filter(|c| !c.host.is_empty() && !c.token.is_empty())
        .is_none()
    {
        return Some("this Mac isn't paired any more");
    }
    if file.ports.is_empty() {
        return Some("no tunnel ports left");
    }
    None
}

async fn serve(store: &ConfigStore, agent_id: &str) -> Result<i32> {
    std::fs::create_dir_all(store.dir())?;
    let Some(_lock) = tunnel_files::lock(store, agent_id, platform::pid_alive)? else {
        // Another helper runs for this Mac.
        return Ok(0);
    };
    let log = Log {
        path: tunnel_files::log_file(store, agent_id),
    };
    let file = tunnel_files::load(store, agent_id);
    let first = paired_mac(store, agent_id);
    if let Some(why) = reason_to_stop(first.as_ref(), &file) {
        log.line(&format!("not starting: {why}"));
        return Ok(0);
    }
    let first = first.expect("paired, as reason_to_stop checked");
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
        if let Err(e) = tunnel_files::save_state(store, agent_id, &s) {
            log.line(&format!("couldn't write the state file: {e}"));
        }
    };

    let (ports_tx, ports_rx) = watch::channel(file.ports.clone());
    let (cfg_store, id) = (store.clone(), agent_id.to_string());
    let mut tunnel = Tunnel::start(
        move || {
            paired_mac(&cfg_store, &id)
                .filter(|c| !c.host.is_empty() && !c.token.is_empty())
                .ok_or(Error::NotPaired)
        },
        ports_rx,
    );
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
                let file = tunnel_files::load(store, agent_id);
                let now = paired_mac(store, agent_id);
                if let Some(why) = reason_to_stop(now.as_ref(), &file) {
                    break (tunnel.state(), why.to_string());
                }
                if let Some(c) = &now {
                    if c.host != host {
                        log.line(&format!("the Mac is at {} now", c.host));
                        host = c.host.clone();
                    }
                }
                let ports = file.ports;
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
    let _ = tunnel_files::save_state(store, agent_id, &s);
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

    fn file(ports: &[u16], stop: bool) -> TunnelFile {
        TunnelFile {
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
        let mac = cfg("10.0.0.2", Some("mac-1"));
        let f = file(&[8081], false);
        assert_eq!(reason_to_stop(Some(&mac), &f), None);
        // A moved Mac keeps it going, and so does another Mac becoming
        // current (that's no input at all).
        let moved = cfg("10.0.0.9", Some("mac-1"));
        assert_eq!(reason_to_stop(Some(&moved), &f), None);
        assert_eq!(
            reason_to_stop(Some(&mac), &file(&[8081], true)),
            Some("stopped (iosway tunnel stop)")
        );
        assert_eq!(
            reason_to_stop(None, &f),
            Some("this Mac isn't paired any more")
        );
        assert_eq!(
            reason_to_stop(Some(&cfg("", None)), &f),
            Some("this Mac isn't paired any more")
        );
        assert_eq!(
            reason_to_stop(Some(&mac), &file(&[], false)),
            Some("no tunnel ports left")
        );
        // stop wins over everything.
        assert_eq!(
            reason_to_stop(None, &file(&[], true)),
            Some("stopped (iosway tunnel stop)")
        );
    }

    #[test]
    fn the_helper_is_found_by_agent_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        store.save(&cfg("10.0.0.2", Some("mac-1"))).unwrap();
        store.save(&cfg("10.0.0.3", Some("mac-2"))).unwrap();
        // mac-2 is current; mac-1 is still found.
        assert_eq!(paired_mac(&store, "mac-1").unwrap().host, "10.0.0.2");
        assert!(paired_mac(&store, "mac-3").is_none());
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
