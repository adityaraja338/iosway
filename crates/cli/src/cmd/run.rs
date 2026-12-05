//! `iosway run [ios|android]` (`runCmd`).

use std::path::Path;
use std::time::Duration;

use iosway_core::config::ConfigStore;
use iosway_core::doctor::direct_from_env;
use iosway_core::metro;
use iosway_core::tunnel::{PortName, PortSpec};
use iosway_core::tunnel_files;

use super::tunnel::CliHelpers;
use iosway_core::run::{Recent, RunDone, RunEvent, RunRequest, RECENT_SHOWN};
use iosway_core::session::Session;
use iosway_core::sync::{detect_cng, find_project_root, project_id};
use iosway_core::tunnel_files::PortWait;
use iosway_core::{Client, Config, Error, Result, DEFAULT_METRO_PORT};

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

const LOST_HINT: &str =
    "If a build was running, it keeps going on the Mac; run \"iosway run ios\" again to pick it up.";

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IosOptions {
    pub device: Option<String>,
    pub rebuild: bool,
    pub clean: bool,
    pub metro_port: u16,
    pub metro_host: Option<String>,
    pub verbose: bool,
    pub skip_sync: bool,
    pub show_mac: bool,
    /// `--direct` (also `--metro-host` and `IOSWAY_NETWORK=direct`).
    pub direct: bool,
}

/// Where `run ios` output goes: a terminal ([`print`]) or `iosway mcp`.
pub(crate) type Sink<'a> = dyn FnMut(RunLine) + Send + 'a;

/// One line of `run ios` output and how it's coloured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunLine {
    pub style: Style,
    pub text: String,
}

impl RunLine {
    pub(crate) fn new(style: Style, text: impl Into<String>) -> Self {
        RunLine {
            style,
            text: text.into(),
        }
    }
}

/// The terminal sink: the line, coloured, on stdout.
pub(crate) fn print(line: RunLine) {
    println!("{}", line.style.paint(line.text));
}

pub(crate) async fn ios(root: &Path, opts: IosOptions) -> Result<i32> {
    Ok(match run_ios_with(root, opts, &mut print).await? {
        Some((done, _)) if done.ok => 0,
        _ => 1,
    })
}

/// `run ios` with every line it would print sent to `sink` instead. None when
/// the Mac was lost on the way (said in the sink, as `while_connected` does).
pub(crate) async fn run_ios_with(
    root: &Path,
    opts: IosOptions,
    sink: &mut Sink<'_>,
) -> Result<Option<(RunDone, Recent)>> {
    let store = ConfigStore::from_env();
    let cfg = super::ready_with(&store, sink).await?;
    // A Mac that doesn't answer fails here, before any Metro warning, as in
    // Node (whose first request fails before it looks at Metro).
    Client::new(cfg.clone())
        .with_json_timeout(Duration::from_secs(5))
        .health()
        .await?;
    let metro_up = metro::metro_running(opts.metro_port).await;
    if !metro_up {
        sink(RunLine::new(
            Style::Yellow,
            format!(
                "! Metro isn't running on port {}. Start it in another terminal: {}",
                opts.metro_port,
                metro::expo_start_command(Some(root))
            ),
        ));
    }
    let tunneled = if wants_direct(&opts, direct_from_env()) {
        None
    } else {
        tunnel_url(&store, &cfg, opts.metro_port, sink).await?
    };
    let metro_url = match tunneled {
        Some(url) => url,
        None => direct_url(&cfg, &opts, metro_up, sink).await?,
    };

    let mut session = Session::hold(&cfg).await?;
    let work = build(&cfg, &store, root, &opts, metro_url, sink);
    let (done, recent) = match super::until_lost(&session, work).await? {
        Ok(r) => r,
        Err(state) => {
            super::lost_lines(state, &cfg, Some(LOST_HINT))
                .into_iter()
                .for_each(&mut *sink);
            return Ok(None);
        }
    };
    session.close();
    for (style, line) in result_lines(&done, &recent, opts.verbose) {
        sink(RunLine::new(style, line));
    }
    Ok(Some((done, recent)))
}

/// Whether the command line or `IOSWAY_NETWORK` (`env`, from
/// `direct_from_env`) asks for the direct connection: `--direct`,
/// `--metro-host` (which names the PC address, so it can only be direct) or
/// `IOSWAY_NETWORK=direct`. `IOSWAY_NETWORK=tunnel` doesn't override
/// the flags. Otherwise the tunnel, when the agent has it.
fn wants_direct(opts: &IosOptions, env: Option<bool>) -> bool {
    opts.direct || opts.metro_host.is_some() || env == Some(true)
}

