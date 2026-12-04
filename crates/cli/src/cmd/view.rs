//! `iosway view` (`viewCmd`, native window only). Owned by W5.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

use iosway_core::devices::match_device;
use iosway_core::types::Device;
use iosway_core::windows_state::{most_recent, OpenWindow, WindowsState};
use iosway_core::{Client, ConfigStore, Error, Result};

use crate::args::{self, flag, value, Opt};
use crate::{out, platform};

const SPEC: &[Opt] = &[
    value("device").short('d'),
    value("port"),
    value("quality"),
    flag("no-open"),
    flag("browser"),
    flag("new-window"),
    flag("replace"),
];

/// How long to wait for `/devices` before leaving the question to the window.
const DEVICES_TIMEOUT: Duration = Duration::from_secs(5);

/// The window's file name, next to iosway(.exe).
fn view_exe_name() -> &'static str {
    if cfg!(windows) {
        "iosway-agent.exe"
    } else {
        "iosway-agent"
    }
}

/// What to say for `--browser` / `--no-open` (decision Q1).
const NO_BROWSER: &str = "The browser window was removed in iosway 0.6. Use the simulator window instead: iosway view [--device <name>]";

/// Where the window was looked for and how to get it.
fn missing_exe(looked: &[PathBuf]) -> Error {
    let mut msg = format!(
        "The simulator window ({}) isn't installed.",
        view_exe_name()
    );
    for p in looked {
        msg.push_str(&format!("\n  Not found: {}", p.display()));
    }
    msg.push_str(if cfg!(windows) {
        "\n  Install iosway.exe and the window (PowerShell):\
         \n    irm https://github.com/adityaraja338/iosway/releases/latest/download/install.ps1 | iex\
         \n  Or build it from the repo with: cargo build --release -p iosway-agent\
         \n  and point IOSWAY_AGENT_EXE at target\\release\\iosway-agent.exe"
    } else {
        "\n  Build it from the repo with: cargo build --release -p iosway-agent\
         \n  and point IOSWAY_AGENT_EXE at target/release/iosway-agent"
    });
    Error::Other(msg)
}

/// What the window does with the device when other windows are open (`--action`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    New,
    Replace,
}

impl Action {
    fn arg(self) -> &'static str {
        match self {
            Action::New => "new",
            Action::Replace => "replace",
        }
    }
}

/// What to start the window with, and whether to ask first.
#[derive(Debug, PartialEq)]
struct Plan {
    /// `--device`: the UDID once matched, else what was typed.
    device: Option<String>,
    /// Shown after "Opened the simulator window".
    label: Option<String>,
    action: Option<Action>,
    /// Ask the 1/2 question: (the new device's name, the most recent window's).
    ask: Option<(String, String)>,
}

/// The candidates for the window exe, in order: `IOSWAY_AGENT_EXE` (when set),
/// then iosway-agent(.exe) next to iosway(.exe).
fn candidates(env: Option<OsString>, current_exe: Option<PathBuf>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = env.filter(|p| !p.is_empty()) {
        out.push(PathBuf::from(p));
    }
    if let Some(dir) = current_exe.as_deref().and_then(Path::parent) {
        out.push(dir.join(view_exe_name()));
    }
    out
}

/// The window exe: `IOSWAY_AGENT_EXE`, else iosway-agent(.exe) next to
/// iosway(.exe); missing: an error with install hints.
pub(crate) fn agent_exe() -> Result<PathBuf> {
    find_exe(&candidates(
        std::env::var_os("IOSWAY_AGENT_EXE"),
        std::env::current_exe().ok(),
    ))
}

/// The first candidate that exists, or the error listing them.
fn find_exe(candidates: &[PathBuf]) -> Result<PathBuf> {
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .ok_or_else(|| missing_exe(candidates))
}

/// The windows the window app has open on a device, if the app is still
/// running (Node's `openWindows`).
fn open_windows(store: &ConfigStore) -> Vec<OpenWindow> {
    match WindowsState::read(store) {
        Some(state) if platform::pid_alive(state.pid) => {
            state.with_device().into_iter().cloned().collect()
        }
        _ => Vec::new(),
    }
}

