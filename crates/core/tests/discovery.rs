//! Discovery against an in-test mDNS responder (and `test/fakes/dns-sd.js` once
//! it exists), reached through `IOSWAY_MDNS_TARGET`, so nothing here touches
//! the real network. Each candidate's `/health` is a tiny HTTP server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iosway_core::discovery::{self, FoundMac, TARGET_ENV};
use simple_dns::rdata::{RData, A, PTR, SRV, TXT};
use simple_dns::{Label, Name, Packet, ResourceRecord, CLASS, QTYPE, TYPE};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

/// `IOSWAY_MDNS_TARGET` is process-wide: one test at a time.
static ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const QUICK: Duration = Duration::from_millis(600);

/// One registration the responder answers for.
#[derive(Clone)]
struct Reg {
    /// The instance label ("Studio" in `Studio._iosway._tcp.local`).
    label: String,
    id: String,
    /// The TXT `name`; None leaves the key out.
    name: Option<String>,
    port: u16,
}

fn reg(label: &str, id: &str, port: u16) -> Reg {
    Reg {
        label: label.into(),
        id: id.into(),
        name: Some(label.into()),
        port,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// PTR in the answers, SRV, TXT and A in the additional records.
    Full,
    /// PTR only; SRV and TXT only when asked for them by name.
    Bare,
}

struct Responder {
    addr: SocketAddr,
    /// The question types of every query received, per packet.
    queries: Arc<Mutex<Vec<Vec<QTYPE>>>>,
}

fn instance(label: &str) -> Name<'static> {
    let mut labels = vec![Label::new_unchecked(label.as_bytes().to_vec())];
    for l in ["_iosway", "_tcp", "local"] {
        labels.push(Label::new_unchecked(l.as_bytes()));
    }
    Name::new_with_labels(&labels).into_owned()
}

fn rr(name: Name<'static>, rdata: RData<'static>) -> ResourceRecord<'static> {
    ResourceRecord::new(name, CLASS::IN, 10, rdata)
}

fn srv_txt_a(r: &Reg) -> Vec<ResourceRecord<'static>> {
    let host = Name::new_unchecked("mac-host.local").into_owned();
    let mut txt = TXT::new();
    let mut strings = vec![
        format!("id={}", r.id),
        "proto=2".to_string(),
        format!("port={}", r.port),
        "ver=0.7.0".to_string(),
    ];
    if let Some(n) = &r.name {
        strings.push(format!("name={n}"));
    }
    for s in strings {
        txt.add_char_string(s.try_into().unwrap());
    }
    vec![
        rr(
            instance(&r.label),
            RData::SRV(SRV {
                priority: 0,
                weight: 0,
                port: r.port,
                target: host.clone(),
            }),
        ),
        rr(instance(&r.label), RData::TXT(txt.into_owned())),
        rr(
            host,
            RData::A(A {
                address: u32::from(std::net::Ipv4Addr::LOCALHOST),
            }),
        ),
    ]
}

/// A UDP responder on 127.0.0.1 answering legacy-unicast queries for `regs`,
/// one packet per registration. With `junk`, garbage and a truncated packet go
/// first.
async fn responder(regs: Vec<Reg>, style: Style, junk: bool) -> Responder {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    let queries = Arc::new(Mutex::new(Vec::new()));
    let log = queries.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 9000];
        while let Ok((n, from)) = sock.recv_from(&mut buf).await {
            let Ok(q) = Packet::parse(&buf[..n]) else {
                continue;
            };
            log.lock()
                .unwrap()
                .push(q.questions.iter().map(|q| q.qtype).collect());
            if junk {
                let _ = sock.send_to(b"\xde\xad\xbe\xef junk", from).await;
                let _ = sock
                    .send_to(&[0x12, 0x34, 0x84, 0x00, 0, 1, 0, 1], from)
                    .await;
            }
            for question in &q.questions {
                let qname = question.qname.to_string();
                for r in &regs {
                    let mut reply = Packet::new_reply(q.id());
                    reply.questions.push(question.clone().into_owned());
                    if question.qtype == QTYPE::TYPE(TYPE::PTR) && qname == discovery::SERVICE {
                        reply.answers.push(rr(
                            Name::new_unchecked(discovery::SERVICE).into_owned(),
                            RData::PTR(PTR(instance(&r.label))),
                        ));
                        if style == Style::Full {
                            reply.additional_records.extend(srv_txt_a(r));
                        }
                    } else if question.qtype == QTYPE::TYPE(TYPE::SRV)
                        && question.qname == instance(&r.label)
                    {
                        // The follow-up: SRV and TXT, A in the additional records.
                        let mut recs = srv_txt_a(r);
                        let a = recs.pop().unwrap();
                        reply.answers.extend(recs);
                        reply.additional_records.push(a);
                    } else {
                        continue;
                    }
                    let bytes = reply.build_bytes_vec_compressed().unwrap();
                    let _ = sock.send_to(&bytes, from).await;
                }
            }
        }
    });
    Responder { addr, queries }
}

