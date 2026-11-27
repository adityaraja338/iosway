//! Pairing this PC with a Mac, and keeping the pairing usable:
//! - `devbridge pair <mac-ip> <token>`: [`pair`], the shared-token path
//!   (`pairCmd` in cli.js), legacy in 0.7 and removed in 0.8
//! - `devbridge pair [<mac-ip>]` with a code: [`pair_with_code`]
//! - `devbridge unpair`: [`unpair`]
//! - every command: [`ensure_ready`] instead of `store.require()`

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::client::Client;
use crate::config::{new_client_id, Config, ConfigStore, TokenKind};
use crate::error::{Error, Result};
use crate::types::{Health, Info, RotateResponse};
use crate::version::{mac_too_old, protocol_problem, Features};

/// The `/health` checks of [`pair_with_code`] and [`ensure_ready`]. Windows
/// takes about 2 s to report a refused connection (it retries the SYN), so less
/// than that turns "the agent isn't running" into "the Mac is asleep".
pub const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);
/// How long [`ensure_ready`] looks for a moved Mac with discovery.
pub const FIND_TIMEOUT: Duration = Duration::from_secs(2);
/// An own token older than this is rotated by [`ensure_ready`] (Q12).
pub const ROTATE_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The JSON timeout of the calls [`ensure_ready`] and [`unpair`] make on the
/// way (rotation, `/info`, `DELETE /pair`): short, since every command waits.
const SIDE_CALL_TIMEOUT: Duration = Duration::from_secs(10);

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
/// Against a protocol-2 agent it then calls `POST /token/rotate` (the swap for
/// this PC's own token) and saves `tokenKind: pc`, `tokenIssuedAt`, `agentId`,
/// `macName` and `wake` too; the printed output stays the same. If the swap
/// fails, the shared token is saved as above and [`ensure_ready`] tries again
/// on the next command. Against a protocol-1 agent it saves as today. When the
/// Mac's id is known, `tunnel.json` is reset for it (`tunnel_files::reset_for`).
pub async fn pair(store: &ConfigStore, req: PairRequest) -> Result<PairOutcome> {
    // Node: `loadConfig()?.clientId || newClientId()`
    let client_id = saved_client_id(store);
    let mut cfg = Config::new(req.host.clone(), req.port, req.token, client_id);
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
    let own_tokens = Features::of(&health).own_tokens;
    if own_tokens {
        let rotated = client
            .clone()
            .with_json_timeout(SIDE_CALL_TIMEOUT)
            .rotate_token()
            .await;
        if let Ok(r) = rotated {
            apply_rotation(&mut cfg, &r, &health);
            cfg.wake = info.wake.clone();
        }
    }
    let file = store.save(&cfg)?;
    if let Some(id) = &cfg.agent_id {
        crate::tunnel_files::reset_for(store, id)?;
    }
    Ok(PairOutcome {
        host: req.host,
        agent_version: health.version.clone().unwrap_or_else(|| "undefined".into()),
        // Node prints it only when truthy.
        previous: paired.previous.filter(|p| !p.is_empty()),
        mac_name: own_tokens
            .then(|| non_empty(health.mac_name.as_deref()).or_else(|| cfg.mac_name.clone()))
            .flatten(),
        agent_id: own_tokens
            .then(|| non_empty(health.agent_id.as_deref()).or_else(|| cfg.agent_id.clone()))
            .flatten(),
        info,
        file,
    })
}

/// The saved `clientId`, else a new one.
fn saved_client_id(store: &ConfigStore) -> String {
    store
        .load()
        .map(|c| c.client_id)
        .filter(|id| !id.is_empty())
        .unwrap_or_else(new_client_id)
}

fn non_empty(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty()).map(str::to_string)
}

/// Puts a `POST /token/rotate` answer into the config: the new token,
/// `tokenKind: pc`, `tokenIssuedAt` (now, if the agent sent none), and the
/// Mac's id and name (from the answer, else `/health`, else as they were).
fn apply_rotation(cfg: &mut Config, r: &RotateResponse, health: &Health) {
    cfg.token = r.token.clone();
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(
        non_empty(Some(&r.issued_at)).unwrap_or_else(|| crate::time::iso_string(SystemTime::now())),
    );
    if let Some(id) = non_empty(Some(&r.agent_id)).or_else(|| non_empty(health.agent_id.as_deref()))
    {
        cfg.agent_id = Some(id);
    }
    if let Some(name) =
        non_empty(Some(&r.mac_name)).or_else(|| non_empty(health.mac_name.as_deref()))
    {
        cfg.mac_name = Some(name);
    }
}

