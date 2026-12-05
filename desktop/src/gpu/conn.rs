// One connection per paired Mac the app uses, shared by every window on that
// Mac: its /session, HTTP client, fallback input poster and device list.
// Events from a Mac carry its key and epoch; a reconnect bumps the epoch, so
// events from the old connection (or another Mac) never reach the new one.

use std::collections::HashMap;

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use iosway_core::config::key;

use crate::core::config::Config;
use crate::core::net::{self, Device, TaskHandle};
use crate::core::ui::UiSink;

use super::Mac;

pub const UNPAIRED: &str = "This Mac isn't paired with this PC any more.";

pub struct MacConn {
    pub key: String,
    pub cfg: Config,
    pub epoch: u64,
    pub client: reqwest::Client,
    pub input_tx: UnboundedSender<Value>,
    pub state: Mac,
    pub lost_msg: String,
    pub devices: Vec<Device>,
    pub devices_loaded: bool,
    // None once the Mac is no longer saved: nothing talks to it any more.
    session: Option<TaskHandle>,
}

impl MacConn {
    pub fn match_device(&self, query: &str) -> Option<Device> {
        let q = query.to_lowercase();
        self.devices
            .iter()
            .find(|d| d.udid.to_lowercase() == q)
            .or_else(|| self.devices.iter().find(|d| d.name.to_lowercase() == q))
            .or_else(|| self.devices.iter().find(|d| d.name.to_lowercase().contains(&q)))
            .cloned()
    }

    // Pooled connections may have died with the network: a new client and input poster.
    pub fn renew_client(&mut self, rt: &tokio::runtime::Handle, ui: &UiSink) {
        self.client = net::http_client(&self.cfg);
        self.input_tx = net::spawn_input_poster(rt, self.cfg.clone(), self.client.clone(), ui.clone());
    }
}

#[derive(Default)]
pub struct Conns {
    macs: HashMap<String, MacConn>,
    next_epoch: u64,
}

fn same(a: &Config, b: &Config) -> bool {
    a.host == b.host && a.port == b.port && a.token == b.token
}

impl Conns {
    fn connect(&mut self, rt: &tokio::runtime::Handle, cfg: Config, ui: &UiSink) -> MacConn {
        self.next_epoch += 1;
        let k = key(&cfg);
        let client = net::http_client(&cfg);
        MacConn {
            input_tx: net::spawn_input_poster(rt, cfg.clone(), client.clone(), ui.clone()),
            session: Some(net::session_task(rt, cfg.clone(), k.clone(), self.next_epoch, ui.clone())),
            key: k,
            cfg,
            epoch: self.next_epoch,
            client,
            state: Mac::Connecting,
            lost_msg: String::new(),
            devices: Vec::new(),
            devices_loaded: false,
        }
    }

    // Reuses an open connection to the same address and token; a changed one,
    // or one no longer saved, connects again.
    pub fn open(&mut self, rt: &tokio::runtime::Handle, cfg: Config, ui: &UiSink) -> &mut MacConn {
        let k = key(&cfg);
        let reuse = self.macs.get(&k).is_some_and(|c| c.session.is_some() && same(&c.cfg, &cfg));
        if !reuse {
            let c = self.connect(rt, cfg, ui);
            self.macs.insert(k.clone(), c);
        }
        self.macs.get_mut(&k).expect("just opened")
    }

