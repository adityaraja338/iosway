//! Metro on this PC, as the Mac sees it.

use std::net::{IpAddr, SocketAddr};
use std::ops::RangeInclusive;
use std::path::PathBuf;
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
/// plain client (no iosway headers), 2 s timeout, and the body contains
/// "running". Any error means false.
pub async fn metro_running(port: u16) -> bool {
    match status(port, METRO_STATUS_TIMEOUT).await {
        Some(resp) => resp
            .text()
            .await
            .map(|t| t.contains("running"))
            .unwrap_or(false),
        None => false,
    }
}

/// `GET http://127.0.0.1:<port>/status` with a plain client (no iosway
/// headers, no proxy); None on any error.
async fn status(port: u16, timeout: Duration) -> Option<reqwest::Response> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .no_proxy()
        .build()
        .ok()?;
    let url = format!("http://127.0.0.1:{port}/status");
    client.get(url).send().await.ok()
}

/// The ports the window looks for Metro on.
pub const METRO_PORTS: RangeInclusive<u16> = 8081..=8085;
/// [`metro_at`]'s timeout per port.
pub const FIND_METRO_TIMEOUT: Duration = Duration::from_millis(500);

/// An Expo/React Native Metro found on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundMetro {
    pub port: u16,
    /// From Metro's `X-React-Native-Project-Root` header.
    pub root: PathBuf,
}

/// The Metros answering on [`METRO_PORTS`], checked in parallel, in port order.
pub async fn find_metros() -> Vec<FoundMetro> {
    futures_util::future::join_all(METRO_PORTS.map(metro_at))
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// The Metro on `port`: its `/status` answers `packager-status:running` with
/// an `X-React-Native-Project-Root` header (anything else on the port is None).
/// Metro percent-encodes the header (`C:%5CUsers%5Cme%5Capp` on Windows).
async fn metro_at(port: u16) -> Option<FoundMetro> {
    let resp = status(port, FIND_METRO_TIMEOUT).await?;
    let raw = resp
        .headers()
        .get("x-react-native-project-root")?
        .to_str()
        .ok()?;
    let root = percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .ok()
        .filter(|r| !r.is_empty())?
        .into_owned()
        .into();
    (resp.text().await.ok()?.trim() == "packager-status:running")
        .then_some(FoundMetro { port, root })
}

/// How to start Metro for the project at `root`: `npx expo start --dev-client`
/// when its package.json lists `expo-dev-client` in dependencies or
/// devDependencies, else `npx expo start` (also without a project).
pub fn expo_start_command(root: Option<&std::path::Path>) -> &'static str {
    if root.is_some_and(has_dev_client) {
        "npx expo start --dev-client"
    } else {
        "npx expo start"
    }
}

/// Whether the project at `root` lists `expo-dev-client` in its package.json
/// dependencies or devDependencies (so Metro starts with `--dev-client`).
pub fn has_dev_client(root: &std::path::Path) -> bool {
    std::fs::read(root.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .is_some_and(|pkg| {
            ["dependencies", "devDependencies"]
                .iter()
                .any(|k| pkg[k].get("expo-dev-client").is_some())
        })
}

/// `http://<host>:<port>`, the `devServerUrl` sent to `/run`.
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
    /// The address to put in `devServerUrl`.
    pub ip: String,
    /// Whether the Mac reached Metro there through `/probe` (None if not checked).
    pub reachable: Option<bool>,
    /// When no candidate answered: the EHOSTUNREACH (Local Network) text or the
    /// firewall text from `doctor`, printed yellow before the build.
    pub problem: Option<String>,
}

