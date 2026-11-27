//! `devbridge pair` (docs/plans/m3-connect.md section 5):
//! - `pair`: finds the Macs on this network (Bonjour), then asks for the code
//!   that `devbridge-host pair` shows on the Mac
//! - `pair <mac-ip>`: the same without discovery
//! - `pair <mac-ip> <token>`: the shared-token path of 0.6 (`pairCmd`), with the
//!   same output; the core then swaps to an own token on a protocol-2 agent
//! - `pair --force` with no address while paired: takes the Mac over with this
//!   PC's own token, no code needed
//!
//! Options: `--port <p>`, `--code <digits>` (required without a terminal),
//! `--force`.

use std::io::IsTerminal;
use std::time::Duration;

use devbridge_core::config::ConfigStore;
use devbridge_core::discovery::{self, FoundMac};
use devbridge_core::doctor::js_number;
use devbridge_core::pairing::{
    self, pairs_with_a_token, CodePairRequest, PairOutcome, PairRequest,
};
use devbridge_core::types::Info;
use devbridge_core::version::{mac_too_old, protocol_problem, Features};
use devbridge_core::{Client, Config, Error, Result, DEFAULT_PORT};

use crate::args::{self, flag, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("port"), value("code"), flag("force")];

const USAGE: &str = "Usage: devbridge pair [<mac-ip>] [--code <digits>] [--port 7878] [--force], or devbridge pair <mac-ip> <token>";

const NO_TERMINAL: &str = "There's no terminal to type the code in. Give it with --code: devbridge pair [<mac-ip>] --code <digits>";

const SEVERAL: &str = "There are several Macs and no terminal to pick one in. Give its address: devbridge pair <mac-ip> --code <digits>";

const LOCKED: &str = "Too many wrong codes, so the Mac closed pairing. Run devbridge-host pair on the Mac for a new code.";

const CLOSED: &str =
    "Pairing isn't open on the Mac (a code lasts 2 minutes). Run devbridge-host pair on the Mac.";

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Plan {
    /// `pair <ip> <token>`
    Token(PairRequest),
    /// `pair [<ip>]` with a code; `host` None means discovery.
    Code {
        host: Option<String>,
        port: u16,
        code: Option<String>,
        force: bool,
    },
}

fn plan(args: &[String]) -> Result<Plan> {
    let p = args::parse(args, SPEC, true)?;
    // Node: `if (!host || !token)`, so empty strings count as missing.
    let host = p.positionals.first().filter(|s| !s.is_empty()).cloned();
    let token = p.positionals.get(1).filter(|s| !s.is_empty()).cloned();
    if p.positionals.len() > 2 || (p.positionals.len() == 2 && (host.is_none() || token.is_none()))
    {
        return Err(Error::Usage(USAGE.into()));
    }
    let port = super::port_arg(p.value("port"), "port", DEFAULT_PORT)?;
    let force = p.flag("force");
    if let (Some(host), Some(token)) = (&host, token) {
        if p.value("code").is_some() {
            return Err(Error::Usage(USAGE.into()));
        }
        return Ok(Plan::Token(PairRequest {
            host: host.clone(),
            port,
            token,
            force,
        }));
    }
    if p.positionals.len() == 1 && host.is_none() {
        return Err(Error::Usage(USAGE.into()));
    }
    let code = match p.value("code") {
        None => None,
        Some(c) => Some(clean_code(c).ok_or_else(|| {
            Error::Usage(format!(
                "\"{c}\" isn't a pairing code. Use the 6 digits devbridge-host pair shows on the Mac."
            ))
        })?),
    };
    Ok(Plan::Code {
        host,
        port,
        code,
        force,
    })
}

