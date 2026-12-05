//! `iosway start` (also plain `iosway`) and `iosway view`: open the iosway
//! app (iosway-agent). One app runs per PC; a later launch hands it its
//! request and exits, which brings the app forward.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::time::Duration;

use iosway_core::{ConfigStore, Error, Result};

use crate::args::{self, flag, value, Opt};
use crate::{out, platform};

const SPEC: &[Opt] = &[
    value("device").short('d'),
    value("port"),
    value("quality"),
    flag("no-open"),
    flag("browser"),
];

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

/// Starts the app with `args`, detached, and says so.
fn open(store: &ConfigStore, args: &[String]) -> Result<i32> {
    let exe = agent_exe()?;
    let couldnt =
        |e: std::io::Error| Error::Other(format!("Couldn't start {}: {e}", exe.display()));
    #[cfg(windows)]
    {
        let _ = store;
        platform::spawn_detached(&exe, args, None).map_err(couldnt)?;
    }
    // Off Windows an app that can't start has nowhere to say so but stderr.
    #[cfg(not(windows))]
    {
        let log = store.dir().join("view.log");
        if let Some(why) = platform::spawn_watched(&exe, args, &log, Duration::from_millis(1500))
            .map_err(couldnt)?
        {
            return Err(Error::Other(format!(
                "iosway couldn't start: {why}\n  Full output: {}",
                log.display()
            )));
        }
    }
    out::ok("Opened iosway.");
    Ok(0)
}

/// `iosway start` and plain `iosway`: opens the app. No options, and no
/// pairing needed (the app's home screen pairs).
pub async fn start(args: Vec<String>) -> Result<i32> {
    args::parse(&args, &[], false)?;
    open(&ConfigStore::from_env(), &[])
}

/// The app's command line for `iosway view`.
fn viewer_args(device: Option<&str>, quality: Option<&str>) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(d) = device {
        a.extend(["--device".to_string(), d.to_string()]);
    }
    if let Some(q) = quality {
        a.extend(["--quality".to_string(), q.to_string()]);
    }
    a
}

/// `iosway view [-d <name|udid>] [--quality <q>]`: needs a pairing, then opens
/// the app as `start` does with the device and quality passed on (a running app
/// opens or selects that simulator's session on the current Mac). `--port` is
/// accepted and unused, as in Node; `--browser` / `--no-open` only say the
/// browser window is gone (decision Q1).
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    if p.flag("browser") || p.flag("no-open") {
        return Err(Error::Other(NO_BROWSER.into()));
    }
    let store = ConfigStore::from_env();
    super::ready(&store).await?;
    open(&store, &viewer_args(p.value("device"), p.value("quality")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_command_line() {
        assert_eq!(
            viewer_args(Some("iPad"), Some("sharp")),
            ["--device", "iPad", "--quality", "sharp"]
        );
        assert!(viewer_args(None, None).is_empty());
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

    #[tokio::test]
    async fn browser_flags_point_to_the_window() {
        for flag in ["--browser", "--no-open"] {
            let e = run(vec![flag.to_string()]).await.unwrap_err();
            assert_eq!(e.to_string(), NO_BROWSER);
        }
        let e = run(vec!["--bogus".into()]).await.unwrap_err();
        assert_eq!(e.to_string(), "Unknown option '--bogus'");
    }

    #[tokio::test]
    async fn start_takes_no_options() {
        let e = start(vec!["--device".into()]).await.unwrap_err();
        assert_eq!(e.to_string(), "Unknown option '--device'");
    }
}
