//! Wake-on-LAN for the Mac, from the `wake` details saved in config.json
//! (`GET /info` `wake` at pairing, refreshed by `doctor` and `ensure_ready`).
//!
//! The magic packet (6 × 0xFF, then 16 copies of the MAC address) goes to
//! `255.255.255.255:9` and to the Mac's directed broadcast
//! (`address | !netmask`) on ports 9 and 7, from each local IPv4 interface
//! (`set_broadcast`), three times 300 ms apart. A Wi-Fi Mac usually can't wake
//! from it (a Bonjour Sleep Proxy may still wake it); "Wake for network access"
//! must be on.
//!
//! **Test seam:** [`TARGET_ENV`] (`SIMCAST_WAKE_TARGET`): `<ip:port>` sends the
//! three packets unicast there instead (to a mock UDP listener); `off`, or a
//! value that isn't a socket address, sends nothing (and `send` succeeds), so
//! tests never broadcast on the real network.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::{sleep, Instant, MissedTickBehavior};

use crate::client::Client;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::netif;
use crate::types::WakeInfo;

/// How long [`wait_awake`] waits by default.
pub const WAIT: Duration = Duration::from_secs(30);
/// Between the three sends.
pub const RESEND_GAP: Duration = Duration::from_millis(300);
/// The UDP ports the packet goes to (the limited broadcast uses only 9).
pub const PORTS: [u16; 2] = [9, 7];
/// How many times the packets are sent.
pub const SENDS: usize = 3;
/// `SIMCAST_WAKE_TARGET`: `<ip:port>` or `off` (see the module docs).
pub const TARGET_ENV: &str = "SIMCAST_WAKE_TARGET";

/// The 102-byte magic packet for `mac`.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut p = [0xFFu8; 102];
    for i in 0..16 {
        p[6 + i * 6..12 + i * 6].copy_from_slice(&mac);
    }
    p
}

