//! `devbridge doctor` (`doctorCmd` in cli.js): the same checks, order and
//! wording. The CLI prints each line as it comes:
//! Ok "✓ {text}" (green ✓), Bad "✗ {text}" (red ✗), Warn "! {text}" (yellow !),
//! then each of `details` dim on its own line.

use std::path::PathBuf;

use serde::Serialize;

use crate::config::ConfigStore;
use crate::error::Result;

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
///    `idb_companion is not installed on the Mac, so "devbridge view" uses the slower AXe mode. Install it with: brew install facebook/fb/idb-companion`.
/// 7. Ok `AXe {v} (fallback mode)`, else (only without idb_companion) Warn
///    `AXe is not installed either, so the window is view-only. Install one of the two.`
/// 8. hostApp: Warn `{hostApp} is open on the Mac. While it shows a simulator, it takes that simulator's screen and the Windows window gets no picture. Quit it on the Mac.`
/// 9. Ok `Node {node} on the Mac`.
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
///     `  New-NetFirewallRule -DisplayName "Metro {p}" -Direction Inbound -Protocol TCP -LocalPort {p} -Action Allow -Profile Private`.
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
    todo!()
}

/// A number as JS's `String(n)` prints it for the values doctor shows
/// (integers without ".0", otherwise the shortest round-trip form).
pub fn js_number(n: f64) -> String {
    todo!()
}
