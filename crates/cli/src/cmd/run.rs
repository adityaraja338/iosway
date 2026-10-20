//! `devbridge run [ios|android]` (`runCmd`).

use std::path::Path;

use devbridge_core::config::ConfigStore;
use devbridge_core::metro;
use devbridge_core::run::{Recent, RunDone, RunEvent, RunRequest, RECENT_SHOWN};
use devbridge_core::session::Session;
use devbridge_core::sync::{detect_cng, find_project_root, project_id};
use devbridge_core::{Client, Config, Error, Result, DEFAULT_METRO_PORT};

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
];

const LOST_HINT: &str =
    "If a build was running, it keeps going on the Mac; run \"devbridge run ios\" again to pick it up.";

/// Options as Node: `-d/--device <d>`, `--rebuild`, `--clean`, `--metro-port <p>`,
/// `--metro-host <ip>`, `-v/--verbose`, `--skip-sync`, `--show-mac`; positionals allowed.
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
/// 1. config; metro port (default 8081); metro host = `--metro-host` or `metro::local_address_to`
/// 2. if `!metro::metro_running(port)`: yellow
///    "! Metro isn't running on port {p}. Start it in another terminal: npx expo start --dev-client"
/// 3. `Session::hold`; on a later loss: red "\n✗ {msg}" then dim
///    "  If a build was running, it keeps going on the Mac; run \"devbridge run ios\" again to pick it up.", exit 1
/// 4. sync (as `devbridge sync`), unless `--skip-sync` (then `project_id`/`detect_cng` only)
/// 5. `client.run(RunRequest{…})`, events printed as documented on `RunEvent`, inside
///    `select!` with `session.lost()`
/// 6. close the session. Ok: green "✓ Running on the simulator ({secs:.1}s). Edit on this PC and Fast Refresh will update it."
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct IosOptions {
    device: Option<String>,
    rebuild: bool,
    clean: bool,
    metro_port: u16,
    metro_host: Option<String>,
    verbose: bool,
    skip_sync: bool,
    show_mac: bool,
}

async fn ios(root: &Path, opts: IosOptions) -> Result<i32> {
    let store = ConfigStore::from_env();
    let cfg = store.require()?;
    let host = match &opts.metro_host {
        Some(h) => h.clone(),
        None => metro::local_address_to(&cfg).await?,
    };
    let metro_url = metro::metro_url(&host, opts.metro_port);
    if !metro::metro_running(opts.metro_port).await {
        println!(
            "{}",
            out::yellow(format!(
                "! Metro isn't running on port {}. Start it in another terminal: npx expo start --dev-client",
                opts.metro_port
            ))
        );
    }

    let mut session = Session::hold(&cfg).await?;
    let work = build(&cfg, &store, root, &opts, metro_url);
    let Some((done, recent)) =
        super::while_connected(&session, &cfg, Some(LOST_HINT), work).await?
    else {
        return Ok(1);
    };
    session.close();
    for (style, line) in result_lines(&done, &recent, opts.verbose) {
        println!("{}", style.paint(line));
    }
    Ok(if done.ok { 0 } else { 1 })
}

/// Sync and `/run`, printing events as they come, up to the `done` event.
/// Returns it with the last log lines.
async fn build(
    cfg: &Config,
    store: &ConfigStore,
    root: &Path,
    opts: &IosOptions,
    metro_url: String,
) -> Result<(RunDone, Recent)> {
    let client = Client::new(cfg.clone());
    let (id, cng) = if opts.skip_sync {
        (project_id(root), detect_cng(root))
    } else {
        let (r, cng) = super::sync::do_sync(&client, store, root).await?;
        (r.id, cng)
    };
    let req = RunRequest {
        project: id,
        device: opts.device.clone(),
        metro_url,
        rebuild: opts.rebuild,
        clean: opts.clean,
        cng,
        show_ui: opts.show_mac,
    };
    let mut stream = client.run(&req).await.map_err(super::without_tail)?;
    let mut recent = Recent::default();
    let mut result = None;
    while let Some(ev) = stream.next().await? {
        if let RunEvent::Log { line, .. } = &ev {
            recent.push(line.clone());
        }
        if let Some((style, line)) = event_line(&ev, opts.verbose) {
            println!("{}", style.paint(line));
        }
        if let RunEvent::Done(done) = ev {
            result = Some(done);
        }
    }
    // `next` only ends after a done event (else it's Error::RunLost).
    let done = result.ok_or(Error::RunLost)?;
    Ok((done, recent))
}

/// How a line is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Plain,
    Cyan,
    Dim,
    Yellow,
    Green,
    Red,
}

impl Style {
    fn paint(self, s: String) -> String {
        match self {
            Style::Plain => s,
            Style::Cyan => out::cyan(s),
            Style::Dim => out::dim(s),
            Style::Yellow => out::yellow(s),
            Style::Green => out::green(s),
            Style::Red => out::red(s),
        }
    }
}