/// An agent's `/health` on 127.0.0.1: protocol 2, version 0.7.1, this id.
async fn health_server(id: &str) -> u16 {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    let body = serde_json::json!({
        "ok": true, "name": "iosway-host", "version": "0.7.1", "protocol": 2,
        "protocolMin": 1, "protocolMax": 2, "agentId": id, "platform": "darwin"
    })
    .to_string();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = tcp.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    port
}

fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn target(addr: SocketAddr) {
    std::env::set_var(TARGET_ENV, addr.to_string());
}

fn localhost() -> std::net::IpAddr {
    "127.0.0.1".parse().unwrap()
}

#[tokio::test]
async fn answers_with_additional_records() {
    let _env = ENV.lock().await;
    let port = health_server("id-studio").await;
    let r = responder(vec![reg("Studio", "id-studio", port)], Style::Full, false).await;
    target(r.addr);

    let found = discovery::browse(QUICK).await.unwrap();
    assert_eq!(
        found,
        [FoundMac {
            agent_id: "id-studio".into(),
            name: "Studio".into(),
            host: localhost(),
            port,
            protocol: 2,
            version: "0.7.1".into(),
        }]
    );
    // Three PTR queries over the timeout, no follow-up needed.
    let queries = r.queries.lock().unwrap().clone();
    let ptr = vec![QTYPE::TYPE(TYPE::PTR)];
    assert_eq!(queries, [ptr.clone(), ptr.clone(), ptr]);
}

#[tokio::test]
async fn answers_without_additional_records_get_a_follow_up() {
    let _env = ENV.lock().await;
    let port = health_server("id-mini").await;
    let mut mini = reg("Adi's Mac mini", "id-mini", port);
    mini.name = None;
    let r = responder(vec![mini], Style::Bare, false).await;
    target(r.addr);

    let found = discovery::browse(QUICK).await.unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].agent_id, "id-mini");
    // No TXT name: the instance label.
    assert_eq!(found[0].name, "Adi's Mac mini");
    assert_eq!((found[0].host, found[0].port), (localhost(), port));
    let queries = r.queries.lock().unwrap().clone();
    let follow = vec![QTYPE::TYPE(TYPE::SRV), QTYPE::TYPE(TYPE::TXT)];
    assert_eq!(
        queries.iter().filter(|q| **q == follow).count(),
        1,
        "one follow-up: {queries:?}"
    );
}

#[tokio::test]
async fn two_agents_sorted_by_name_and_a_dead_one_left_out() {
    let _env = ENV.lock().await;
    let zeta = health_server("id-zeta").await;
    let alpha = health_server("id-alpha").await;
    let regs = vec![
        reg("Zeta", "id-zeta", zeta),
        reg("alpha", "id-alpha", alpha),
        reg("Gone", "id-gone", closed_port()),
    ];
    let r = responder(regs, Style::Full, false).await;
    target(r.addr);

    let found = discovery::browse(QUICK).await.unwrap();
    let got: Vec<(&str, &str, u16)> = found
        .iter()
        .map(|f| (f.name.as_str(), f.agent_id.as_str(), f.port))
        .collect();
    assert_eq!(
        got,
        [("alpha", "id-alpha", alpha), ("Zeta", "id-zeta", zeta)]
    );
}