/// "The Mac runs devbridge {v}, which pairs with a token. Update it on the Mac (curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash), or pair with: devbridge pair <mac-ip> <token> (devbridge-host token on the Mac prints it)."
pub fn pairs_with_a_token(version: &str) -> String {
    format!("The Mac runs devbridge {version}, which pairs with a token. Update it on the Mac (curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash), or pair with: devbridge pair <mac-ip> <token> (devbridge-host token on the Mac prints it).")
}

/// Pairs with a code:
/// 1. `Client::probe_health` (3 s), then `protocol_problem` → `Error::Protocol`;
///    a protocol-1 agent → `Error::Protocol(pairs_with_a_token(version))`
/// 2. `POST /pair/code {code, force}` with the saved `clientId` (or a new one).
///    Errors come back as `Error::Agent` with their `code` for the CLI to word:
///    `wrong-code` (`details()["attemptsLeft"]`), `pairing-locked`,
///    `pairing-closed`, `in-use` (`details()["by"]`); a 404 (no such route) is
///    `pairs_with_a_token` as for protocol 1
/// 3. `GET /info` with the new token (a failure here doesn't undo the
///    pairing: the info is left empty)
/// 4. save a config of {host, port, token, clientId, agentId, macName,
///    tokenKind: pc, tokenIssuedAt, wake}, and reset `tunnel.json` if the
///    agent id changed (`tunnel_files::reset_for`)
pub async fn pair_with_code(store: &ConfigStore, req: CodePairRequest) -> Result<PairOutcome> {
    let health = Client::probe_health(&req.host, req.port, HEALTH_TIMEOUT).await?;
    if let Some(problem) = protocol_problem(&health) {
        return Err(Error::Protocol(problem));
    }
    let version = health.version.clone().unwrap_or_else(|| "undefined".into());
    if !Features::of(&health).code_pairing {
        return Err(Error::Protocol(pairs_with_a_token(&version)));
    }
    let mut cfg = Config::new(req.host.clone(), req.port, "", saved_client_id(store));
    let paired = match Client::new(cfg.clone())
        .with_json_timeout(SIDE_CALL_TIMEOUT)
        .pair_code(&req.code, req.force)
        .await
    {
        Ok(p) => p,
        Err(e) if e.status() == Some(404) && e.code().is_none() => {
            return Err(Error::Protocol(pairs_with_a_token(&version)))
        }
        Err(e) => return Err(e),
    };
    cfg.token = paired.token.clone();
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(crate::time::iso_string(SystemTime::now()));
    cfg.agent_id =
        non_empty(Some(&paired.agent_id)).or_else(|| non_empty(health.agent_id.as_deref()));
    cfg.mac_name =
        non_empty(Some(&paired.mac_name)).or_else(|| non_empty(health.mac_name.as_deref()));
    let info = Client::new(cfg.clone())
        .with_json_timeout(SIDE_CALL_TIMEOUT)
        .info()
        .await
        .unwrap_or_default();
    cfg.wake = info.wake.clone();
    let file = store.save(&cfg)?;
    if let Some(id) = &cfg.agent_id {
        crate::tunnel_files::reset_for(store, id)?;
    }
    Ok(PairOutcome {
        host: req.host,
        agent_version: version,
        previous: paired.previous.filter(|p| !p.is_empty()),
        info,
        file,
        mac_name: cfg.mac_name.clone(),
        agent_id: cfg.agent_id.clone(),
    })
}

/// What [`unpair`] did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unpaired {
    /// config.json `macName`, else the host.
    pub mac_name: String,
    /// True when the Mac answered `DELETE /pair`, or answered 401 because it had
    /// already forgotten this PC: "Unpaired from {mac_name}. Run
    /// devbridge pair to pair again." False when it couldn't be reached and only
    /// this PC forgot it: "Forgot {mac_name} on this PC; the Mac still lists it
    /// (devbridge-host unpair on the Mac removes it)."
    pub mac_forgot: bool,
}

