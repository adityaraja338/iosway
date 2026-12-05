//! Versions, the wire protocol range and the default ports, plus the protocol
//! compatibility rule and its messages (see "Versioning" in docs/protocol.md).

use crate::types::Health;

/// This client's version: the Cargo workspace version, which always equals
/// package.json (and `VERSION` in `src/common.js`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The newest protocol this client speaks, sent as [`PROTOCOL_HEADER`] with every
/// request and upgrade. Must match `PROTOCOL` in `src/common.js`, the agent's
/// newest (test/version.test.js checks it). See docs/protocol.md.
pub const PROTOCOL: u32 = 5;

/// The oldest agent protocol this client works with: an agent reporting a
/// `protocol` in `[MIN_AGENT_PROTOCOL, PROTOCOL]` is fine ([`protocol_problem`]).
pub const MIN_AGENT_PROTOCOL: u32 = 5;

/// The oldest client protocol the agent serves (`MIN_CLIENT_PROTOCOL` in
/// `src/common.js`; test/version.test.js checks the two are equal). The client
/// doesn't use it; it is here so both halves of the range rule sit together.
pub const MIN_CLIENT_PROTOCOL: u32 = 5;

/// The request header that carries [`PROTOCOL`] (`Config::headers` adds it). The
/// agent answers with `protocol: min(header, its PROTOCOL)`, or its PROTOCOL when
/// the header is missing or below its range (so an old client is told to update).
pub const PROTOCOL_HEADER: &str = "x-iosway-protocol";

/// The agent's port when the config or `--port` doesn't say.
pub const DEFAULT_PORT: u16 = 7878;

/// Metro's port on this PC when `--metro-port` doesn't say.
pub const DEFAULT_METRO_PORT: u16 = 8081;

/// The protocol an agent reports in `/health` or a hello. Agents from before
/// versioning report none and count as 0. Like Node's
/// `Number.isInteger(msg.protocol) ? msg.protocol : 0`, a non-integer counts as 0.
pub fn agent_protocol(msg: &Health) -> i64 {
    match &msg.protocol {
        Some(v) => v
            .as_i64()
            .or_else(|| {
                v.as_f64()
                    .filter(|f| f.fract() == 0.0 && f.abs() < 9.007_199_254_740_992e15)
                    .map(|f| f as i64)
            })
            .unwrap_or(0),
        None => 0,
    }
}

/// `${msg.version}` as Node prints it: a missing version prints "undefined".
fn version_of(msg: &Health) -> &str {
    msg.version.as_deref().unwrap_or("undefined")
}

/// "The Mac runs iosway {version} (protocol {n}). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash"
pub fn mac_too_old(msg: &Health) -> String {
    format!(
        "The Mac runs iosway {} (protocol {}). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash",
        version_of(msg),
        agent_protocol(msg)
    )
}

/// "This PC runs iosway {VERSION} but the Mac expects protocol {n}. Update iosway on this PC."
pub fn pc_too_old(msg: &Health) -> String {
    format!(
        "This PC runs iosway {VERSION} but the Mac expects protocol {}. Update iosway on this PC.",
        agent_protocol(msg)
    )
}

/// Whether the agent has the `/ui` routes the agent tools use (protocol 3).
pub fn ui_supported(msg: &Health) -> bool {
    agent_protocol(msg) >= 3
}

/// The message when [`ui_supported`] is false.
pub const UI_HOST_TOO_OLD: &str = "The Mac's iosway-host is too old for agent tools. Update it on the Mac: npm i -g iosway-host@latest";

/// Whether the agent has long press, `grant` and `/crashes` (protocol 4).
pub fn agent_tools_2_supported(msg: &Health) -> bool {
    agent_protocol(msg) >= 4
}

/// The message when [`agent_tools_2_supported`] is false.
pub const AGENT_TOOLS_2_HOST_TOO_OLD: &str = "The Mac's iosway-host is too old for this tool. Update it on the Mac: npm i -g iosway-host@latest";

/// None when this PC can work with the agent: its protocol (from `/health` or a
/// hello) is in `[MIN_AGENT_PROTOCOL, PROTOCOL]`. Below that, including 0 or
/// missing: [`mac_too_old`].
/// Above it: [`pc_too_old`].
pub fn protocol_problem(msg: &Health) -> Option<String> {
    let theirs = agent_protocol(msg);
    if theirs < i64::from(MIN_AGENT_PROTOCOL) {
        Some(mac_too_old(msg))
    } else if theirs > i64::from(PROTOCOL) {
        Some(pc_too_old(msg))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn health(v: Value) -> Health {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn protocol_rules() {
        assert_eq!(
            agent_protocol(&health(json!({ "ok": true, "version": "0.3.0" }))),
            0
        );
        assert_eq!(
            agent_protocol(&health(json!({ "ok": true, "protocol": 1.5 }))),
            0
        );
        assert_eq!(
            agent_protocol(&health(json!({ "ok": true, "protocol": "1" }))),
            0
        );
        assert_eq!(
            agent_protocol(&health(json!({ "ok": true, "protocol": 2.0 }))),
            2
        );
        assert_eq!(
            mac_too_old(&health(json!({ "ok": true }))),
            "The Mac runs iosway undefined (protocol 0). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash"
        );
    }

    /// 5 is fine; 4, 0, missing or anything below is "update the Mac";
    /// above 5 is "update this PC".
    #[test]
    fn protocol_problem_table() {
        let mac = |v: &str, p: i64| {
            format!("The Mac runs iosway {v} (protocol {p}). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash")
        };
        let pc = |p: i64| {
            format!("This PC runs iosway {VERSION} but the Mac expects protocol {p}. Update iosway on this PC.")
        };
        let cases: Vec<(Value, Option<String>)> = vec![
            (
                json!({ "ok": true, "version": "0.6.2", "protocol": 1 }),
                Some(mac("0.6.2", 1)),
            ),
            (
                json!({ "ok": true, "version": "0.7.0", "protocol": 2 }),
                Some(mac("0.7.0", 2)),
            ),
            (
                json!({ "ok": true, "version": "0.4.0", "protocol": 0 }),
                Some(mac("0.4.0", 0)),
            ),
            (
                json!({ "ok": true, "version": "0.3.0" }),
                Some(mac("0.3.0", 0)),
            ),
            (
                json!({ "ok": true, "version": "0.3.0", "protocol": "2" }),
                Some(mac("0.3.0", 0)),
            ),
            (
                json!({ "ok": true, "version": "0.1.0", "protocol": -1 }),
                Some(mac("0.1.0", -1)),
            ),
            (
                json!({ "ok": true, "version": "0.14.0", "protocol": 4 }),
                Some(mac("0.14.0", 4)),
            ),
            (
                json!({ "ok": true, "version": "0.15.0", "protocol": 5 }),
                None,
            ),
            (
                json!({ "ok": true, "version": "9.0.0", "protocol": 6 }),
                Some(pc(6)),
            ),
            (
                json!({ "ok": true, "version": "9.0.0", "protocol": 99 }),
                Some(pc(99)),
            ),
        ];
        for (h, want) in cases {
            assert_eq!(protocol_problem(&health(h.clone())), want, "{h}");
        }
        assert_eq!(
            (MIN_AGENT_PROTOCOL, PROTOCOL, MIN_CLIENT_PROTOCOL),
            (5, 5, 5)
        );
        assert_eq!(PROTOCOL_HEADER, "x-iosway-protocol");
    }
}
