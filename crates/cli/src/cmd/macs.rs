//! `iosway macs`: the paired Macs, the current one first (●, the others ○),
//! as "● {macName}  {host ID}  {host}:{port}" (the ID in groups of three);
//! none → "No Macs paired yet. Run iosway pair.". `iosway macs use <name>`
//! makes one current ("Now using {macName}."); a name that matches none or
//! several is an error (exit 1).

use iosway_core::config::key;
use iosway_core::macs::format_host_id;
use iosway_core::{Config, ConfigStore, Error, Result};

use crate::args;
use crate::out;

const USAGE: &str = "Usage: iosway macs [use <name>]";

pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, &[], true)?;
    let store = ConfigStore::from_env();
    match p.positionals.as_slice() {
        [] => {
            for line in lines(&store.macs(), store.current_key().as_deref()) {
                println!("{line}");
            }
            Ok(0)
        }
        [u, name] if u == "use" => {
            let cfg = store.use_mac(name)?;
            println!("{}", now_using(&cfg));
            Ok(0)
        }
        _ => Err(Error::Usage(USAGE.into())),
    }
}

/// The Mac's name: `macName`, else its host.
pub(crate) fn name(cfg: &Config) -> &str {
    cfg.mac_name
        .as_deref()
        .filter(|n| !n.is_empty())
        .unwrap_or(&cfg.host)
}

/// "Now using {macName}."
pub(crate) fn now_using(cfg: &Config) -> String {
    out::green(format!("Now using {}.", name(cfg)))
}

fn lines(macs: &[Config], current: Option<&str>) -> Vec<String> {
    if macs.is_empty() {
        return vec!["No Macs paired yet. Run iosway pair.".into()];
    }
    let w = macs
        .iter()
        .map(|m| out::utf16_len(name(m)))
        .max()
        .unwrap_or(0);
    let is_current = |m: &Config| current == Some(key(m).as_str());
    let (mut first, rest): (Vec<&Config>, Vec<&Config>) = macs.iter().partition(|m| is_current(m));
    first.extend(rest);
    first
        .into_iter()
        .map(|m| {
            let mark = if is_current(m) { "●" } else { "○" };
            let id = format_host_id(m.agent_id.as_deref().unwrap_or_default());
            format!(
                "{mark} {}  {:<11}  {}:{}",
                out::pad_end(name(m), w),
                id,
                m.host,
                m.port
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_first() {
        let mac = |id: &str, name: &str, host: &str| {
            let mut c = Config::new(host, 7878, "t", "");
            c.agent_id = Some(id.into());
            c.mac_name = Some(name.into());
            c
        };
        let macs = [
            mac("482915306", "Studio", "192.168.1.30"),
            mac("740078558", "Aditya's Mac mini", "192.168.1.20"),
        ];
        assert_eq!(
            lines(&macs, Some("740078558")),
            [
                "● Aditya's Mac mini  740 078 558  192.168.1.20:7878",
                "○ Studio             482 915 306  192.168.1.30:7878",
            ]
        );
        assert_eq!(lines(&[], None), ["No Macs paired yet. Run iosway pair."]);
    }
}