/// `devbridge unpair`: `DELETE /pair` (a 401 counts as done: the Mac already
/// forgot this PC; any other failure, such as an unreachable Mac or a 404 from
/// a 0.6 agent, is not an error, see
/// [`Unpaired::mac_forgot`]), then saves config.json without `host`, `token`
/// and the Mac's keys, keeping `clientId` (and keys this client doesn't know).
/// A `tunnel.json` that exists is cleared and marked `stop`, so a running
/// helper exits. `Error::NotPaired` when there is no pairing.
pub async fn unpair(store: &ConfigStore) -> Result<Unpaired> {
    let cfg = store.require()?;
    let mac_name = non_empty(cfg.mac_name.as_deref()).unwrap_or_else(|| cfg.host.clone());
    // A 401 means the Mac doesn't know this token any more: it already forgot
    // this PC (unpaired on the Mac, or the shared token was revoked).
    let mac_forgot = match Client::new(cfg.clone())
        .with_json_timeout(SIDE_CALL_TIMEOUT)
        .unpair_self()
        .await
    {
        Ok(_) => true,
        Err(e) => e.status() == Some(401),
    };
    let mut left = cfg;
    left.host = String::new();
    left.token = String::new();
    left.agent_id = None;
    left.mac_name = None;
    left.token_kind = None;
    left.token_issued_at = None;
    left.wake = None;
    store.save(&left)?;
    if crate::tunnel_files::tunnel_file(store).exists() {
        let file = crate::tunnel_files::TunnelFile {
            agent_id: None,
            ports: Vec::new(),
            stop: true,
        };
        crate::tunnel_files::save(store, &file)?;
    }
    Ok(Unpaired {
        mac_name,
        mac_forgot,
    })
}

/// Something [`ensure_ready`] did on the way, which the CLI prints dim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Note {
    /// "  The Mac moved to {to}; saved." `from` and `to` are `host:port`.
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
/// 2. `/health` (3 s)
/// 3. if it failed (including ECONNREFUSED, or answered with another
///    `agentId`) and `agent_id` is set: `discovery::find` (2 s); a Mac at a
///    new address is saved (`Note::Moved`) and step 2 is retried
/// 4. if still unreachable (timeout, EHOSTUNREACH or ENETUNREACH, not
///    ECONNREFUSED) and `wake` is set: `Note::Waking`, `wake::send`, then
///    `wake::wait_awake` (30 s), and step 2 again
/// 5. a `/health` with a protocol this PC can't work with is
///    `Error::Protocol` (`protocol_problem`)
/// 6. against protocol 2 or more: `rotate_token` when `token_kind != Pc`
///    (`Note::OwnToken`), or silently when `token_issued_at` is over 30 days
///    old (or missing); `agentId` and `macName` filled in from `/health` when
///    missing, and `wake` from `/info` after a rotation or when those were
///    missing. A failed rotation or `/info` is left for the next command.
/// 7. the config (as saved)
///
/// An unreachable Mac is not an error here: the command's own request then
/// fails with the usual message.
pub async fn ensure_ready(store: &ConfigStore, mut on_note: impl FnMut(Note)) -> Result<Config> {
    let mut cfg = store.require()?;
    let mut health = health_of(&cfg).await;

    // Whether the Mac might be elsewhere: any error (including ECONNREFUSED,
    // since the old address may now belong to another device) or a different
    // agentId, when we have an agent_id to look for.
    let other_mac = |h: &Result<Health>, cfg: &Config| match (h, &cfg.agent_id) {
        (Err(_), Some(_)) => true,
        (Ok(h), Some(want)) => h.agent_id.as_ref().is_some_and(|id| id != want),
        _ => false,
    };
    if other_mac(&health, &cfg) {
        let want = cfg.agent_id.clone().unwrap_or_default();
        if let Ok(Some(found)) = crate::discovery::find(&want, FIND_TIMEOUT).await {
            let to = found.host.to_string();
            if to != cfg.host || found.port != cfg.port {
                let from = format!("{}:{}", cfg.host, cfg.port);
                cfg.host = to;
                cfg.port = found.port;
                store.save(&cfg)?;
                let to = format!("{}:{}", cfg.host, cfg.port);
                on_note(Note::Moved { from, to });
                health = health_of(&cfg).await;
            }
        }
    }

    if let (Err(e), Some(wake)) = (&health, cfg.wake.clone()) {
        if is_asleep_error(e) {
            on_note(Note::Waking);
            let _ = crate::wake::send(&wake).await;
            if crate::wake::wait_awake(&cfg, crate::wake::WAIT).await {
                health = health_of(&cfg).await;
            }
        }
    }

    let Ok(health) = health else {
        return Ok(cfg);
    };
    if let Some(problem) = protocol_problem(&health) {
        return Err(Error::Protocol(problem));
    }
    if !Features::of(&health).own_tokens {
        return Ok(cfg);
    }

    let mut changed = false;
    let missing_ids = cfg.agent_id.is_none() || cfg.mac_name.is_none();
    let client = Client::new(cfg.clone()).with_json_timeout(SIDE_CALL_TIMEOUT);
    let swap = cfg.token_kind != Some(TokenKind::Pc);
    let rotate = swap || rotation_due(cfg.token_issued_at.as_deref(), SystemTime::now());
    let mut rotated = false;
    if rotate {
        // Only one devbridge process on this PC rotates at a time (a second
        // terminal, the tunnel helper). Without that, two would both rotate and
        // the one that saved last could keep a token the Mac only accepts for the
        // grace period, or not at all.
        if let Some(_lock) = RotateLock::take(store).await {
            match store.load() {
                // Another process rotated while this one waited: use its token.
                Some(latest) if latest.token != cfg.token => {
                    cfg.token = latest.token;
                    cfg.token_kind = latest.token_kind;
                    cfg.token_issued_at = latest.token_issued_at;
                    if cfg.wake.is_none() {
                        cfg.wake = latest.wake;
                    }
                }
                _ => {
                    if let Ok(r) = client.rotate_token().await {
                        if !r.token.is_empty() {
                            apply_rotation(&mut cfg, &r, &health);
                            changed = true;
                            rotated = true;
                            if swap {
                                on_note(Note::OwnToken);
                            }
                        }
                    }
                }
            }
            // Saved while the lock is held, so the next process reads the new token.
            if changed {
                store.save(&cfg)?;
            }
        }
    }
    if cfg.agent_id.is_none() {
        cfg.agent_id = non_empty(health.agent_id.as_deref());
        changed |= cfg.agent_id.is_some();
    }
    if cfg.mac_name.is_none() {
        cfg.mac_name = non_empty(health.mac_name.as_deref());
        changed |= cfg.mac_name.is_some();
    }
    if (rotated || missing_ids) && cfg.wake.is_none() {
        let client = Client::new(cfg.clone()).with_json_timeout(SIDE_CALL_TIMEOUT);
        if let Ok(Some(wake)) = client.info().await.map(|i| i.wake) {
            cfg.wake = Some(wake);
            changed = true;
        }
    }
    if changed {
        store.save(&cfg)?;
    }
    Ok(cfg)
}

