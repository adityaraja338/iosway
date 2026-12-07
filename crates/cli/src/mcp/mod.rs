//! `iosway mcp`: an MCP server over stdio, so an AI agent can run the app on
//! the Mac's simulator, look at it, act on it and read its logs.
//!
//! JSON-RPC 2.0, one message per line. stdout carries only these messages:
//! nothing this reaches prints to stdout (run output goes into results, notes
//! to stderr).

mod app;
pub mod metro;
mod tools;

use std::path::PathBuf;

use iosway_core::{ConfigStore, Result, DEFAULT_METRO_PORT, VERSION};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::args::{self, flag, value, Opt};
use tools::Tools;

const SPEC: &[Opt] = &[
    value("project"),
    value("metro-port"),
    value("device").short('d'),
    flag("read-only"),
];

/// The MCP versions this server speaks; the first is the answer to any other.
const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26"];

/// Options: `--project <dir>` (default: the current directory), `--metro-port
/// <n>` (8081), `-d/--device <name>`, `--read-only` (only the tools that
/// change nothing). Serves stdin until it closes, then stops
/// the Metro it started (never one it found running).
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let dir = match p.value("project") {
        Some(d) => PathBuf::from(d),
        None => crate::cmd::cwd()?,
    };
    let port = crate::cmd::port_arg(p.value("metro-port"), "metro-port", DEFAULT_METRO_PORT)?;
    let device = p.value("device").map(str::to_string);
    let mut tools = Tools::new(ConfigStore::from_env(), dir, device, port);
    tools.read_only = p.flag("read-only");
    let served = serve(
        &mut tools,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
    )
    .await;
    drop(tools); // stops an owned Metro
    served.map(|()| 0)
}

/// Answers each request line on `input` with one line on `output`, until
/// `input` ends. Notifications get no answer.
async fn serve(
    tools: &mut Tools,
    input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
) -> Result<()> {
    let mut lines = input.lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle(tools, &line).await {
            output.write_all(format!("{reply}\n").as_bytes()).await?;
            output.flush().await?;
        }
    }
    Ok(())
}