/// A code as typed ("482913", "482 913", "482-913") as its 6 digits; None
/// for anything else.
fn clean_code(s: &str) -> Option<String> {
    let digits: String = s
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

pub async fn run(args: Vec<String>) -> Result<i32> {
    let store = ConfigStore::from_env();
    match plan(&args)? {
        Plan::Token(req) => {
            let outcome = pairing::pair(&store, req).await?;
            print(&outcome, false);
            Ok(0)
        }
        Plan::Code {
            host,
            port,
            code,
            force,
        } => {
            if host.is_none() && force && code.is_none() {
                if let Some(cfg) = paired(&store) {
                    return take_over(&store, cfg).await;
                }
            }
            if code.is_none() && !std::io::stdin().is_terminal() {
                return Err(Error::Usage(NO_TERMINAL.into()));
            }
            let (host, port) = match host {
                Some(h) => {
                    check_mac(&h, port).await?;
                    (h, port)
                }
                None => match pick_mac(&store).await? {
                    Some(found) => (found.host.to_string(), found.port),
                    None => return Ok(1),
                },
            };
            with_code(&store, host, port, code, force).await
        }
    }
}

/// The saved pairing, if there is one.
fn paired(store: &ConfigStore) -> Option<Config> {
    store
        .load()
        .filter(|c| !c.host.is_empty() && !c.token.is_empty())
}

/// `pair <ip>`: the Mac answers and can pair with a code.
async fn check_mac(host: &str, port: u16) -> Result<()> {
    let health = Client::probe_health(host, port, pairing::HEALTH_TIMEOUT).await?;
    if let Some(problem) = protocol_problem(&health) {
        return Err(Error::Protocol(problem));
    }
    if !Features::of(&health).code_pairing {
        let v = health.version.as_deref().unwrap_or("undefined");
        return Err(Error::Protocol(pairs_with_a_token(v)));
    }
    Ok(())
}

/// What `pair` says when Bonjour finds no Mac: most often the host isn't
/// installed yet, so the first thing it offers is the one-line install. On a
/// Mac client, macOS's Local Network privacy can also hide every Mac (the first
/// run asks, and finds nothing while it asks).
fn no_host_found_lines(macos: bool) -> Vec<String> {
    let mut lines: Vec<String> = [
        "✗ No Mac found on this network.",
        "  On the Mac, install devbridge-host with one line:",
        "    curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash",
        "  Already installed? Check it runs (devbridge-host status) and that both machines are on the same network.",
        "  Or pair by address: devbridge pair <mac-ip>",
    ]
    .map(String::from)
    .to_vec();
    if macos {
        lines.push("  On this Mac, allow your terminal in System Settings › Privacy & Security › Local Network, then run devbridge pair again.".into());
    }
    lines
}

/// Discovery, then the Mac to pair with: the one found, or the user's pick.
/// None (after saying why) when there's none to pair with.
async fn pick_mac(store: &ConfigStore) -> Result<Option<FoundMac>> {
    println!("Looking for Macs on this network…");
    let mut found = discovery::browse(discovery::DEFAULT_TIMEOUT).await?;
    if found.is_empty() {
        let lines = no_host_found_lines(cfg!(target_os = "macos"));
        eprintln!("{}", out::red(&lines[0]));
        for line in &lines[1..] {
            eprintln!("{}", out::dim(line));
        }
        return Ok(None);
    }
    let mac = if found.len() == 1 {
        let mac = found.remove(0);
        println!("Found {} ({}).", mac.name, mac.host);
        mac
    } else {
        let mine = store.load().and_then(|c| c.agent_id);
        for line in list_lines(&found, mine.as_deref()) {
            println!("{line}");
        }
        if !std::io::stdin().is_terminal() {
            return Err(Error::Usage(SEVERAL.into()));
        }
        let question = format!("Which Mac? [1-{}]: ", found.len());
        loop {
            let Some(answer) = tokio::task::block_in_place(|| out::prompt(&question)) else {
                return Ok(None);
            };
            match answer.parse::<usize>() {
                Ok(n) if (1..=found.len()).contains(&n) => break found.remove(n - 1),
                _ => {}
            }
        }
    };
    if mac.protocol < 2 {
        return Err(Error::Protocol(pairs_with_a_token(&mac.version)));
    }
    Ok(Some(mac))
}

/// "  1) <macName>  <ip>  (paired)", the names padded to line up.
fn list_lines(found: &[FoundMac], mine: Option<&str>) -> Vec<String> {
    let w = found
        .iter()
        .map(|m| out::utf16_len(&m.name))
        .max()
        .unwrap_or(0);
    found
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let line = format!("  {}) {}  {}", i + 1, out::pad_end(&m.name, w), m.host);
            if mine == Some(m.agent_id.as_str()) {
                format!("{line}  {}", out::dim("(paired)"))
            } else {
                line
            }
        })
        .collect()
}

/// Asks for the code until it's 6 digits. None at the end of input.
fn ask_code() -> Option<String> {
    loop {
        let typed = out::prompt("Code: ")?;
        if let Some(code) = clean_code(&typed) {
            return Some(code);
        }
        println!(
            "{}",
            out::dim("  Type the 6 digits devbridge-host pair shows on the Mac.")
        );
    }
}

/// "✗ That code is wrong. {n} tries left."
fn wrong_code(left: u64) -> String {
    let tries = if left == 1 { "try" } else { "tries" };
    format!("That code is wrong. {left} {tries} left.")
}

