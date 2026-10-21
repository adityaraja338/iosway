//! `devbridge doctor` (`doctorCmd` in cli.js): the same checks, order and
//! wording. The CLI prints each line as it comes:
//! Ok "✓ {text}" (green ✓), Bad "✗ {text}" (red ✗), Warn "! {text}" (yellow !),
//! then each of `details` dim on its own line.

use std::path::PathBuf;

use serde::Serialize;

use crate::client::Client;
use crate::config::ConfigStore;
use crate::error::Result;
use crate::metro;
use crate::sync::{detect_cng, find_project_root};
use crate::version::{agent_protocol, protocol_problem, PROTOCOL, VERSION};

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
/// 1. no config: Bad `Not paired. Run "devbridge pair <mac-ip> <token>" (the Mac prints this command).`, stop.
///    Then `store.require()` (errors propagate), Ok `Paired with {host}:{port}`.
/// 2. `GET /info`; error: Bad `{err}`, stop. Else Ok `Agent {version} on macOS {macos} ({arch})`.
/// 3. `GET /health` (errors ignored): Bad `protocol_problem`, or if the protocol
///    isn't PROTOCOL, Warn `Agent protocol {theirs} (from before protocol versioning), this PC protocol {PROTOCOL}. Most things work; update the Mac to {VERSION} when you can.`,
///    else Ok `Protocol {theirs} on the Mac and on this PC`.
/// 4. Xcode: Ok `{xcode}` + `, Device Hub present` if deviceHub, else Bad
///    `Xcode not found. Install it and run: sudo xcode-select -s /Applications/Xcode.app`.
/// 5. CocoaPods: Ok `CocoaPods {v}`, else Bad `CocoaPods not found on the Mac. Install it with: brew install cocoapods`.
/// 6. Ok `idb_companion found (real-time video and live touch)`, else Warn
///    `idb_companion is not installed on the Mac, so the window is slow and view-only. Install it with: brew install facebook/fb/idb-companion`.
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
        out.bad(
            "Not paired. Run \"devbridge pair <mac-ip> <token>\" (the Mac prints this command).",
        );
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

    if let Ok(health) = client.health().await {
        let theirs = agent_protocol(&health);
        if let Some(problem) = protocol_problem(&health) {
            out.bad(problem);
        } else if theirs != i64::from(PROTOCOL) {
            out.warn(format!("Agent protocol {theirs} (from before protocol versioning), this PC protocol {PROTOCOL}. Most things work; update the Mac to {VERSION} when you can."));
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
        None => out.bad("CocoaPods not found on the Mac. Install it with: brew install cocoapods"),
    }
    if truthy(&info.idb_companion).is_some() {
        out.ok("idb_companion found (real-time video and live touch)");
    } else {
        out.warn("idb_companion is not installed on the Mac, so the window is slow and view-only. Install it with: brew install facebook/fb/idb-companion");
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
            // Node: `remote.error || remote.status`
            let why = match truthy(&remote.error) {
                Some(e) => e.to_string(),
                None => remote
                    .status
                    .map_or_else(|| "undefined".into(), |s| s.to_string()),
            };
            // EHOSTUNREACH comes from macOS's Local Network privacy blocking the
            // agent; Windows Firewall drops packets, which times out instead.
            let details = if why.contains("EHOSTUNREACH") {
                vec![
                    "  macOS keeps the agent off your network. On the Mac, turn on node in".into(),
                    "  System Settings › Privacy & Security › Local Network, then run: brew services restart devbridge-agent".into(),
                ]
            } else {
                vec![
                    "  Allow it in Windows Firewall (PowerShell as admin):".into(),
                    format!("  New-NetFirewallRule -DisplayName \"Metro {p}\" -Direction Inbound -Protocol TCP -LocalPort {p} -Action Allow -Profile Private"),
                ]
            };
            out.push(
                Level::Bad,
                format!("The Mac can't reach Metro at {url} ({why})."),
                details,
            );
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
    Ok(out.report)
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
            .starts_with("Not paired. Run \"devbridge pair"));
    }
}
