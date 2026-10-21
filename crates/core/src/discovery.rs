//! Finding devbridge agents on the LAN with Bonjour, without binding UDP 5353
//! (so no firewall prompt, and it works on Public networks): one-shot "legacy
//! unicast" mDNS queries (RFC 6762 §5.1 and §6.7).
//!
//! - One UDP socket on an ephemeral port for each up, non-loopback IPv4
//!   interface (`netif::ipv4_interfaces`).
//! - A PTR query for [`SERVICE`] to 224.0.0.251:5353, sent three times over the
//!   timeout. Responders answer by unicast to the source port; Windows Firewall
//!   lets these in ("allow unicast response to multicast", on by default, 3 s).
//! - Answers are parsed with `simple-dns` (PTR, SRV, TXT and A, using the
//!   additional records). When SRV or TXT is missing, a follow-up query asks for
//!   them.
//! - The host is the A record on the receiving interface's subnet, else the
//!   packet's source IP.
//! - Results are deduplicated by the TXT `id`, sorted by name, and each is
//!   checked with `GET /health` ([`HEALTH_TIMEOUT`], `Client::probe_health`),
//!   which gives the real protocol and version.
//!
//! The agent registers `dns-sd -R "<macName>" _devbridge._tcp local <port>
//! id=<agentId> name=<macName> proto=2 port=<port> ver=<version>`.
//!
//! **Test seam:** [`TARGET_ENV`] (`DEVBRIDGE_MDNS_TARGET`): `<ip:port>` sends the
//! queries unicast there instead (to an in-test responder or
//! `test/fakes/dns-sd.js`); `off` disables discovery (browse finds nothing). The
//! e2e harness always sets it, so tests never find a real Mac.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use serde::Serialize;

use crate::error::Result;

/// The service type the agent registers.
pub const SERVICE: &str = "_devbridge._tcp.local";
/// mDNS's multicast group and port.
pub const MDNS_ADDR: &str = "224.0.0.251:5353";
/// How long [`browse`] listens by default.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(2);
/// The `/health` check of each candidate.
pub const HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);
/// `DEVBRIDGE_MDNS_TARGET`: `<ip:port>` or `off` (see the module docs).
pub const TARGET_ENV: &str = "DEVBRIDGE_MDNS_TARGET";

/// A Mac that answered, and whose `/health` answered too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FoundMac {
    /// The TXT `id` (equal to `/health` `agentId`).
    pub agent_id: String,
    /// The TXT `name` (the Mac's ComputerName), else the instance name.
    pub name: String,
    pub host: IpAddr,
    /// The SRV port (the agent's port).
    pub port: u16,
    /// `/health` `protocol`, negotiated with this PC's `x-devbridge-protocol`.
    pub protocol: i64,
    /// `/health` `version`.
    pub version: String,
}

/// Where the queries go, from [`TARGET_ENV`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The default: [`MDNS_ADDR`] from every interface.
    Multicast,
    /// `DEVBRIDGE_MDNS_TARGET=<ip:port>`: unicast there, from one socket.
    Unicast(SocketAddr),
    /// `DEVBRIDGE_MDNS_TARGET=off`: no queries; nothing is found.
    Off,
}

impl Target {
    /// Reads [`TARGET_ENV`]. Unset or empty: [`Target::Multicast`]. A value that
    /// is neither `off` nor a socket address is also `Off`, so a typo in a test
    /// never reaches the real network.
    pub fn from_env() -> Target {
        todo!("W3")
    }
}

/// Every devbridge agent that answers within `timeout`, each checked with
/// `/health`; deduplicated by agent id and sorted by name. A Mac whose
/// `/health` doesn't answer is left out. An empty list is not an error; errors
/// are only for sockets this PC can't open at all.
pub async fn browse(timeout: Duration) -> Result<Vec<FoundMac>> {
    let _ = timeout;
    todo!("W3")
}

/// The agent with this id, if it answers within `timeout` (stops listening as
/// soon as it does). `ensure_ready` uses it to re-find a Mac whose address
/// changed.
pub async fn find(agent_id: &str, timeout: Duration) -> Result<Option<FoundMac>> {
    let _ = (agent_id, timeout);
    todo!("W3")
}

/// The DNS packets: queries out, answers in (`simple-dns`).
#[allow(dead_code)] // W0 skeleton; W3 fills it in and uses it from browse/find.
mod mdns {
    use std::collections::BTreeMap;
    use std::net::Ipv4Addr;

    /// What one response says about one service instance.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(super) struct Answer {
        /// The PTR target, e.g. `Studio._devbridge._tcp.local`.
        pub instance: String,
        /// SRV target host and port, when present.
        pub target: Option<String>,
        pub port: Option<u16>,
        /// TXT keys: `id`, `name`, `proto`, `port`, `ver`.
        pub txt: BTreeMap<String, String>,
        /// A records for the SRV target (from answers or additional records).
        pub addrs: Vec<Ipv4Addr>,
    }

    /// A one-shot PTR query for `_devbridge._tcp.local` (QU bit clear, legacy
    /// unicast: sent from an ephemeral port), with this id.
    pub(super) fn ptr_query(id: u16) -> Vec<u8> {
        let _ = id;
        todo!("W3")
    }

    /// The follow-up query for an instance whose SRV or TXT was missing.
    pub(super) fn srv_txt_query(id: u16, instance: &str) -> Vec<u8> {
        let _ = (id, instance);
        todo!("W3")
    }

    /// Every devbridge instance in a response. Junk or unrelated packets give
    /// an empty list.
    pub(super) fn parse_response(packet: &[u8]) -> Vec<Answer> {
        let _ = packet;
        todo!("W3")
    }
}
