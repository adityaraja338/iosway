//! Wake-on-LAN for the Mac, from the `wake` details saved in config.json
//! (`GET /info` `wake` at pairing, refreshed by `doctor` and `ensure_ready`).
//!
//! The magic packet (6 × 0xFF, then 16 copies of the MAC address) goes to
//! `255.255.255.255:9` and to the Mac's directed broadcast
//! (`address | !netmask`) on ports 9 and 7, from each local IPv4 interface
//! (`set_broadcast`), three times 300 ms apart. A Wi-Fi Mac usually can't wake
//! from it (a Bonjour Sleep Proxy may still wake it); "Wake for network access"
//! must be on.

use std::time::Duration;

use crate::config::Config;
use crate::error::Result;
use crate::types::WakeInfo;

/// How long [`wait_awake`] waits by default.
pub const WAIT: Duration = Duration::from_secs(30);
/// Between the three sends.
pub const RESEND_GAP: Duration = Duration::from_millis(300);
/// The UDP ports the packet goes to (the limited broadcast uses only 9).
pub const PORTS: [u16; 2] = [9, 7];

/// The 102-byte magic packet for `mac`.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let _ = mac;
    todo!("W3")
}

/// "aa:bb:cc:dd:ee:ff" (or with `-`), case-insensitive, to bytes. None if malformed.
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let _ = s;
    todo!("W3")
}

/// Sends the magic packet for `info` as the module docs say. An error only when
/// `info.mac` is malformed or no packet could be sent at all.
pub async fn send(info: &WakeInfo) -> Result<()> {
    let _ = info;
    todo!("W3")
}

/// Polls the agent's `/health` every second until it answers (true) or
/// `timeout` passes (false).
pub async fn wait_awake(cfg: &Config, timeout: Duration) -> bool {
    let _ = (cfg, timeout);
    todo!("W3")
}
