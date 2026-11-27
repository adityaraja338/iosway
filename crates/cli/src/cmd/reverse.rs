//! `devbridge reverse <port>[:<pc-port>]`, `--list`, `--remove <port>` and
//! `--remove-all`: a port on this PC reachable as `localhost:<port>` on the
//! Mac (a backend for the app), through the tunnel helper. Needs a protocol-2
//! agent. The ports are kept in `tunnel.json` until removed, or until this PC
//! pairs with another Mac (Q10).

use devbridge_core::tunnel::{PortName, PortSpec};
use devbridge_core::tunnel_files;
use devbridge_core::version::Features;
use devbridge_core::{Client, Config, ConfigStore, Error, Result};

use super::tunnel::{self as helper, PortWait};
use crate::args::{self, flag, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[flag("list"), value("remove"), flag("remove-all")];

const USAGE: &str =
    "Usage: devbridge reverse <port>[:<pc-port>] | --list | --remove <port> | --remove-all";

const OLD_AGENT: &str = "devbridge reverse needs devbridge-host 0.7 on the Mac. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash";

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Add { port: u16, pc_port: u16 },
    List,
    Remove(u16),
    RemoveAll,
}

fn action(args: &[String]) -> Result<Action> {
    let p = args::parse(args, SPEC, true)?;
    let chosen = [
        !p.positionals.is_empty(),
        p.flag("list"),
        p.value("remove").is_some(),
        p.flag("remove-all"),
    ]
    .iter()
    .filter(|&&b| b)
    .count();
    if chosen != 1 || p.positionals.len() > 1 {
        return Err(Error::Usage(USAGE.into()));
    }
    if p.flag("list") {
        return Ok(Action::List);
    }
    if p.flag("remove-all") {
        return Ok(Action::RemoveAll);
    }
    if let Some(v) = p.value("remove") {
        return Ok(Action::Remove(port_number(v)?));
    }
    let spec = &p.positionals[0];
    let (port, pc_port) = match spec.split_once(':') {
        Some((a, b)) => (port_number(a)?, port_number(b)?),
        None => {
            let p = port_number(spec)?;
            (p, p)
        }
    };
    // Q11: the Mac port equals the PC port for now (the syntax stays open);
    // the agent's test-only port offset is the exception.
    let offset = std::env::var_os("DEVBRIDGE_TUNNEL_PORT_OFFSET").is_some_and(|v| !v.is_empty());
    if port != pc_port && !offset {
        return Err(Error::Usage(format!(
            "The port on the Mac must be the same as the one on this PC for now: devbridge reverse {pc_port}"
        )));
    }
    Ok(Action::Add { port, pc_port })
}

fn port_number(s: &str) -> Result<u16> {
    match s.trim().parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(Error::Usage(format!(
            "\"{s}\" isn't a port. Use a number from 1 to 65535."
        ))),
    }
}

pub async fn run(args: Vec<String>) -> Result<i32> {
    let action = action(&args)?;
    let store = ConfigStore::from_env();
    match action {
        Action::Remove(port) => {
            let before = tunnel_files::load(&store);
            if !before.ports.iter().any(|p| p.port == port) {
                return Err(Error::Other(format!(
                    "Port {port} isn't in the tunnel (devbridge reverse --list shows the ports)."
                )));
            }
            tunnel_files::remove_port(&store, port)?;
            out::ok(format!(
                "Removed port {port}: localhost:{port} on the Mac no longer reaches this PC."
            ));
            Ok(0)
        }
        Action::RemoveAll => {
            let file = tunnel_files::load(&store);
            for p in file.ports.iter().filter(|p| p.name == PortName::Reverse) {
                tunnel_files::remove_port(&store, p.port)?;
            }
            out::ok("Removed every reverse port.");
            Ok(0)
        }
        Action::List => {
            let cfg = super::ready(&store).await?;
            check_agent(&cfg).await?;
            list(&store, &cfg).await
        }
        Action::Add { port, pc_port } => {
            let cfg = super::ready(&store).await?;
            let agent_id = check_agent(&cfg).await?;
            add(&store, &cfg, &agent_id, port, pc_port).await
        }
    }
}

