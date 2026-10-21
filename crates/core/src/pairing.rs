//! Pairing this PC with a Mac, and keeping the pairing usable:
//! - `devbridge pair <mac-ip> <token>`: [`pair`], the shared-token path
//!   (`pairCmd` in cli.js), legacy in 0.7 and removed in 0.8
//! - `devbridge pair [<mac-ip>]` with a code: [`pair_with_code`]
//! - `devbridge unpair`: [`unpair`]
//! - every command: [`ensure_ready`] instead of `store.require()`

use std::path::PathBuf;

use serde::Serialize;

use crate::client::Client;
use crate::config::{new_client_id, Config, ConfigStore};
use crate::error::{Error, Result};
use crate::types::Info;
use crate::version::{mac_too_old, protocol_problem};

/// What the user gave `pair <ip> <token>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairRequest {
    pub host: String,
    /// `--port`, else `DEFAULT_PORT`.
    pub port: u16,
    pub token: String,
    /// `--force`: take the Mac over even if another PC is using it.
    pub force: bool,
}

/// What the user gave `pair` with a code: the Mac picked from discovery (or
/// `pair <ip>`), and the code typed at the prompt or given with `--code`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodePairRequest {
    pub host: String,
    /// The discovered SRV port, `--port`, or `DEFAULT_PORT`.
    pub port: u16,
    /// As typed: "482913", "482 913" and "482-913" all work (the agent strips
    /// spaces and dashes).
    pub code: String,
    /// Take the Mac over even if another PC is connected (after the user
    /// answered y to "in use", or `--force`).
    pub force: bool,
}

/// A successful pairing. The CLI prints:
/// - green "Paired with {host} (agent {agent_version})." for the shared-token
///   path, or "Paired with {mac_name} at {host} (agent {agent_version})." for a code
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
    /// The Mac's name, from a protocol-2 agent (None from a 0.6 agent).
    pub mac_name: Option<String>,
    /// The Mac's agent id, from a protocol-2 agent (None from a 0.6 agent).
    pub agent_id: Option<String>,
}

/// Pairs with the shared token, in Node's order, with the 120 s JSON timeout:
/// 1. a config of host, port, token and the saved `clientId` (or a new one)
/// 2. `GET /health`, then `version::protocol_problem` → `Error::Protocol`
/// 3. `POST /pair {force}`; a 404 (an agent from before pairing) →
///    `Error::Protocol(mac_too_old(health))`; other errors as they are (409 "in use", 401)
/// 4. `GET /info`
/// 5. save a fresh config of {host, port, token, clientId}: like Node, other keys
///    of the old file belong to the old pairing and are not kept
///
/// M3 (W4): against a protocol-2 agent it then calls `rotate_token` and saves
/// `tokenKind: pc`, `tokenIssuedAt`, `agentId`, `macName` and `wake` too; the
/// printed output stays the same. Against a protocol-1 agent it saves as today.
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
        // Agents from before pairing have no /pair.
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
        mac_name: None,
        agent_id: None,
    })
}

/// "The Mac runs devbridge {v}, which pairs with a token. Update it on the Mac (brew upgrade devbridge-agent && brew services restart devbridge-agent), or pair with: devbridge pair <mac-ip> <token> (devbridge-agent token on the Mac prints it)."
pub fn pairs_with_a_token(version: &str) -> String {
    format!("The Mac runs devbridge {version}, which pairs with a token. Update it on the Mac (brew upgrade devbridge-agent && brew services restart devbridge-agent), or pair with: devbridge pair <mac-ip> <token> (devbridge-agent token on the Mac prints it).")
}

