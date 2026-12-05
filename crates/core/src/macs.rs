//! The home screen's list of Macs: paired ones that answer now, ones Bonjour
//! finds that aren't paired, and paired ones that don't answer.

use std::collections::HashSet;

use futures_util::future::join_all;

use crate::client::Client;
use crate::config::{key, Config, ConfigStore};
use crate::discovery::{browse, FoundMac, DEFAULT_TIMEOUT, HEALTH_TIMEOUT};

/// A host ID as a person reads it out: "740078558" → "740 078 558".
pub fn format_host_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    chars
        .chunks(3)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The three groups, each sorted by name.
#[derive(Clone, Debug, PartialEq)]
pub struct MacList {
    /// Paired and answering.
    pub paired: Vec<MacRow>,
    /// Found on this network, not paired.
    pub nearby: Vec<FoundMac>,
    /// Paired, not answering.
    pub before: Vec<MacRow>,
}

/// A paired Mac, and whether it is the current one.
#[derive(Clone, Debug, PartialEq)]
pub struct MacRow {
    pub cfg: Config,
    pub current: bool,
}

/// Splits the saved Macs into `paired` (their key is in `online`, or Bonjour
/// found their `agentId`) and `before`; `nearby` is what Bonjour found that
/// isn't saved. Each group is sorted by name (a saved Mac without one by host).
pub fn group(
    saved: Vec<Config>,
    current: Option<&str>,
    online: &HashSet<String>,
    found: Vec<FoundMac>,
) -> MacList {
    let found_ids: HashSet<&str> = found.iter().map(|f| f.agent_id.as_str()).collect();
    let (mut paired, mut before): (Vec<MacRow>, Vec<MacRow>) = saved
        .iter()
        .map(|cfg| MacRow {
            current: current == Some(key(cfg).as_str()),
            cfg: cfg.clone(),
        })
        .partition(|r| {
            online.contains(&key(&r.cfg))
                || r.cfg
                    .agent_id
                    .as_deref()
                    .is_some_and(|id| found_ids.contains(id))
        });
    let mut nearby: Vec<FoundMac> = found
        .into_iter()
        .filter(|f| {
            !saved
                .iter()
                .any(|c| c.agent_id.as_ref() == Some(&f.agent_id))
        })
        .collect();
    let name = |c: &Config| {
        c.mac_name
            .clone()
            .unwrap_or_else(|| c.host.clone())
            .to_lowercase()
    };
    paired.sort_by_cached_key(|r| name(&r.cfg));
    before.sort_by_cached_key(|r| name(&r.cfg));
    nearby.sort_by_cached_key(|f| f.name.to_lowercase());
    MacList {
        paired,
        nearby,
        before,
    }
}

/// The home screen's list: `/health` on every saved address
/// ([`HEALTH_TIMEOUT`]) and a Bonjour browse ([`DEFAULT_TIMEOUT`]), all at
/// once. A saved Mac found by its `agentId` at another address has the new
/// one saved (the current Mac stays as it is).
pub async fn list(store: &ConfigStore) -> MacList {
    let mut saved = store.macs();
    let probes = saved.iter().map(|cfg| async move {
        let health = Client::probe_health(&cfg.host, cfg.port, HEALTH_TIMEOUT).await;
        // Another Mac at this address isn't this one.
        health
            .is_ok_and(|h| h.agent_id.is_none() || h.agent_id == cfg.agent_id)
            .then(|| key(cfg))
    });
    let (answered, found) = tokio::join!(join_all(probes), browse(DEFAULT_TIMEOUT));
    let online: HashSet<String> = answered.into_iter().flatten().collect();
    let found = found.unwrap_or_default();
    for cfg in saved.iter_mut().filter(|c| !online.contains(&key(c))) {
        let Some(f) = found
            .iter()
            .find(|f| cfg.agent_id.as_ref() == Some(&f.agent_id))
        else {
            continue;
        };
        let host = f.host.to_string();
        if host != cfg.host || f.port != cfg.port {
            cfg.host = host;
            cfg.port = f.port;
            // ponytail: a failed save only means the next list finds it again.
            let _ = store.update(cfg);
        }
    }
    group(saved, store.current_key().as_deref(), &online, found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(host: &str, id: Option<&str>, name: Option<&str>) -> Config {
        let mut cfg = Config::new(host, 7878, "t", "abc");
        cfg.agent_id = id.map(String::from);
        cfg.mac_name = name.map(String::from);
        cfg
    }

    fn found(id: &str, name: &str) -> FoundMac {
        FoundMac {
            agent_id: id.into(),
            name: name.into(),
            host: "10.0.0.50".parse().unwrap(),
            port: 7878,
            protocol: 4,
            version: "0.13.0".into(),
        }
    }

    fn hosts(rows: &[MacRow]) -> Vec<&str> {
        rows.iter().map(|r| r.cfg.host.as_str()).collect()
    }

    #[test]
    fn host_id_in_groups_of_three() {
        assert_eq!(format_host_id("740078558"), "740 078 558");
    }

    #[test]
    fn group_splits_online_and_offline() {
        let saved = vec![
            mac("10.0.0.1", Some("A"), Some("Alpha")),
            mac("10.0.0.2", None, Some("Beta")),
            mac("10.0.0.3", Some("C"), Some("Gamma")),
        ];
        let online: HashSet<String> = ["A".to_string(), "10.0.0.2:7878".to_string()].into();
        let list = group(saved, Some("C"), &online, vec![found("N", "New")]);
        assert_eq!(hosts(&list.paired), ["10.0.0.1", "10.0.0.2"]);
        assert!(list.paired.iter().all(|r| !r.current));
        assert_eq!(hosts(&list.before), ["10.0.0.3"]);
        assert!(list.before[0].current);
        assert_eq!(list.nearby, [found("N", "New")]);
    }

    #[test]
    fn group_lists_a_found_paired_mac_once() {
        let saved = vec![mac("10.0.0.1", Some("A"), Some("Alpha"))];
        let list = group(
            saved,
            Some("A"),
            &HashSet::new(),
            vec![found("A", "Alpha"), found("N", "New")],
        );
        assert_eq!(hosts(&list.paired), ["10.0.0.1"]);
        assert!(list.paired[0].current);
        assert!(list.before.is_empty());
        assert_eq!(list.nearby, [found("N", "New")]);
    }

    #[test]
    fn group_sorts_by_name() {
        let saved = vec![
            mac("10.0.0.1", Some("Z"), Some("zeta")),
            mac("10.0.0.2", Some("B"), None),
            mac("10.0.0.3", Some("A"), Some("Alpha")),
            mac("10.0.0.4", Some("Y"), Some("Yak")),
            mac("10.0.0.5", Some("X"), Some("bee")),
        ];
        let online: HashSet<String> = ["Z", "B", "A"].map(String::from).into();
        let list = group(
            saved,
            None,
            &online,
            vec![found("M", "mango"), found("K", "Kiwi")],
        );
        // "10.0.0.2" has no name, so it sorts by its host.
        assert_eq!(hosts(&list.paired), ["10.0.0.2", "10.0.0.3", "10.0.0.1"]);
        assert_eq!(hosts(&list.before), ["10.0.0.5", "10.0.0.4"]);
        let names: Vec<_> = list.nearby.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Kiwi", "mango"]);
    }
}