/// The answer to one message, or None for a notification.
async fn handle(tools: &mut Tools, line: &str) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Some(error(Value::Null, -32700, format!("Parse error: {e}"))),
    };
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or_default();
    let params = &msg["params"];
    let result = match method {
        "initialize" => {
            if let Some(name) = params["clientInfo"]["name"].as_str() {
                tools.client_name = name.to_string();
            }
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = PROTOCOL_VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&PROTOCOL_VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "iosway", "version": VERSION },
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::list(tools.read_only) }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            match tools.call(name, &params["arguments"]).await {
                Some(r) => r,
                None => return Some(error(id, -32602, format!("Unknown tool: {name}"))),
            }
        }
        _ => return Some(error(id, -32601, format!("Method not found: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn error(id: Value, code: i64, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tools::tests::{four, mock_agent, paired, two_deletes};

    /// Runs `script` (one request per line) through the loop; the answers.
    async fn exchange(tools: &mut Tools, script: &[Value]) -> Vec<Value> {
        let input: String = script.iter().map(|m| format!("{m}\n")).collect();
        let mut out = Vec::new();
        serve(tools, input.as_bytes(), &mut out).await.unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.is_empty() || text.ends_with('\n'), "{text:?}");
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l:?}")))
            .collect()
    }

    fn req(id: i64, method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    #[tokio::test]
    async fn a_session_answers_every_request_in_json_lines() {
        let (home, mut tools) = paired(mock_agent(two_deletes));
        let answers = exchange(
            &mut tools,
            &[
                req(1, "initialize", json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } })),
                json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
                req(2, "tools/list", json!({})),
                req(3, "tools/call", json!({ "name": "tap", "arguments": { "label": "Delete" } })),
                req(4, "resources/list", json!({})),
                req(5, "tools/call", json!({ "name": "nope", "arguments": {} })),
                req(6, "ping", json!({})),
            ],
        )
        .await;
        // One answer per request, none for the notification, in order.
        let ids: Vec<i64> = answers.iter().map(|a| a["id"].as_i64().unwrap()).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5, 6]);
        assert!(answers.iter().all(|a| a["jsonrpc"] == "2.0"));

        let init = &answers[0]["result"];
        assert_eq!(init["protocolVersion"], "2025-03-26");
        assert_eq!(init["serverInfo"]["name"], "iosway");
        assert_eq!(init["capabilities"], json!({ "tools": {} }));

        let names: Vec<&str> = answers[1]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "list_sessions",
                "attach_session",
                "start_session",
                "app_status",
                "run_app",
                "reload_app",
                "screenshot",
                "describe_ui",
                "tap",
                "type_text",
                "scroll",
                "swipe",
                "press_button",
                "wait_for",
                "logs",
                "list_devices",
                "boot_device",
                "open_url",
                "set_appearance",
                "set_location",
                "send_push",
                "long_press",
                "record_start",
                "record_stop",
                "crashes",
                "grant_permission",
                "erase_device"
            ]
        );

        let tap = &answers[2]["result"];
        assert_eq!(tap["isError"], true);
        let text = tap["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("at 300,120 ") && text.contains("at 300,180.5 "),
            "{text}"
        );

        assert_eq!(answers[3]["error"]["code"], -32601);
        assert_eq!(answers[4]["error"]["code"], -32602);
        assert_eq!(answers[5]["result"], json!({}));
        // The app knows the agent by its clientInfo name.
        assert_eq!(home.app.sessions()[0].agents, ["t"]);
    }

    fn names(list: &Value) -> Vec<&str> {
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn read_only_lists_the_looking_tools_and_refuses_the_rest() {
        let (_home, mut tools) = paired(mock_agent(four));
        tools.read_only = true;
        let answers = exchange(
            &mut tools,
            &[
                req(1, "tools/list", json!({})),
                req(
                    2,
                    "tools/call",
                    json!({ "name": "tap", "arguments": { "label": "Delete" } }),
                ),
                req(
                    3,
                    "tools/call",
                    json!({ "name": "erase_device", "arguments": {} }),
                ),
                req(4, "tools/call", json!({ "name": "nope", "arguments": {} })),
            ],
        )
        .await;
        assert_eq!(
            names(&answers[0]),
            [
                "list_sessions",
                "attach_session",
                "app_status",
                "screenshot",
                "describe_ui",
                "wait_for",
                "logs",
                "list_devices",
                "crashes"
            ]
        );
        for (a, tool) in [(&answers[1], "tap"), (&answers[2], "erase_device")] {
            assert_eq!(a["result"]["isError"], true);
            assert_eq!(
                a["result"]["content"][0]["text"],
                format!("iosway mcp runs read-only (--read-only): {tool} changes the app or the simulator.")
            );
        }
        assert_eq!(answers[3]["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn record_stop_without_a_recording_is_a_tool_error_and_the_server_goes_on() {
        let (_home, mut tools) = paired(mock_agent(four));
        let answers = exchange(
            &mut tools,
            &[
                req(
                    1,
                    "tools/call",
                    json!({ "name": "record_stop", "arguments": {} }),
                ),
                req(2, "ping", json!({})),
            ],
        )
        .await;
        assert_eq!(answers[0]["result"]["isError"], true);
        let text = answers[0]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("isn't recording"), "{text}");
        assert_eq!(answers[1]["result"], json!({}));
    }

    #[tokio::test]
    async fn an_unknown_protocol_version_gets_ours_and_bad_json_an_error() {
        let (_home, mut tools) = paired(mock_agent(two_deletes));
        let mut out = Vec::new();
        let input = "{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"1999-01-01\"}}\nnot json\n\n";
        serve(&mut tools, input.as_bytes(), &mut out).await.unwrap();
        let answers: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0]["id"], "a");
        assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(answers[1]["error"]["code"], -32700);
        assert_eq!(answers[1]["id"], Value::Null);
    }

    #[tokio::test]
    async fn a_mac_that_is_down_is_a_tool_error_and_the_server_goes_on() {
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (_home, mut tools) = paired(closed);
        let answers = exchange(
            &mut tools,
            &[
                req(
                    1,
                    "tools/call",
                    json!({ "name": "describe_ui", "arguments": {} }),
                ),
                req(
                    2,
                    "tools/call",
                    json!({ "name": "app_status", "arguments": {} }),
                ),
                req(3, "ping", json!({})),
            ],
        )
        .await;
        let failed = &answers[0]["result"];
        assert_eq!(failed["isError"], true);
        let text = failed["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(&closed.to_string()), "{text}");
        let status: Value =
            serde_json::from_str(answers[1]["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(status["mac"]["reachable"], false);
        assert_eq!(answers[2]["result"], json!({}));
    }
}