/// "aa:bb:cc:dd:ee:ff" (or with `-`), case-insensitive, to bytes. None if malformed.
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let s = s.trim();
    let sep = if s.contains(':') { ':' } else { '-' };
    let mut out = [0u8; 6];
    let mut parts = s.split(sep);
    for byte in out.iter_mut() {
        let part = parts.next()?;
        if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

/// Whether `mac` is locally administered (bit 0x02 of the first octet), like
/// the `02:00:00:00:00:00` macOS 27 reports to Node for privacy: not the
/// hardware address, so it can't wake the Mac. False when it doesn't parse.
pub fn locally_administered(mac: &str) -> bool {
    parse_mac(mac).is_some_and(|m| m[0] & 0x02 != 0)
}

/// Where the packets go, from [`TARGET_ENV`].
enum Target {
    Broadcast,
    Unicast(SocketAddr),
    Off,
}

fn target_from_env() -> Target {
    match std::env::var(TARGET_ENV) {
        Err(_) => Target::Broadcast,
        Ok(v) if v.trim().is_empty() => Target::Broadcast,
        Ok(v) => v
            .trim()
            .parse::<SocketAddr>()
            .map(Target::Unicast)
            .unwrap_or(Target::Off),
    }
}

/// The destinations for `info`: the limited broadcast on 9, then the directed
/// broadcast on [`PORTS`] when the address and netmask parse.
fn destinations(info: &WakeInfo) -> Vec<SocketAddr> {
    let mut out = vec![SocketAddr::from((Ipv4Addr::BROADCAST, PORTS[0]))];
    let addr = info.address.trim().parse::<Ipv4Addr>();
    let mask = info.netmask.trim().parse::<Ipv4Addr>();
    if let (Ok(addr), Ok(mask)) = (addr, mask) {
        let b = netif::broadcast(addr, mask);
        if b != Ipv4Addr::BROADCAST && b != addr {
            out.extend(PORTS.iter().map(|&p| SocketAddr::from((b, p))));
        }
    }
    out
}

/// Sends the magic packet for `info` as the module docs say. An error only when
/// `info.mac` is malformed or no packet could be sent at all.
pub async fn send(info: &WakeInfo) -> Result<()> {
    let mac = parse_mac(&info.mac).ok_or_else(|| {
        Error::Other(format!(
            "The saved Wake-on-LAN address isn't a MAC address: {}",
            info.mac
        ))
    })?;
    let packet = magic_packet(mac);

    // (socket, destinations) pairs.
    let mut plan: Vec<(UdpSocket, Vec<SocketAddr>)> = Vec::new();
    let mut last_err: Option<std::io::Error> = None;
    match target_from_env() {
        Target::Off => return Ok(()),
        Target::Unicast(to) => {
            let bind: SocketAddr = match to.ip() {
                IpAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
                IpAddr::V6(_) => (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
            };
            let sock = UdpSocket::bind(bind).await?;
            plan.push((sock, vec![to]));
        }
        Target::Broadcast => {
            let dests = destinations(info);
            let mut sources: Vec<Ipv4Addr> = netif::ipv4_interfaces()
                .into_iter()
                .map(|i| i.addr)
                .collect();
            if sources.is_empty() {
                sources.push(Ipv4Addr::UNSPECIFIED);
            }
            for src in sources {
                match UdpSocket::bind((src, 0)).await {
                    Ok(sock) => {
                        if let Err(e) = sock.set_broadcast(true) {
                            last_err = Some(e);
                            continue;
                        }
                        plan.push((sock, dests.clone()));
                    }
                    Err(e) => last_err = Some(e),
                }
            }
        }
    }

    let mut sent = 0usize;
    for round in 0..SENDS {
        if round > 0 {
            sleep(RESEND_GAP).await;
        }
        for (sock, dests) in &plan {
            for to in dests {
                match sock.send_to(&packet, to).await {
                    Ok(_) => sent += 1,
                    Err(e) => last_err = Some(e),
                }
            }
        }
    }
    if sent > 0 {
        return Ok(());
    }
    Err(Error::Other(match last_err {
        Some(e) => format!("Couldn't send the Wake-on-LAN packet: {e}"),
        None => "Couldn't send the Wake-on-LAN packet: no network interface".to_string(),
    }))
}

/// Polls the agent's `/health` every second until it answers (true) or
/// `timeout` passes (false). Any HTTP answer counts, an error status included.
pub async fn wait_awake(cfg: &Config, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let left = (deadline - now).min(Duration::from_secs(1));
        match Client::probe_health(&cfg.host, cfg.port, left).await {
            Ok(_) | Err(Error::Agent { .. }) => return true,
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_packet_layout() {
        let mac = [0x00, 0x1b, 0x63, 0x84, 0x45, 0xe6];
        let p = magic_packet(mac);
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..6], &[0xFF; 6]);
        for i in 0..16 {
            assert_eq!(&p[6 + i * 6..12 + i * 6], &mac, "copy {i}");
        }
    }

    #[test]
    fn mac_parsing() {
        let want = [0xaa, 0xbb, 0xcc, 0x0d, 0xee, 0xff];
        assert_eq!(parse_mac("aa:bb:cc:0d:ee:ff"), Some(want));
        assert_eq!(parse_mac("AA-BB-CC-0D-EE-FF"), Some(want));
        assert_eq!(parse_mac(" aa:BB:cc:0d:Ee:ff\n"), Some(want));
        for bad in [
            "",
            "aa:bb:cc:dd:ee",
            "aa:bb:cc:dd:ee:ff:00",
            "aa:bb:cc:dd:ee:f",
            "aa:bb:cc:dd:ee:fff",
            "aa-bb:cc:dd:ee:ff",
            "gg:bb:cc:dd:ee:ff",
            "aabbccddeeff",
            "+a:bb:cc:dd:ee:ff",
        ] {
            assert_eq!(parse_mac(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn destinations_limited_then_directed() {
        let info = WakeInfo {
            mac: "aa:bb:cc:dd:ee:ff".into(),
            interface: "en0".into(),
            address: "192.168.29.148".into(),
            netmask: "255.255.255.0".into(),
        };
        let d: Vec<String> = destinations(&info).iter().map(|a| a.to_string()).collect();
        assert_eq!(
            d,
            ["255.255.255.255:9", "192.168.29.255:9", "192.168.29.255:7"]
        );
        let bare = WakeInfo {
            mac: "aa:bb:cc:dd:ee:ff".into(),
            ..WakeInfo::default()
        };
        let d: Vec<String> = destinations(&bare).iter().map(|a| a.to_string()).collect();
        assert_eq!(d, ["255.255.255.255:9"]);
    }

    // The only test in this crate's unit tests that sets TARGET_ENV.
    #[tokio::test]
    async fn send_through_the_seam_and_bad_macs() {
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let to = listener.local_addr().unwrap();
        std::env::set_var(TARGET_ENV, to.to_string());
        let info = WakeInfo {
            mac: "00:1B:63:84:45:E6".into(),
            ..WakeInfo::default()
        };
        let start = Instant::now();
        send(&info).await.unwrap();
        assert!(start.elapsed() >= RESEND_GAP * 2);
        let want = magic_packet([0x00, 0x1b, 0x63, 0x84, 0x45, 0xe6]);
        let mut buf = [0u8; 200];
        for _ in 0..SENDS {
            let (n, _) = tokio::time::timeout(Duration::from_secs(2), listener.recv_from(&mut buf))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&buf[..n], &want[..]);
        }

        let bad = WakeInfo {
            mac: "not a mac".into(),
            ..WakeInfo::default()
        };
        let e = send(&bad).await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "The saved Wake-on-LAN address isn't a MAC address: not a mac"
        );

        std::env::set_var(TARGET_ENV, "off");
        send(&info).await.unwrap();
        std::env::remove_var(TARGET_ENV);
    }

    #[tokio::test]
    async fn wait_awake_sees_health_or_gives_up() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = tcp.accept().await {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf).await;
                let body = r#"{"ok":true,"protocol":2}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let mut cfg = Config::new("127.0.0.1", port, "t", "client");
        assert!(wait_awake(&cfg, Duration::from_secs(5)).await);

        // A port nothing listens on: false once the timeout passes.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        cfg.port = free.local_addr().unwrap().port();
        drop(free);
        let start = Instant::now();
        assert!(!wait_awake(&cfg, Duration::from_millis(2500)).await);
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(2400) && took < Duration::from_secs(5),
            "{took:?}"
        );
    }
}