/// Pairs with a code: asks for it (unless given), retries a wrong code on a
/// terminal, and asks before taking over a Mac that's in use.
async fn with_code(
    store: &ConfigStore,
    host: String,
    port: u16,
    given: Option<String>,
    mut force: bool,
) -> Result<i32> {
    let interactive = given.is_none();
    let mut next = given;
    if interactive {
        println!("On the Mac, run devbridge-host pair and type the code it shows.");
    }
    loop {
        let code = match next.take() {
            Some(c) => c,
            None => match tokio::task::block_in_place(ask_code) {
                Some(c) => c,
                None => return Ok(1),
            },
        };
        let req = CodePairRequest {
            host: host.clone(),
            port,
            code: code.clone(),
            force,
        };
        let err = match pairing::pair_with_code(store, req).await {
            Ok(outcome) => {
                print(&outcome, true);
                return Ok(0);
            }
            Err(e) => e,
        };
        match err.code() {
            Some("wrong-code") => {
                let left = err.details()["attemptsLeft"].as_u64().unwrap_or(0);
                if !interactive {
                    return Err(Error::Other(wrong_code(left)));
                }
                println!("{}", out::red(format!("✗ {}", wrong_code(left))));
            }
            Some("pairing-locked") => return Err(Error::Other(LOCKED.into())),
            Some("pairing-closed") => return Err(Error::Other(CLOSED.into())),
            Some("in-use") if !force => {
                let by = err.details()["by"]
                    .as_str()
                    .unwrap_or("another PC")
                    .to_string();
                let question = format!("The Mac is in use by {by} right now. Take it over? [y/N] ");
                if !std::io::stdin().is_terminal() {
                    return Err(Error::Other(format!(
                        "The Mac is in use by {by} right now. Run again with --force to take it over."
                    )));
                }
                match tokio::task::block_in_place(|| out::prompt(&question)) {
                    Some(a) if a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("yes") => {
                        // The code isn't used up by an in-use answer.
                        force = true;
                        next = Some(code);
                    }
                    _ => return Ok(1),
                }
            }
            _ => return Err(err),
        }
    }
}

/// `pair --force` while paired: `POST /pair {force: true}` with this PC's
/// token, then the usual checks of every command (the shared-token swap).
async fn take_over(store: &ConfigStore, cfg: Config) -> Result<i32> {
    let client = Client::new(cfg.clone());
    let health = client.health().await?;
    if let Some(problem) = protocol_problem(&health) {
        return Err(Error::Protocol(problem));
    }
    let paired = match client.pair(true).await {
        Ok(p) => p,
        Err(e) if e.status() == Some(404) => return Err(Error::Protocol(mac_too_old(&health))),
        Err(e) => return Err(e),
    };
    let cfg = super::ready(store).await?;
    let info = Client::new(cfg.clone())
        .with_json_timeout(Duration::from_secs(10))
        .info()
        .await
        .unwrap_or_default();
    let outcome = PairOutcome {
        host: cfg.host.clone(),
        agent_version: health.version.clone().unwrap_or_else(|| "undefined".into()),
        previous: paired.previous.filter(|p| !p.is_empty()),
        info,
        file: store.file(),
        mac_name: cfg.mac_name.clone(),
        agent_id: cfg.agent_id.clone(),
    };
    // Nothing new was saved, so no "Saved to" line.
    for line in outcome_lines(&outcome, true).into_iter().take(3) {
        if !line.is_empty() {
            println!("{line}");
        }
    }
    Ok(0)
}

fn print(o: &PairOutcome, named: bool) {
    for line in outcome_lines(o, named) {
        if !line.is_empty() {
            println!("{line}");
        }
    }
}

/// The success lines: "Paired with …", the "previous" line (empty without
/// one), the Mac line and "Saved to …". `named`: "Paired with {macName} at
/// {host}" when the Mac's name is known (a code pairing or a takeover); the
/// shared-token path prints "Paired with {host}" as 0.6 did.
fn outcome_lines(o: &PairOutcome, named: bool) -> [String; 4] {
    let head = match &o.mac_name {
        Some(name) if named && !name.is_empty() => format!(
            "Paired with {name} at {} (agent {}).",
            o.host, o.agent_version
        ),
        _ => format!("Paired with {} (agent {}).", o.host, o.agent_version),
    };
    let previous = o.previous.as_ref().map_or(String::new(), |prev| {
        out::yellow(format!(
            "  The Mac was paired with {prev}, which is now disconnected."
        ))
    });
    [
        out::green(head),
        previous,
        mac_line(&o.info),
        out::dim(format!("  Saved to {}", o.file.display())),
    ]
}

