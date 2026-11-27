//! Versions, the wire protocol range and the default ports, plus the protocol
//! compatibility rule and its messages (see "Versioning" in docs/protocol.md).

use serde::Serialize;

use crate::types::Health;

/// This client's version: the Cargo workspace version, which always equals
/// package.json (and `VERSION` in `src/common.js`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The newest protocol this client speaks, sent as [`PROTOCOL_HEADER`] with every
/// request and upgrade. Must match `PROTOCOL` in `src/common.js`, the agent's
/// newest (test/version.test.js checks it). See docs/protocol.md.
pub const PROTOCOL: u32 = 2;

/// The oldest agent protocol this client works with: an agent reporting a
/// `protocol` in `[MIN_AGENT_PROTOCOL, PROTOCOL]` is fine ([`protocol_problem`]).
/// Each release keeps the previous protocol; protocol 0 (0.4.0 and older) is
/// dropped in 0.7, protocol 1 goes in 0.8.
pub const MIN_AGENT_PROTOCOL: u32 = 1;

/// The oldest client protocol the agent serves (`MIN_CLIENT_PROTOCOL` in
/// `src/common.js`; test/version.test.js checks the two are equal). The client
/// doesn't use it; it is here so both halves of the range rule sit together.
pub const MIN_CLIENT_PROTOCOL: u32 = 1;

/// The request header that carries [`PROTOCOL`] (`Config::headers` adds it). The
/// agent answers with `protocol: min(header, its PROTOCOL)`, or 1 when the header
/// is missing (every client before 0.7).
pub const PROTOCOL_HEADER: &str = "x-devbridge-protocol";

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

/// "The Mac runs devbridge {version} (protocol {n}). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash"
pub fn mac_too_old(msg: &Health) -> String {
    format!(
        "The Mac runs devbridge {} (protocol {}). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash",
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

/// None when this PC can work with the agent: its protocol (from `/health` or a
/// hello) is in `[MIN_AGENT_PROTOCOL, PROTOCOL]`. Below that, including 0 or
/// missing (agents from before versioning, dropped in 0.7): [`mac_too_old`].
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

/// What an agent can do, from the protocol in its `/health` (or hello).
/// Everything M3 added needs protocol 2: against a protocol-1 agent (0.6.x) the
/// client pairs with the shared token, connects directly and has no `reverse`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Features {
    /// `POST /pair/code`: pairing with a 6-digit code.
    pub code_pairing: bool,
    /// A token for each PC: `POST /token/rotate` and `DELETE /pair`.
    pub own_tokens: bool,
    /// The `/tunnel` control WebSocket and `/tunnel/data` streams (Metro over the tunnel).
    pub tunnel: bool,
    /// `devbridge reverse`: backend ports over the same tunnel.
    pub reverse: bool,
    /// `GET /doctor`: the host's own checks (0.8, `features: ["doctor"]`).
    pub host_doctor: bool,
}

impl Features {
    /// The M3 ones are on when the agent's protocol is 2 or more; later ones
    /// come from the `features` list in `/health`.
    pub fn of(health: &Health) -> Features {
        let on = agent_protocol(health) >= 2;
        Features {
            code_pairing: on,
            own_tokens: on,
            tunnel: on,
            reverse: on,
            host_doctor: health.features.iter().any(|f| f == "doctor"),
        }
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
            "The Mac runs devbridge undefined (protocol 0). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash"
        );
    }

    /// docs/plans/m3-connect.md 2.1: [1, 2] is fine; 0, missing or anything
    /// below 1 is "update the Mac"; above 2 is "update this PC".
    #[test]
    fn protocol_problem_table() {
        let mac = |v: &str, p: i64| {
            format!("The Mac runs devbridge {v} (protocol {p}). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash")
        };
        let pc = |p: i64| {
            format!("This PC runs devbridge {VERSION} but the Mac expects protocol {p}. Update devbridge on this PC.")
        };
        let cases: Vec<(Value, Option<String>)> = vec![
            (
                json!({ "ok": true, "version": "0.6.2", "protocol": 1 }),
                None,
            ),
            (
                json!({ "ok": true, "version": "0.7.0", "protocol": 2 }),
                None,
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
                json!({ "ok": true, "version": "9.0.0", "protocol": 3 }),
                Some(pc(3)),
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
            (1, 2, 1)
        );
        assert_eq!(PROTOCOL_HEADER, "x-devbridge-protocol");
    }

    #[test]
    fn features_follow_the_protocol() {
        let all = Features {
            code_pairing: true,
            own_tokens: true,
            tunnel: true,
            reverse: true,
            host_doctor: false,
        };
        let of = |v: Value| Features::of(&health(v));
        assert_eq!(of(json!({ "ok": true, "protocol": 2 })), all);
        assert_eq!(of(json!({ "ok": true, "protocol": 3 })), all);
        assert_eq!(
            of(json!({ "ok": true, "protocol": 1 })),
            Features::default()
        );
        assert_eq!(of(json!({ "ok": true })), Features::default());
    }

    #[test]
    fn features_from_health() {
        let of = |v: Value| Features::of(&health(v));
        assert!(of(json!({ "ok": true, "protocol": 2, "features": ["doctor"] })).host_doctor);
        assert!(!of(json!({ "ok": true, "protocol": 2 })).host_doctor);
        assert!(!of(json!({ "ok": true, "protocol": 2, "features": ["other"] })).host_doctor);
    }
}