/// `GET /health` with [`HEALTH_TIMEOUT`].
/// `<config dir>/rotate.lock`, held while a process rotates and saves its token.
/// Made with `create_new`; one older than [`RotateLock::STALE`] is left from a
/// process that died and is taken over. Removed on drop.
struct RotateLock(PathBuf);

impl RotateLock {
    const STALE: Duration = Duration::from_secs(30);
    const WAIT: Duration = Duration::from_secs(5);

    /// The lock, or None when another process held it for longer than
    /// [`RotateLock::WAIT`] (the rotation is then left for the next command).
    async fn take(store: &ConfigStore) -> Option<RotateLock> {
        let path = store.dir().join("rotate.lock");
        let end = std::time::Instant::now() + Self::WAIT;
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Some(RotateLock(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .map(|t| t.elapsed().unwrap_or_default() > Self::STALE)
                        .unwrap_or(false);
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if std::time::Instant::now() >= end {
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(_) => return None,
            }
        }
    }
}

impl Drop for RotateLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn health_of(cfg: &Config) -> Result<Health> {
    Client::new(cfg.clone())
        .with_json_timeout(HEALTH_TIMEOUT)
        .health()
        .await
}

/// Whether a failed `/health` looks like a sleeping (or absent) Mac rather
/// than one that answered: a timeout, EHOSTUNREACH or ENETUNREACH. A refused
/// connection means the Mac is up and the agent isn't, so no Wake-on-LAN.
fn is_asleep_error(e: &Error) -> bool {
    use std::io::ErrorKind;
    match e {
        Error::Unreachable { code, .. } => *code != "ECONNREFUSED",
        Error::Timeout { .. } => true,
        Error::Io(io) => matches!(
            io.kind(),
            ErrorKind::TimedOut | ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable
        ),
        _ => false,
    }
}

/// Whether a token issued at `issued_at` (ISO time) is due for rotation at
/// `now`: more than [`ROTATE_AFTER`] old, or the time is missing or unreadable.
pub fn rotation_due(issued_at: Option<&str>, now: SystemTime) -> bool {
    let Some(issued) = issued_at.and_then(parse_iso_ms) else {
        return true;
    };
    let now_ms = match now.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(_) => return false,
    };
    now_ms - issued > ROTATE_AFTER.as_millis() as i64
}