#[tokio::test]
async fn the_same_id_twice_is_one_mac() {
    let _env = ENV.lock().await;
    let port = health_server("id-studio").await;
    let regs = vec![
        reg("Studio", "id-studio", port),
        // The same agent after a name conflict ("Studio (2)").
        reg("Studio (2)", "id-studio", port),
    ];
    let r = responder(regs, Style::Full, false).await;
    target(r.addr);

    let found = discovery::browse(QUICK).await.unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].agent_id, "id-studio");
}

#[tokio::test]
async fn junk_packets_are_ignored() {
    let _env = ENV.lock().await;
    let port = health_server("id-studio").await;
    let r = responder(vec![reg("Studio", "id-studio", port)], Style::Full, true).await;
    target(r.addr);
    let found = discovery::browse(QUICK).await.unwrap();
    assert_eq!(found.len(), 1, "{found:?}");

    // Only junk: nothing, and no error.
    let r = responder(vec![], Style::Full, true).await;
    target(r.addr);
    assert_eq!(discovery::browse(QUICK).await.unwrap(), []);
}

#[tokio::test]
async fn nobody_answers() {
    let _env = ENV.lock().await;
    // A UDP port nothing listens on (Windows then reports a reset on receive).
    let free = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = free.local_addr().unwrap();
    drop(free);
    target(addr);
    let start = Instant::now();
    assert_eq!(discovery::browse(QUICK).await.unwrap(), []);
    assert!(start.elapsed() < QUICK + Duration::from_secs(1));
    assert_eq!(discovery::find("id-x", QUICK).await.unwrap(), None);
}

#[tokio::test]
async fn find_stops_as_soon_as_the_mac_answers() {
    let _env = ENV.lock().await;
    let studio = health_server("id-studio").await;
    let other = health_server("id-other").await;
    let regs = vec![
        reg("Other", "id-other", other),
        reg("Studio", "id-studio", studio),
    ];
    let r = responder(regs, Style::Bare, false).await;
    target(r.addr);

    let start = Instant::now();
    let found = discovery::find("id-studio", Duration::from_secs(3))
        .await
        .unwrap()
        .expect("found");
    assert!(
        start.elapsed() < Duration::from_millis(1500),
        "{:?}",
        start.elapsed()
    );
    assert_eq!((found.agent_id.as_str(), found.port), ("id-studio", studio));

    let start = Instant::now();
    assert_eq!(discovery::find("id-nobody", QUICK).await.unwrap(), None);
    assert!(start.elapsed() >= QUICK);
}

#[tokio::test]
async fn off_finds_nothing() {
    let _env = ENV.lock().await;
    let port = health_server("id-studio").await;
    let r = responder(vec![reg("Studio", "id-studio", port)], Style::Full, false).await;
    for off in ["off", "not-an-address"] {
        std::env::set_var(TARGET_ENV, off);
        let start = Instant::now();
        assert_eq!(discovery::browse(QUICK).await.unwrap(), []);
        assert_eq!(discovery::find("id-studio", QUICK).await.unwrap(), None);
        assert!(start.elapsed() < Duration::from_millis(200));
    }
    assert!(r.queries.lock().unwrap().is_empty());
}

