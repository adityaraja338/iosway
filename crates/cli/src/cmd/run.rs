//! `iosway run [ios|android]` (`runCmd`).

use std::path::Path;

use iosway_core::config::ConfigStore;
use iosway_core::run_ios::{run_ios, IosOptions, RunLine, Style};
use iosway_core::sync::find_project_root;
use iosway_core::{Error, Result, DEFAULT_METRO_PORT};

use super::tunnel::CliHelpers;
use crate::args::{self, flag, value, Opt};
use crate::{out, platform};

const SPEC: &[Opt] = &[
    value("device").short('d'),
    flag("rebuild"),
    flag("clean"),
    value("metro-port"),
    value("metro-host"),
    flag("verbose").short('v'),
    flag("skip-sync"),
    flag("show-mac"),
    flag("direct"),
];

/// Options as Node: `-d/--device <d>`, `--rebuild`, `--clean`, `--metro-port <p>`,
/// `--metro-host <ip>`, `-v/--verbose`, `--skip-sync`, `--show-mac`, and M3's
/// `--direct`; positionals allowed.
/// The platform is the first positional, default "ios". The project root is found
/// first (`Error::NoProject` even for android).
///
/// **android:** `platform::npx()` with `expo run:android` plus every argument after
/// "android" as given (more permissive than Node, which rejects unknown options),
/// in the project root, stdio inherited; the exit code is the child's.
///
/// **other platforms:** `Unknown platform "{p}". Use ios or android.`
///
/// **ios:**
/// 1. `ensure_ready` (its notes dim); metro port (default 8081)
/// 2. if `!metro::metro_running(port)`: yellow
///    "! Metro isn't running on port {p}. Start it in another terminal: npx expo start --dev-client"
///    (`npx expo start` when the project doesn't list expo-dev-client)
/// 3. the mode: direct with `--direct`, `--metro-host` or `IOSWAY_NETWORK=direct`;
///    else the tunnel:
///    `tunnel_files::add_port(metro)`, the helper started if needed, and up to
///    5 s for the port to listen on the Mac. Then dim "  Metro tunnel:
///    localhost:{macPort} on the Mac → port {p} on this PC" (and, when the
///    helper was just started, "  (runs in the background; iosway tunnel
///    stop ends it)") and `devServerUrl` `http://localhost:{macPort}`. A busy port
///    on the Mac is an error; a tunnel that doesn't come up is yellow "! The
///    tunnel didn't come up ({detail}); using the direct connection this time."
/// 4. direct: `--metro-host`, else `metro::direct_host` (when Metro runs; its
///    problem printed yellow), else `metro::local_address_to`
/// 5. `Session::hold`; on a later loss: red "\n✗ {msg}" then dim
///    "  If a build was running, it keeps going on the Mac; run \"iosway run ios\" again to pick it up.", exit 1
/// 6. sync (as `iosway sync`), unless `--skip-sync` (then `project_id`/`detect_cng` only)
/// 7. `client.run(RunRequest{…})`, events printed as documented on `RunEvent`, inside
///    `select!` with `session.lost()`
/// 8. close the session. Ok: green "✓ Running on the simulator ({secs:.1}s). Edit on this PC and Fast Refresh will update it."
///    Failed: red "✗ {error}", then (unless verbose) the tail or the last 25 recent lines dim
///    with 4 spaces, then dim "  Full log on the Mac: {logFile}", exit 1.
pub async fn run(args: Vec<String>) -> Result<i32> {
    if let Some(i) = platform_index(&args).filter(|&i| args[i] == "android") {
        let root = find_project_root(&super::cwd()?)?;
        return android(&root, &args[i + 1..]).await;
    }
    let p = args::parse(&args, SPEC, true)?;
    let plat = p
        .positionals
        .first()
        .filter(|s| !s.is_empty())
        .map_or("ios", String::as_str);
    let root = find_project_root(&super::cwd()?)?;
    if plat != "ios" {
        return Err(Error::Other(format!(
            "Unknown platform \"{plat}\". Use ios or android."
        )));
    }
    let opts = IosOptions {
        device: p.value("device").map(str::to_string),
        rebuild: p.flag("rebuild"),
        clean: p.flag("clean"),
        metro_port: super::port_arg(p.value("metro-port"), "metro-port", DEFAULT_METRO_PORT)?,
        metro_host: p
            .value("metro-host")
            .filter(|h| !h.is_empty())
            .map(str::to_string),
        verbose: p.flag("verbose"),
        skip_sync: p.flag("skip-sync"),
        show_mac: p.flag("show-mac"),
        direct: p.flag("direct"),
    };
    ios(&root, opts).await
}

