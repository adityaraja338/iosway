//! The `iosway run ios` pipeline, shared by the CLI, `iosway mcp` and the app:
//! the Mac made ready, Metro through the tunnel (or directly), sync, `/run`,
//! and every line the CLI prints, sent to a [`Sink`] with its [`Style`].

use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::{Config, ConfigStore};
use crate::doctor::direct_from_env;
use crate::metro;
use crate::pairing::{ensure_ready, ensure_ready_for};
use crate::run::{is_important, Recent, RunDone, RunEvent, RunRequest, RECENT_SHOWN};
use crate::session::{Session, SessionState};
use crate::sync::{
    detect_cng, onedrive_root, onedrive_warning, project_id, sync_project, SyncEvent, SyncOptions,
    SyncResult,
};
use crate::tunnel::{PortName, PortSpec};
use crate::tunnel_files::{self, HelperProcess, PortWait};
use crate::{Client, Error, Result};

/// What `run ios` says when the Mac is lost on the way.
pub const LOST_HINT: &str =
    "If a build was running, it keeps going on the Mac; run \"iosway run ios\" again to pick it up.";

/// How long a command whose connection to the Mac just broke waits for the
/// session to say whether the Mac is gone. When the agent dies, its HTTP
/// responses and the session's WebSocket break at the same moment, and either
/// can be seen first.
pub const LOSS_GRACE: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IosOptions {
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

/// How a line is coloured. The CLI paints it; the app and `iosway mcp` read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Plain,
    Cyan,
    Dim,
    Yellow,
    Green,
    Red,
    /// A leading "✓ " in green, the rest plain (`iosway sync`'s line).
    Ok,
}

/// One line of `run ios` output and how it's coloured.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLine {
    pub style: Style,
    pub text: String,
}

impl RunLine {
    pub fn new(style: Style, text: impl Into<String>) -> Self {
        RunLine {
            style,
            text: text.into(),
        }
    }
}

/// Where `run ios` output goes: a terminal, `iosway mcp` or a session's panel.
pub type Sink<'a> = dyn FnMut(RunLine) + Send + 'a;

/// How a run ended, when the Mac stayed.
#[derive(Clone, Debug)]
pub struct RunOutcome {
    pub done: RunDone,
    pub recent: Recent,
    /// The Metro's Mac port when tunneled.
    pub mac_port: Option<u16>,
}

/// `run ios` on the Mac with key `mac` (`config::key`), or on the current Mac
/// with None (the CLI). Every line it would print goes to `sink`. None when
/// the Mac was lost on the way (said in the sink, as `while_connected` does).
pub async fn run_ios(
    store: &ConfigStore,
    mac: Option<&str>,
    root: &Path,
    opts: IosOptions,
    helpers: &dyn HelperProcess,
    sink: &mut Sink<'_>,
) -> Result<Option<RunOutcome>> {
    let note = |n: crate::pairing::Note| sink(RunLine::new(Style::Dim, n.message()));
    let cfg = match mac {
        Some(k) => ensure_ready_for(store, store.find_mac(k)?, note).await?,
        None => ensure_ready(store, note).await?,
    };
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
        tunnel_url(store, &cfg, opts.metro_port, helpers, sink).await?
    };
    let (metro_url, mac_port) = match tunneled {
        Some((url, mac_port)) => (url, Some(mac_port)),
        None => (direct_url(&cfg, &opts, metro_up, sink).await?, None),
    };

    let mut session = Session::hold(&cfg).await?;
    let work = build(&cfg, store, root, &opts, metro_url, sink);
    let (done, recent) = match until_lost(&session, work).await? {
        Ok(r) => r,
        Err(state) => {
            lost_lines(state, &cfg, Some(LOST_HINT))
                .into_iter()
                .for_each(&mut *sink);
            return Ok(None);
        }
    };
    session.close();
    for (style, line) in result_lines(&done, &recent, opts.verbose) {
        sink(RunLine::new(style, line));
    }
    Ok(Some(RunOutcome {
        done,
        recent,
        mac_port,
    }))
}