/// How long [`direct_host`] waits for each `/probe` answer: the agent's own
/// fetch gives up after 3 s, plus time for the answer to come back.
pub const DIRECT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// What `doctor` and [`direct_host`] say when the Mac can't reach Metro at
/// `url` (port `port`) because of `why` (`/probe`'s error, or its status):
/// "The Mac can't reach Metro at {url} ({why})." and two detail lines, each
/// with two leading spaces. For EHOSTUNREACH (macOS Local Network privacy
/// keeping the agent off the network):
/// - "  macOS keeps the host off your network. On the Mac, turn on node in"
/// - "  System Settings › Privacy & Security › Local Network, then run: iosway-host install"
///
/// Otherwise (Windows Firewall drops the packets, which times out):
/// - "  Allow it in Windows Firewall (PowerShell as admin):"
/// - "  New-NetFirewallRule -DisplayName \"Metro {port}\" -Direction Inbound -Protocol TCP -LocalPort {port} -Action Allow -Profile Private"
pub fn unreachable_metro(url: &str, why: &str, port: u16) -> (String, Vec<String>) {
    let details = if why.contains("EHOSTUNREACH") {
        vec![
            "  macOS keeps the host off your network. On the Mac, turn on node in".into(),
            "  System Settings › Privacy & Security › Local Network, then run: iosway-host install"
                .into(),
        ]
    } else {
        vec![
            "  Allow it in Windows Firewall (PowerShell as admin):".into(),
            format!("  New-NetFirewallRule -DisplayName \"Metro {port}\" -Direction Inbound -Protocol TCP -LocalPort {port} -Action Allow -Profile Private"),
        ]
    };
    (
        format!("The Mac can't reach Metro at {url} ({why})."),
        details,
    )
}

/// The candidates of [`direct_host`] after the route address: this PC's
/// other IPv4 addresses on the same subnet as the Mac. None when the Mac's
/// host isn't an IPv4 address (a name, IPv6) or is loopback.
fn same_subnet_addresses(mac_host: &str, route: &str) -> Vec<String> {
    let Ok(IpAddr::V4(mac)) = mac_host.parse::<IpAddr>() else {
        return Vec::new();
    };
    if mac.is_loopback() {
        return Vec::new();
    }
    crate::netif::ipv4_interfaces()
        .into_iter()
        .filter(|i| crate::netif::same_subnet(i.addr, mac, i.netmask))
        .map(|i| i.addr.to_string())
        .filter(|ip| ip != route)
        .fold(Vec::new(), |mut out, ip| {
            if !out.contains(&ip) {
                out.push(ip);
            }
            out
        })
}

/// Picks the PC address the Mac can reach Metro on. Candidates:
/// [`local_address_to`] (the route the OS picks), then this PC's other IPv4
/// addresses on the Mac's subnet (`netif`). All are checked at once through
/// `/probe?url=http://<ip>:<port>/status` ([`DIRECT_PROBE_TIMEOUT`]); the
/// first in candidate order that answers wins (`reachable: Some(true)`). If
/// none answers, the route address with `reachable: Some(false)` and a
/// `problem`: [`unreachable_metro`]'s lines joined with "\n", for the route
/// address's probe. When no probe could be made at all (the agent didn't
/// answer `/probe`), the route address's error is returned. Errors from
/// [`local_address_to`] are returned as they are.
pub async fn direct_host(
    client: &crate::client::Client,
    cfg: &Config,
    port: u16,
) -> Result<DirectHost> {
    let route = local_address_to(cfg).await?;
    let mut candidates = vec![route.clone()];
    candidates.extend(same_subnet_addresses(&cfg.host, &route));
    let probes = candidates.iter().map(|ip| async move {
        let url = format!("{}/status", metro_url(ip, port));
        match tokio::time::timeout(DIRECT_PROBE_TIMEOUT, client.probe(&url)).await {
            Ok(r) => r,
            Err(_) => Ok(crate::types::Probe {
                ok: false,
                error: Some("no answer from the Mac's check".into()),
                ..Default::default()
            }),
        }
    });
    let mut results = futures_util::future::join_all(probes).await;
    if let Some(i) = results.iter().position(|r| r.as_ref().is_ok_and(|p| p.ok)) {
        return Ok(DirectHost {
            ip: candidates.swap_remove(i),
            reachable: Some(true),
            problem: None,
        });
    }
    let why = match results.swap_remove(0) {
        Err(e) => return Err(e),
        // Node: `remote.error || remote.status`
        Ok(p) => match p.error.filter(|e| !e.is_empty()) {
            Some(e) => e,
            None => p
                .status
                .map_or_else(|| "undefined".into(), |s| s.to_string()),
        },
    };
    let (headline, details) = unreachable_metro(&metro_url(&route, port), &why, port);
    let problem = std::iter::once(headline)
        .chain(details)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(DirectHost {
        ip: route,
        reachable: Some(false),
        problem: Some(problem),
    })
}