/// Here, not in a file of its own: it sets `IOSWAY_MDNS_TARGET`, so it takes
/// this file's lock.
#[tokio::test]
async fn list_moves_a_mac_found_at_a_new_address() {
    use iosway_core::{config::key, macs, Config, ConfigStore};
    let _env = ENV.lock().await;
    let moved = health_server("id-studio").await;
    let mini = health_server("id-mini").await;
    let r = responder(vec![reg("Studio", "id-studio", moved)], Style::Full, false).await;
    target(r.addr);

    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path());
    let saved = |host: &str, port: u16, id: &str, name: &str| {
        let mut cfg = Config::new(host, port, "t", "abc");
        cfg.agent_id = Some(id.into());
        cfg.mac_name = Some(name.into());
        cfg
    };
    // Studio's old address answers nothing; Mini (current) answers where saved.
    store
        .save(&saved("localhost", closed_port(), "id-studio", "Studio"))
        .unwrap();
    store
        .save(&saved("127.0.0.1", mini, "id-mini", "Mini"))
        .unwrap();

    let start = Instant::now();
    let list = macs::list(&store).await;
    // The probes and the browse run at once: about one browse, not the sum.
    assert!(
        start.elapsed() < Duration::from_millis(3200),
        "{:?}",
        start.elapsed()
    );
    let paired: Vec<(&str, u16, bool)> = list
        .paired
        .iter()
        .map(|r| (r.cfg.host.as_str(), r.cfg.port, r.current))
        .collect();
    assert_eq!(
        paired,
        [("127.0.0.1", mini, true), ("127.0.0.1", moved, false)]
    );
    assert!(list.nearby.is_empty(), "{:?}", list.nearby);
    assert!(list.before.is_empty());

    let studio = store.find_mac("id-studio").unwrap();
    assert_eq!((studio.host.as_str(), studio.port), ("127.0.0.1", moved));
    assert_eq!(store.current_key().as_deref(), Some("id-mini"));
    assert_eq!(
        store.macs().iter().map(key).collect::<Vec<_>>(),
        ["id-studio", "id-mini"]
    );
}

/// Kills the fake when the test ends, pass or fail.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `test/fakes/dns-sd.js` (W2) answers legacy queries for its registration on
/// 127.0.0.1:$IOSWAY_FAKE_MDNS_PORT. Skips until that fake exists, or when
/// node isn't installed.
#[tokio::test]
async fn the_fake_dns_sd_is_found() {
    let fake = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test/fakes/dns-sd.js");
    if !fake.exists() {
        eprintln!("skipped: {} doesn't exist yet", fake.display());
        return;
    }
    let _env = ENV.lock().await;
    let port = health_server("fake-agent-id").await;
    let udp = {
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.local_addr().unwrap().port()
    };
    let spawned = std::process::Command::new("node")
        .arg(&fake)
        .args(["-R", "Test Mac", "_iosway._tcp", "local"])
        .arg(port.to_string())
        .args(["id=fake-agent-id", "name=Test Mac", "proto=2"])
        .arg(format!("port={port}"))
        .arg("ver=0.7.0")
        .env("IOSWAY_FAKE_MDNS_PORT", udp.to_string())
        .env_remove("IOSWAY_FAKE_LOG")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    let _child = match spawned {
        Ok(c) => Child(c),
        Err(e) => {
            eprintln!("skipped: can't run node: {e}");
            return;
        }
    };
    target(SocketAddr::from(([127, 0, 0, 1], udp)));

    // The fake needs a moment to start listening.
    let deadline = Instant::now() + Duration::from_secs(15);
    let found = loop {
        let found = discovery::browse(QUICK).await.unwrap();
        if !found.is_empty() || Instant::now() > deadline {
            break found;
        }
    };
    assert_eq!(found.len(), 1, "{found:?}");
    let f = &found[0];
    assert_eq!(f.agent_id, "fake-agent-id");
    assert_eq!(f.name, "Test Mac");
    assert_eq!((f.host, f.port, f.protocol), (localhost(), port, 2));

    let again = discovery::find("fake-agent-id", Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(again.as_ref(), Some(f));
}

/// The real network, by hand only (`cargo test -p iosway-core --test
/// discovery -- --ignored --nocapture`): multicast from every interface; prints
/// what answered. Never fails on an empty network.
#[tokio::test]
#[ignore]
async fn real_network() {
    let _env = ENV.lock().await;
    std::env::remove_var(TARGET_ENV);
    let start = Instant::now();
    let found = discovery::browse(discovery::DEFAULT_TIMEOUT).await.unwrap();
    eprintln!(
        "{} Mac(s) in {:?}: {found:#?}",
        found.len(),
        start.elapsed()
    );
    for i in iosway_core::netif::ipv4_interfaces() {
        let virt = iosway_core::netif::is_virtual(&i.name);
        eprintln!(
            "interface {:?} {} {} virtual={virt}",
            i.name, i.addr, i.netmask
        );
    }
}