/// Pairs with a code:
/// 1. `Client::probe_health` (1.5 s), then `protocol_problem` → `Error::Protocol`;
///    a protocol-1 agent → `Error::Protocol(pairs_with_a_token(version))`
/// 2. `POST /pair/code {code, force}` with the saved `clientId` (or a new one).
///    Errors come back as `Error::Agent` with their `code` for the CLI to word:
///    `wrong-code` (`details()["attemptsLeft"]`), `pairing-locked`,
///    `pairing-closed`, `in-use` (`details()["by"]`)
/// 3. `GET /info` with the new token
/// 4. save a config of {host, port, token, clientId, agentId, macName,
///    tokenKind: pc, tokenIssuedAt, wake}, and reset `tunnel.json` if the
///    agent id changed (`tunnel_files::reset_for`)
pub async fn pair_with_code(store: &ConfigStore, req: CodePairRequest) -> Result<PairOutcome> {
    let _ = (store, req);
    todo!("W4")
}

/// What [`unpair`] did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unpaired {
    /// config.json `macName`, else the host.
    pub mac_name: String,
    /// True when the Mac answered `DELETE /pair`: "Unpaired from {mac_name}. Run
    /// devbridge pair to pair again." False when it couldn't be reached and only
    /// this PC forgot it: "Forgot {mac_name} on this PC; the Mac still lists it
    /// (devbridge-agent unpair on the Mac removes it)."
    pub mac_forgot: bool,
}

/// `devbridge unpair`: `DELETE /pair` (an unreachable Mac or a 401 is not an
/// error, see [`Unpaired::mac_forgot`]), then saves config.json without `host`,
/// `token` and the Mac's keys, keeping `clientId`. `Error::NotPaired` when there
/// is no pairing.
pub async fn unpair(store: &ConfigStore) -> Result<Unpaired> {
    let _ = store;
    todo!("W4")
}

/// Something [`ensure_ready`] did on the way, which the CLI prints dim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Note {
    /// "  The Mac moved to {to}; saved."
    Moved { from: String, to: String },
    /// "  The Mac isn't answering; sending Wake-on-LAN…"
    Waking,
    /// "  This PC now has its own token for the Mac."
    OwnToken,
}

impl Note {
    /// The line the CLI prints (dim), with its two leading spaces.
    pub fn message(&self) -> String {
        match self {
            Note::Moved { to, .. } => format!("  The Mac moved to {to}; saved."),
            Note::Waking => "  The Mac isn't answering; sending Wake-on-LAN…".to_string(),
            Note::OwnToken => "  This PC now has its own token for the Mac.".to_string(),
        }
    }
}

/// What every command calls instead of `store.require()`:
/// 1. `store.require()`
/// 2. `/health` (1.5 s)
/// 3. if unreachable and `agent_id` is set: `discovery::find` (2 s); a Mac at a
///    new address is saved (`Note::Moved`) and step 2 is retried
/// 4. if still unreachable (timeout, EHOSTUNREACH or ENETUNREACH, not
///    ECONNREFUSED) and `wake` is set: `Note::Waking`, `wake::send`, then
///    `wake::wait_awake` (30 s)
/// 5. against protocol 2 or more: `rotate_token` when `token_kind != Pc`
///    (`Note::OwnToken`), or silently when `token_issued_at` is over 30 days
///    old; and `wake`, `agentId`, `macName` refreshed from `/info` when missing
/// 6. the config (as saved)
///
/// An unreachable Mac is not an error here: the command's own request then
/// fails with the usual message.
pub async fn ensure_ready(store: &ConfigStore, on_note: impl FnMut(Note)) -> Result<Config> {
    let _ = (store, on_note);
    todo!("W4")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_lines() {
        let moved = Note::Moved {
            from: "192.168.1.20".into(),
            to: "192.168.1.40".into(),
        };
        assert_eq!(moved.message(), "  The Mac moved to 192.168.1.40; saved.");
        assert_eq!(
            Note::Waking.message(),
            "  The Mac isn't answering; sending Wake-on-LAN…"
        );
        assert_eq!(
            Note::OwnToken.message(),
            "  This PC now has its own token for the Mac."
        );
        assert!(pairs_with_a_token("0.6.2")
            .starts_with("The Mac runs devbridge 0.6.2, which pairs with a token."));
    }
}
