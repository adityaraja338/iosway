//! `devbridge pair <mac-ip> <token> [--port 7878] [--force]` (`pairCmd`).

use devbridge_core::config::ConfigStore;
use devbridge_core::doctor::js_number;
use devbridge_core::pairing::{self, PairOutcome, PairRequest};
use devbridge_core::{Error, Result, DEFAULT_PORT};

use crate::args::{self, flag, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("port"), flag("force")];

const USAGE: &str = "Usage: devbridge pair <mac-ip> <token> [--port 7878] [--force]";

/// Options: `--port <p>`, `--force`; positionals allowed.
/// - without host and token: `Error::Usage("Usage: devbridge pair <mac-ip> <token> [--port 7878] [--force]")`
/// - port: `Number(--port || 7878)`
/// - then `devbridge_core::pairing::pair`, printing its `PairOutcome` as documented there
pub async fn run(args: Vec<String>) -> Result<i32> {
    let req = request(&args)?;
    let outcome = pairing::pair(&ConfigStore::from_env(), req).await?;
    print(&outcome);
    Ok(0)
}

/// The command line as a `PairRequest`.
fn request(args: &[String]) -> Result<PairRequest> {
    let p = args::parse(args, SPEC, true)?;
    // Node: `if (!host || !token)`, so empty strings count as missing.
    let host = p.positionals.first().filter(|s| !s.is_empty());
    let token = p.positionals.get(1).filter(|s| !s.is_empty());
    let (Some(host), Some(token)) = (host, token) else {
        return Err(Error::Usage(USAGE.into()));
    };
    Ok(PairRequest {
        host: host.clone(),
        port: super::port_arg(p.value("port"), "port", DEFAULT_PORT)?,
        token: token.clone(),
        force: p.flag("force"),
    })
}

fn print(o: &PairOutcome) {
    println!(
        "{}",
        out::green(format!(
            "Paired with {} (agent {}).",
            o.host, o.agent_version
        ))
    );
    if let Some(prev) = &o.previous {
        println!(
            "{}",
            out::yellow(format!(
                "  The Mac was paired with {prev}, which is now disconnected."
            ))
        );
    }
    println!("{}", mac_line(o));
    println!("{}", out::dim(format!("  Saved to {}", o.file.display())));
}

/// "  macOS {macos}, {xcode || 'Xcode not found'}, {memoryGB} GB RAM"
fn mac_line(o: &PairOutcome) -> String {
    let xcode = o
        .info
        .xcode
        .as_deref()
        .filter(|x| !x.is_empty())
        .unwrap_or("Xcode not found");
    format!(
        "  macOS {}, {xcode}, {} GB RAM",
        out::js_opt(&o.info.macos),
        js_number(o.info.memory_gb)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(args: &[&str]) -> Result<PairRequest> {
        request(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn arguments() {
        let r = req(&["10.0.0.5", "tok", "--force"]).unwrap();
        assert_eq!(
            r,
            PairRequest {
                host: "10.0.0.5".into(),
                port: 7878,
                token: "tok".into(),
                force: true,
            }
        );
        let r = req(&["--port", "9000", "h", "t"]).unwrap();
        assert_eq!((r.port, r.force), (9000, false));
        for bad in [&[][..], &["h"], &["h", ""], &["", "t"]] {
            assert_eq!(req(bad).unwrap_err().to_string(), USAGE);
        }
        assert!(matches!(req(&["h", "t", "--x"]), Err(Error::Usage(_))));
    }

    #[test]
    fn the_mac_line() {
        let info: devbridge_core::types::Info = serde_json::from_value(serde_json::json!({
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
        assert_eq!(mac_line(&o), "  macOS 26.0, Xcode not found, 16 GB RAM");
        o.info.xcode = Some("Xcode 26.0".into());
        o.info.memory_gb = 7.5;
        assert_eq!(mac_line(&o), "  macOS 26.0, Xcode 26.0, 7.5 GB RAM");
    }
}
