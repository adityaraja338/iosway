//! `iosway pair` (docs/plans/m3-connect.md section 5):
//! - `pair`: finds the Macs on this network (Bonjour), then asks for the code
//!   that `iosway-host pair` shows on the Mac
//! - `pair <mac-ip>`: the same without discovery
//!
//! Options: `--port <p>`, `--code <digits>` (required without a terminal).

use std::io::IsTerminal;

use iosway_core::config::ConfigStore;
use iosway_core::discovery::{self, FoundMac};
use iosway_core::doctor::js_number;
use iosway_core::pairing::{self, CodePairRequest, PairOutcome, PairProblem};
use iosway_core::types::Info;
use iosway_core::version::protocol_problem;
use iosway_core::{Client, Error, Result, DEFAULT_PORT};

use crate::args::{self, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("port"), value("code")];

const USAGE: &str = "Usage: iosway pair [<mac-ip>] [--code <digits>] [--port 7878]";

const NO_TERMINAL: &str = "There's no terminal to type the code in. Give it with --code: iosway pair [<mac-ip>] --code <digits>";

const SEVERAL: &str = "There are several Macs and no terminal to pick one in. Give its address: iosway pair <mac-ip> --code <digits>";

/// What the command line asks for: `pair [<ip>]` with a code; `host` None
/// means discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Plan {
    host: Option<String>,
    port: u16,
    code: Option<String>,
}

fn plan(args: &[String]) -> Result<Plan> {
    let p = args::parse(args, SPEC, true)?;
    let host = p.positionals.first().filter(|s| !s.is_empty()).cloned();
    if p.positionals.len() > 1 || (p.positionals.len() == 1 && host.is_none()) {
        return Err(Error::Usage(USAGE.into()));
    }
    let port = super::port_arg(p.value("port"), "port", DEFAULT_PORT)?;
    let code = match p.value("code") {
        None => None,
        Some(c) => Some(clean_code(c).ok_or_else(|| {
            Error::Usage(format!(
                "\"{c}\" isn't a pairing code. Use the 6 digits iosway-host pair shows on the Mac."
            ))
        })?),
    };
    Ok(Plan { host, port, code })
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
    let Plan { host, port, code } = plan(&args)?;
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
    with_code(&store, host, port, code).await
}

/// `pair <ip>`: the Mac answers with a protocol this PC speaks.
async fn check_mac(host: &str, port: u16) -> Result<()> {
    let health = Client::probe_health(host, port, pairing::HEALTH_TIMEOUT).await?;
    match protocol_problem(&health) {
        Some(problem) => Err(Error::Protocol(problem)),
        None => Ok(()),
    }
}

/// What `pair` says when Bonjour finds no Mac: most often the host isn't
/// installed yet, so the first thing it offers is the one-line install. On a
/// Mac client, macOS's Local Network privacy can also hide every Mac (the first
/// run asks, and finds nothing while it asks).
fn no_host_found_lines(macos: bool) -> Vec<String> {
    let mut lines: Vec<String> = [
        "✗ No Mac found on this network.",
        "  On the Mac, install iosway-host with one line:",
        "    curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash",
        "  Already installed? Check it runs (iosway-host status) and that both machines are on the same network.",
        "  Or pair by address: iosway pair <mac-ip>",
    ]
    .map(String::from)
    .to_vec();
    if macos {
        lines.push("  On this Mac, allow your terminal in System Settings › Privacy & Security › Local Network, then run iosway pair again.".into());
    }
    lines
}

/// Discovery, then the Mac to pair with: the one found, or the user's pick.
/// None (after saying why) when there's none to pair with.
async fn pick_mac(store: &ConfigStore) -> Result<Option<FoundMac>> {
    println!("{}", out::marks("Looking for Macs on this network…"));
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
            out::dim("  Type the 6 digits iosway-host pair shows on the Mac.")
        );
    }
}