/// The decision of `viewCmd`, given the open windows and, when they were
/// fetched, the Mac's devices. `devices` is None when there are no open windows
/// or the Mac didn't answer: then the window asks in a popup if it must.
fn plan(
    device: Option<&str>,
    action: Option<Action>,
    open: &[OpenWindow],
    devices: Option<&[Device]>,
) -> Result<Plan> {
    let mut plan = Plan {
        device: device.map(str::to_string),
        label: device.map(str::to_string),
        action,
        ask: None,
    };
    let (Some(query), Some(devices)) = (device, devices) else {
        return Ok(plan);
    };
    if open.is_empty() {
        return Ok(plan);
    }
    let dev = match_device(devices, query).ok_or_else(|| {
        Error::Other(format!(
            "No simulator matches \"{query}\". Run \"iosway devices\" to list them."
        ))
    })?;
    plan.device = Some(dev.udid.clone());
    plan.label = Some(dev.name.clone());
    let already_open = open
        .iter()
        .any(|w| w.udid.as_deref() == Some(dev.udid.as_str()));
    if action.is_none() && !already_open {
        if let Some(recent) = most_recent(open) {
            let current = recent
                .name
                .clone()
                .or_else(|| recent.udid.clone())
                .unwrap_or_default();
            plan.ask = Some((dev.name.clone(), current));
        }
    }
    Ok(plan)
}

/// The question's lines (`askWhere`), before the prompt.
fn question(new_name: &str, current: &str) -> String {
    format!(
        "{} isn't open. Your most recent window shows {current}.\n  1  Open in that window {}\n  2  Open in a new window {}",
        out::bold(new_name),
        out::dim(format!("(shuts down {current} on the Mac)")),
        out::dim(format!("({current} stays open)")),
    )
}

const PROMPT: &str = "Choose 1 or 2 (Enter for 2; anything else cancels): ";

/// The answer: "1" replaces, "" or "2" opens a new window, anything else cancels.
fn parse_answer(answer: &str) -> Option<Action> {
    match answer.trim() {
        "1" => Some(Action::Replace),
        "" | "2" => Some(Action::New),
        _ => None,
    }
}

/// Asks the 1/2 question on the terminal. None cancels (also on end of input).
async fn ask_where(new_name: String, current: String) -> Result<Option<Action>> {
    println!("{}", question(&new_name, &current));
    let answer = tokio::task::spawn_blocking(|| out::prompt(PROMPT))
        .await
        .map_err(|e| Error::Other(e.to_string()))?;
    Ok(answer.and_then(|a| parse_answer(&a)))
}

/// The window's command line.
fn viewer_args(plan: &Plan, quality: Option<&str>) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(d) = &plan.device {
        a.extend(["--device".to_string(), d.clone()]);
    }
    if let Some(q) = quality {
        a.extend(["--quality".to_string(), q.to_string()]);
    }
    if let Some(action) = plan.action {
        a.extend(["--action".to_string(), action.arg().to_string()]);
    }
    a
}