/// Whether the command line or `IOSWAY_NETWORK` (`env`, from
/// `direct_from_env`) asks for the direct connection: `--direct`,
/// `--metro-host` (which names the PC address, so it can only be direct) or
/// `IOSWAY_NETWORK=direct`. `IOSWAY_NETWORK=tunnel` doesn't override
/// the flags. Otherwise the tunnel, when the agent has it.
fn wants_direct(opts: &IosOptions, env: Option<bool>) -> bool {
    opts.direct || opts.metro_host.is_some() || env == Some(true)
}

/// Metro through this Mac's tunnel: its `devServerUrl`
/// (`http://localhost:{macPort}`) and the Mac port, or None to connect
/// directly (a tunnel that didn't come up, said). A port the Mac can't listen
/// on is an error.
async fn tunnel_url(
    store: &ConfigStore,
    cfg: &Config,
    port: u16,
    helpers: &dyn HelperProcess,
    sink: &mut Sink<'_>,
) -> Result<Option<(String, u16)>> {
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
    let wait = match tunnel_files::ensure_helper(store, &agent_id, helpers) {
        Ok(h) => (
            h,
            tunnel_files::wait_for_port(store, cfg, h, port, helpers).await,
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
            Ok(Some((metro::tunnel_url(mac_port), mac_port)))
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
        let (r, cng) = do_sync(&client, store, root, sink).await?;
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
    let mut stream = client.run(&req).await.map_err(without_tail)?;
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

/// What Node prints for one event, if anything.
fn event_line(ev: &RunEvent, verbose: bool) -> Option<(Style, String)> {
    match ev {
        RunEvent::Step(m) => Some((Style::Cyan, format!("▸ {m}"))),
        RunEvent::Info(m) => Some((Style::Dim, format!("  {m}"))),
        RunEvent::Warn(m) => Some((Style::Yellow, format!("  ! {m}"))),
        RunEvent::Log { line, .. } if verbose => Some((Style::Dim, format!("    {line}"))),
        RunEvent::Log { line, .. } if is_important(line) => {
            Some((Style::Plain, format!("    {line}")))
        }
        _ => None,
    }
}

/// What Node prints after the run: the success line, or the error, the tail
/// (the agent's, else the last 25 log lines; none when verbose) and the log file.
fn result_lines(done: &RunDone, recent: &Recent, verbose: bool) -> Vec<(Style, String)> {
    let secs = to_fixed(done.ms / 1000.0, 1);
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

/// Node's `doSync`, plus a yellow warning first when the project is inside
/// OneDrive (its online-only files are skipped). Returns the result and `cng`.
/// Its lines go to `sink`.
pub async fn do_sync(
    client: &Client,
    store: &ConfigStore,
    root: &Path,
    sink: &mut Sink<'_>,
) -> Result<(SyncResult, bool)> {
    if let Some(onedrive) = onedrive_root(root) {
        sink(RunLine::new(Style::Yellow, onedrive_warning(&onedrive)));
    }
    let cng = detect_cng(root);
    let t = Instant::now();
    let r = sync_project(client, store, root, SyncOptions { cng }, |ev| match ev {
        SyncEvent::Uploading { count } => sink(RunLine::new(Style::Dim, uploading(count))),
    })
    .await?;
    // Node: Date.now() differences, so whole milliseconds.
    let secs = t.elapsed().as_millis() as f64 / 1000.0;
    sink(RunLine::new(Style::Ok, format!("✓ {}", synced(&r, secs))));
    Ok((r, cng))
}

/// "  Uploading {n} changed file[s]"
fn uploading(count: usize) -> String {
    format!(
        "  Uploading {count} changed file{}",
        if count == 1 { "" } else { "s" }
    )
}

/// "Synced {total} files ({uploaded} uploaded, {deleted} removed) in {secs}s"
fn synced(r: &SyncResult, secs: f64) -> String {
    format!(
        "Synced {} files ({} uploaded, {} removed) in {}s",
        r.total,
        r.uploaded,
        r.deleted,
        to_fixed(secs, 1)
    )
}

/// `work`'s result while the session stays up, or `Err` with the session's
/// state when the Mac was lost first.
///
/// When `work` fails with a connection error (not an answer from the agent),
/// the session gets [`LOSS_GRACE`] to report a loss, which then wins: a killed
/// agent gives "Lost the connection to the Mac." and the hint, not "The
/// connection to the Mac closed before the run finished." (In Node, the
/// session's `process.exit` usually wins the same race.)
pub async fn until_lost<T, F>(
    session: &Session,
    work: F,
) -> Result<std::result::Result<T, SessionState>>
where
    F: Future<Output = Result<T>>,
{
    tokio::select! {
        r = work => match r {
            Err(e) if is_connection_error(&e) => {
                match tokio::time::timeout(LOSS_GRACE, session.lost()).await {
                    Ok(state) => Ok(Err(state)),
                    Err(_) => Err(e),
                }
            }
            r => r.map(Ok),
        },
        state = session.lost() => Ok(Err(state)),
    }
}

/// What a command says on a loss: red "\n✗ {msg}", then dim "  {hint}".
pub fn lost_lines(state: SessionState, cfg: &Config, hint: Option<&str>) -> Vec<RunLine> {
    let msg = state
        .node_message(&cfg.host, cfg.port, true)
        .unwrap_or_default();
    let mut lines = vec![RunLine::new(Style::Red, format!("\n✗ {msg}"))];
    if let Some(hint) = hint {
        lines.push(RunLine::new(Style::Dim, format!("  {hint}")));
    }
    lines
}

/// Errors that can come from a broken connection, rather than from the agent
/// or this PC.
fn is_connection_error(e: &Error) -> bool {
    !matches!(
        e,
        Error::Agent { .. }
            | Error::Usage(_)
            | Error::NoProject
            | Error::NotPaired
            | Error::Protocol(_)
            | Error::Refused(_)
    )
}

/// An agent error without its tail lines, for the calls where Node reads only
/// the body's `error` (screenshot, the start of /run, /logs and /stream).
pub fn without_tail(e: Error) -> Error {
    match e {
        Error::Agent {
            status,
            message,
            code,
            details,
            ..
        } => Error::Agent {
            status,
            message,
            tail: vec![],
            code,
            details,
        },
        e => e,
    }
}

/// JS `x.toFixed(digits)` for the non-negative numbers the CLI prints (seconds,
/// fps): Rust's `{:.N}` except at an exact tie, which JS rounds up ("pick the
/// larger n") and Rust rounds to even: `(1.25).toFixed(1)` is "1.3", not "1.2".
pub fn to_fixed(x: f64, digits: usize) -> String {
    if x.is_finite() && x >= 0.0 {
        // Every finite double has an exact decimal form of at most 1074
        // fractional digits, so this shows whether the dropped part is exactly 5.
        let exact = format!("{x:.1100}");
        if let Some((_, frac)) = exact.split_once('.') {
            let rest = &frac[digits..];
            if rest.starts_with('5') && rest[1..].bytes().all(|b| b == b'0') {
                let scale = 10f64.powi(digits as i32);
                return format!("{:.*}", digits, ((x * scale).floor() + 1.0) / scale);
            }
        }
    }
    format!("{x:.digits$}")
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn wording() {
        assert_eq!(uploading(1), "  Uploading 1 changed file");
        assert_eq!(uploading(3), "  Uploading 3 changed files");
        let r = SyncResult {
            id: "app-12345678".into(),
            total: 120,
            uploaded: 3,
            deleted: 1,
        };
        assert_eq!(
            synced(&r, 1.25),
            "Synced 120 files (3 uploaded, 1 removed) in 1.3s"
        );
    }

    #[test]
    fn tails_are_dropped() {
        let e = without_tail(Error::agent(500, Some("x".into()), vec!["t".into()], None));
        assert!(e.tail().is_empty());
        assert_eq!(e.to_string(), "x");
        assert_eq!(e.status(), Some(500));
    }

    #[test]
    fn to_fixed_matches_js() {
        // (x).toFixed(1) in Node 24
        for (x, want) in [
            (0.0, "0.0"),
            (1.25, "1.3"),
            (0.25, "0.3"),
            (0.75, "0.8"),
            (2.5, "2.5"),
            (1.15, "1.1"),
            (1.05, "1.1"),
            (12.345, "12.3"),
            (0.04, "0.0"),
            (0.05, "0.1"),
            (59.95, "60.0"),
            (3.0, "3.0"),
        ] {
            assert_eq!(to_fixed(x, 1), want, "{x}");
        }
        assert_eq!(to_fixed(0.125, 2), "0.13");
    }
}
