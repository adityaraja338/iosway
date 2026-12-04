//! The server ↔ window link: the server spawns the window with piped
//! stdin/stdout and they trade one JSON object per line.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Window → server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "ServerWire", try_from = "ServerWire")]
pub enum ToServer {
    /// `{"log": "..."}`: a line to print in the terminal.
    Log(String),
    /// `{"run": {"project", "device", "metroPort"}}`: run the project on the device.
    Run {
        project: PathBuf,
        device: String,
        metro_port: u16,
    },
    /// `{"stop": true}`
    Stop,
}

/// Server → window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "WindowWire", try_from = "WindowWire")]
pub enum ToWindow {
    /// `{"run": {"line": "..."}}`: a step of the run.
    RunLine(String),
    /// `{"run": {"done": true, "ok": bool, "error"?: "..."}}`
    RunDone { ok: bool, error: Option<String> },
    /// `{"newWindow": true}`
    NewWindow,
}

/// `m` as one line of JSON, ending in `\n` (serde_json escapes newlines in strings).
pub fn encode<T: Serialize>(m: &T) -> String {
    // ponytail: these messages hold only strings, numbers and bools, so this can't fail.
    serde_json::to_string(m).expect("link message as JSON") + "\n"
}

/// A window → server line; None for anything else.
pub fn decode_to_server(line: &str) -> Option<ToServer> {
    serde_json::from_str(line).ok()
}

/// A server → window line; None for anything else.
pub fn decode_to_window(line: &str) -> Option<ToWindow> {
    serde_json::from_str(line).ok()
}

// The wire shapes: one optional key per message; unknown keys are ignored and
// a line with none of the known ones is not a message.

#[derive(Serialize, Deserialize, Default)]
struct ServerWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    log: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<RunWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunWire {
    project: PathBuf,
    device: String,
    metro_port: u16,
}

impl From<ToServer> for ServerWire {
    fn from(m: ToServer) -> Self {
        match m {
            ToServer::Log(line) => Self {
                log: Some(line),
                ..Default::default()
            },
            ToServer::Run {
                project,
                device,
                metro_port,
            } => Self {
                run: Some(RunWire {
                    project,
                    device,
                    metro_port,
                }),
                ..Default::default()
            },
            ToServer::Stop => Self {
                stop: Some(true),
                ..Default::default()
            },
        }
    }
}

impl TryFrom<ServerWire> for ToServer {
    type Error = &'static str;
    fn try_from(w: ServerWire) -> Result<Self, Self::Error> {
        match w {
            ServerWire { log: Some(l), .. } => Ok(Self::Log(l)),
            ServerWire { run: Some(r), .. } => Ok(Self::Run {
                project: r.project,
                device: r.device,
                metro_port: r.metro_port,
            }),
            ServerWire {
                stop: Some(true), ..
            } => Ok(Self::Stop),
            _ => Err("not a message to the server"),
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct WindowWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<RunProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new_window: Option<bool>,
}

#[derive(Serialize, Deserialize, Default)]
struct RunProgress {
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl From<ToWindow> for WindowWire {
    fn from(m: ToWindow) -> Self {
        match m {
            ToWindow::RunLine(line) => Self {
                run: Some(RunProgress {
                    line: Some(line),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ToWindow::RunDone { ok, error } => Self {
                run: Some(RunProgress {
                    done: Some(true),
                    ok: Some(ok),
                    error,
                    ..Default::default()
                }),
                ..Default::default()
            },
            ToWindow::NewWindow => Self {
                new_window: Some(true),
                ..Default::default()
            },
        }
    }
}

impl TryFrom<WindowWire> for ToWindow {
    type Error = &'static str;
    fn try_from(w: WindowWire) -> Result<Self, Self::Error> {
        match w {
            WindowWire {
                run: Some(RunProgress { line: Some(l), .. }),
                ..
            } => Ok(Self::RunLine(l)),
            WindowWire {
                run:
                    Some(RunProgress {
                        done: Some(true),
                        ok: Some(ok),
                        error,
                        ..
                    }),
                ..
            } => Ok(Self::RunDone { ok, error }),
            WindowWire {
                new_window: Some(true),
                ..
            } => Ok(Self::NewWindow),
            _ => Err("not a message to the window"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trip_server(m: ToServer, json: &str) {
        assert_eq!(encode(&m), format!("{json}\n"));
        assert_eq!(decode_to_server(json), Some(m));
    }

    fn trip_window(m: ToWindow, json: &str) {
        assert_eq!(encode(&m), format!("{json}\n"));
        assert_eq!(decode_to_window(json), Some(m));
    }

    #[test]
    fn to_server_round_trips() {
        trip_server(ToServer::Log("a\nb".into()), r#"{"log":"a\nb"}"#);
        trip_server(
            ToServer::Run {
                project: "/p/app".into(),
                device: "UDID".into(),
                metro_port: 8082,
            },
            r#"{"run":{"project":"/p/app","device":"UDID","metroPort":8082}}"#,
        );
        trip_server(ToServer::Stop, r#"{"stop":true}"#);
    }

    #[test]
    fn to_window_round_trips() {
        trip_window(
            ToWindow::RunLine("Building".into()),
            r#"{"run":{"line":"Building"}}"#,
        );
        trip_window(
            ToWindow::RunDone {
                ok: true,
                error: None,
            },
            r#"{"run":{"done":true,"ok":true}}"#,
        );
        trip_window(
            ToWindow::RunDone {
                ok: false,
                error: Some("Build failed".into()),
            },
            r#"{"run":{"done":true,"ok":false,"error":"Build failed"}}"#,
        );
        trip_window(ToWindow::NewWindow, r#"{"newWindow":true}"#);
    }

    #[test]
    fn decode_ignores_garbage_and_unknown_keys() {
        for bad in [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"hello":1}"#,
            r#"{"stop":false}"#,
            r#"{"run":{}}"#,
        ] {
            assert_eq!(decode_to_server(bad), None, "{bad}");
            assert_eq!(decode_to_window(bad), None, "{bad}");
        }
        assert_eq!(decode_to_window(r#"{"newWindow":false}"#), None);
        assert_eq!(decode_to_window(r#"{"run":{"done":true}}"#), None);
        // Extra keys next to a known message are ignored.
        assert_eq!(
            decode_to_server(r#"{"stop":true,"x":1}"#),
            Some(ToServer::Stop)
        );
        assert_eq!(
            decode_to_window("{\"newWindow\":true}\r\n"),
            Some(ToWindow::NewWindow)
        );
    }
}