/// Options: `-d/--device <d>`, `--quality <q>`, `--new-window`, `--replace`,
/// `--port <p>` (accepted and unused, as in Node). `--browser` / `--no-open` are
/// recognised only to say the browser window is gone and to use the native window
/// (decision Q1).
/// 1. (Since 0.8 the window runs on Windows, macOS and Linux.)
/// 2. the exe: `IOSWAY_AGENT_EXE`, else `iosway-agent(.exe)` next to `current_exe`;
///    missing: an error with install hints
/// 3. with `--device` and open windows (`WindowsState::read` + `platform::pid_alive`):
///    `client.devices(false)` (5 s timeout; failure skips this step), `match_device`
///    (none: `No simulator matches "{d}". Run "iosway devices" to list them.`),
///    and unless `--new-window`/`--replace` or already open, the 1/2 prompt of
///    `askWhere` on a TTY ("Cancelled." on anything else)
/// 4. `platform::spawn_detached(exe, [--device udid] [--quality q] [--action new|replace])`
/// 5. "✓ Opened the simulator window[ ({name})]."
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    if p.flag("browser") || p.flag("no-open") {
        return Err(Error::Other(NO_BROWSER.into()));
    }
    let store = ConfigStore::from_env();
    let cfg = super::ready(&store).await?;
    let exe = agent_exe()?;

    // One device per window. A device that's already open comes to the front;
    // otherwise, if windows are open, ask whether to switch the most recent one
    // (shutting its simulator down) or open another window.
    let device = p.value("device");
    let action = if p.flag("new-window") {
        Some(Action::New)
    } else if p.flag("replace") {
        Some(Action::Replace)
    } else {
        None
    };
    let open = if device.is_some() {
        open_windows(&store)
    } else {
        Vec::new()
    };
    let devices = if open.is_empty() {
        None
    } else {
        Client::new(cfg)
            .with_json_timeout(DEVICES_TIMEOUT)
            .devices(false)
            .await
            .ok()
    };
    let mut plan = plan(device, action, &open, devices.as_deref())?;
    // Without an answer here (no terminal to ask in, or the Mac is unreachable),
    // the window asks in a popup.
    if let Some((new_name, current)) = plan.ask.take() {
        if std::io::stdin().is_terminal() {
            match ask_where(new_name, current).await? {
                Some(a) => plan.action = Some(a),
                None => {
                    println!("Cancelled.");
                    return Ok(0);
                }
            }
        }
    }

    let viewer = viewer_args(&plan, p.value("quality"));
    let couldnt =
        |e: std::io::Error| Error::Other(format!("Couldn't start {}: {e}", exe.display()));
    #[cfg(windows)]
    platform::spawn_detached(&exe, &viewer, None).map_err(couldnt)?;
    // Off Windows a window that can't start has nowhere to say so but stderr.
    #[cfg(not(windows))]
    {
        let log = store.dir().join("view.log");
        if let Some(why) = platform::spawn_watched(&exe, &viewer, &log, Duration::from_millis(1500))
            .map_err(couldnt)?
        {
            return Err(Error::Other(format!(
                "The simulator window couldn't start: {why}\n  Full output: {}",
                log.display()
            )));
        }
    }
    match &plan.label {
        Some(l) => out::ok(format!("Opened the simulator window ({l}).")),
        None => out::ok("Opened the simulator window."),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(udid: &str, name: &str) -> Device {
        Device {
            udid: udid.into(),
            name: name.into(),
            state: "Booted".into(),
            runtime: "iOS 18.2".into(),
            rank: 0,
        }
    }

    fn win(udid: &str, name: &str, last_active: f64) -> OpenWindow {
        OpenWindow {
            udid: Some(udid.into()),
            name: Some(name.into()),
            last_active,
        }
    }

    fn devices() -> Vec<Device> {
        vec![
            dev("AAAA", "iPhone 17 Pro"),
            dev("BBBB", "iPad Air 13-inch"),
            dev("CCCC", "iPhone 16e"),
        ]
    }

    #[test]
    fn no_device_or_no_windows_passes_through() {
        let d = devices();
        let p = plan(None, None, &[], Some(&d)).unwrap();
        assert_eq!(
            p,
            Plan {
                device: None,
                label: None,
                action: None,
                ask: None
            }
        );
        // No open windows: the typed name goes to the window as is.
        let p = plan(Some("ipad"), None, &[], Some(&d)).unwrap();
        assert_eq!(p.device.as_deref(), Some("ipad"));
        assert_eq!(p.label.as_deref(), Some("ipad"));
        assert_eq!(p.ask, None);
        // Windows open but the Mac didn't answer: also as is, the window asks.
        let open = [win("AAAA", "iPhone 17 Pro", 1.0)];
        let p = plan(Some("ipad"), Some(Action::New), &open, None).unwrap();
        assert_eq!(p.device.as_deref(), Some("ipad"));
        assert_eq!(p.action, Some(Action::New));
        assert_eq!(p.ask, None);
    }

    #[test]
    fn asks_against_the_most_recent_window() {
        let d = devices();
        let open = [
            win("AAAA", "iPhone 17 Pro", 5.0),
            win("CCCC", "iPhone 16e", 9.0),
            win("DDDD", "Old", 9.0),
        ];
        let p = plan(Some("ipad"), None, &open, Some(&d)).unwrap();
        assert_eq!(p.device.as_deref(), Some("BBBB"));
        assert_eq!(p.label.as_deref(), Some("iPad Air 13-inch"));
        assert_eq!(
            p.ask,
            Some(("iPad Air 13-inch".to_string(), "iPhone 16e".to_string()))
        );
        // An explicit choice doesn't ask.
        let p = plan(Some("ipad"), Some(Action::Replace), &open, Some(&d)).unwrap();
        assert_eq!((p.ask, p.action), (None, Some(Action::Replace)));
    }

    #[test]
    fn an_open_device_comes_forward_without_asking() {
        let d = devices();
        let open = [
            win("AAAA", "iPhone 17 Pro", 5.0),
            win("CCCC", "iPhone 16e", 9.0),
        ];
        let p = plan(Some("iphone 17 pro"), None, &open, Some(&d)).unwrap();
        assert_eq!(p.device.as_deref(), Some("AAAA"));
        assert_eq!(p.ask, None);
        assert_eq!(p.action, None);
    }

    #[test]
    fn no_match_is_an_error() {
        let d = devices();
        let open = [win("AAAA", "iPhone 17 Pro", 5.0)];
        let e = plan(Some("pixel"), None, &open, Some(&d)).unwrap_err();
        assert_eq!(
            e.to_string(),
            "No simulator matches \"pixel\". Run \"iosway devices\" to list them."
        );
    }

    #[test]
    fn answers() {
        assert_eq!(parse_answer("1\r\n"), Some(Action::Replace));
        assert_eq!(parse_answer("2\n"), Some(Action::New));
        assert_eq!(parse_answer("\n"), Some(Action::New));
        assert_eq!(parse_answer("  "), Some(Action::New));
        assert_eq!(parse_answer("3"), None);
        assert_eq!(parse_answer("n"), None);
    }

    #[test]
    fn question_text() {
        // Plain when stdout isn't a terminal (as under cargo test).
        if !out::use_color() {
            assert_eq!(
                question("iPad Air", "iPhone 17 Pro"),
                "iPad Air isn't open. Your most recent window shows iPhone 17 Pro.\n  1  Open in that window (shuts down iPhone 17 Pro on the Mac)\n  2  Open in a new window (iPhone 17 Pro stays open)"
            );
        }
    }

    #[test]
    fn window_command_line() {
        let p = Plan {
            device: Some("BBBB".into()),
            label: None,
            action: Some(Action::Replace),
            ask: None,
        };
        assert_eq!(
            viewer_args(&p, Some("sharp")),
            [
                "--device",
                "BBBB",
                "--quality",
                "sharp",
                "--action",
                "replace"
            ]
        );
        let p = Plan {
            device: None,
            label: None,
            action: None,
            ask: None,
        };
        assert!(viewer_args(&p, None).is_empty());
    }

    #[test]
    fn view_exe_name_per_os() {
        assert_eq!(
            view_exe_name(),
            if cfg!(windows) {
                "iosway-agent.exe"
            } else {
                "iosway-agent"
            }
        );
    }

    #[test]
    fn finding_the_exe() {
        let dir = tempfile::tempdir().unwrap();
        let next_to = dir.path().join("bin");
        std::fs::create_dir(&next_to).unwrap();
        let cli = next_to.join("iosway.exe");
        let override_exe = dir.path().join("custom-view.exe");

        let c = candidates(Some(override_exe.clone().into()), Some(cli.clone()));
        assert_eq!(c, [override_exe.clone(), next_to.join(view_exe_name())]);
        assert_eq!(
            candidates(Some(OsString::new()), Some(cli.clone())),
            [next_to.join(view_exe_name())]
        );

        let e = find_exe(&c).unwrap_err().to_string();
        assert!(e.starts_with(&format!(
            "The simulator window ({}) isn't installed.",
            view_exe_name()
        )));
        assert!(e.contains(if cfg!(windows) {
            "install.ps1 | iex"
        } else {
            "cargo build --release -p iosway-agent"
        }));
        assert!(e.contains(&override_exe.display().to_string()));

        std::fs::write(next_to.join(view_exe_name()), b"").unwrap();
        assert_eq!(find_exe(&c).unwrap(), next_to.join(view_exe_name()));
        std::fs::write(&override_exe, b"").unwrap();
        assert_eq!(find_exe(&c).unwrap(), override_exe);
    }

    #[test]
    fn open_windows_needs_a_live_app() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        assert!(open_windows(&store).is_empty());
        std::fs::write(
            store.windows_file(),
            r#"{"pid":0,"windows":[{"udid":"A","name":"a","lastActive":1}]}"#,
        )
        .unwrap();
        assert!(open_windows(&store).is_empty());
        #[cfg(windows)]
        {
            let text = format!(
                r#"{{"pid":{},"windows":[{{"udid":"A","name":"a","lastActive":1}},{{"udid":null,"name":null,"lastActive":2}}]}}"#,
                std::process::id()
            );
            std::fs::write(store.windows_file(), text).unwrap();
            let open = open_windows(&store);
            assert_eq!(open.len(), 1);
            assert_eq!(open[0].udid.as_deref(), Some("A"));
        }
    }

    #[tokio::test]
    async fn browser_flags_point_to_the_window() {
        for flag in ["--browser", "--no-open"] {
            let e = run(vec![flag.to_string()]).await.unwrap_err();
            assert_eq!(e.to_string(), NO_BROWSER);
        }
        let e = run(vec!["--bogus".into()]).await.unwrap_err();
        assert_eq!(e.to_string(), "Unknown option '--bogus'");
    }
}