    pub fn get(&self, key: &str) -> Option<&MacConn> {
        self.macs.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut MacConn> {
        self.macs.get_mut(key)
    }

    /// The live connection this event is for: None for an unknown Mac or an older epoch.
    pub fn current(&mut self, key: &str, epoch: u64) -> Option<&mut MacConn> {
        self.macs.get_mut(key).filter(|c| c.epoch == epoch)
    }

    /// Reconnects (new epoch, client, input poster, /session) each open Mac
    /// whose saved host, port or token changed; marks one no longer saved
    /// Refused (UNPAIRED). Returns the keys that changed either way.
    pub fn refresh(&mut self, rt: &tokio::runtime::Handle, saved: &[Config], ui: &UiSink) -> Vec<String> {
        let mut changed = Vec::new();
        let keys: Vec<String> = self.macs.keys().cloned().collect();
        for k in keys {
            match saved.iter().find(|c| key(c) == k) {
                Some(cfg) => {
                    let c = &self.macs[&k];
                    if c.session.is_none() || !same(&c.cfg, cfg) {
                        let c = self.connect(rt, cfg.clone(), ui);
                        self.macs.insert(k.clone(), c);
                        changed.push(k);
                    }
                }
                None => {
                    let c = self.macs.get_mut(&k).expect("listed");
                    if c.session.take().is_some() {
                        c.state = Mac::Refused;
                        c.lost_msg = UNPAIRED.into();
                        changed.push(k);
                    }
                }
            }
        }
        changed
    }

    // Drops Macs no window uses.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.macs.retain(|k, _| keep(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn setup() -> (tokio::runtime::Runtime, UiSink) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        (rt, UiSink::new(tx, Arc::new(|| {})))
    }

    // Nothing listens at 127.0.0.1:1, and the current-thread runtime never runs the tasks anyway.
    fn mac(id: &str, token: &str) -> Config {
        let mut c = Config::new("127.0.0.1", 1, token, "client");
        c.agent_id = Some(id.into());
        c
    }

    #[test]
    fn open_reuses_and_retain_drops() {
        let (rt, ui) = setup();
        let (a, b) = (mac("a", "t"), mac("b", "t"));
        let mut conns = Conns::default();
        let ea = conns.open(rt.handle(), a.clone(), &ui).epoch;
        assert_eq!(conns.open(rt.handle(), a.clone(), &ui).epoch, ea);
        assert_eq!(conns.macs.len(), 1);
        conns.open(rt.handle(), b.clone(), &ui);
        conns.retain(|k| k == key(&b));
        assert!(conns.get(&key(&a)).is_none());
        assert!(conns.get(&key(&b)).is_some());
    }

    #[test]
    fn events_for_another_mac_or_an_old_epoch_are_dropped() {
        let (rt, ui) = setup();
        let (a, b) = (mac("a", "t"), mac("b", "t"));
        let mut conns = Conns::default();
        let ea = conns.open(rt.handle(), a.clone(), &ui).epoch;
        let eb = conns.open(rt.handle(), b.clone(), &ui).epoch;
        assert!(conns.current(&key(&a), ea).is_some());
        assert!(conns.current(&key(&a), ea + 100).is_none());
        assert!(conns.current(&key(&a), eb).is_none());
        assert!(conns.current("no-such-mac", ea).is_none());
    }

    #[test]
    fn refresh_reconnects_only_a_changed_mac() {
        let (rt, ui) = setup();
        let (a, b) = (mac("a", "t"), mac("b", "t"));
        let mut conns = Conns::default();
        let ea = conns.open(rt.handle(), a.clone(), &ui).epoch;
        let eb = conns.open(rt.handle(), b.clone(), &ui).epoch;
        assert!(conns.refresh(rt.handle(), &[a.clone(), b.clone()], &ui).is_empty());

        let b2 = mac("b", "new token");
        assert_eq!(conns.refresh(rt.handle(), &[a.clone(), b2.clone()], &ui), vec![key(&b)]);
        assert_eq!(conns.get(&key(&a)).unwrap().epoch, ea);
        let b_now = conns.get(&key(&b)).unwrap();
        assert_ne!(b_now.epoch, eb);
        assert_eq!(b_now.cfg.token, "new token");

        // a unpaired: refused once, not again.
        assert_eq!(conns.refresh(rt.handle(), std::slice::from_ref(&b2), &ui), vec![key(&a)]);
        let a_now = conns.get(&key(&a)).unwrap();
        assert_eq!(a_now.state, Mac::Refused);
        assert_eq!(a_now.lost_msg, UNPAIRED);
        assert!(conns.refresh(rt.handle(), std::slice::from_ref(&b2), &ui).is_empty());
        // Paired again: connects again.
        assert_eq!(conns.refresh(rt.handle(), &[a.clone(), b2], &ui), vec![key(&a)]);
        assert_eq!(conns.get(&key(&a)).unwrap().state, Mac::Connecting);
    }
}
