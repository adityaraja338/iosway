//! Finding devbridge agents on the LAN with Bonjour, without binding UDP 5353
//! (so no firewall prompt, and it works on Public networks): one-shot "legacy
//! unicast" mDNS queries (RFC 6762 §5.1 and §6.7).
//!
//! - One UDP socket on an ephemeral port for each up, non-loopback IPv4
//!   interface (`netif::ipv4_interfaces`), bound to that interface's address so
//!   the multicast leaves through it.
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
//! e2e harness always sets it, so tests never find a real Mac. In unicast mode
//! the host is always the answer's source IP.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use serde::Serialize;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{sleep_until, Instant};

use crate::client::Client;
use crate::error::Result;
use crate::netif::{self, Iface};
use crate::types::Health;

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

/// How many times the PTR query is sent over the timeout.
const QUERIES: u32 = 3;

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
        match std::env::var(TARGET_ENV) {
            Err(_) => Target::Multicast,
            Ok(v) => Target::parse(&v),
        }
    }

    fn parse(v: &str) -> Target {
        let v = v.trim();
        if v.is_empty() {
            return Target::Multicast;
        }
        v.parse::<SocketAddr>()
            .map(Target::Unicast)
            .unwrap_or(Target::Off)
    }
}

/// Every devbridge agent that answers within `timeout`, each checked with
/// `/health`; deduplicated by agent id and sorted by name. A Mac whose
/// `/health` doesn't answer is left out. An empty list is not an error; errors
/// are only for sockets this PC can't open at all.
pub async fn browse(timeout: Duration) -> Result<Vec<FoundMac>> {
    let Some((mut rx, _tasks)) = start(Target::from_env(), timeout).await? else {
        return Ok(Vec::new());
    };
    // The tasks stop at the deadline and drop their senders; the margin only
    // guards against a stuck task.
    let deadline = Instant::now() + timeout + Duration::from_millis(250);
    let mut by_id: Vec<(String, Vec<Candidate>)> = Vec::new();
    while let Ok(Some(c)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        match by_id.iter_mut().find(|(id, _)| *id == c.agent_id) {
            Some((_, list)) => {
                if !list.contains(&c) {
                    list.push(c);
                }
            }
            None => by_id.push((c.agent_id.clone(), vec![c])),
        }
    }
    // Each agent's addresses in the order they were heard; the first whose
    // /health answers wins. Agents are checked at once.
    let checks = by_id.into_iter().map(|(_, list)| async move {
        for c in list {
            if let Some(found) = check(&c).await {
                return Some(found);
            }
        }
        None
    });
    let mut found: Vec<FoundMac> = futures_util::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .collect();
    found.sort_by(|a, b| {
        (a.name.to_lowercase(), &a.name, &a.agent_id).cmp(&(
            b.name.to_lowercase(),
            &b.name,
            &b.agent_id,
        ))
    });
    Ok(found)
}

/// The agent with this id, if it answers within `timeout` (stops listening as
/// soon as it does). `ensure_ready` uses it to re-find a Mac whose address
/// changed.
pub async fn find(agent_id: &str, timeout: Duration) -> Result<Option<FoundMac>> {
    let Some((mut rx, _tasks)) = start(Target::from_env(), timeout).await? else {
        return Ok(None);
    };
    let deadline = Instant::now() + timeout + Duration::from_millis(250);
    let mut tried: Vec<Candidate> = Vec::new();
    while let Ok(Some(c)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        if c.agent_id != agent_id || tried.contains(&c) {
            continue;
        }
        if let Some(found) = check(&c).await {
            return Ok(Some(found));
        }
        tried.push(c);
    }
    Ok(None)
}

/// A complete answer: an instance with an id, a host and a port.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Candidate {
    agent_id: String,
    name: String,
    host: IpAddr,
    port: u16,
    /// The TXT `ver`, used when `/health` has no version.
    ver: Option<String>,
}

/// `GET /health` on the candidate: a [`FoundMac`] when it answers (and, when it
/// says its agent id, that id is the TXT's).
async fn check(c: &Candidate) -> Option<FoundMac> {
    let host = match c.host {
        IpAddr::V4(a) => a.to_string(),
        IpAddr::V6(a) => format!("[{a}]"),
    };
    let health = Client::probe_health(&host, c.port, HEALTH_TIMEOUT)
        .await
        .ok()?;
    found_mac(c, &health)
}