/// What Node prints for one event, if anything.
fn event_line(ev: &RunEvent, verbose: bool) -> Option<(Style, String)> {
    match ev {
        RunEvent::Step(m) => Some((Style::Cyan, format!("▸ {m}"))),
        RunEvent::Info(m) => Some((Style::Dim, format!("  {m}"))),
        RunEvent::Warn(m) => Some((Style::Yellow, format!("  ! {m}"))),
        RunEvent::Log { line, .. } if verbose => Some((Style::Dim, format!("    {line}"))),
        RunEvent::Log { line, .. } if devbridge_core::run::is_important(line) => {
            Some((Style::Plain, format!("    {line}")))
        }
        _ => None,
    }
}

/// What Node prints after the run: the success line, or the error, the tail
/// (the agent's, else the last 25 log lines; none when verbose) and the log file.
fn result_lines(done: &RunDone, recent: &Recent, verbose: bool) -> Vec<(Style, String)> {
    let secs = out::to_fixed(done.ms / 1000.0, 1);
    if done.ok {
        return vec![(
            Style::Green,
            format!("✓ Running on the simulator ({secs}s). Edit on this PC and Fast Refresh will update it."),
        )];
    }
    let mut lines = vec![(
        Style::Red,
        format!("✗ {}", done.error.as_deref().unwrap_or("undefined")),
    )];
    if !verbose {
        let tail = if done.tail.is_empty() {
            recent.last(RECENT_SHOWN)
        } else {
            done.tail.clone()
        };
        lines.extend(tail.into_iter().map(|l| (Style::Dim, format!("    {l}"))));
    }
    lines.push((
        Style::Dim,
        format!(
            "  Full log on the Mac: {}",
            done.log_file.as_deref().unwrap_or("undefined")
        ),
    ));
    lines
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
    fn events() {
        let log = |l: &str| RunEvent::Log {
            line: l.into(),
            stream: Some("stdout".into()),
        };
        assert_eq!(
            event_line(&RunEvent::Step("Building".into()), false),
            Some((Style::Cyan, "▸ Building".into()))
        );
        assert_eq!(
            event_line(&RunEvent::Info("cached".into()), false),
            Some((Style::Dim, "  cached".into()))
        );
        assert_eq!(
            event_line(&RunEvent::Warn("slow".into()), false),
            Some((Style::Yellow, "  ! slow".into()))
        );
        assert_eq!(event_line(&log("compiling a.m"), false), None);
        assert_eq!(
            event_line(&log("a.m:1: error: x"), false),
            Some((Style::Plain, "    a.m:1: error: x".into()))
        );
        assert_eq!(
            event_line(&log("compiling a.m"), true),
            Some((Style::Dim, "    compiling a.m".into()))
        );
        assert_eq!(event_line(&RunEvent::Done(RunDone::default()), false), None);
        assert_eq!(
            event_line(&RunEvent::Unknown(serde_json::json!({"t": "x"})), false),
            None
        );
    }

    #[test]
    fn success_and_failure_tails() {
        let mut recent = Recent::default();
        for i in 0..50 {
            recent.push(format!("line {i}"));
        }
        let ok = RunDone {
            ok: true,
            ms: 12345.0,
            ..RunDone::default()
        };
        assert_eq!(
            result_lines(&ok, &recent, false),
            [(
                Style::Green,
                "✓ Running on the simulator (12.3s). Edit on this PC and Fast Refresh will update it."
                    .to_string()
            )]
        );

        let failed = RunDone {
            ok: false,
            ms: 1000.0,
            log_file: Some("/tmp/run.log".into()),
            error: Some("Build failed".into()),
            tail: vec![],
        };
        // No tail from the agent: the last 25 of the 40 kept lines.
        let lines = result_lines(&failed, &recent, false);
        assert_eq!(lines.len(), 1 + 25 + 1);
        assert_eq!(lines[0], (Style::Red, "✗ Build failed".into()));
        assert_eq!(lines[1], (Style::Dim, "    line 25".into()));
        assert_eq!(lines[25], (Style::Dim, "    line 49".into()));
        assert_eq!(
            lines[26],
            (Style::Dim, "  Full log on the Mac: /tmp/run.log".into())
        );

        // The agent's tail wins.
        let with_tail = RunDone {
            tail: vec!["a".into(), "b".into()],
            ..failed.clone()
        };
        let lines = result_lines(&with_tail, &recent, false);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1].1, "    a");

        // Verbose already showed everything; missing fields print as JS does.
        let bare = RunDone::default();
        assert_eq!(
            result_lines(&bare, &recent, true),
            [
                (Style::Red, "✗ undefined".to_string()),
                (Style::Dim, "  Full log on the Mac: undefined".to_string()),
            ]
        );
    }
}
