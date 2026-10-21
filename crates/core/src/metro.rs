//! Metro on this PC, as the Mac sees it.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use tokio::net::TcpStream;

use crate::config::Config;
use crate::error::{Error, Result};

/// `local_address_to`'s connect timeout (Node: `timeout: 5000`).
pub const LOCAL_ADDRESS_TIMEOUT: Duration = Duration::from_secs(5);
/// `metro_running`'s timeout (Node: `AbortSignal.timeout(2000)`).
pub const METRO_STATUS_TIMEOUT: Duration = Duration::from_secs(2);

/// The address this PC uses to reach the Mac, which is also the address the Mac
/// should use to reach Metro on this PC (`localAddressTo` in http.js): a TCP
/// connect to the agent's host and port, then the socket's local address with an
/// IPv4-mapped IPv6 address unmapped (`::ffff:1.2.3.4` → `1.2.3.4`).
/// Errors: "Timed out connecting to the Mac" (`Error::Other`) after 5 s; a
/// connect error otherwise (`Error::from_connect`).
pub async fn local_address_to(cfg: &Config) -> Result<String> {
    let connect = TcpStream::connect((cfg.host.as_str(), cfg.port));
    let sock = match tokio::time::timeout(LOCAL_ADDRESS_TIMEOUT, connect).await {
        Err(_) => return Err(Error::Other("Timed out connecting to the Mac".into())),
        Ok(Err(e)) => return Err(Error::from_connect(&cfg.host, cfg.port, e)),
        Ok(Ok(sock)) => sock,
    };
    let local = sock.local_addr()?;
    Ok(unmapped(local).to_string())
}

/// The IP of a socket address, with an IPv4-mapped IPv6 address unmapped.
fn unmapped(addr: SocketAddr) -> IpAddr {
    match addr.ip() {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

/// Whether Metro answers on this PC: `GET http://127.0.0.1:<port>/status` with a
/// plain client (no devbridge headers), 2 s timeout, and the body contains
/// "running". Any error means false.
pub async fn metro_running(port: u16) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(METRO_STATUS_TIMEOUT)
        .no_proxy()
        .build()
    else {
        return false;
    };
    let url = format!("http://127.0.0.1:{port}/status");
    match client.get(url).send().await {
        Ok(resp) => resp
            .text()
            .await
            .map(|t| t.contains("running"))
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// `http://<host>:<port>`, the `metroUrl` sent to `/run`.
pub fn metro_url(host: &str, port: u16) -> String {
    format!("http://{host}:{port}")
}

/// `http://localhost:<mac_port>`, the `devServerUrl` sent to `/run` in tunnel
/// mode (ATS allows plain http to localhost on iOS).
pub fn tunnel_url(mac_port: u16) -> String {
    format!("http://localhost:{mac_port}")
}

/// The PC address picked for direct mode by [`direct_host`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DirectHost {
    /// The address to put in `metroUrl`.
    pub ip: String,
    /// Whether the Mac reached Metro there through `/probe` (None if not checked).
    pub reachable: Option<bool>,
    /// When no candidate answered: the EHOSTUNREACH (Local Network) text or the
    /// firewall text from `doctor`, printed yellow before the build.
    pub problem: Option<String>,
}

/// Picks the PC address the Mac can reach Metro on. Candidates:
/// [`local_address_to`] (the route the OS picks), then this PC's other IPv4
/// addresses on the Mac's subnet (`netif`). All are checked at once through
/// `/probe?url=http://<ip>:<port>/status` (3 s); the first in candidate order
/// that answers wins. If none answers, the route address with a `problem`.
pub async fn direct_host(
    client: &crate::client::Client,
    cfg: &Config,
    port: u16,
) -> Result<DirectHost> {
    let _ = (client, cfg, port);
    todo!("W4")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_urls() {
        assert_eq!(tunnel_url(8081), "http://localhost:8081");
    }

    #[test]
    fn unmaps_ipv4_mapped_addresses() {
        let a = |s: &str| unmapped(s.parse().unwrap()).to_string();
        assert_eq!(a("[::ffff:192.168.1.5]:50000"), "192.168.1.5");
        assert_eq!(a("192.168.1.5:50000"), "192.168.1.5");
        assert_eq!(a("[fe80::1]:50000"), "fe80::1");
        assert_eq!(a("[::1]:1"), "::1");
        assert_eq!(metro_url("10.0.0.2", 8081), "http://10.0.0.2:8081");
    }
}
