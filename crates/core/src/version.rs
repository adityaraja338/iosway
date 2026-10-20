//! Versions, the wire protocol number and the default ports, plus the protocol
//! compatibility messages of `src/client/http.js`.

use crate::types::Health;

/// This client's version: the Cargo workspace version, which always equals
/// package.json (and `VERSION` in `src/common.js`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Agent and client are compatible when these are equal. Must match `PROTOCOL`
/// in `src/common.js` (test/version.test.js checks it). See docs/protocol.md.
pub const PROTOCOL: u32 = 1;

/// The agent's port when the config or `--port` doesn't say.
pub const DEFAULT_PORT: u16 = 7878;

/// Metro's port on this PC when `--metro-port` doesn't say.
pub const DEFAULT_METRO_PORT: u16 = 8081;

/// The protocol an agent reports in `/health` or the session hello. Agents from
/// before versioning report none and count as 0. Like Node's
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

/// "The Mac runs devbridge {version} (protocol {n}). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent"
pub fn mac_too_old(msg: &Health) -> String {
    format!(
        "The Mac runs devbridge {} (protocol {}). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent",
        version_of(msg),
        agent_protocol(msg)
    )
}

/// "This PC runs devbridge {VERSION} but the Mac expects protocol {n}. Update devbridge on this PC."
pub fn pc_too_old(msg: &Health) -> String {
    format!(
        "This PC runs devbridge {VERSION} but the Mac expects protocol {}. Update devbridge on this PC.",
        agent_protocol(msg)
    )
}

/// None when this PC can work with the agent. Protocol 0 agents are still used
/// for what they support; a missing endpoint is reported where it's hit.
pub fn protocol_problem(msg: &Health) -> Option<String> {
    let theirs = agent_protocol(msg);
    let mine = i64::from(PROTOCOL);
    if theirs == mine || theirs == 0 {
        None
    } else if theirs < mine {
        Some(mac_too_old(msg))
    } else {
        Some(pc_too_old(msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn health(v: serde_json::Value) -> Health {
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
            protocol_problem(&health(
                json!({ "ok": true, "version": "0.5.0", "protocol": 1 })
            )),
            None
        );
        assert_eq!(
            protocol_problem(&health(json!({ "ok": true, "version": "0.3.0" }))),
            None
        );
        assert_eq!(
            protocol_problem(&health(json!({ "ok": true, "version": "9.0.0", "protocol": 2 }))).unwrap(),
            format!("This PC runs devbridge {VERSION} but the Mac expects protocol 2. Update devbridge on this PC.")
        );
        assert_eq!(
            protocol_problem(&health(json!({ "ok": true, "version": "0.1.0", "protocol": -1 }))).unwrap(),
            "The Mac runs devbridge 0.1.0 (protocol -1). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent"
        );
        assert_eq!(
            mac_too_old(&health(json!({ "ok": true }))),
            "The Mac runs devbridge undefined (protocol 0). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent"
        );
    }
}