/// The agent can do `reverse`; gives its id.
async fn check_agent(cfg: &Config) -> Result<String> {
    let health = Client::new(cfg.clone()).health().await?;
    if !Features::of(&health).reverse {
        return Err(Error::Other(OLD_AGENT.into()));
    }
    cfg.agent_id
        .clone()
        .or(health.agent_id)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::Other(OLD_AGENT.into()))
}

async fn add(
    store: &ConfigStore,
    cfg: &Config,
    agent_id: &str,
    port: u16,
    pc_port: u16,
) -> Result<i32> {
    let spec = PortSpec {
        port,
        pc_port,
        name: PortName::Reverse,
    };
    tunnel_files::add_port(store, agent_id, spec)?;
    let h = helper::ensure_helper(store)?;
    match helper::wait_for_port(store, cfg, h, port).await {
        PortWait::Listening(p) => {
            let mac = if p.mac_port != 0 { p.mac_port } else { port };
            out::ok(format!(
                "localhost:{mac} on the Mac now reaches localhost:{pc_port} on this PC."
            ));
            if h.started {
                println!(
                    "{}",
                    out::dim("  (runs in the background; devbridge tunnel stop ends it)")
                );
            }
            Ok(0)
        }
        PortWait::Failed(p) => {
            tunnel_files::remove_port(store, port)?;
            Err(Error::Other(p.error.unwrap_or_default()))
        }
        PortWait::TimedOut(why) => Err(Error::Other(format!(
            "The tunnel didn't come up ({why}). Port {port} is saved; devbridge tunnel shows when it's up."
        ))),
    }
}

async fn list(store: &ConfigStore, cfg: &Config) -> Result<i32> {
    let file = tunnel_files::load(store);
    let ports: Vec<PortSpec> = if file.agent_id == cfg.agent_id {
        file.ports
    } else {
        Vec::new()
    };
    if ports.is_empty() {
        println!("No tunnel ports. Add one: devbridge reverse <port>");
        return Ok(0);
    }
    let status = Client::new(cfg.clone()).tunnel_ports().await?;
    for spec in &ports {
        let line = match status.ports.iter().find(|p| p.port == spec.port) {
            Some(p) if status.connected => helper::port_line(p),
            _ => helper::wanted_line(spec, "not connected (devbridge tunnel)"),
        };
        println!("{line}{}", helper::name_suffix(Some(spec.name)));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(args: &[&str]) -> Result<Action> {
        action(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn arguments() {
        assert_eq!(
            act(&["3000"]).unwrap(),
            Action::Add {
                port: 3000,
                pc_port: 3000
            }
        );
        assert_eq!(
            act(&["3000:3000"]).unwrap(),
            Action::Add {
                port: 3000,
                pc_port: 3000
            }
        );
        assert_eq!(act(&["--list"]).unwrap(), Action::List);
        assert_eq!(act(&["--remove", "3000"]).unwrap(), Action::Remove(3000));
        assert_eq!(act(&["--remove-all"]).unwrap(), Action::RemoveAll);
        for bad in [
            &[][..],
            &["3000", "--list"],
            &["--list", "--remove-all"],
            &["1", "2"],
        ] {
            assert_eq!(act(bad).unwrap_err().to_string(), USAGE, "{bad:?}");
        }
        assert_eq!(
            act(&["x"]).unwrap_err().to_string(),
            "\"x\" isn't a port. Use a number from 1 to 65535."
        );
        assert!(matches!(act(&["0"]), Err(Error::Usage(_))));
        assert!(matches!(act(&["--remove", "70000"]), Err(Error::Usage(_))));
        if std::env::var_os("DEVBRIDGE_TUNNEL_PORT_OFFSET").is_none() {
            assert_eq!(
                act(&["3000:3001"]).unwrap_err().to_string(),
                "The port on the Mac must be the same as the one on this PC for now: devbridge reverse 3001"
            );
        }
    }
}