/// Reloads the app the way Metro's own `r` does: `{"version":2,"method":"reload"}`
/// on `ws://127.0.0.1:{port}/message`.
/// Any failure to reach it is "Metro isn't running on port {port}. Start it in
/// your project's terminal."
pub async fn reload(port: u16) -> Result<()> {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let not_running = || {
        Error::Other(format!(
            "Metro isn't running on port {port}. Start it in your project's terminal."
        ))
    };
    let url = format!("ws://127.0.0.1:{port}/message");
    let (mut ws, _) =
        tokio::time::timeout(METRO_STATUS_TIMEOUT, tokio_tungstenite::connect_async(url))
            .await
            .map_err(|_| not_running())?
            .map_err(|_| not_running())?;
    ws.send(Message::text(r#"{"version":2,"method":"reload"}"#))
        .await
        .map_err(|_| not_running())?;
    let _ = ws.close(None).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[allow(clippy::result_large_err)] // tungstenite's handshake callback type
    async fn reload_sends_metros_reload_message() {
        use futures_util::StreamExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut path = String::new();
            let cb = |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                path = req.uri().path().to_string();
                Ok(res)
            };
            let mut ws = tokio_tungstenite::accept_hdr_async(sock, cb).await.unwrap();
            let mut texts = vec![];
            while let Some(Ok(m)) = ws.next().await {
                if let tokio_tungstenite::tungstenite::Message::Text(t) = m {
                    texts.push(t.to_string());
                }
            }
            (path, texts)
        });
        reload(port).await.unwrap();
        let (path, texts) = server.await.unwrap();
        assert_eq!(path, "/message");
        assert_eq!(texts, [r#"{"version":2,"method":"reload"}"#]);
    }

    #[tokio::test]
    async fn reload_without_metro_says_so() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert_eq!(
            reload(port).await.unwrap_err().to_string(),
            format!("Metro isn't running on port {port}. Start it in your project's terminal.")
        );
    }

    #[test]
    fn start_command_says_dev_client_only_when_listed() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = |pkg: &str| {
            std::fs::write(dir.path().join("package.json"), pkg).unwrap();
            expo_start_command(Some(dir.path()))
        };
        assert_eq!(cmd(r#"{"dependencies":{"expo":"*"}}"#), "npx expo start");
        assert_eq!(
            cmd(r#"{"dependencies":{"expo-dev-client":"*"}}"#),
            "npx expo start --dev-client"
        );
        assert_eq!(
            cmd(r#"{"devDependencies":{"expo-dev-client":"*"}}"#),
            "npx expo start --dev-client"
        );
        assert_eq!(cmd("not json"), "npx expo start");
        assert_eq!(expo_start_command(None), "npx expo start");
    }

    /// A one-shot HTTP server on port 0 answering `response`; returns its port.
    async fn answer_once(response: &'static str) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            sock.write_all(response.as_bytes()).await.unwrap();
        });
        port
    }

    #[tokio::test]
    async fn metro_at_reads_the_project_root() {
        let port = answer_once(
            "HTTP/1.1 200 OK\r\nX-React-Native-Project-Root: /Users/me/app\r\nContent-Length: 23\r\nConnection: close\r\n\r\npackager-status:running",
        )
        .await;
        assert_eq!(
            metro_at(port).await,
            Some(FoundMetro {
                port,
                root: "/Users/me/app".into()
            })
        );
    }

    #[tokio::test]
    async fn metro_at_decodes_the_project_root() {
        let port = answer_once(
            "HTTP/1.1 200 OK\r\nX-React-Native-Project-Root: C:%5CUsers%5Cadi%5Cmy%20app\r\nContent-Length: 23\r\nConnection: close\r\n\r\npackager-status:running",
        )
        .await;
        assert_eq!(
            metro_at(port).await.map(|m| m.root),
            Some(r"C:\Users\adi\my app".into())
        );
    }

    #[tokio::test]
    async fn metro_at_without_the_header_is_none() {
        let port = answer_once(
            "HTTP/1.1 200 OK\r\nContent-Length: 23\r\nConnection: close\r\n\r\npackager-status:running",
        )
        .await;
        assert_eq!(metro_at(port).await, None);
        // Header present but another server's body.
        let port = answer_once(
            "HTTP/1.1 200 OK\r\nX-React-Native-Project-Root: /x\r\nContent-Length: 7\r\nConnection: close\r\n\r\nrunning",
        )
        .await;
        assert_eq!(metro_at(port).await, None);
    }

    #[tokio::test]
    async fn metro_at_closed_port_is_none() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert_eq!(metro_at(port).await, None);
    }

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