fn found_mac(c: &Candidate, health: &Health) -> Option<FoundMac> {
    if let Some(id) = &health.agent_id {
        if *id != c.agent_id {
            return None;
        }
    }
    let protocol = health
        .protocol
        .as_ref()
        .and_then(|v| v.as_i64())
        .or(health.protocol_max)
        .unwrap_or(0);
    let version = health
        .version
        .clone()
        .or_else(|| c.ver.clone())
        .unwrap_or_default();
    Some(FoundMac {
        agent_id: c.agent_id.clone(),
        name: c.name.clone(),
        host: c.host,
        port: c.port,
        protocol,
        version,
    })
}

/// One query socket: where its queries go, and the interface it is on (None
/// in unicast mode).
struct Querier {
    sock: UdpSocket,
    dest: SocketAddr,
    iface: Option<Iface>,
}

type Started = (mpsc::UnboundedReceiver<Candidate>, JoinSet<()>);

/// Opens the sockets for `target` and starts one task for each; candidates
/// arrive on the receiver until `timeout` passes (dropping the `JoinSet` stops
/// the tasks). None for [`Target::Off`], or when this PC has no IPv4 interface
/// at all.
async fn start(target: Target, timeout: Duration) -> Result<Option<Started>> {
    let queriers = match target {
        Target::Off => return Ok(None),
        Target::Unicast(dest) => {
            let bind: SocketAddr = match dest {
                SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
                SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
            };
            let sock = UdpSocket::bind(bind).await?;
            vec![Querier {
                sock,
                dest,
                iface: None,
            }]
        }
        Target::Multicast => {
            let dest: SocketAddr = MDNS_ADDR.parse().expect("MDNS_ADDR");
            let ifaces = netif::ipv4_interfaces();
            if ifaces.is_empty() {
                return Ok(None);
            }
            let mut out = Vec::new();
            let mut last_err = None;
            for iface in ifaces {
                // Bound to the interface's address: Windows, Linux and macOS
                // all send multicast out of the interface owning the source.
                match UdpSocket::bind((iface.addr, 0)).await {
                    Ok(sock) => {
                        let _ = sock.set_multicast_ttl_v4(255);
                        out.push(Querier {
                            sock,
                            dest,
                            iface: Some(iface),
                        });
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            if out.is_empty() {
                return match last_err {
                    Some(e) => Err(e.into()),
                    None => Ok(None),
                };
            }
            out
        }
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let deadline = Instant::now() + timeout;
    let mut tasks = JoinSet::new();
    for q in queriers {
        tasks.spawn(query(q, timeout, deadline, tx.clone()));
    }
    Ok(Some((rx, tasks)))
}

/// One socket's work: the PTR query three times over `timeout`, a follow-up
/// for each instance missing its SRV or TXT, and every complete instance sent
/// on `tx` (again whenever what it says changes).
async fn query(
    q: Querier,
    timeout: Duration,
    deadline: Instant,
    tx: mpsc::UnboundedSender<Candidate>,
) {
    let id = random_id();
    let ptr = mdns::ptr_query(id);
    let start = Instant::now();
    let iface = q.iface.as_ref().map(|i| (i.addr, i.netmask));
    let mut next_query = 0u32;
    // Instance label (lowercase) → what this socket has heard, and from where.
    let mut heard: HashMap<String, (mdns::Answer, IpAddr)> = HashMap::new();
    let mut asked: HashSet<String> = HashSet::new();
    let mut sent: Vec<Candidate> = Vec::new();
    let mut buf = vec![0u8; 9000];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let query_at = start + timeout * next_query / QUERIES;
        if next_query < QUERIES && now >= query_at {
            // A send error (no route on this interface, say) only loses this try.
            let _ = q.sock.send_to(&ptr, q.dest).await;
            next_query += 1;
            continue;
        }
        let wake = if next_query < QUERIES {
            query_at.min(deadline)
        } else {
            deadline
        };
        let (n, from) = tokio::select! {
            _ = sleep_until(wake) => continue,
            r = q.sock.recv_from(&mut buf) => match r {
                Ok(r) => r,
                // Windows reports an earlier ICMP "port unreachable" as a
                // reset on the next receive; ignore it and keep listening.
                Err(_) => continue,
            },
        };
        let source = unmapped(from.ip());
        for a in mdns::parse_response(&buf[..n]) {
            let key = a.label.to_lowercase();
            let (answer, src) = heard.entry(key.clone()).or_insert_with(|| {
                let empty = mdns::Answer {
                    instance: a.instance.clone(),
                    label: a.label.clone(),
                    ..Default::default()
                };
                (empty, source)
            });
            answer.merge(a);
            *src = source;
            match candidate(answer, iface, source) {
                Some(c) => {
                    if !sent.contains(&c) {
                        sent.push(c.clone());
                        if tx.send(c).is_err() {
                            return;
                        }
                    }
                }
                None => {
                    if asked.insert(key) {
                        let follow = mdns::srv_txt_query(id, &answer.label);
                        if !follow.is_empty() {
                            let _ = q.sock.send_to(&follow, q.dest).await;
                        }
                    }
                }
            }
        }
    }
}

/// The candidate an answer gives, once it has an id and a port (SRV, else the
/// TXT `port`).
fn candidate(
    a: &mdns::Answer,
    iface: Option<(Ipv4Addr, Ipv4Addr)>,
    source: IpAddr,
) -> Option<Candidate> {
    let agent_id = a.txt.get("id").filter(|s| !s.is_empty())?.clone();
    let port = a
        .port
        .filter(|p| *p != 0)
        .or_else(|| a.txt.get("port").and_then(|p| p.parse().ok()))
        .filter(|p| *p != 0)?;
    let name = a
        .txt
        .get("name")
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| a.label.clone());
    Some(Candidate {
        agent_id,
        name,
        host: pick_host(&a.addrs, iface, source),
        port,
        ver: a.txt.get("ver").filter(|s| !s.is_empty()).cloned(),
    })
}

/// The A record on the receiving interface's subnet (`iface` = its address and
/// netmask), else the packet's source IP. Unicast mode has no interface, so it
/// always uses the source.
fn pick_host(addrs: &[Ipv4Addr], iface: Option<(Ipv4Addr, Ipv4Addr)>, source: IpAddr) -> IpAddr {
    if let Some((addr, mask)) = iface {
        if let Some(a) = addrs
            .iter()
            .find(|a| !a.is_unspecified() && netif::same_subnet(**a, addr, mask))
        {
            return IpAddr::V4(*a);
        }
    }
    source
}

fn unmapped(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

fn random_id() -> u16 {
    let mut b = [0u8; 2];
    let _ = getrandom::getrandom(&mut b);
    u16::from_be_bytes(b)
}

/// The DNS packets: queries out, answers in (`simple-dns`).
mod mdns {
    use std::collections::BTreeMap;
    use std::net::Ipv4Addr;

    use simple_dns::rdata::RData;
    use simple_dns::{Label, Name, Packet, Question, ResourceRecord, CLASS, TYPE};

    /// `_devbridge._tcp.local` as labels, after the instance label.
    const SERVICE_LABELS: [&str; 3] = ["_devbridge", "_tcp", "local"];

    /// What one response says about one service instance.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub(super) struct Answer {
        /// The PTR target, e.g. `Studio._devbridge._tcp.local`.
        pub instance: String,
        /// Its first label, the instance name as registered ("Studio"); it may
        /// hold dots and spaces.
        pub label: String,
        /// SRV target host and port, when present.
        pub target: Option<String>,
        pub port: Option<u16>,
        /// TXT keys (lowercased): `id`, `name`, `proto`, `port`, `ver`.
        pub txt: BTreeMap<String, String>,
        /// A records for the SRV target (from answers or additional records).
        pub addrs: Vec<Ipv4Addr>,
    }

    impl Answer {
        /// Adds what `other` (a later packet about the same instance) says.
        pub fn merge(&mut self, other: Answer) {
            if other.target.is_some() {
                self.target = other.target;
            }
            if other.port.is_some() {
                self.port = other.port;
            }
            self.txt.extend(other.txt);
            for a in other.addrs {
                if !self.addrs.contains(&a) {
                    self.addrs.push(a);
                }
            }
        }
    }

    fn labels_match(labels: &[Label], want: &[&str]) -> bool {
        labels.len() == want.len()
            && labels
                .iter()
                .zip(want)
                .all(|(l, s)| l.to_string().eq_ignore_ascii_case(s))
    }

    /// The instance label of `<label>.<service>`, else None.
    fn instance_label(name: &Name, service: &[&str]) -> Option<String> {
        let labels = name.get_labels();
        (labels.len() == service.len() + 1 && labels_match(&labels[1..], service))
            .then(|| labels[0].to_string())
    }

    fn question(name: Name<'_>, ty: TYPE) -> Question<'_> {
        // QU bit clear: a legacy unicast query (from a port other than 5353)
        // is answered by unicast anyway (RFC 6762 §6.7).
        Question::new(name, ty.into(), CLASS::IN.into(), false)
    }

    /// A one-shot PTR query for `_devbridge._tcp.local` (QU bit clear, legacy
    /// unicast: sent from an ephemeral port), with this id.
    pub(super) fn ptr_query(id: u16) -> Vec<u8> {
        let mut p = Packet::new_query(id);
        p.questions
            .push(question(Name::new_unchecked(super::SERVICE), TYPE::PTR));
        p.build_bytes_vec().expect("a fixed query builds")
    }

    /// The follow-up query for an instance whose SRV or TXT was missing: SRV
    /// and TXT for `<label>._devbridge._tcp.local`. Empty if `label` can't be a
    /// DNS label (empty or longer than 63 bytes). Instance labels are free
    /// UTF-8 ("Adi's Mac mini"), so they aren't checked as host names.
    pub(super) fn srv_txt_query(id: u16, label: &str) -> Vec<u8> {
        if label.is_empty() || label.len() > 63 {
            return Vec::new();
        }
        let mut labels = vec![Label::new_unchecked(label.as_bytes())];
        labels.extend(
            SERVICE_LABELS
                .iter()
                .map(|l| Label::new_unchecked(l.as_bytes())),
        );
        let name = Name::new_with_labels(&labels);
        let mut p = Packet::new_query(id);
        p.questions.push(question(name.clone(), TYPE::SRV));
        p.questions.push(question(name, TYPE::TXT));
        p.build_bytes_vec().unwrap_or_default()
    }

    /// Index of the answer for `label` in `out`, added if new.
    fn entry<'o>(out: &'o mut Vec<Answer>, label: String, service: &[&str]) -> &'o mut Answer {
        let i = match out
            .iter()
            .position(|a| a.label.eq_ignore_ascii_case(&label))
        {
            Some(i) => i,
            None => {
                out.push(Answer {
                    instance: format!("{label}.{}", service.join(".")),
                    label,
                    ..Default::default()
                });
                out.len() - 1
            }
        };
        &mut out[i]
    }

    /// Every devbridge instance in a response: those a PTR for the service
    /// names, and those with an SRV or TXT record of their own (the answer to a
    /// follow-up). Junk or unrelated packets give an empty list.
    pub(super) fn parse_response(packet: &[u8]) -> Vec<Answer> {
        parse_service(packet, &SERVICE_LABELS)
    }

    /// [`parse_response`] for any service type, as labels (the tests also parse
    /// a real capture of another service with it).
    pub(super) fn parse_service(packet: &[u8], service: &[&str]) -> Vec<Answer> {
        let Ok(p) = Packet::parse(packet) else {
            return Vec::new();
        };
        let records: Vec<&ResourceRecord> = p
            .answers
            .iter()
            .chain(p.additional_records.iter())
            .collect();
        let mut out: Vec<Answer> = Vec::new();
        for r in &records {
            match &r.rdata {
                RData::PTR(ptr) if labels_match(r.name.get_labels(), service) => {
                    if let Some(label) = instance_label(&ptr.0, service) {
                        entry(&mut out, label, service);
                    }
                }
                RData::SRV(srv) => {
                    if let Some(label) = instance_label(&r.name, service) {
                        let a = entry(&mut out, label, service);
                        a.target = Some(srv.target.to_string());
                        a.port = Some(srv.port);
                    }
                }
                RData::TXT(txt) => {
                    if let Some(label) = instance_label(&r.name, service) {
                        let a = entry(&mut out, label, service);
                        for (k, v) in txt.attributes() {
                            // An empty TXT (a single empty string) has no keys.
                            if k.is_empty() {
                                continue;
                            }
                            a.txt
                                .entry(k.to_ascii_lowercase())
                                .or_insert(v.unwrap_or_default());
                        }
                    }
                }
                _ => {}
            }
        }
        for a in &mut out {
            let Some(target) = &a.target else { continue };
            for r in &records {
                if let RData::A(rec) = &r.rdata {
                    if r.name.to_string().eq_ignore_ascii_case(target) {
                        let ip = Ipv4Addr::from(rec.address);
                        if !a.addrs.contains(&ip) {
                            a.addrs.push(ip);
                        }
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::mdns::{parse_response, ptr_query, srv_txt_query, Answer};
    use super::*;
    use simple_dns::{Packet, QTYPE, TYPE};

    /// A legacy-unicast answer laid out by hand as mDNSResponder sends it:
    /// question echoed, PTR in the answers, then SRV, TXT and two A records in
    /// the additional records, with name compression throughout.
    fn golden_answer() -> Vec<u8> {
        let mut p: Vec<u8> = vec![
            0x12, 0x34, 0x84, 0x00, // id, flags: response, authoritative
            0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x04, // qd 1, an 1, ns 0, ar 4
        ];
        // 12: _devbridge._tcp.local PTR IN ("local" at 28)
        p.extend_from_slice(b"\x0a_devbridge\x04_tcp\x05local\x00\x00\x0c\x00\x01");
        // 39: PTR -> Studio._devbridge._tcp.local ("Studio" at 51)
        p.extend_from_slice(b"\xc0\x0c\x00\x0c\x00\x01\x00\x00\x00\x0a\x00\x09");
        p.extend_from_slice(b"\x06Studio\xc0\x0c");
        // 60: SRV 0 0 8080 Studio.local (the host label "Studio" at 78)
        p.extend_from_slice(b"\xc0\x33\x00\x21\x80\x01\x00\x00\x00\x0a\x00\x0f");
        p.extend_from_slice(b"\x00\x00\x00\x00\x1f\x90\x06Studio\xc0\x1c");
        // 87: TXT id, name, proto, port, ver
        p.extend_from_slice(b"\xc0\x33\x00\x10\x80\x01\x00\x00\x11\x94\x00\x32");
        p.extend_from_slice(b"\x09id=abc123\x0bname=Studio\x07proto=2\x09port=8080\x09ver=0.7.0");
        // 149, 165: A records for Studio.local on two interfaces
        p.extend_from_slice(b"\xc0\x4e\x00\x01\x80\x01\x00\x00\x00\x0a\x00\x04\xc0\xa8\x1d\x94");
        p.extend_from_slice(b"\xc0\x4e\x00\x01\x80\x01\x00\x00\x00\x0a\x00\x04\x0a\x00\x00\x07");
        assert_eq!(p.len(), 181);
        p
    }

    #[test]
    fn parses_the_golden_answer() {
        let answers = parse_response(&golden_answer());
        assert_eq!(answers.len(), 1);
        let a = &answers[0];
        assert_eq!(a.instance, "Studio._devbridge._tcp.local");
        assert_eq!(a.label, "Studio");
        assert_eq!(a.target.as_deref(), Some("Studio.local"));
        assert_eq!(a.port, Some(8080));
        let txt: Vec<(&str, &str)> = a
            .txt
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            txt,
            [
                ("id", "abc123"),
                ("name", "Studio"),
                ("port", "8080"),
                ("proto", "2"),
                ("ver", "0.7.0")
            ]
        );
        assert_eq!(
            a.addrs,
            [Ipv4Addr::new(192, 168, 29, 148), Ipv4Addr::new(10, 0, 0, 7)]
        );
    }

    /// A real legacy-unicast answer from macOS 26 mDNSResponder to a PTR query
    /// for `_ssh._tcp.local` from an ephemeral port (captured on a LAN, with the
    /// Mac's name and IPv6 addresses replaced by same-length stand-ins): PTR,
    /// then SRV, an empty TXT, a `_device-info` TXT, two AAAA and an A in the
    /// additional records; cache-flush bits clear, TTL 10, as RFC 6762 §6.7 says.
    const REAL_SSH_ANSWER: &str = concat!(
        "424284000001000100000006045f737368045f746370056c6f63616c00000c0001c00c000c00010000000a0016135374",
        "7564696fe2809973204d6163206d696e69c00cc02d002100010000000a00190000000000161053747564696f732d4d61",
        "632d6d696e69c016c02d001000010000000a0001001353747564696fe2809973204d6163206d696e690c5f6465766963",
        "652d696e666fc011001000010000000a00230e6d6f64656c3d4d616331362c31300a6f7378766572733d32350869636f",
        "6c6f723d30c055001c00010000000a0010fe800000000000000000000000000001c055001c00010000000a001020010d",
        "b8000000000000000000000001c055000100010000000a0004c0a81d94",
    );

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn parses_a_real_mdnsresponder_answer() {
        let packet = unhex(REAL_SSH_ANSWER);
        let answers = super::mdns::parse_service(&packet, &["_ssh", "_tcp", "local"]);
        assert_eq!(answers.len(), 1, "{answers:?}");
        let a = &answers[0];
        assert_eq!(a.label, "Studio\u{2019}s Mac mini");
        assert_eq!(a.instance, "Studio\u{2019}s Mac mini._ssh._tcp.local");
        assert_eq!(a.target.as_deref(), Some("Studios-Mac-mini.local"));
        assert_eq!(a.port, Some(22));
        assert!(a.txt.is_empty(), "{:?}", a.txt);
        assert_eq!(a.addrs, [Ipv4Addr::new(192, 168, 29, 148)]);
        // It is not a devbridge answer.
        assert!(parse_response(&packet).is_empty());
        // The same label in a follow-up query survives the round trip.
        let q = srv_txt_query(1, &a.label);
        let p = Packet::parse(&q).unwrap();
        assert_eq!(
            p.questions[0].qname.get_labels()[0].to_string(),
            "Studio\u{2019}s Mac mini"
        );
    }

    #[test]
    fn junk_and_unrelated_packets_give_nothing() {
        assert!(parse_response(&[]).is_empty());
        assert!(parse_response(&[0xde, 0xad, 0xbe, 0xef]).is_empty());
        assert!(parse_response(&golden_answer()[..100]).is_empty());
        // Our own query: no answers.
        assert!(parse_response(&ptr_query(7)).is_empty());
        // Another service's PTR, SRV and TXT.
        let mut other = golden_answer();
        let i = other.windows(10).position(|w| w == b"_devbridge").unwrap();
        other[i..i + 10].copy_from_slice(b"_airplay__");
        assert!(parse_response(&other).is_empty());
    }

    #[test]
    fn queries_are_legacy_unicast() {
        let q = ptr_query(0xbeef);
        // Header: the id, a standard query with no flags, one question.
        assert_eq!(&q[..6], &[0xbe, 0xef, 0x00, 0x00, 0x00, 0x01]);
        let p = Packet::parse(&q).unwrap();
        assert_eq!(p.questions.len(), 1);
        let qu = &p.questions[0];
        assert_eq!(qu.qname.to_string(), SERVICE);
        assert_eq!(qu.qtype, QTYPE::TYPE(TYPE::PTR));
        assert!(!qu.unicast_response);
        assert!(p.answers.is_empty());

        let q = srv_txt_query(9, "Adi's Mac.mini");
        let p = Packet::parse(&q).unwrap();
        let types: Vec<QTYPE> = p.questions.iter().map(|q| q.qtype).collect();
        assert_eq!(types, [QTYPE::TYPE(TYPE::SRV), QTYPE::TYPE(TYPE::TXT)]);
        let labels: Vec<String> = p.questions[0]
            .qname
            .get_labels()
            .iter()
            .map(|l| l.to_string())
            .collect();
        assert_eq!(labels, ["Adi's Mac.mini", "_devbridge", "_tcp", "local"]);
        assert!(srv_txt_query(9, &"x".repeat(64)).is_empty());
    }

    #[test]
    fn hosts_and_candidates() {
        let a = parse_response(&golden_answer()).remove(0);
        let src: IpAddr = "192.168.29.148".parse().unwrap();
        let mask = Ipv4Addr::new(255, 255, 255, 0);
        let lan = Some((Ipv4Addr::new(192, 168, 29, 40), mask));
        let other = Some((Ipv4Addr::new(10, 0, 0, 5), mask));
        let far = Some((Ipv4Addr::new(172, 16, 0, 5), Ipv4Addr::new(255, 255, 0, 0)));
        let fallback: IpAddr = "172.16.9.9".parse().unwrap();
        assert_eq!(pick_host(&a.addrs, lan, fallback), src);
        assert_eq!(pick_host(&a.addrs, other, src).to_string(), "10.0.0.7");
        assert_eq!(pick_host(&a.addrs, far, fallback), fallback);
        assert_eq!(pick_host(&a.addrs, None, fallback), fallback);

        let c = candidate(&a, lan, src).unwrap();
        assert_eq!(
            c,
            Candidate {
                agent_id: "abc123".into(),
                name: "Studio".into(),
                host: src,
                port: 8080,
                ver: Some("0.7.0".into()),
            }
        );
        // No TXT yet: not a candidate (a follow-up asks).
        let bare = Answer {
            txt: Default::default(),
            ..a.clone()
        };
        assert_eq!(candidate(&bare, lan, src), None);
        // TXT but no SRV: the TXT port; no TXT name: the instance label.
        let mut no_srv = Answer {
            port: None,
            target: None,
            addrs: vec![],
            ..a.clone()
        };
        no_srv.txt.remove("name");
        let c = candidate(&no_srv, lan, src).unwrap();
        assert_eq!((c.port, c.name.as_str(), c.host), (8080, "Studio", src));
    }

    #[test]
    fn merging_follow_up_answers() {
        let full = parse_response(&golden_answer()).remove(0);
        let mut a = Answer {
            instance: full.instance.clone(),
            label: full.label.clone(),
            ..Default::default()
        };
        a.merge(Answer {
            txt: full.txt.clone(),
            ..Default::default()
        });
        assert_eq!(a.port, None);
        a.merge(full.clone());
        a.merge(full.clone());
        assert_eq!(a, full);
    }

    #[test]
    fn health_gives_protocol_and_version() {
        let c = Candidate {
            agent_id: "abc".into(),
            name: "Studio".into(),
            host: "127.0.0.1".parse().unwrap(),
            port: 7300,
            ver: Some("0.7.0".into()),
        };
        let health = |v: serde_json::Value| -> Health { serde_json::from_value(v).unwrap() };
        let h = health(serde_json::json!({
            "ok": true, "version": "0.7.1", "protocol": 2, "agentId": "abc"
        }));
        let f = found_mac(&c, &h).unwrap();
        assert_eq!((f.protocol, f.version.as_str()), (2, "0.7.1"));
        let h = health(serde_json::json!({ "ok": true, "protocol": 1 }));
        let f = found_mac(&c, &h).unwrap();
        assert_eq!((f.protocol, f.version.as_str()), (1, "0.7.0"));
        let h = health(serde_json::json!({ "ok": true, "protocol": 2, "agentId": "other" }));
        assert_eq!(found_mac(&c, &h), None);
    }

    #[test]
    fn targets() {
        assert_eq!(Target::parse(""), Target::Multicast);
        assert_eq!(Target::parse("  "), Target::Multicast);
        assert_eq!(Target::parse("off"), Target::Off);
        assert_eq!(Target::parse("OFF"), Target::Off);
        assert_eq!(Target::parse("127.0.0.1"), Target::Off);
        assert_eq!(Target::parse("localhost:5353"), Target::Off);
        assert_eq!(
            Target::parse(" 127.0.0.1:5399 "),
            Target::Unicast("127.0.0.1:5399".parse().unwrap())
        );
        assert_eq!(
            Target::parse("[::1]:5399"),
            Target::Unicast("[::1]:5399".parse().unwrap())
        );
    }
}
