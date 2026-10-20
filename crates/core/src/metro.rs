//! Metro on this PC, as the Mac sees it.

use std::time::Duration;

use crate::config::Config;
use crate::error::Result;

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
    todo!()
}

/// Whether Metro answers on this PC: `GET http://127.0.0.1:<port>/status` with a
/// plain client (no devbridge headers), 2 s timeout, and the body contains
/// "running". Any error means false.
pub async fn metro_running(port: u16) -> bool {
    todo!()
}

/// `http://<host>:<port>`, the `metroUrl` sent to `/run`.
pub fn metro_url(host: &str, port: u16) -> String {
    format!("http://{host}:{port}")
}
