//! `devbridge doctor` (`doctorCmd` in cli.js): the same checks, order and
//! wording. The CLI prints each line as it comes:
//! Ok "✓ {text}" (green ✓), Bad "✗ {text}" (red ✗), Warn "! {text}" (yellow !),
//! then each of `details` dim on its own line.

use std::path::PathBuf;

use serde::Serialize;

use crate::client::Client;
use crate::config::{Config, ConfigStore, TokenKind};
use crate::discovery;
use crate::error::Result;
use crate::metro;
use crate::sync::{detect_cng, find_project_root};
use crate::types::{Health, HostCheck, HostDoctor, Info};
use crate::version::{agent_protocol, protocol_problem, Features, PROTOCOL, VERSION};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoctorOptions {
    /// `--metro-port`, else `DEFAULT_METRO_PORT`.
    pub metro_port: u16,
    /// Where to look for the project (the current directory).
    pub cwd: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Level {
    Ok,
    Bad,
    Warn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DoctorLine {
    pub level: Level,
    pub text: String,
    /// Dim lines printed after it, already indented as Node prints them
    /// ("  Allow it in Windows Firewall (PowerShell as admin):", "  New-NetFirewallRule …").
    pub details: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DoctorReport {
    pub lines: Vec<DoctorLine>,
}

/// Runs the checks of `doctorCmd`, in order, calling `on_line` for each line as it
/// is found (so the CLI prints progressively, as Node does) and returning them all.
///
/// The checks and their exact text (`{…}` are values):
/// 1. no config: Bad `Not paired with a Mac yet. Run: devbridge pair` (M3; Node
///    still says `Not paired. Run "devbridge pair <mac-ip> <token>" (the Mac prints this command).`), stop.
///    Then `store.require()` (errors propagate), Ok `Paired with {host}:{port}`.
/// 2. `GET /info`; error: Bad `{err}`, stop. Else Ok `Agent {version} on macOS {macos} ({arch})`.
/// 3. `GET /health` (errors ignored): Bad `protocol_problem` (outside
///    `[MIN_AGENT_PROTOCOL, PROTOCOL]`), or if the protocol is in that range but
///    below PROTOCOL, Warn `Agent protocol {theirs}, this PC protocol {PROTOCOL}. Everything works except pairing with a code, the tunnel and devbridge reverse; update the Mac to {VERSION} when you can.`,
///    else Ok `Protocol {theirs} on the Mac and on this PC`.
/// 4. Xcode: Ok `{xcode}` + `, Device Hub present` if deviceHub, else Bad
///    `Xcode not found. Install it and run: sudo xcode-select -s /Applications/Xcode.app`.
/// 5. CocoaPods: Ok `CocoaPods {v}`, else Bad `CocoaPods not found on the Mac. Install it there with: devbridge-host setup`.
/// 6. Ok `idb_companion found (real-time video and live touch)`, else Warn
///    `idb_companion is not installed on the Mac, so the window is slow and view-only. Install it on the Mac with: devbridge-host setup --only idb-companion`.
/// 7. hostApp: Warn `{hostApp} is open on the Mac. While it shows a simulator, it takes that simulator's screen and the Windows window gets no picture. Quit it on the Mac.`
/// 8. Ok `Node {node} on the Mac`.
/// 10. mem = `{memoryGB} GB RAM, {freeMemoryGB} GB free right now`: memoryGB <= 8:
///     Warn `{mem}. Keep Xcode's window closed and run one simulator at a time.`, else Ok `{mem}`.
/// 11. freeDiskGB not null: < 25: Warn `Only {freeDiskGB} GB free on the Mac. Low disk makes macOS swap badly and freeze. Try: xcrun simctl delete unavailable`,
///     else Ok `{freeDiskGB} GB free disk on the Mac`.
/// 12. `metro::metro_running`: no: Warn `Metro isn't running on this PC (port {p}). Start it in your project: npx expo start --dev-client`.
///     Yes: Ok `Metro is running on this PC (port {p})`; then `metro::local_address_to`
///     and `GET /probe?url=http://{ip}:{p}/status` (errors propagate, as in Node):
///     ok: Ok `The Mac can reach Metro at http://{ip}:{p}`; else Bad
///     `The Mac can't reach Metro at http://{ip}:{p} ({error or status}).` with details
///     `  Allow it in Windows Firewall (PowerShell as admin):` and
///     `  New-NetFirewallRule -DisplayName "Metro {p}" -Direction Inbound -Protocol TCP -LocalPort {p} -Action Allow -Profile Private`,
///     or, for EHOSTUNREACH (macOS Local Network privacy), the two lines pointing to
///     System Settings › Privacy & Security › Local Network.
/// 13. project from `cwd`: Ok `Project: {root} (prebuild mode, ios/ is generated on the Mac)` or
///     `Project: {root} (ios/ folder is synced from this PC)`; none: Warn
///     `Not inside a project folder, so project checks were skipped.`
/// 14. (M3, Rust only) against a protocol-1 agent only Ok
///     `Network: direct (the Mac runs devbridge {v}; update it on the Mac for the tunnel)`.
///     Otherwise:
///     - Ok `This PC has its own token`, or Warn `This PC still uses the Mac's shared token (switched on the next command)`
///     - with an agent id, `discovery::find`: Ok `Bonjour: found {macName} on this network`, or
///       Warn `Bonjour: {macName} isn't advertising on this network; pairing by address still works`
///     - `DEVBRIDGE_NETWORK=direct`: Ok `Network: direct (DEVBRIDGE_NETWORK=direct)`. Else Ok
///       `Network: tunnel (…)`, then `GET /tunnel/ports`: Ok `Tunnel: connected, {n} port[s]`
///       (and Bad `Tunnel port {p}: {error}` for each failed port), then for the Metro port a
///       `/probe` of `http://localhost:{macPort}/status`; or Warn that Metro isn't in the
///       tunnel, or that the tunnel isn't running
///     - `wake` from `/info` is saved when it changed; Ok `Wake-on-LAN: {mac}` or Warn `No Wake-on-LAN address saved`
///
/// Numbers print as JS prints them (16, 7.5). The CLI exits 0 whatever the lines
/// say (decision Q3); only a propagated error exits 1.
pub async fn doctor(
    store: &ConfigStore,
    opts: DoctorOptions,
    on_line: impl FnMut(&DoctorLine),
) -> Result<DoctorReport> {
    let mut out = Lines {
        report: DoctorReport::default(),
        on_line,
    };
    let p = opts.metro_port;

    if store.load().is_none() {
        out.bad("Not paired with a Mac yet. Run: devbridge pair");
        return Ok(out.report);
    }
    let cfg = store.require()?;
    out.ok(format!("Paired with {}:{}", cfg.host, cfg.port));
    let client = Client::new(cfg.clone());

    let info = match client.info().await {
        Ok(info) => info,
        Err(err) => {
            out.bad(err.to_string());
            return Ok(out.report);
        }
    };
    out.ok(format!(
        "Agent {} on macOS {} ({})",
        info.version,
        js_opt(&info.macos),
        js_opt(&info.arch)
    ));

    let health = client.health().await.ok();
    if let Some(health) = &health {
        let theirs = agent_protocol(health);
        if let Some(problem) = protocol_problem(health) {
            out.bad(problem);
        } else if theirs < i64::from(PROTOCOL) {
            // In this PC's range ([MIN_AGENT_PROTOCOL, PROTOCOL]), but older.
            out.warn(format!("Agent protocol {theirs}, this PC protocol {PROTOCOL}. Everything works except pairing with a code, the tunnel and devbridge reverse; update the Mac to {VERSION} when you can."));
        } else {
            out.ok(format!("Protocol {theirs} on the Mac and on this PC"));
        }
    }

    match truthy(&info.xcode) {
        Some(xcode) => out.ok(format!(
            "{xcode}{}",
            if info.device_hub {
                ", Device Hub present"
            } else {
                ""
            }
        )),
        None => out.bad(
            "Xcode not found. Install it and run: sudo xcode-select -s /Applications/Xcode.app",
        ),
    }
    match truthy(&info.cocoapods) {
        Some(v) => out.ok(format!("CocoaPods {v}")),
        None => {
            out.bad("CocoaPods not found on the Mac. Install it there with: devbridge-host setup")
        }
    }
    if truthy(&info.idb_companion).is_some() {
        out.ok("idb_companion found (real-time video and live touch)");
    } else {
        out.warn("idb_companion is not installed on the Mac, so the window is slow and view-only. Install it on the Mac with: devbridge-host setup --only idb-companion");
    }
    if let Some(app) = truthy(&info.host_app) {
        out.warn(format!("{app} is open on the Mac. While it shows a simulator, it takes that simulator's screen and the Windows window gets no picture. Quit it on the Mac."));
    }
    out.ok(format!("Node {} on the Mac", js_opt(&info.node)));
    let mem = format!(
        "{} GB RAM, {} GB free right now",
        js_number(info.memory_gb),
        js_number(info.free_memory_gb)
    );
    if info.memory_gb <= 8.0 {
        out.warn(format!(
            "{mem}. Keep Xcode's window closed and run one simulator at a time."
        ));
    } else {
        out.ok(mem);
    }
    if let Some(disk) = info.free_disk_gb {
        if disk < 25.0 {
            out.warn(format!("Only {} GB free on the Mac. Low disk makes macOS swap badly and freeze. Try: xcrun simctl delete unavailable", js_number(disk)));
        } else {
            out.ok(format!("{} GB free disk on the Mac", js_number(disk)));
        }
    }

    if !metro::metro_running(p).await {
        out.warn(format!("Metro isn't running on this PC (port {p}). Start it in your project: npx expo start --dev-client"));
    } else {
        out.ok(format!("Metro is running on this PC (port {p})"));
        let ip = metro::local_address_to(&cfg).await?;
        let url = format!("http://{ip}:{p}");
        let remote = client.probe(&format!("{url}/status")).await?;
        if remote.ok {
            out.ok(format!("The Mac can reach Metro at {url}"));
        } else {
            // EHOSTUNREACH comes from macOS's Local Network privacy blocking the
            // agent; Windows Firewall drops packets, which times out instead.
            let (text, details) = metro::unreachable_metro(&url, &probe_why(&remote), p);
            out.push(Level::Bad, text, details);
        }
    }

    match find_project_root(&opts.cwd) {
        Ok(root) => out.ok(format!(
            "Project: {} ({})",
            root.display(),
            if detect_cng(&root) {
                "prebuild mode, ios/ is generated on the Mac"
            } else {
                "ios/ folder is synced from this PC"
            }
        )),
        Err(_) => out.warn("Not inside a project folder, so project checks were skipped."),
    }

    connection_checks(store, &cfg, &client, &info, health.as_ref(), p, &mut out).await?;
    Ok(out.report)
}

/// `DEVBRIDGE_NETWORK`: Some(true) for "direct", Some(false) for "tunnel",
/// None when unset, empty or anything else. `--direct` and `--metro-host`
/// on `run ios` also mean direct.
pub fn direct_from_env() -> Option<bool> {
    match std::env::var("DEVBRIDGE_NETWORK")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "direct" => Some(true),
        "tunnel" => Some(false),
        _ => None,
    }
}

/// The M3 lines, after the checks above: the token, Bonjour, the network mode
/// (with the tunnel's state and a check of Metro through it), and
/// Wake-on-LAN. The saved `wake` is refreshed from `/info` on the way.
async fn connection_checks<F: FnMut(&DoctorLine)>(
    store: &ConfigStore,
    cfg: &Config,
    client: &Client,
    info: &Info,
    health: Option<&Health>,
    metro_port: u16,
    out: &mut Lines<F>,
) -> Result<()> {
    let features = health.map(Features::of).unwrap_or_default();
    let version = health
        .and_then(|h| h.version.clone())
        .unwrap_or_else(|| info.version.clone());
    if !features.own_tokens {
        out.ok(format!(
            "Network: direct (the Mac runs devbridge {version}; update it on the Mac for the tunnel)"
        ));
        return Ok(());
    }

    if cfg.token_kind == Some(TokenKind::Pc) {
        out.ok("This PC has its own token");
    } else {
        out.warn("This PC still uses the Mac's shared token (switched on the next command)");
    }

    let name = truthy(&cfg.mac_name)
        .or(truthy(&info.mac_name))
        .unwrap_or(&cfg.host)
        .to_string();
    let agent_id = cfg
        .agent_id
        .clone()
        .or_else(|| health.and_then(|h| h.agent_id.clone()));
    if let Some(id) = agent_id.filter(|id| !id.is_empty()) {
        match discovery::find(&id, discovery::DEFAULT_TIMEOUT).await {
            Ok(Some(_)) => out.ok(format!("Bonjour: found {name} on this network")),
            _ => out.warn(format!(
                "Bonjour: {name} isn't advertising on this network; pairing by address still works"
            )),
        }
    }

    if direct_from_env() == Some(true) {
        out.ok("Network: direct (DEVBRIDGE_NETWORK=direct)");
    } else {
        out.ok(
            "Network: tunnel (the Mac reaches Metro and devbridge reverse ports on its localhost)",
        );
        match client.tunnel_ports().await {
            Ok(t) if t.connected => {
                out.ok(format!(
                    "Tunnel: connected, {} port{}",
                    t.ports.len(),
                    if t.ports.len() == 1 { "" } else { "s" }
                ));
                for p in &t.ports {
                    if let Some(e) = truthy(&p.error) {
                        out.bad(format!("Tunnel port {}: {e}", p.port));
                    }
                }
                match t.ports.iter().find(|p| p.port == metro_port && p.listening) {
                    Some(m) => {
                        let url =
                            metro::tunnel_url(if m.mac_port != 0 { m.mac_port } else { m.port });
                        let remote = client.probe(&format!("{url}/status")).await?;
                        if remote.ok {
                            out.ok(format!("The Mac reaches Metro through the tunnel at {url}"));
                        } else {
                            out.bad(format!(
                                "The Mac can't reach Metro through the tunnel at {url} ({}). Is Metro running on this PC (port {metro_port})?",
                                probe_why(&remote)
                            ));
                        }
                    }
                    None => out.warn(format!(
                        "Metro (port {metro_port}) isn't in the tunnel; devbridge run ios adds it"
                    )),
                }
            }
            Ok(_) => out.warn(
                "The tunnel isn't running (devbridge run ios or devbridge reverse starts it)",
            ),
            Err(e) => out.warn(format!("Couldn't read the tunnel's state: {e}")),
        }
    }

    let mut wake = cfg.wake.clone();
    if let Some(fresh) = info.wake.clone().filter(|w| !w.mac.is_empty()) {
        if wake.as_ref() != Some(&fresh) {
            let mut saved = store.load().unwrap_or_else(|| cfg.clone());
            if saved.host == cfg.host {
                saved.wake = Some(fresh.clone());
                store.save(&saved)?;
            }
            wake = Some(fresh);
        }
    }
    match wake.filter(|w| !w.mac.is_empty()) {
        Some(w) => out.ok(format!("Wake-on-LAN: {}", w.mac)),
        None => out.warn("No Wake-on-LAN address saved"),
    }
    Ok(())
}

/// `GET /doctor` on a 0.8 host (check `Features::host_doctor` first): the
/// host's own checks as lines, mapped by [`host_lines`].
pub async fn host_checks(client: &Client) -> Result<Vec<DoctorLine>> {
    let r: HostDoctor = client.json(reqwest::Method::GET, "/doctor", None).await?;
    Ok(host_lines(&r.checks))
}

/// ok → Ok, warn → Warn, fail → Bad, skipped dropped. The text is
/// "{title}: {detail}"; the detail line is the check's `manual` text, else its
/// fix's commands as `devbridge-host setup --check` prints them ("Fix: a && b").
pub fn host_lines(checks: &[HostCheck]) -> Vec<DoctorLine> {
    checks
        .iter()
        .filter_map(|c| {
            let level = match c.status.as_str() {
                "ok" => Level::Ok,
                "warn" => Level::Warn,
                "fail" => Level::Bad,
                _ => return None,
            };
            let text = if c.detail.is_empty() {
                c.title.clone()
            } else {
                format!("{}: {}", c.title, c.detail)
            };
            let hint = truthy(&c.manual)
                .map(str::to_string)
                .or_else(|| fix_text(c.fix.as_ref()?));
            let details = match (level, hint) {
                (Level::Ok, _) | (_, None) => vec![],
                (_, Some(h)) => vec![format!("  {h}")],
            };
            Some(DoctorLine {
                level,
                text,
                details,
            })
        })
        .collect()
}

/// "Fix: cmd args && cmd args" (with "sudo " when the fix needs it), None
/// without commands.
fn fix_text(fix: &serde_json::Value) -> Option<String> {
    let sudo = if fix["sudo"].as_bool() == Some(true) {
        "sudo "
    } else {
        ""
    };
    let cmds: Vec<String> = fix["commands"]
        .as_array()?
        .iter()
        .filter_map(|argv| {
            let words: Vec<String> = argv
                .as_array()?
                .iter()
                .filter_map(|w| w.as_str())
                .map(|w| {
                    if w.contains(char::is_whitespace) {
                        format!("'{w}'")
                    } else {
                        w.to_string()
                    }
                })
                .collect();
            Some(format!("{sudo}{}", words.join(" ")))
        })
        .collect();
    (!cmds.is_empty()).then(|| format!("Fix: {}", cmds.join(" && ")))
}

/// Node's `remote.error || remote.status`.
fn probe_why(remote: &crate::types::Probe) -> String {
    match truthy(&remote.error) {
        Some(e) => e.to_string(),
        None => remote
            .status
            .map_or_else(|| "undefined".into(), |s| s.to_string()),
    }
}

/// Collects the lines and reports each as it comes.
struct Lines<F> {
    report: DoctorReport,
    on_line: F,
}

impl<F: FnMut(&DoctorLine)> Lines<F> {
    fn push(&mut self, level: Level, text: String, details: Vec<String>) {
        let line = DoctorLine {
            level,
            text,
            details,
        };
        (self.on_line)(&line);
        self.report.lines.push(line);
    }
    fn ok(&mut self, text: impl Into<String>) {
        self.push(Level::Ok, text.into(), vec![]);
    }
    fn bad(&mut self, text: impl Into<String>) {
        self.push(Level::Bad, text.into(), vec![]);
    }
    fn warn(&mut self, text: impl Into<String>) {
        self.push(Level::Warn, text.into(), vec![]);
    }
}

/// The value when JS would call it truthy (a non-empty string).
fn truthy(v: &Option<String>) -> Option<&str> {
    v.as_deref().filter(|s| !s.is_empty())
}

/// An optional string field in a JS template: the agent sends null for what it
/// couldn't find, which prints "null".
fn js_opt(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("null")
}

/// A number as JS's `String(n)` prints it for the values doctor shows
/// (integers without ".0", otherwise the shortest round-trip form).
pub fn js_number(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if n == 0.0 {
        // Also -0, which JS prints as "0".
        return "0".into();
    }
    if !(1e-6..1e21).contains(&n.abs()) {
        // JS's exponent form: "1e-7", "1.5e+21".
        let s = format!("{n:e}");
        return match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        };
    }
    // Rust's Display is the shortest round-trip form and drops ".0".
    format!("{n}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_print_like_js() {
        // String(n)
        for (n, want) in [
            (16.0, "16"),
            (7.5, "7.5"),
            (0.1 + 0.2, "0.30000000000000004"),
            (-0.0, "0"),
            (0.0, "0"),
            (123.4, "123.4"),
            (-3.0, "-3"),
            (1e21, "1e+21"),
            (1.5e21, "1.5e+21"),
            (1e-7, "1e-7"),
            (0.000001, "0.000001"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
        ] {
            assert_eq!(js_number(n), want, "{n}");
        }
    }

    #[test]
    fn truthiness() {
        assert_eq!(truthy(&Some("x".into())), Some("x"));
        assert_eq!(truthy(&Some(String::new())), None);
        assert_eq!(truthy(&None), None);
        assert_eq!(js_opt(&None), "null");
    }

    #[test]
    fn host_checks_map_to_lines() {
        let checks: crate::types::HostDoctor = serde_json::from_value(serde_json::json!({ "checks": [
            { "id": "xcode", "title": "Xcode", "status": "ok", "detail": "Xcode 26.1", "fix": null, "manual": null },
            { "id": "pods", "title": "CocoaPods", "status": "fail", "detail": "Not found",
              "fix": { "commands": [["gem", "install", "cocoapods"]], "sudo": false, "slow": true }, "manual": null },
            { "id": "idb", "title": "idb_companion", "status": "warn", "detail": "Missing",
              "fix": { "commands": [["brew", "install", "idb-companion"]], "sudo": true }, "manual": "Install it by hand." },
            { "id": "sim", "title": "Simulator", "status": "skipped", "detail": "Waiting for: Xcode", "fix": null, "manual": null },
        ]})).unwrap();
        let lines = host_lines(&checks.checks);
        assert_eq!(
            lines,
            vec![
                DoctorLine {
                    level: Level::Ok,
                    text: "Xcode: Xcode 26.1".into(),
                    details: vec![]
                },
                DoctorLine {
                    level: Level::Bad,
                    text: "CocoaPods: Not found".into(),
                    details: vec!["  Fix: gem install cocoapods".into()]
                },
                DoctorLine {
                    level: Level::Warn,
                    text: "idb_companion: Missing".into(),
                    details: vec!["  Install it by hand.".into()]
                },
            ]
        );
    }

    #[tokio::test]
    async fn not_paired_stops_at_the_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        let mut seen = vec![];
        let report = doctor(
            &store,
            DoctorOptions {
                metro_port: 8081,
                cwd: dir.path().to_path_buf(),
            },
            |l| seen.push(l.clone()),
        )
        .await
        .unwrap();
        assert_eq!(report.lines, seen);
        assert_eq!(report.lines.len(), 1);
        assert_eq!(report.lines[0].level, Level::Bad);
        assert!(report.lines[0]
            .text
            .starts_with("Not paired with a Mac yet. Run: devbridge pair"));
    }
}
