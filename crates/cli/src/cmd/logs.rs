//! `devbridge logs [--all] [-d <device>]` (`logsCmd`).

use std::io::Write;

use devbridge_core::config::ConfigStore;
use devbridge_core::session::Session;
use devbridge_core::sync::{find_project_root, project_id};
use devbridge_core::types::LogsQuery;
use devbridge_core::{Client, Result};

use crate::args::{self, flag, value, Opt};

const SPEC: &[Opt] = &[value("device").short('d'), flag("all")];

/// Options: `-d/--device <d>`, `--all`; no positionals. Requires the config and a
/// project (its id is sent). Holds a session (a loss prints red "\n✗ {msg}" and
/// exits 1, no hint), then streams `client.logs(…)` to stdout byte for byte until
/// the body ends or Ctrl+C.
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let cfg = super::ready(&ConfigStore::from_env()).await?;
    let query = LogsQuery {
        project: project_id(&find_project_root(&super::cwd()?)?),
        device: p.value("device").map(str::to_string),
        all: p.flag("all"),
    };
    let session = Session::hold(&cfg).await?;
    let client = Client::new(cfg.clone());
    let work = async {
        let mut resp = client.logs(&query).await.map_err(super::without_tail)?;
        let mut stdout = std::io::stdout();
        // Like `res.pipe(process.stdout)` and waiting for 'end': a body that
        // breaks off just ends the command...
        while let Ok(Some(chunk)) = resp.chunk().await {
            stdout.write_all(&chunk)?;
            stdout.flush()?;
        }
        // ...unless the Mac went away, which ends the body too (the session may
        // see it a moment later): then it's "Lost the connection", exit 1.
        tokio::time::sleep(super::LOSS_GRACE).await;
        Ok(0)
    };
    Ok(super::while_connected(&session, &cfg, None, work)
        .await?
        .unwrap_or(1))
}