/// Pairs with a code: asks for it (unless given), and retries a wrong code on
/// a terminal.
async fn with_code(
    store: &ConfigStore,
    host: String,
    port: u16,
    given: Option<String>,
) -> Result<i32> {
    let interactive = given.is_none();
    let mut next = given;
    if interactive {
        println!("On the Mac, run iosway-host pair and type the code it shows.");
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
            code,
        };
        let err = match pairing::pair_with_code(store, req).await {
            Ok(outcome) => {
                print(&outcome);
                if store.macs().len() > 1 {
                    if let Some(cfg) = store.load() {
                        println!("{}", super::macs::now_using(&cfg));
                    }
                }
                return Ok(0);
            }
            Err(e) => e,
        };
        match pairing::pair_error_text(&err) {
            Some(PairProblem::WrongCode { text, .. }) => {
                if !interactive {
                    return Err(Error::Other(text));
                }
                println!("{}", out::red(format!("✗ {text}")));
            }
            Some(PairProblem::Locked(text) | PairProblem::Closed(text)) => {
                return Err(Error::Other(text))
            }
            None => return Err(err),
        }
    }
}

fn print(o: &PairOutcome) {
    for line in outcome_lines(o) {
        println!("{line}");
    }
}

/// The success lines: "Paired with …", the Mac line and "Saved to …".
/// "Paired with {macName} at {host}" when the Mac's name is known.
fn outcome_lines(o: &PairOutcome) -> [String; 3] {
    let head = match &o.mac_name {
        Some(name) if !name.is_empty() => format!(
            "Paired with {name} at {} (host {}).",
            o.host, o.agent_version
        ),
        _ => format!("Paired with {} (host {}).", o.host, o.agent_version),
    };
    [
        out::green(head),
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
                "  On the Mac, install iosway-host with one line:",
                "    curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash",
                "  Already installed? Check it runs (iosway-host status) and that both machines are on the same network.",
                "  Or pair by address: iosway pair <mac-ip>",
            ]
        );
        let mac = no_host_found_lines(true);
        assert_eq!(mac.len(), 6);
        assert!(mac[5].contains("Privacy & Security › Local Network"));
    }

    #[test]
    fn a_second_argument_is_a_usage_error() {
        for bad in [
            &["h", "t"][..],
            &["h", ""],
            &["", "t"],
            &[""],
            &["a", "b", "c"],
        ] {
            assert_eq!(plan_of(bad).unwrap_err().to_string(), USAGE, "{bad:?}");
        }
        assert!(matches!(plan_of(&["h", "--x"]), Err(Error::Usage(_))));
    }

    #[test]
    fn the_code_path() {
        assert_eq!(
            plan_of(&[]).unwrap(),
            Plan {
                host: None,
                port: 7878,
                code: None,
            }
        );
        assert_eq!(
            plan_of(&["192.168.1.20", "--code", "482 913", "--port", "1"]).unwrap(),
            Plan {
                host: Some("192.168.1.20".into()),
                port: 1,
                code: Some("482913".into()),
            }
        );
        assert!(matches!(plan_of(&["--force"]), Err(Error::Usage(_))));
        assert_eq!(
            plan_of(&["--code", "12345"]).unwrap_err().to_string(),
            "\"12345\" isn't a pairing code. Use the 6 digits iosway-host pair shows on the Mac."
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
    }

    #[test]
    fn the_list_of_macs() {
        let mac = |id: &str, name: &str, ip: &str| FoundMac {
            agent_id: id.into(),
            name: name.into(),
            host: ip.parse().unwrap(),
            port: 7878,
            protocol: 2,
            version: "0.9.0".into(),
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
            "version": "0.9.0", "macos": "26.0", "xcode": null, "memoryGB": 16
        }))
        .unwrap();
        let mut o = PairOutcome {
            host: "h".into(),
            agent_version: "0.9.0".into(),
            info,
            file: "x".into(),
            mac_name: None,
            agent_id: None,
        };
        assert_eq!(
            outcome_lines(&o),
            [
                "Paired with h (host 0.9.0).",
                "  macOS 26.0, Xcode not found, 16 GB RAM",
                "  Saved to x"
            ]
        );
        o.info.xcode = Some("Xcode 26.0".into());
        o.info.memory_gb = 7.5;
        o.mac_name = Some("Studio".into());
        o.agent_id = Some("id".into());
        assert_eq!(
            outcome_lines(&o),
            [
                "Paired with Studio at h (host 0.9.0).",
                "  macOS 26.0, Xcode 26.0, 7.5 GB RAM",
                "  Saved to x"
            ]
        );
    }
}
