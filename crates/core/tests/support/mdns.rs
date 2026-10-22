//! A tiny mDNS responder for the core's tests, reached through
//! `DEVBRIDGE_MDNS_TARGET=127.0.0.1:<port>`: it answers every query with one
//! devbridge agent (PTR, plus SRV, TXT and A in the additional records), like
//! `dns-sd -R` would.

use std::net::Ipv4Addr;

use simple_dns::rdata::{RData, A, PTR, SRV, TXT};
use simple_dns::{Name, Packet, ResourceRecord, CLASS};

/// The agent the responder announces.
#[derive(Clone, Debug)]
pub struct Announce {
    pub agent_id: String,
    pub name: String,
    pub port: u16,
    pub addr: Ipv4Addr,
}

/// Starts the responder on `127.0.0.1:<ephemeral>` (a thread, for the life of
/// the test process) and returns its address as `DEVBRIDGE_MDNS_TARGET` wants it.
pub fn responder(announce: Announce) -> String {
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let addr = sock.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut buf = [0u8; 9000];
        loop {
            let Ok((n, from)) = sock.recv_from(&mut buf) else {
                return;
            };
            let Ok(query) = Packet::parse(&buf[..n]) else {
                continue;
            };
            if let Some(reply) = answer(&query, &announce) {
                let _ = sock.send_to(&reply, from);
            }
        }
    });
    addr
}

fn answer(query: &Packet<'_>, a: &Announce) -> Option<Vec<u8>> {
    let service = "_devbridge._tcp.local";
    let instance = format!("{}.{service}", a.name);
    let host = format!("{}.local", a.name.replace(' ', "-"));
    let txt_strings = [
        format!("id={}", a.agent_id),
        format!("name={}", a.name),
        "proto=2".to_string(),
        format!("port={}", a.port),
        "ver=0.7.0".to_string(),
    ];

    let mut reply = Packet::new_reply(query.id());
    for q in &query.questions {
        reply.questions.push(q.clone());
    }
    let ttl = 120;
    reply.answers.push(ResourceRecord::new(
        Name::new_unchecked(service),
        CLASS::IN,
        ttl,
        RData::PTR(PTR(Name::new_unchecked(&instance))),
    ));
    reply.additional_records.push(ResourceRecord::new(
        Name::new_unchecked(&instance),
        CLASS::IN,
        ttl,
        RData::SRV(SRV {
            priority: 0,
            weight: 0,
            port: a.port,
            target: Name::new_unchecked(&host),
        }),
    ));
    let mut txt = TXT::new();
    for s in &txt_strings {
        txt.add_string(s).ok()?;
    }
    reply.additional_records.push(ResourceRecord::new(
        Name::new_unchecked(&instance),
        CLASS::IN,
        ttl,
        RData::TXT(txt),
    ));
    reply.additional_records.push(ResourceRecord::new(
        Name::new_unchecked(&host),
        CLASS::IN,
        ttl,
        RData::A(A {
            address: u32::from(a.addr),
        }),
    ));
    reply.build_bytes_vec().ok()
}
