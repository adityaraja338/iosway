//! `devbridge pair <mac-ip> <token>` (`pairCmd` in cli.js). M3 adds pairing
//! with a code (`pair_with_code`) here.

use std::path::PathBuf;

use serde::Serialize;

use crate::client::Client;
use crate::config::{new_client_id, Config, ConfigStore};
use crate::error::{Error, Result};
use crate::types::Info;
use crate::version::{mac_too_old, protocol_problem};

/// What the user gave `pair`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairRequest {
    pub host: String,
    /// `--port`, else `DEFAULT_PORT`.
    pub port: u16,
    pub token: String,
    /// `--force`: take the Mac over even if another PC is using it.
    pub force: bool,
}

/// A successful pairing. The CLI prints:
/// - green "Paired with {host} (agent {agent_version})."
/// - if `previous`: yellow "  The Mac was paired with {previous}, which is now disconnected."
/// - "  macOS {info.macos}, {info.xcode or 'Xcode not found'}, {info.memoryGB} GB RAM"
/// - dim "  Saved to {file}"
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PairOutcome {
    pub host: String,
    /// `/health`'s version ("undefined" if missing, as Node prints it).
    pub agent_version: String,
    pub previous: Option<String>,
    pub info: Info,
    pub file: PathBuf,
}

/// Pairs, in Node's order, with the 120 s JSON timeout:
/// 1. a config of host, port, token and the saved `clientId` (or a new one)
/// 2. `GET /health`, then `version::protocol_problem` → `Error::Protocol`
/// 3. `POST /pair {force}`; a 404 (an agent from before pairing) →
///    `Error::Protocol(mac_too_old(health))`; other errors as they are (409 "in use", 401)
/// 4. `GET /info`
/// 5. save a fresh config of {host, port, token, clientId}: like Node, other keys
///    of the old file belong to the old pairing and are not kept
pub async fn pair(store: &ConfigStore, req: PairRequest) -> Result<PairOutcome> {
    // Node: `loadConfig()?.clientId || newClientId()`
    let client_id = store
        .load()
        .map(|c| c.client_id)
        .filter(|id| !id.is_empty())
        .unwrap_or_else(new_client_id);
    let cfg = Config::new(req.host.clone(), req.port, req.token, client_id);
    let client = Client::new(cfg.clone());
    let health = client.health().await?;
    if let Some(problem) = protocol_problem(&health) {
        return Err(Error::Protocol(problem));
    }
    let paired = match client.pair(req.force).await {
        Ok(p) => p,
        // Protocol 0 covers agents from before pairing, which have no /pair.
        Err(e) if e.status() == Some(404) => return Err(Error::Protocol(mac_too_old(&health))),
        Err(e) => return Err(e),
    };
    let info = client.info().await?;
    let file = store.save(&cfg)?;
    Ok(PairOutcome {
        host: req.host,
        agent_version: health.version.unwrap_or_else(|| "undefined".into()),
        // Node prints it only when truthy.
        previous: paired.previous.filter(|p| !p.is_empty()),
        info,
        file,
    })
}