/// Milliseconds since 1970 of an ISO time as JS writes it
/// (`YYYY-MM-DDTHH:MM:SS[.sss]Z`, or with a `±HH:MM` offset). None if malformed.
fn parse_iso_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once('T')?;
    let mut d = date.splitn(3, '-');
    let y: i64 = d.next()?.parse().ok()?;
    let m: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let (time, offset_min) = if let Some(t) = rest.strip_suffix('Z') {
        (t, 0)
    } else {
        let at = rest.rfind(['+', '-'])?;
        let (t, off) = rest.split_at(at);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let (oh, om) = off[1..].split_once(':')?;
        (
            t,
            sign * (oh.parse::<i64>().ok()? * 60 + om.parse::<i64>().ok()?),
        )
    };
    let mut t = time.splitn(3, ':');
    let hh: i64 = t.next()?.parse().ok()?;
    let mm: i64 = t.next()?.parse().ok()?;
    let sec = t.next()?;
    let (ss, frac) = sec.split_once('.').unwrap_or((sec, ""));
    let ss: i64 = ss.parse().ok()?;
    let ms: i64 = if frac.is_empty() {
        0
    } else {
        let digits: String = frac.chars().take(3).collect();
        if !frac.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        format!("{digits:0<3}").parse().ok()?
    };
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let days = days_from_civil(y, m, day);
    Some(((days * 86_400 + hh * 3600 + mm * 60 + ss) - offset_min * 60) * 1000 + ms)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_lines() {
        let moved = Note::Moved {
            from: "192.168.1.20:7878".into(),
            to: "192.168.1.40:7878".into(),
        };
        assert_eq!(
            moved.message(),
            "  The Mac moved to 192.168.1.40:7878; saved."
        );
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

    #[test]
    fn iso_times_parse_like_js() {
        let at = |ms: u64| UNIX_EPOCH + Duration::from_millis(ms);
        for ms in [0, 951_782_400_000, 1_700_000_000_123, 1_709_251_199_999] {
            let iso = crate::time::iso_string(at(ms));
            assert_eq!(parse_iso_ms(&iso), Some(ms as i64), "{iso}");
        }
        assert_eq!(
            parse_iso_ms("2023-11-14T22:13:20Z"),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_iso_ms("2023-11-14T23:13:20.5+01:00"),
            Some(1_700_000_000_500)
        );
        for bad in [
            "",
            "yesterday",
            "2023-13-01T00:00:00Z",
            "2023-11-14",
            "2023-11-14T22:13Z",
        ] {
            assert_eq!(parse_iso_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn rotation_is_due_after_30_days() {
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let ago = |days: u64| crate::time::iso_string(now - Duration::from_secs(days * 86_400));
        assert!(!rotation_due(Some(&ago(1)), now));
        assert!(!rotation_due(Some(&ago(30)), now));
        assert!(rotation_due(Some(&ago(31)), now));
        assert!(rotation_due(None, now));
        assert!(rotation_due(Some("garbage"), now));
    }

    #[test]
    fn which_failures_wake_the_mac() {
        let unreachable = |code| Error::Unreachable {
            host: "h".into(),
            port: 1,
            code,
        };
        assert!(is_asleep_error(&unreachable("ETIMEDOUT")));
        assert!(is_asleep_error(&unreachable("EHOSTUNREACH")));
        assert!(!is_asleep_error(&unreachable("ECONNREFUSED")));
        assert!(is_asleep_error(&Error::Timeout {
            host: "h".into(),
            port: 1
        }));
        assert!(is_asleep_error(&Error::Io(
            std::io::ErrorKind::NetworkUnreachable.into()
        )));
        assert!(!is_asleep_error(&Error::agent(500, None, vec![], None)));
    }
}