/// Where the platform word is in the raw arguments: the first positional, as
/// `parseArgs` would find it with [`SPEC`] (skipping option values, and taking
/// the word after a `--`). None without one.
fn platform_index(args: &[String]) -> Option<usize> {
    let takes_value_long = |name: &str| {
        SPEC.iter()
            .any(|o| o.long == name && o.kind == args::Kind::Value)
    };
    let takes_value_short = |c: char| {
        SPEC.iter()
            .any(|o| o.short == Some(c) && o.kind == args::Kind::Value)
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return (i + 1 < args.len()).then_some(i + 1);
        }
        if let Some(long) = a.strip_prefix("--") {
            if !long.contains('=') && takes_value_long(long) {
                i += 1;
            }
        } else if a.len() > 1 && a.starts_with('-') {
            // A short group: a value option takes the rest of the group, or the
            // next word when it ends the group.
            let chars: Vec<char> = a[1..].chars().collect();
            if let Some(pos) = chars.iter().position(|&c| takes_value_short(c)) {
                if pos == chars.len() - 1 {
                    i += 1;
                }
            }
        } else {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `npx expo run:android <rest>` in the project, with this console.
async fn android(root: &Path, rest: &[String]) -> Result<i32> {
    let mut cmd = platform::npx();
    cmd.args(["expo", "run:android"])
        .args(rest)
        .current_dir(root);
    let status = tokio::task::spawn_blocking(move || cmd.status())
        .await
        .map_err(|e| Error::Other(format!("npx stopped: {e}")))??;
    Ok(status.code().unwrap_or(1))
}

/// The terminal sink: the line, coloured, on stdout.
pub(crate) fn print(line: RunLine) {
    println!("{}", paint(line.style, line.text));
}

/// A line coloured for the terminal.
pub(crate) fn paint(style: Style, s: String) -> String {
    match style {
        Style::Plain => out::marks(s),
        Style::Ok => format!(
            "{} {}",
            out::green("✓"),
            out::marks(s.strip_prefix("✓ ").unwrap_or(&s))
        ),
        Style::Cyan => out::cyan(s),
        Style::Dim => out::dim(s),
        Style::Yellow => out::yellow(s),
        Style::Green => out::green(s),
        Style::Red => out::red(s),
    }
}

pub(crate) async fn ios(root: &Path, opts: IosOptions) -> Result<i32> {
    let store = ConfigStore::from_env();
    Ok(
        match run_ios(&store, None, root, opts, &CliHelpers, &mut print).await? {
            Some(o) if o.done.ok => 0,
            _ => 1,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finds_the_platform_word() {
        let at = |a: &[&str]| platform_index(&words(a));
        assert_eq!(at(&[]), None);
        assert_eq!(at(&["ios"]), Some(0));
        assert_eq!(
            at(&["--rebuild", "android", "--variant", "release"]),
            Some(1)
        );
        assert_eq!(at(&["-d", "android", "ios"]), Some(2));
        assert_eq!(at(&["--device", "x", "android"]), Some(2));
        assert_eq!(at(&["--device=x", "android"]), Some(1));
        assert_eq!(at(&["-vd", "x", "android"]), Some(2));
        assert_eq!(at(&["-dx", "android"]), Some(1));
        assert_eq!(at(&["--metro-port", "1", "--", "android"]), Some(3));
        assert_eq!(at(&["-v", "--clean"]), None);
        assert_eq!(at(&["-", "x"]), Some(0));
    }

    #[test]
    fn options() {
        let p = args::parse(
            &words(&[
                "ios",
                "--direct",
                "--metro-host",
                "10.0.0.2",
                "--metro-port",
                "9000",
            ]),
            SPEC,
            true,
        )
        .unwrap();
        assert!(p.flag("direct"));
        assert_eq!(p.value("metro-host"), Some("10.0.0.2"));
        assert_eq!(p.value("metro-port"), Some("9000"));
    }
}
