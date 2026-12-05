//! `iosway logs [--all] [-d <device>]` (`logsCmd`).

use std::io::Write;
use std::path::PathBuf;

use iosway_core::config::ConfigStore;
use iosway_core::session::Session;
use iosway_core::sync::{find_project_root, project_id};
use iosway_core::types::LogsQuery;
use iosway_core::{Client, Result};

use crate::args::{self, flag, value, Opt};

const SPEC: &[Opt] = &[value("device").short('d'), flag("all")];

/// Printed dim once the stream starts: a JS-only app logs nothing here.
const LOGS_HINT: &str = "These are the app's native logs. JavaScript console.log output appears in the Metro terminal on this PC.";

/// Options: `-d/--device <d>`, `--all`; no positionals. Requires the config and a
/// project (its id is sent). Holds a session (a loss prints red "\n✗ {msg}" and
/// exits 1, no hint), then prints [`LOGS_HINT`] dim and streams `client.logs(…)`
/// to stdout byte for byte until the body ends or Ctrl+C.
pub async fn run(args: Vec<String>) -> Result<i32> {
    run_in(args, None).await
}

/// [`run`] for the project at `root` (None: the one in the current folder).
pub(crate) async fn run_in(args: Vec<String>, root: Option<PathBuf>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let cfg = super::ready(&ConfigStore::from_env()).await?;
    let root = match root {
        Some(root) => root,
        None => find_project_root(&super::cwd()?)?,
    };
    let query = LogsQuery {
        project: project_id(&root),
        device: p.value("device").map(str::to_string),
        all: p.flag("all"),
    };
    let session = Session::hold(&cfg).await?;
    let client = Client::new(cfg.clone());
    let work = async {
        let mut resp = client
            .logs(&query)
            .await
            .map_err(iosway_core::run_ios::without_tail)?;
        println!("{}", crate::out::dim(LOGS_HINT));
        let mut stdout = std::io::stdout();
        // Like `res.pipe(process.stdout)` and waiting for 'end': a body that
        // breaks off just ends the command...
        while let Ok(Some(chunk)) = resp.chunk().await {
            stdout.write_all(&chunk)?;
            stdout.flush()?;
        }
        // ...unless the Mac went away, which ends the body too (the session may
        // see it a moment later): then it's "Lost the connection", exit 1.
        tokio::time::sleep(iosway_core::run_ios::LOSS_GRACE).await;
        Ok(0)
    };
    Ok(super::while_connected(&session, &cfg, None, work)
        .await?
        .unwrap_or(1))
}