/// Metro through the tunnel: its `devServerUrl` (`http://localhost:{macPort}`),
/// or None to connect directly (a tunnel that didn't come up, said). A port the Mac can't listen on is an error.
async fn tunnel_url(
    store: &ConfigStore,
    cfg: &Config,
    port: u16,
    sink: &mut Sink<'_>,
) -> Result<Option<String>> {
    // The saved id: the helper finds its Mac by it.
    let agent_id = cfg.agent_id.clone().filter(|id| !id.is_empty());
    let Some(agent_id) = agent_id else {
        sink(not_up("the Mac didn't say who it is"));
        return Ok(None);
    };
    let spec = PortSpec {
        port,
        pc_port: port,
        name: PortName::Metro,
    };
    tunnel_files::add_port(store, &agent_id, spec)?;
    let wait = match tunnel_files::ensure_helper(store, &agent_id, &CliHelpers) {
        Ok(h) => (
            h,
            tunnel_files::wait_for_port(store, cfg, h, port, &CliHelpers).await,
        ),
        Err(e) => {
            sink(not_up(&e.to_string()));
            return Ok(None);
        }
    };
    match wait {
        (h, PortWait::Listening(p)) => {
            let mac_port = if p.mac_port != 0 { p.mac_port } else { port };
            sink(RunLine::new(
                Style::Dim,
                format!("  Metro tunnel: localhost:{mac_port} on the Mac → port {port} on this PC"),
            ));
            if h.started {
                sink(RunLine::new(
                    Style::Dim,
                    "  (runs in the background; iosway tunnel stop ends it)",
                ));
            }
            Ok(Some(metro::tunnel_url(mac_port)))
        }
        (_, PortWait::Failed(p)) => {
            tunnel_files::remove_port(store, &agent_id, port)?;
            let mac_port = if p.mac_port != 0 { p.mac_port } else { port };
            Err(Error::Other(busy_port(
                mac_port,
                p.error.as_deref().unwrap_or_default(),
            )))
        }
        (_, PortWait::TimedOut(why)) => {
            sink(not_up(&why));
            Ok(None)
        }
    }
}

/// "! The tunnel didn't come up ({detail}); using the direct connection this time."
fn not_up(why: &str) -> RunLine {
    RunLine::new(
        Style::Yellow,
        format!("! The tunnel didn't come up ({why}); using the direct connection this time."),
    )
}

/// The error when the Mac can't listen on the Metro port.
fn busy_port(port: u16, error: &str) -> String {
    if error.contains("in use") {
        format!("Port {port} is in use on the Mac, so the tunnel can't use it. Stop what's using it on the Mac, or run with --direct.")
    } else {
        format!("{error} Run with --direct to connect directly.")
    }
}

/// Metro directly: `--metro-host`, else the PC address the Mac reaches Metro on
/// (`metro::direct_host`, which checks through the Mac when Metro runs; its
/// problem is printed yellow), else the route to the Mac.
async fn direct_url(
    cfg: &Config,
    opts: &IosOptions,
    metro_up: bool,
    sink: &mut Sink<'_>,
) -> Result<String> {
    let port = opts.metro_port;
    let host = match &opts.metro_host {
        Some(h) => h.clone(),
        None if metro_up => {
            let client = Client::new(cfg.clone());
            let picked = metro::direct_host(&client, cfg, port).await?;
            if let Some(problem) = &picked.problem {
                for (i, line) in problem.lines().enumerate() {
                    let line = if i == 0 {
                        format!("! {line}")
                    } else {
                        line.to_string()
                    };
                    sink(RunLine::new(Style::Yellow, line));
                }
            }
            picked.ip
        }
        None => metro::local_address_to(cfg).await?,
    };
    Ok(metro::metro_url(&host, port))
}

/// Sync and `/run`, printing events as they come, up to the `done` event.
/// Returns it with the last log lines.
async fn build(
    cfg: &Config,
    store: &ConfigStore,
    root: &Path,
    opts: &IosOptions,
    metro_url: String,
    sink: &mut Sink<'_>,
) -> Result<(RunDone, Recent)> {
    let client = Client::new(cfg.clone());
    let (id, cng) = if opts.skip_sync {
        (project_id(root), detect_cng(root))
    } else {
        let (r, cng) = super::sync::do_sync(&client, store, root, sink).await?;
        (r.id, cng)
    };
    let req = RunRequest {
        project: id,
        device: opts.device.clone(),
        dev_server_url: metro_url,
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
            sink(RunLine::new(style, line));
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
pub(crate) enum Style {
    Plain,
    Cyan,
    Dim,
    Yellow,
    Green,
    Red,
    /// A leading "✓ " in green, the rest plain (`iosway sync`'s line).
    Ok,
}

impl Style {
    pub(crate) fn paint(self, s: String) -> String {
        match self {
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
}

/// What Node prints for one event, if anything.
fn event_line(ev: &RunEvent, verbose: bool) -> Option<(Style, String)> {
    match ev {
        RunEvent::Step(m) => Some((Style::Cyan, format!("▸ {m}"))),
        RunEvent::Info(m) => Some((Style::Dim, format!("  {m}"))),
        RunEvent::Warn(m) => Some((Style::Yellow, format!("  ! {m}"))),
        RunEvent::Log { line, .. } if verbose => Some((Style::Dim, format!("    {line}"))),
        RunEvent::Log { line, .. } if iosway_core::run::is_important(line) => {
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
    fn the_network_mode() {
        let tunnel = IosOptions::default();
        assert!(!wants_direct(&tunnel, None));
        assert!(!wants_direct(&tunnel, Some(false)));
        assert!(wants_direct(&tunnel, Some(true)));
        let direct = IosOptions {
            direct: true,
            ..IosOptions::default()
        };
        assert!(wants_direct(&direct, None));
        assert!(wants_direct(&direct, Some(false)));
        let host = IosOptions {
            metro_host: Some("192.168.1.10".into()),
            ..IosOptions::default()
        };
        assert!(wants_direct(&host, None));
        assert!(wants_direct(&host, Some(false)));
    }

    #[test]
    fn a_busy_metro_port() {
        assert_eq!(
            busy_port(8081, "Port 8081 is in use on the Mac."),
            "Port 8081 is in use on the Mac, so the tunnel can't use it. Stop what's using it on the Mac, or run with --direct."
        );
        assert_eq!(
            busy_port(80, "Ports below 1024 can't be used on the Mac."),
            "Ports below 1024 can't be used on the Mac. Run with --direct to connect directly."
        );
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