/// "  macOS {macos}, {xcode || 'Xcode not found'}, {memoryGB} GB RAM"
fn mac_line(info: &Info) -> String {
    let xcode = info
        .xcode
        .as_deref()
        .filter(|x| !x.is_empty())
        .unwrap_or("Xcode not found");
    format!(
        "  macOS {}, {xcode}, {} GB RAM",
        out::js_opt(&info.macos),
        js_number(info.memory_gb)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_of(args: &[&str]) -> Result<Plan> {
        plan(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn no_host_found_points_at_the_host_installer() {
        assert_eq!(
            no_host_found_lines(false),
            vec![
                "✗ No Mac found on this network.",
                "  On the Mac, install devbridge-host with one line:",
                "    curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash",
                "  Already installed? Check it runs (devbridge-host status) and that both machines are on the same network.",
                "  Or pair by address: devbridge pair <mac-ip>",
            ]
        );
        let mac = no_host_found_lines(true);
        assert_eq!(mac.len(), 6);
        assert!(mac[5].contains("Privacy & Security › Local Network"));
    }

    #[test]
    fn the_token_path() {
        let r = plan_of(&["10.0.0.5", "tok", "--force"]).unwrap();
        assert_eq!(
            r,
            Plan::Token(PairRequest {
                host: "10.0.0.5".into(),
                port: 7878,
                token: "tok".into(),
                force: true,
            })
        );
        let Plan::Token(r) = plan_of(&["--port", "9000", "h", "t"]).unwrap() else {
            panic!()
        };
        assert_eq!((r.port, r.force), (9000, false));
        for bad in [&["h", ""][..], &["", "t"], &[""], &["a", "b", "c"]] {
            assert_eq!(plan_of(bad).unwrap_err().to_string(), USAGE, "{bad:?}");
        }
        assert!(matches!(
            plan_of(&["h", "t", "--code", "123456"]),
            Err(Error::Usage(_))
        ));
        assert!(matches!(plan_of(&["h", "t", "--x"]), Err(Error::Usage(_))));
    }

    #[test]
    fn the_code_path() {
        assert_eq!(
            plan_of(&[]).unwrap(),
            Plan::Code {
                host: None,
                port: 7878,
                code: None,
                force: false
            }
        );
        assert_eq!(
            plan_of(&[
                "192.168.1.20",
                "--code",
                "482 913",
                "--force",
                "--port",
                "1"
            ])
            .unwrap(),
            Plan::Code {
                host: Some("192.168.1.20".into()),
                port: 1,
                code: Some("482913".into()),
                force: true
            }
        );
        assert_eq!(
            plan_of(&["--code", "12345"]).unwrap_err().to_string(),
            "\"12345\" isn't a pairing code. Use the 6 digits devbridge-host pair shows on the Mac."
        );
    }

    #[test]
    fn codes() {
        assert_eq!(clean_code("482913").as_deref(), Some("482913"));
        assert_eq!(clean_code(" 482 913 ").as_deref(), Some("482913"));
        assert_eq!(clean_code("482-913").as_deref(), Some("482913"));
        for bad in ["", "48291", "4829134", "48291x", "482_913"] {
            assert_eq!(clean_code(bad), None, "{bad}");
        }
        assert_eq!(wrong_code(2), "That code is wrong. 2 tries left.");
        assert_eq!(wrong_code(1), "That code is wrong. 1 try left.");
    }

    #[test]
    fn the_list_of_macs() {
        let mac = |id: &str, name: &str, ip: &str| FoundMac {
            agent_id: id.into(),
            name: name.into(),
            host: ip.parse().unwrap(),
            port: 7878,
            protocol: 2,
            version: "0.7.0".into(),
        };
        let found = [
            mac("a", "Studio", "192.168.1.20"),
            mac("b", "Mac mini", "192.168.1.40"),
        ];
        assert_eq!(
            list_lines(&found, Some("b")),
            [
                "  1) Studio    192.168.1.20",
                "  2) Mac mini  192.168.1.40  (paired)",
            ]
        );
    }

    #[test]
    fn success_lines() {
        let info: Info = serde_json::from_value(serde_json::json!({
            "version": "0.6.0", "macos": "26.0", "xcode": null, "memoryGB": 16
        }))
        .unwrap();
        let mut o = PairOutcome {
            host: "h".into(),
            agent_version: "0.6.0".into(),
            previous: None,
            info,
            file: "x".into(),
            mac_name: None,
            agent_id: None,
        };
        assert_eq!(
            outcome_lines(&o, true),
            [
                "Paired with h (agent 0.6.0).",
                "",
                "  macOS 26.0, Xcode not found, 16 GB RAM",
                "  Saved to x"
            ]
        );
        o.info.xcode = Some("Xcode 26.0".into());
        o.info.memory_gb = 7.5;
        o.mac_name = Some("Studio".into());
        o.agent_id = Some("id".into());
        o.previous = Some("PC-2".into());
        // The shared-token path keeps 0.6's first line.
        assert_eq!(outcome_lines(&o, false)[0], "Paired with h (agent 0.6.0).");
        assert_eq!(
            outcome_lines(&o, true),
            [
                "Paired with Studio at h (agent 0.6.0).",
                "  The Mac was paired with PC-2, which is now disconnected.",
                "  macOS 26.0, Xcode 26.0, 7.5 GB RAM",
                "  Saved to x"
            ]
        );
    }
}
