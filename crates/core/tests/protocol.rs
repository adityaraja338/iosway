//! The core against a mock agent: health and protocol checks, error mapping,
//! WebSocket refusals, the request shapes Node sends, and the /run stream.

mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use iosway_core::client::Client;
use iosway_core::mjpeg::PartParser;
use iosway_core::run::{RunDone, RunEvent, RunRequest};
use iosway_core::session::{Session, SessionState};
use iosway_core::types::{CrashQuery, LogsQuery, SimRequest, UiAction, UiDescribe, UiIdle};
use iosway_core::version::{mac_too_old, pc_too_old, protocol_problem};
use iosway_core::ws::{self, check_hello, connect_ws, ConnectError, Hello, OLDER_AGENT};
use iosway_core::{metro, Error, VERSION};
use serde_json::json;
use support::{closed_port, hello, MockAgent, Reply, SessionPlan, Then};

fn health(protocol: Option<i64>) -> impl Fn(&support::Request) -> Reply {
    move |req| match req.path.as_str() {
        "/health" => {
            let mut v = json!({ "ok": true, "name": "iosway-host", "version": "9.0.0", "platform": "darwin" });
            if let Some(p) = protocol {
                v["protocol"] = json!(p);
            }
            Reply::json(200, v)
        }
        _ => support::not_found(req),
    }
}

#[tokio::test]
async fn health_with_protocol_6_is_pc_too_old() {
    let agent = MockAgent::http(health(Some(6))).await;
    let h = Client::new(agent.config()).health().await.unwrap();
    assert_eq!(h.name.as_deref(), Some("iosway-host"));
    let problem = protocol_problem(&h).expect("a problem");
    assert_eq!(problem, pc_too_old(&h));
    assert_eq!(
        problem,
        format!("This PC runs iosway {VERSION} but the Mac expects protocol 6. Update iosway on this PC.")
    );
}

#[tokio::test]
async fn health_with_protocol_5_is_fine_and_4_1_0_or_none_is_mac_too_old() {
    let agent = MockAgent::http(health(Some(5))).await;
    let h = Client::new(agent.config()).health().await.unwrap();
    assert_eq!(protocol_problem(&h), None);
    for protocol in [Some(4), Some(1), Some(0), None] {
        let agent = MockAgent::http(health(protocol)).await;
        let h = Client::new(agent.config()).health().await.unwrap();
        assert_eq!(protocol_problem(&h), Some(mac_too_old(&h)), "{protocol:?}");
    }
}

#[tokio::test]
async fn requests_carry_the_iosway_headers() {
    let agent = MockAgent::http(|req| match req.path.as_str() {
        "/info" => Reply::json(200, json!({ "version": "0.5.0", "xcode": "Xcode 16.2", "memoryGB": 16, "freeDiskGB": null, "live": [] })),
        _ => support::not_found(req),
    })
    .await;
    let info = Client::new(agent.config()).info().await.unwrap();
    assert_eq!(info.xcode.as_deref(), Some("Xcode 16.2"));
    assert_eq!(info.memory_gb, 16.0);
    assert_eq!(info.free_disk_gb, None);
    assert_eq!(info.extra["live"], json!([]));
    let req = agent.last_request();
    assert_eq!((req.method.as_str(), req.path.as_str()), ("GET", "/info"));
    assert_eq!(req.header("authorization"), Some("Bearer test-token"));
    assert_eq!(req.header("x-iosway-client"), Some(support::CLIENT_ID));
    assert_eq!(req.header("x-iosway-client-name"), Some("TEST-PC"));
    assert_eq!(req.header("x-iosway-protocol"), Some("5"));
}

#[tokio::test]
async fn agent_errors_keep_error_tail_and_code() {
    let agent = MockAgent::http(|req| match req.path.as_str() {
        "/devices" => Reply::json(
            403,
            json!({ "error": "This Mac is paired with B.", "code": "other-client" }),
        ),
        "/info" => Reply::json(
            500,
            json!({ "error": "xcodebuild failed", "tail": ["line 1", "line 2"] }),
        ),
        "/sim" => Reply::text(500, "plain failure"),
        "/screen?" => Reply::text(500, ""),
        _ => support::not_found(req),
    })
    .await;
    let client = Client::new(agent.config());
    match client.devices(false).await.unwrap_err() {
        Error::Agent {
            status,
            message,
            code,
            ..
        } => {
            assert_eq!(status, 403);
            assert_eq!(message, "This Mac is paired with B.");
            assert_eq!(code.as_deref(), Some("other-client"));
        }
        e => panic!("{e:?}"),
    }
    let e = client.info().await.unwrap_err();
    assert_eq!(e.to_string(), "xcodebuild failed");
    assert_eq!(e.tail(), ["line 1".to_string(), "line 2".to_string()]);
    let sim = SimRequest {
        action: "boot".into(),
        ..SimRequest::default()
    };
    assert_eq!(
        client.sim(&sim).await.unwrap_err().to_string(),
        "plain failure"
    );
    assert_eq!(
        client.screen(None).await.unwrap_err().to_string(),
        "HTTP 500"
    );
    let e = client.record("u", true).await.unwrap_err();
    assert_eq!(e.status(), Some(404));
}

#[tokio::test]
async fn unreachable_agent() {
    let port = closed_port();
    let e = Client::new(support::config(port))
        .health()
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("Can't reach the Mac host at 127.0.0.1:{port} (ECONNREFUSED). Is it running?")
    );
    assert!(matches!(
        e,
        Error::Unreachable {
            code: "ECONNREFUSED",
            ..
        }
    ));
}

#[tokio::test]
async fn slow_answers_time_out() {
    let agent = MockAgent::http(|_| {
        Reply::json(200, json!({ "ok": true })).delayed(Duration::from_secs(3))
    })
    .await;
    let client = Client::new(agent.config()).with_json_timeout(Duration::from_millis(300));
    let started = std::time::Instant::now();
    let e = client.health().await.unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(matches!(e, Error::Timeout { .. }), "{e:?}");
    assert_eq!(
        e.to_string(),
        format!("Timed out talking to the Mac at 127.0.0.1:{}", agent.port)
    );
}

/// The host's `/ui/describe` names the device (`dev.name`, src/agent/server.js).
fn ui_device() -> serde_json::Value {
    json!("iPhone 17 Pro")
}

fn login_button() -> serde_json::Value {
    json!({ "role": "button", "label": "Log in", "value": null, "id": "login",
            "frame": { "x": 20, "y": 100, "width": 120.5, "height": 44 }, "enabled": true })
}

#[tokio::test]
async fn ui_routes_send_what_the_host_expects() {
    let agent = MockAgent::http(|req| {
        let path = req.path.split('?').next().unwrap();
        match (req.method.as_str(), path) {
            ("POST", "/ui/describe") if req.json()["all"] == true => Reply::json(200, json!({
                "device": ui_device(), "elements": [],
                "notReady": "The app was started before accessibility was on; relaunch it (run_app or reload_app).",
                "errorScreen": null
            })),
            ("POST", "/ui/describe") => Reply::json(200, json!({
                "device": ui_device(), "elements": [login_button()],
                "errorScreen": { "title": "Render Error", "message": "boom" }
            })),
            ("POST", "/ui/action") => Reply::json(200, json!({ "ok": true, "element": login_button() })),
            ("POST", "/ui/idle") => Reply::json(200, json!({ "ok": false, "waitedMs": 5003, "elements": [login_button()] })),
            ("GET", "/screenshot") => Reply::bytes(200, "image/png", b"\x89PNG".to_vec()),
            _ => support::not_found(req),
        }
    })
    .await;
    let client = Client::new(agent.config());

    let screen = client
        .ui_describe(&UiDescribe {
            device: Some("iPhone 17 Pro".into()),
            matching: Some("log".into()),
            ..UiDescribe::default()
        })
        .await
        .unwrap();
    let req = agent.last_request();
    assert_eq!(req.header("x-iosway-protocol"), Some("5"));
    assert_eq!(
        req.json(),
        json!({ "device": "iPhone 17 Pro", "match": "log" })
    );
    assert_eq!(screen.device, "iPhone 17 Pro");
    assert_eq!(screen.not_ready, None);
    let e = &screen.elements[0];
    assert_eq!(
        (
            e.role.as_str(),
            e.label.as_deref(),
            e.value.as_deref(),
            e.id.as_deref(),
            e.enabled
        ),
        ("button", Some("Log in"), None, Some("login"), true)
    );
    assert_eq!((e.frame.x, e.frame.width), (20.0, 120.5));
    let err = screen.error_screen.unwrap();
    assert_eq!(
        (err.title.as_str(), err.message.as_str()),
        ("Render Error", "boom")
    );

    let screen = client
        .ui_describe(&UiDescribe {
            all: true,
            ..UiDescribe::default()
        })
        .await
        .unwrap();
    assert_eq!(agent.last_request().json(), json!({ "all": true }));
    assert!(screen.elements.is_empty() && screen.error_screen.is_none());
    assert!(screen.not_ready.unwrap().starts_with("The app was started"));

    let r = client
        .ui_action(&UiAction {
            action: "tap".into(),
            label: Some("Log in".into()),
            index: Some(1),
            ..UiAction::default()
        })
        .await
        .unwrap();
    assert_eq!(
        agent.last_request().json(),
        json!({ "action": "tap", "label": "Log in", "index": 1 })
    );
    assert!(r.ok);
    assert_eq!(r.element.unwrap().id.as_deref(), Some("login"));
    client
        .ui_action(&UiAction {
            action: "swipe".into(),
            x: Some(10.0),
            y: Some(20.5),
            direction: Some("up".into()),
            amount: Some(0.5),
            ..UiAction::default()
        })
        .await
        .unwrap();
    assert_eq!(
        agent.last_request().json(),
        json!({ "action": "swipe", "x": 10.0, "y": 20.5, "direction": "up", "amount": 0.5 })
    );

    let idle = client
        .ui_idle(&UiIdle {
            timeout_ms: Some(5000),
            label: Some("Welcome".into()),
            gone: true,
            ..UiIdle::default()
        })
        .await
        .unwrap();
    assert_eq!(
        agent.last_request().json(),
        json!({ "timeoutMs": 5000, "label": "Welcome", "gone": true })
    );
    assert_eq!(
        (idle.ok, idle.waited_ms, idle.elements.len()),
        (false, 5003, 1)
    );

    assert_eq!(
        client
            .screenshot_scaled(Some("iPhone 17 Pro"), Some(400))
            .await
            .unwrap(),
        b"\x89PNG"
    );
    assert_eq!(
        agent.last_request().path,
        "/screenshot?device=iPhone%2017%20Pro&width=400"
    );
    client.screenshot_scaled(None, Some(400)).await.unwrap();
    assert_eq!(agent.last_request().path, "/screenshot?width=400");
    client.screenshot_scaled(None, None).await.unwrap();
    assert_eq!(agent.last_request().path, "/screenshot");
}

#[tokio::test]
async fn with_caller_sends_the_header() {
    let agent = MockAgent::http(|req| match req.path.as_str() {
        "/info" => Reply::json(200, json!({})),
        _ => support::not_found(req),
    })
    .await;
    Client::new(agent.config()).info().await.unwrap();
    assert_eq!(agent.last_request().header("x-iosway-caller"), None);
    let client = Client::new(agent.config()).with_caller("mcp");
    client.info().await.unwrap();
    assert_eq!(agent.last_request().header("x-iosway-caller"), Some("mcp"));
    // Kept by the other builders, and on streamed calls too.
    let client = client.with_json_timeout(Duration::from_secs(5));
    let _ = client
        .run(&RunRequest {
            project: "p".into(),
            ..RunRequest::default()
        })
        .await;
    assert_eq!(agent.last_request().path, "/run");
    assert_eq!(agent.last_request().header("x-iosway-caller"), Some("mcp"));
}

#[tokio::test]
async fn crashes_parses_the_list() {
    let agent = MockAgent::http(|req| match req.path.split('?').next().unwrap() {
        "/crashes" => Reply::json(
            200,
            json!({ "crashes": [
            { "file": "cng-2026-12-04-091002.ips", "time": "2026-12-04T09:10:02.000Z",
              "exception": "EXC_BAD_ACCESS (SIGSEGV)", "reason": null,
              "frames": ["objc_msgSend (libobjc.A.dylib)", "cng.debug.dylib + 0x14000"] }
        ] }),
        ),
        _ => support::not_found(req),
    })
    .await;
    let client = Client::new(agent.config());
    let crashes = client
        .crashes(&CrashQuery {
            project: Some("my app-1".into()),
            since: Some("2026-12-04T00:00:00Z".into()),
            ..CrashQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(
        agent.last_request().path,
        "/crashes?project=my+app-1&since=2026-12-04T00%3A00%3A00Z"
    );
    assert_eq!(crashes.len(), 1);
    let c = &crashes[0];
    assert_eq!(c.file, "cng-2026-12-04-091002.ips");
    assert_eq!(c.time, "2026-12-04T09:10:02.000Z");
    assert_eq!(c.exception.as_deref(), Some("EXC_BAD_ACCESS (SIGSEGV)"));
    assert_eq!(c.reason, None);
    assert_eq!(c.frames.len(), 2);
    client.crashes(&CrashQuery::default()).await.unwrap();
    assert_eq!(agent.last_request().path, "/crashes");
    client
        .crashes(&CrashQuery {
            device: Some("iPhone 17".into()),
            bundle_id: Some("com.x".into()),
            ..CrashQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(
        agent.last_request().path,
        "/crashes?device=iPhone+17&bundleId=com.x"
    );
}

#[tokio::test]
async fn crashes_409_no_app_gives_the_run_first_message() {
    let no_app = json!({ "error": "Run the app first, so iosway knows which app this is.", "code": "no-app" });
    let agent = MockAgent::http(move |req| match req.path.split('?').next().unwrap() {
        "/crashes" | "/sim" => Reply::json(409, no_app.clone()),
        _ => support::not_found(req),
    })
    .await;
    let client = Client::new(agent.config());
    let run_first = "Run the app first (iosway run ios, or run_app from an AI agent), so iosway knows which app this is.";
    let e = client.crashes(&CrashQuery::default()).await.unwrap_err();
    assert!(matches!(e, Error::Other(_)), "{e:?}");
    assert_eq!(e.to_string(), run_first);
    let push = SimRequest {
        action: "push".into(),
        ..SimRequest::default()
    };
    assert_eq!(client.sim(&push).await.unwrap_err().to_string(), run_first);
}

#[tokio::test]
async fn ui_action_longpress_sends_seconds() {
    let agent = MockAgent::http(|req| match req.path.as_str() {
        "/ui/action" => Reply::json(200, json!({ "ok": true, "element": login_button() })),
        _ => support::not_found(req),
    })
    .await;
    let client = Client::new(agent.config());
    client
        .ui_action(&UiAction {
            action: "longpress".into(),
            label: Some("Log in".into()),
            seconds: Some(2.5),
            ..UiAction::default()
        })
        .await
        .unwrap();
    assert_eq!(
        agent.last_request().json(),
        json!({ "action": "longpress", "label": "Log in", "seconds": 2.5 })
    );
}

#[tokio::test]
async fn ui_action_not_found_and_ambiguous_list_the_elements() {
    let agent = MockAgent::http(|req| {
        let body = req.json();
        match (req.path.as_str(), body["label"].as_str()) {
            ("/ui/action", Some("Nope")) => Reply::json(404, json!({
                "error": "No element labelled 'Nope'.", "code": "not-found",
                "visible": [login_button(), { "role": "textField", "label": null, "value": "", "id": "email",
                    "frame": { "x": 0, "y": 0, "width": 1, "height": 1 }, "enabled": true }]
            })),
            ("/ui/action", Some("Delete")) => Reply::json(409, json!({
                "error": "2 elements are labelled 'Delete'; pass index.", "code": "ambiguous",
                "matches": [
                    { "role": "button", "label": "Delete", "value": null, "id": null,
                      "frame": { "x": 300, "y": 120, "width": 60, "height": 44 }, "enabled": true },
                    { "role": "button", "label": "Delete", "value": null, "id": null,
                      "frame": { "x": 300, "y": 180.5, "width": 60, "height": 44 }, "enabled": true }
                ]
            })),
            ("/ui/action", _) => Reply::json(500, json!({ "error": "idb_companion isn't installed on the Mac" })),
            _ => support::not_found(req),
        }
    })
    .await;
    let client = Client::new(agent.config());
    let tap = |label: &str| UiAction {
        action: "tap".into(),
        label: Some(label.into()),
        ..UiAction::default()
    };

    let e = client.ui_action(&tap("Nope")).await.unwrap_err();
    assert!(matches!(e, Error::Other(_)), "{e:?}");
    assert_eq!(e.to_string(), "No element labelled 'Nope'.");
    let e = client.ui_action(&tap("Delete")).await.unwrap_err();
    assert!(matches!(e, Error::Other(_)), "{e:?}");
    assert_eq!(
        e.to_string(),
        "2 elements are labelled 'Delete'; pass index."
    );
    // Other failures stay agent errors.
    let e = client.ui_action(&tap("Other")).await.unwrap_err();
    assert_eq!(e.status(), Some(500));
}

#[tokio::test]
async fn typed_calls_send_what_node_sends() {
    let agent = MockAgent::http(|req| {
        let path = req.path.split('?').next().unwrap();
        match (req.method.as_str(), path) {
            ("GET", "/devices") => Reply::json(200, json!({ "devices": [
                { "udid": "U1", "name": "iPhone 16", "state": "Booted", "runtime": "iOS 18.2", "rank": 180200 },
                { "udid": "U2", "name": "iPad", "state": "Shutdown", "runtime": "iOS 17.0" }
            ] })),
            ("GET", "/probe") => Reply::json(200, json!({ "ok": true, "status": 200, "body": "packager-status:running" })),
            ("POST", "/sim") => Reply::json(200, json!({ "ok": true, "device": { "udid": "U1", "name": "iPhone 16", "state": "Booted", "runtime": "iOS 18.2" } })),
            ("POST", "/sync/manifest") => Reply::json(200, json!({ "need": ["a.js"], "deleted": 2 })),
            ("POST", "/sync/upload") if req.body == b"tarball" => Reply::json(200, json!({ "ok": true, "files": 1 })),
            ("POST", "/sync/upload") => Reply::json(400, json!({ "error": "bad tar" })),
            ("GET", "/pasteboard") => Reply::json(200, json!({ "text": "hi there" })),
            ("POST", "/pasteboard") | ("POST", "/input") => Reply::json(200, json!({ "ok": true })),
            ("POST", "/record") => Reply::bytes(200, "video/mp4", b"MP4DATA".to_vec()),
            ("GET", "/screenshot") => Reply::bytes(200, "image/png", b"\x89PNG".to_vec()),
            ("GET", "/screen") => Reply::json(200, json!({ "device": { "udid": "U1", "name": "iPhone 16", "state": "Booted", "runtime": "iOS 18.2" }, "points": null, "stream": { "mode": "screenshot", "frames": 3, "viewers": 0, "lastError": null } })),
            ("GET", "/logs") => Reply::stream("text/plain", &[(0, "line one\n"), (20, "line two\n")]),
            _ => support::not_found(req),
        }
    })
    .await;
    let client = Client::new(agent.config());

    let devices = client.devices(true).await.unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[1].rank, 0);
    assert_eq!(agent.last_request().path, "/devices?all=1");

    let probe = client
        .probe("http://192.168.1.5:8081/status")
        .await
        .unwrap();
    assert!(probe.ok);
    assert_eq!(
        agent.last_request().path,
        "/probe?url=http%3A%2F%2F192.168.1.5%3A8081%2Fstatus"
    );

    let sim = SimRequest {
        action: "url".into(),
        value: Some(json!("myapp://x")),
        device: None,
        bundle_id: Some("com.x".into()),
        project: None,
    };
    assert_eq!(client.sim(&sim).await.unwrap().device.name, "iPhone 16");
    let req = agent.last_request();
    assert_eq!(req.header("content-type"), Some("application/json"));
    assert_eq!(
        req.json(),
        json!({ "action": "url", "value": "myapp://x", "bundleId": "com.x" })
    );

    let mut files = BTreeMap::new();
    files.insert("a.js".to_string(), "da39a3ee".to_string());
    let m = client
        .sync_manifest("my-app-1a2b3c4d", &files)
        .await
        .unwrap();
    assert_eq!((m.need, m.deleted), (vec!["a.js".to_string()], 2));
    assert_eq!(
        agent.last_request().json(),
        json!({ "project": "my-app-1a2b3c4d", "files": { "a.js": "da39a3ee" } })
    );

    let up = client
        .sync_upload("my app", reqwest::Body::from("tarball"))
        .await
        .unwrap();
    assert_eq!(up.files, 1);
    let req = agent.last_request();
    assert_eq!(req.path, "/sync/upload?project=my%20app");
    assert_eq!(req.header("content-type"), Some("application/gzip"));
    let e = client
        .sync_upload("p", reqwest::Body::from("nope"))
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Upload failed: bad tar");

    assert_eq!(
        client.pasteboard_get("iPhone 16").await.unwrap(),
        "hi there"
    );
    assert_eq!(agent.last_request().path, "/pasteboard?device=iPhone%2016");
    client.pasteboard_set("U1", "yo").await.unwrap();
    assert_eq!(
        agent.last_request().json(),
        json!({ "device": "U1", "text": "yo" })
    );
    client
        .input(&json!({ "kind": "tap", "nx": 0.5, "ny": 0.5 }))
        .await
        .unwrap();
    assert_eq!(agent.last_request().path, "/input");

    assert_eq!(client.record("U1", true).await.unwrap(), None);
    assert_eq!(
        agent.last_request().json(),
        json!({ "action": "start", "device": "U1" })
    );
    assert_eq!(
        client.record("U1", false).await.unwrap(),
        Some(b"MP4DATA".to_vec())
    );

    assert_eq!(
        client.screenshot(Some("iPhone 16")).await.unwrap(),
        b"\x89PNG"
    );
    assert_eq!(agent.last_request().path, "/screenshot?device=iPhone%2016");
    client.screenshot(None).await.unwrap();
    assert_eq!(agent.last_request().path, "/screenshot");

    let screen = client.screen(None).await.unwrap();
    assert_eq!(screen.stream.unwrap().frames, 3);
    assert_eq!(agent.last_request().path, "/screen?");
    client.screen(Some("U 1")).await.unwrap();
    assert_eq!(agent.last_request().path, "/screen?device=U%201");

    let query = LogsQuery {
        project: "my app-1".into(),
        device: Some("iPhone 16".into()),
        all: true,
    };
    let text = client.logs(&query).await.unwrap().text().await.unwrap();
    assert_eq!(text, "line one\nline two\n");
    assert_eq!(
        agent.last_request().path,
        "/logs?project=my+app-1&device=iPhone+16&all=1"
    );
    let query = LogsQuery {
        project: "p".into(),
        ..LogsQuery::default()
    };
    client.logs(&query).await.unwrap();
    assert_eq!(agent.last_request().path, "/logs?project=p");
}

#[tokio::test]
async fn mjpeg_stream_through_the_part_parser() {
    let agent = MockAgent::http(|req| {
        if req.path.starts_with("/stream") {
            Reply::stream(
                "multipart/x-mixed-replace; boundary=ioswayframe",
                &[
                    (0, "--ioswayframe\r\nContent-Type: image/jpeg\r\nContent-Len"),
                    (20, "gth: 3\r\n\r\nab"),
                    (20, "c\r\n--ioswayframe\r\nContent-Type: image/jpeg\r\nContent-Length: 2\r\n\r\nxy\r\n"),
                ],
            )
        } else {
            Reply::json(500, json!({ "error": "No simulator matches \"x\"." }))
        }
    })
    .await;
    let client = Client::new(agent.config());
    let mut resp = client.stream(Some("iPhone 16"), 30).await.unwrap();
    assert_eq!(
        agent.last_request().path,
        "/stream?device=iPhone%2016&fps=30"
    );
    let mut parser = PartParser::new();
    let mut frames = Vec::new();
    while let Some(chunk) = resp.chunk().await.unwrap() {
        frames.extend(parser.push(&chunk));
    }
    assert_eq!(frames, vec![b"abc".to_vec(), b"xy".to_vec()]);
    client.stream(None, 5).await.unwrap();
    assert_eq!(agent.last_request().path, "/stream?fps=5");
    let agent =
        MockAgent::http(|_| Reply::json(500, json!({ "error": "No simulator matches \"x\"." })))
            .await;
    let e = Client::new(agent.config())
        .stream(Some("x"), 30)
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "No simulator matches \"x\".");
}

fn run_request() -> RunRequest {
    RunRequest {
        project: "app-1a2b3c4d".into(),
        device: Some("iPhone 16".into()),
        dev_server_url: "http://10.0.0.2:8081".into(),
        rebuild: false,
        clean: false,
        cng: true,
        show_ui: true,
    }
}

async fn run_agent(pieces: &'static [(u64, &'static str)]) -> MockAgent {
    MockAgent::http(move |req| match req.path.as_str() {
        "/run" => Reply::stream("application/x-ndjson", pieces),
        _ => support::not_found(req),
    })
    .await
}

#[tokio::test]
async fn run_stream_parses_ndjson_incrementally() {
    let agent = run_agent(&[
        (0, "{\"t\":\"step\",\"msg\":\"Prep"),
        (30, "aring simulator\"}\n{\"t\":\"info\",\"msg\":\"iPhone 16\"}\r\n\n  \n"),
        (30, "{\"t\":\"warn\",\"msg\":\"Metro unreachable\"}\n{\"t\":\"log\",\"line\":\"** BUILD SUCCEEDED **\",\"stream\":\"stdout\"}\n"),
        (30, "{\"t\":\"progress\",\"pct\":50}\n"),
        (30, "{\"t\":\"done\",\"ok\":true,\"ms\":4200,\"logFile\":\"/Users/m/.iosway/logs/run.log\"}"),
    ])
    .await;
    let client = Client::new(agent.config());
    let mut stream = client.run(&run_request()).await.unwrap();
    let req = agent.last_request();
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.json(),
        json!({ "project": "app-1a2b3c4d", "device": "iPhone 16", "devServerUrl": "http://10.0.0.2:8081", "rebuild": false, "clean": false, "cng": true, "showUI": true })
    );
    let mut events = Vec::new();
    while let Some(ev) = stream.next().await.unwrap() {
        events.push(ev);
    }
    assert_eq!(
        events,
        vec![
            RunEvent::Step("Preparing simulator".into()),
            RunEvent::Info("iPhone 16".into()),
            RunEvent::Warn("Metro unreachable".into()),
            RunEvent::Log {
                line: "** BUILD SUCCEEDED **".into(),
                stream: Some("stdout".into())
            },
            RunEvent::Unknown(json!({ "t": "progress", "pct": 50 })),
            RunEvent::Done(RunDone {
                ok: true,
                ms: 4200.0,
                log_file: Some("/Users/m/.iosway/logs/run.log".into()),
                error: None,
                tail: vec![],
            }),
        ]
    );
    // Then the end it stays ended.
    assert!(stream.next().await.unwrap().is_none());
}

#[tokio::test]
async fn run_stream_without_done_is_lost() {
    let agent = run_agent(&[
        (0, "{\"t\":\"step\",\"msg\":\"Building\"}\n"),
        (30, "{\"t\":\"log\",\"line\":\"compiling\"}\n"),
    ])
    .await;
    let mut stream = Client::new(agent.config())
        .run(&run_request())
        .await
        .unwrap();
    assert_eq!(
        stream.next().await.unwrap(),
        Some(RunEvent::Step("Building".into()))
    );
    assert!(matches!(
        stream.next().await.unwrap(),
        Some(RunEvent::Log { .. })
    ));
    let e = stream.next().await.unwrap_err();
    assert!(matches!(e, Error::RunLost));
    assert_eq!(
        e.to_string(),
        "The connection to the Mac closed before the run finished."
    );
}

#[tokio::test]
async fn run_stream_with_a_failed_build() {
    let agent = run_agent(&[(
        0,
        "{\"t\":\"done\",\"ok\":false,\"ms\":900,\"logFile\":\"/l\",\"error\":\"Build failed\",\"tail\":[\"e1\",\"e2\"]}\n",
    )])
    .await;
    let mut stream = Client::new(agent.config())
        .run(&run_request())
        .await
        .unwrap();
    match stream.next().await.unwrap() {
        Some(RunEvent::Done(d)) => {
            assert!(!d.ok);
            assert_eq!(d.error.as_deref(), Some("Build failed"));
            assert_eq!(d.tail, vec!["e1".to_string(), "e2".to_string()]);
        }
        other => panic!("{other:?}"),
    }
    assert!(stream.next().await.unwrap().is_none());
}

#[tokio::test]
async fn run_stream_bad_line_and_refusal() {
    let agent = run_agent(&[(0, "not json\n")]).await;
    let mut stream = Client::new(agent.config())
        .run(&run_request())
        .await
        .unwrap();
    assert!(matches!(stream.next().await.unwrap_err(), Error::Json(_)));

    let agent = MockAgent::http(|_| {
        Reply::json(
            409,
            json!({ "error": "The Mac is busy (sync). Try again when it finishes." }),
        )
    })
    .await;
    let e = Client::new(agent.config())
        .run(&run_request())
        .await
        .err()
        .unwrap();
    assert_eq!(e.status(), Some(409));
    assert_eq!(
        e.to_string(),
        "The Mac is busy (sync). Try again when it finishes."
    );
}

#[tokio::test]
async fn hello_with_protocol_6_is_a_mismatch() {
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(Some(6)), Then::Serve)).await;
    let mut ws = connect_ws(&agent.config(), "/session").await.unwrap();
    let expected = format!(
        "This PC runs iosway {VERSION} but the Mac expects protocol 6. Update iosway on this PC."
    );
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Mismatch(expected.clone())
    );

    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if *m == expected), "{e:?}");

    let s = Session::open(
        &agent.config(),
        iosway_core::session::Reconnect::Immediately,
    );
    let mut rx = s.watch();
    let state = rx
        .wait_for(|s| *s != SessionState::Connecting)
        .await
        .unwrap()
        .clone();
    assert_eq!(state, SessionState::Refused(expected));
}

#[tokio::test]
async fn hello_variants() {
    let agent = MockAgent::session(|n| match n {
        0 => SessionPlan::Hello(hello(Some(5)), Then::Serve),
        1 => SessionPlan::Hello(hello(None), Then::Serve),
        2 => SessionPlan::Hello(json!({ "t": "other" }), Then::Serve),
        _ => SessionPlan::Hello(hello(Some(-1)), Then::Serve),
    })
    .await;
    let cfg = agent.config();
    let mut ws = connect_ws(&cfg, "/session").await.unwrap();
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Compatible {
            version: Some("9.9.9".into()),
            protocol: 5
        }
    );
    let mut ws = connect_ws(&cfg, "/session").await.unwrap();
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Mismatch("The Mac runs iosway 0.3.0 (protocol 0). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash".into())
    );
    let mut ws = connect_ws(&cfg, "/session").await.unwrap();
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Compatible {
            version: None,
            protocol: 0
        }
    );
    let mut ws = connect_ws(&cfg, "/session").await.unwrap();
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Mismatch("The Mac runs iosway 9.9.9 (protocol -1). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash".into())
    );
}

#[tokio::test]
async fn upgrade_401_with_header_is_refused_with_the_decoded_text() {
    let header = "Bad%20or%20missing%20token.%20Pair%20again%20with%20%22iosway%20pair%22.";
    let agent = MockAgent::session(move |_| SessionPlan::Refuse(401, Some(header.into()))).await;
    let decoded = "Bad or missing token. Pair again with \"iosway pair\".";
    let e = connect_ws(&agent.config(), "/session").await.err().unwrap();
    assert_eq!(e, ConnectError::Refused(decoded.into()));
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if m == decoded), "{e:?}");
}

#[tokio::test]
async fn upgrade_403_without_header() {
    let agent = MockAgent::session(|_| SessionPlan::Refuse(403, None)).await;
    let e = connect_ws(&agent.config(), "/session").await.err().unwrap();
    assert_eq!(
        e,
        ConnectError::Refused("The Mac answered HTTP 403.".into())
    );
}

#[tokio::test]
async fn upgrade_404_is_an_older_agent() {
    let agent = MockAgent::session(|_| SessionPlan::Refuse(404, Some("No%20route".into()))).await;
    let e = connect_ws(&agent.config(), "/session").await.err().unwrap();
    assert_eq!(e, ConnectError::Other(OLDER_AGENT.into()));
    // /live on this mock is a 404 too.
    let e = connect_ws(
        &agent.config(),
        &format!("/live?device={}", ws::encode("iPhone 16")),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(e, ConnectError::Other(OLDER_AGENT.into()));
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if m == OLDER_AGENT), "{e:?}");
    assert_eq!(
        e.to_string(),
        "The Mac runs an older iosway host. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-host.sh | bash"
    );
}

#[tokio::test]
async fn ws_to_a_closed_port() {
    let e = connect_ws(&support::config(closed_port()), "/session")
        .await
        .err()
        .unwrap();
    assert_eq!(
        e,
        ConnectError::Unreachable("the host isn't running".into())
    );
}

#[tokio::test]
async fn metro_checks() {
    let agent = MockAgent::http(|req| match req.path.as_str() {
        "/status" => Reply::text(200, "packager-status:running"),
        _ => support::not_found(req),
    })
    .await;
    assert_eq!(
        metro::local_address_to(&agent.config()).await.unwrap(),
        "127.0.0.1"
    );
    assert!(metro::metro_running(agent.port).await);
    let req = agent.last_request();
    assert_eq!(req.path, "/status");
    assert_eq!(req.header("authorization"), None);
    assert_eq!(req.header("x-iosway-client"), None);

    let other = MockAgent::http(|_| Reply::text(200, "something else")).await;
    assert!(!metro::metro_running(other.port).await);
    assert!(!metro::metro_running(closed_port()).await);

    let port = closed_port();
    let e = metro::local_address_to(&support::config(port))
        .await
        .unwrap_err();
    assert!(
        matches!(
            e,
            Error::Unreachable {
                code: "ECONNREFUSED",
                ..
            }
        ),
        "{e:?}"
    );
}

#[tokio::test]
async fn sync_uploads_only_files_from_the_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("app");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("package.json"), "{}").unwrap();
    std::fs::write(project.join("a.js"), "a").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
    let outside = dir.path().join("secret.txt").to_string_lossy().into_owned();

    let agent = MockAgent::http(move |req| {
        match (req.method.as_str(), req.path.split('?').next().unwrap()) {
            // An agent asking for more than it was offered.
            ("POST", "/sync/manifest") => Reply::json(
                200,
                json!({ "need": ["a.js", "../secret.txt", outside, "missing.js"], "deleted": 0 }),
            ),
            ("POST", "/sync/upload") => Reply::json(200, json!({ "ok": true, "files": 1 })),
            _ => support::not_found(req),
        }
    })
    .await;
    let client = Client::new(agent.config());
    let store = iosway_core::ConfigStore::at(dir.path().join("client"));
    let r = iosway_core::sync::sync_project(
        &client,
        &store,
        &project,
        iosway_core::sync::SyncOptions { cng: true },
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(r.uploaded, 1);

    let upload = agent
        .requests()
        .into_iter()
        .find(|r| r.path.starts_with("/sync/upload"))
        .expect("an upload");
    let tar = flate2::read::GzDecoder::new(upload.body.as_slice());
    let names: Vec<String> = tar::Archive::new(tar)
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["a.js"]);
}

/// A Metro stand-in on 127.0.0.1 that answers every request with "packager-status:running".
fn fake_metro() -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let _ = conn.read(&mut buf);
            let body = "packager-status:running";
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

#[tokio::test]
async fn doctor_points_ehostunreach_at_local_network_and_timeouts_at_the_firewall() {
    use iosway_core::doctor::{doctor, DoctorOptions, Level};
    let metro = fake_metro();
    for (error, hint) in [
        (
            "connect EHOSTUNREACH 127.0.0.1:1",
            "System Settings › Privacy & Security › Local Network",
        ),
        (
            "connect ETIMEDOUT 127.0.0.1:1",
            "Allow it in Windows Firewall",
        ),
    ] {
        let agent = MockAgent::http(move |req| match req.path.split('?').next().unwrap() {
            "/health" => Reply::json(200, json!({ "ok": true, "name": "iosway-host", "version": VERSION, "protocol": 5, "platform": "darwin" })),
            "/info" => Reply::json(200, json!({ "version": VERSION, "macos": "26.0", "arch": "arm64", "node": "v24", "memoryGB": 16, "freeMemoryGB": 4, "freeDiskGB": 100 })),
            "/probe" => Reply::json(200, json!({ "ok": false, "error": error })),
            _ => support::not_found(req),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let store = iosway_core::ConfigStore::at(dir.path().join("client"));
        store.save(&agent.config()).unwrap();
        let report = doctor(
            &store,
            DoctorOptions {
                metro_port: metro,
                cwd: dir.path().to_path_buf(),
            },
            |_| {},
        )
        .await
        .unwrap();
        let line = report
            .lines
            .iter()
            .find(|l| l.text.starts_with("The Mac can't reach Metro"))
            .unwrap_or_else(|| panic!("no Metro line in {:#?}", report.lines));
        assert_eq!(line.level, Level::Bad);
        assert!(line.text.contains(error), "{}", line.text);
        assert!(
            line.details.iter().any(|d| d.contains(hint)),
            "{error}: {:#?}",
            line.details
        );
    }
}

// ---------------------------------------------------------------------------
// M3: pairing by code, own tokens, ensure_ready, unpair, 4001, direct mode
// ---------------------------------------------------------------------------

use iosway_core::config::{ConfigStore, TokenKind};
use iosway_core::pairing::{ensure_ready, pair_with_code, unpair, CodePairRequest, Note};
use iosway_core::tunnel_files;
use iosway_core::types::WakeInfo;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// When the mock Mac issued its tokens: now, so a fresh token is never already
// due for rotation (a fixed date turned this into a time bomb after 30 days).
static ISSUED_AT: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| iosway_core::time::iso_string(std::time::SystemTime::now()));

fn wake_info() -> WakeInfo {
    WakeInfo {
        mac: "aa:bb:cc:dd:ee:ff".into(),
        interface: "en0".into(),
        address: "192.168.1.20".into(),
        netmask: "255.255.255.0".into(),
    }
}

/// A mock Mac of this protocol (None: no protocol at all). From protocol 2 on
/// it has the M3 routes: `POST /pair/code` answers by code ("111111" wrong,
/// "222222" locked, "333333" closed, anything else pairs), `POST /token/rotate` hands out "own-1", "own-2"…, and `/info`
/// has `wake`. `rotations` counts the rotations.
fn mac(protocol: Option<i64>, rotations: Arc<AtomicUsize>) -> impl Fn(&support::Request) -> Reply {
    move |req| {
        let m3 = protocol.is_some_and(|p| p >= 2);
        let path = req.path.split('?').next().unwrap_or_default();
        match (req.method.as_str(), path) {
            ("GET", "/health") => {
                let mut v = json!({ "ok": true, "name": "iosway-host", "version": if m3 { "0.7.0" } else { "0.6.2" }, "platform": "darwin" });
                if let Some(p) = protocol {
                    v["protocol"] = json!(p);
                }
                if m3 {
                    v["protocolMin"] = json!(5);
                    v["protocolMax"] = json!(5);
                    v["agentId"] = json!("mac-1");
                    v["macName"] = json!("Studio");
                    v["pairing"] = json!(true);
                }
                Reply::json(200, v)
            }
            ("POST", "/pair/code") if m3 => {
                let body = req.json();
                match body["code"].as_str().unwrap_or_default() {
                    "111111" => Reply::json(
                        403,
                        json!({ "code": "wrong-code", "attemptsLeft": 2, "error": "That code is wrong." }),
                    ),
                    "222222" => Reply::json(
                        403,
                        json!({ "code": "pairing-locked", "error": "Too many wrong codes." }),
                    ),
                    "333333" => Reply::json(
                        403,
                        json!({ "code": "pairing-closed", "error": "Pairing isn't open on the Mac. Run iosway-host pair on the Mac." }),
                    ),
                    _ => Reply::json(
                        200,
                        json!({ "ok": true, "token": "own-code-token", "agentId": "mac-1", "macName": "Studio" }),
                    ),
                }
            }
            ("POST", "/token/rotate") if m3 => {
                let n = rotations.fetch_add(1, Ordering::SeqCst) + 1;
                Reply::json(
                    200,
                    json!({ "token": format!("own-{n}"), "agentId": "mac-1", "macName": "Studio", "issuedAt": *ISSUED_AT }),
                )
            }
            ("GET", "/info") => {
                let mut v = json!({ "version": "0.7.0", "macos": "26.0", "xcode": "Xcode 27.0", "memoryGB": 16, "freeMemoryGB": 4, "freeDiskGB": 100 });
                if m3 {
                    v["wake"] = serde_json::to_value(wake_info()).unwrap();
                    v["agentId"] = json!("mac-1");
                }
                Reply::json(200, v)
            }
            ("DELETE", "/pair") if m3 => Reply::json(200, json!({ "ok": true })),
            ("GET", "/tunnel/ports") if m3 => Reply::json(
                200,
                json!({ "connected": true, "ports": [ { "port": 8081, "pcPort": 8081, "macPort": 8081, "listening": true, "connections": 1 } ] }),
            ),
            _ => support::not_found(req),
        }
    }
}

async fn mac_agent(protocol: Option<i64>) -> (MockAgent, Arc<AtomicUsize>) {
    let rotations = Arc::new(AtomicUsize::new(0));
    (
        MockAgent::http(mac(protocol, rotations.clone())).await,
        rotations,
    )
}

fn temp_store() -> (tempfile::TempDir, ConfigStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = ConfigStore::at(dir.path().join("client"));
    (dir, store)
}

fn code_request(port: u16, code: &str) -> CodePairRequest {
    CodePairRequest {
        host: "127.0.0.1".into(),
        port,
        code: code.into(),
    }
}

fn saved(store: &ConfigStore) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(store.file()).unwrap()).unwrap()
}

/// The current Mac's entry in config.json.
fn saved_mac(store: &ConfigStore) -> serde_json::Value {
    let v = saved(store);
    let current = v["current"].as_str().unwrap().to_string();
    v["macs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| {
            iosway_core::config::key(&serde_json::from_value((*e).clone()).unwrap()) == current
        })
        .unwrap()
        .clone()
}

fn requests_to(agent: &MockAgent, method: &str, path: &str) -> Vec<support::Request> {
    agent
        .requests()
        .into_iter()
        .filter(|r| r.method == method && r.path.split('?').next() == Some(path))
        .collect()
}

/// `IOSWAY_MDNS_TARGET` is process-wide: one test at a time.
static DISCOVERY_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn pair_with_code_saves_this_pcs_own_token() {
    let (agent, _) = mac_agent(Some(5)).await;
    let (_dir, store) = temp_store();
    // The client id of an earlier pairing is kept.
    let mut old = support::config(1);
    old.client_id = "kept-client-id-1".into();
    store.save(&old).unwrap();

    let out = pair_with_code(&store, code_request(agent.port, "482 913"))
        .await
        .unwrap();
    assert_eq!(out.mac_name.as_deref(), Some("Studio"));
    assert_eq!(out.agent_id.as_deref(), Some("mac-1"));
    assert_eq!(out.agent_version, "0.7.0");
    assert_eq!(out.info.macos.as_deref(), Some("26.0"));
    assert_eq!(out.file, store.file());

    assert_eq!(saved(&store)["clientId"], "kept-client-id-1");
    let v = saved_mac(&store);
    assert_eq!(v["host"], "127.0.0.1");
    assert_eq!(v["port"], agent.port);
    assert_eq!(v["token"], "own-code-token");
    assert_eq!(v["tokenKind"], "pc");
    assert_eq!(v["agentId"], "mac-1");
    assert_eq!(v["macName"], "Studio");
    assert_eq!(v["wake"], serde_json::to_value(wake_info()).unwrap());
    assert!(v["tokenIssuedAt"].as_str().unwrap().ends_with('Z'));

    // /health with the protocol header; the code as typed, with the client id.
    let health = &requests_to(&agent, "GET", "/health")[0];
    assert_eq!(health.header("x-iosway-protocol"), Some("5"));
    let code = &requests_to(&agent, "POST", "/pair/code")[0];
    assert_eq!(code.json(), json!({ "code": "482 913" }));
    assert_eq!(code.header("x-iosway-client"), Some("kept-client-id-1"));
    // /info with the new token.
    let info = &requests_to(&agent, "GET", "/info")[0];
    assert_eq!(info.header("authorization"), Some("Bearer own-code-token"));
    // Pairing writes no tunnel file.
    assert!(tunnel_files::helper_macs(&store).is_empty());
}

#[tokio::test]
async fn pair_with_code_errors_keep_their_codes() {
    let (agent, _) = mac_agent(Some(5)).await;
    let (_dir, store) = temp_store();
    let e = pair_with_code(&store, code_request(agent.port, "111111"))
        .await
        .unwrap_err();
    assert_eq!((e.status(), e.code()), (Some(403), Some("wrong-code")));
    assert_eq!(e.details()["attemptsLeft"], 2);
    let e = pair_with_code(&store, code_request(agent.port, "222222"))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("pairing-locked"));
    let e = pair_with_code(&store, code_request(agent.port, "333333"))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("pairing-closed"));
    assert_eq!(
        e.to_string(),
        "Pairing isn't open on the Mac. Run iosway-host pair on the Mac."
    );
    assert!(!store.file().exists(), "a failed pairing saved a config");
    pair_with_code(&store, code_request(agent.port, "444444"))
        .await
        .unwrap();
    assert_eq!(saved_mac(&store)["token"], "own-code-token");
}

#[tokio::test]
async fn pair_with_code_against_other_agents() {
    let (_dir, store) = temp_store();
    // Protocol 4, 1, 0 (or none): update the Mac. Protocol 6: update this PC.
    for (protocol, start) in [
        (
            Some(4),
            "The Mac runs iosway 0.7.0 (protocol 4). Update it on the Mac",
        ),
        (
            Some(1),
            "The Mac runs iosway 0.6.2 (protocol 1). Update it on the Mac",
        ),
        (
            Some(0),
            "The Mac runs iosway 0.6.2 (protocol 0). Update it on the Mac",
        ),
        (
            None,
            "The Mac runs iosway 0.6.2 (protocol 0). Update it on the Mac",
        ),
        (Some(6), "This PC runs iosway"),
    ] {
        let (agent, _) = mac_agent(protocol).await;
        let e = pair_with_code(&store, code_request(agent.port, "123456"))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, Error::Protocol(m) if m.starts_with(start)),
            "{protocol:?}: {e:?}"
        );
        assert!(requests_to(&agent, "POST", "/pair/code").is_empty());
    }
    // Nothing answers. (On Windows a refused loopback connect takes about 2 s,
    // longer than the 1.5 s health check, so it can be a timeout there.)
    let e = pair_with_code(&store, code_request(closed_port(), "123456"))
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Unreachable { .. } | Error::Timeout { .. }),
        "{e:?}"
    );
    assert!(!store.file().exists());
}

/// A store paired with `agent`, without the token's issue time (so it is due
/// for rotation) or the Mac's id, name and wake address.
fn bare_pairing(agent: &MockAgent) -> (tempfile::TempDir, ConfigStore) {
    let (dir, store) = temp_store();
    store.save(&agent.config()).unwrap();
    (dir, store)
}

#[tokio::test]
async fn ensure_ready_rotates_a_token_without_an_issue_time_once() {
    let (agent, rotations) = mac_agent(Some(5)).await;
    let (_dir, store) = bare_pairing(&agent);
    let mut notes = Vec::new();
    let cfg = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(cfg.token, "own-1");
    assert_eq!(cfg.token_kind, Some(TokenKind::Pc));
    assert_eq!(cfg.agent_id.as_deref(), Some("mac-1"));
    assert_eq!(cfg.mac_name.as_deref(), Some("Studio"));
    assert_eq!(cfg.wake, Some(wake_info()));
    assert_eq!(store.load().unwrap().token, "own-1");
    let rotate = &requests_to(&agent, "POST", "/token/rotate")[0];
    assert_eq!(rotate.header("authorization"), Some("Bearer test-token"));

    // Next time: nothing to do.
    let mut notes = Vec::new();
    let again = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert!(notes.is_empty());
    assert_eq!(again.token, "own-1");
    assert_eq!(rotations.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn two_commands_at_once_rotate_only_once() {
    // A second terminal (or the tunnel helper) runs ensure_ready at the same
    // moment: the rotation lock makes the second use the first one's token
    // instead of rotating again (which could leave one of them on a token the
    // Mac no longer accepts).
    let (agent, rotations) = mac_agent(Some(5)).await;
    let (_dir, store) = bare_pairing(&agent);
    let (a, b) = tokio::join!(ensure_ready(&store, |_| {}), ensure_ready(&store, |_| {}));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(rotations.load(Ordering::SeqCst), 1);
    assert_eq!(a.token, "own-1");
    assert_eq!(b.token, "own-1");
    assert_eq!(store.load().unwrap().token, "own-1");
    assert!(
        !store.dir().join("rotate.lock").exists(),
        "the lock is removed"
    );
}

#[tokio::test]
async fn ensure_ready_rotates_an_own_token_after_30_days_silently() {
    let (agent, rotations) = mac_agent(Some(5)).await;
    let (_dir, store) = temp_store();
    let mut cfg = agent.config();
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.agent_id = Some("mac-1".into());
    cfg.mac_name = Some("Studio".into());
    cfg.wake = Some(wake_info());
    let days_ago = |d: u64| {
        iosway_core::time::iso_string(
            std::time::SystemTime::now() - Duration::from_secs(d * 86_400),
        )
    };
    cfg.token_issued_at = Some(days_ago(2));
    store.save(&cfg).unwrap();
    let mut notes = Vec::new();
    let fresh = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(fresh.token, "test-token");
    assert_eq!(rotations.load(Ordering::SeqCst), 0);

    cfg.token_issued_at = Some(days_ago(31));
    store.save(&cfg).unwrap();
    let rotated = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(rotated.token, "own-1");
    assert_eq!(rotated.token_issued_at.as_deref(), Some(ISSUED_AT.as_str()));
    assert_eq!(store.load().unwrap().token, "own-1");
    // The id, name and wake were there already: no /info.
    assert!(requests_to(&agent, "GET", "/info").is_empty());
}

#[tokio::test]
async fn ensure_ready_refuses_other_protocols() {
    for (protocol, start) in [
        (Some(1), "The Mac runs iosway 0.6.2 (protocol 1)."),
        (Some(0), "The Mac runs iosway 0.6.2 (protocol 0)."),
        (Some(6), "This PC runs iosway"),
    ] {
        let (agent, _) = mac_agent(protocol).await;
        let (_dir, store) = bare_pairing(&agent);
        let e = ensure_ready(&store, |_| {}).await.unwrap_err();
        assert!(
            matches!(&e, Error::Protocol(m) if m.starts_with(start)),
            "{protocol:?}: {e:?}"
        );
    }
}

#[tokio::test]
async fn ensure_ready_without_a_pairing_or_a_mac() {
    let (_dir, store) = temp_store();
    let e = ensure_ready(&store, |_| {}).await.unwrap_err();
    assert!(matches!(e, Error::NotPaired), "{e:?}");
    // An unreachable Mac (no agent id, no wake address) isn't an error here:
    // the command's own request says so.
    store.save(&support::config(closed_port())).unwrap();
    let mut notes = Vec::new();
    let cfg = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(cfg.token, "test-token");
    assert!(notes.is_empty());
}

#[tokio::test]
async fn ensure_ready_finds_a_mac_that_moved() {
    let _env = DISCOVERY_ENV.lock().await;
    let (agent, _) = mac_agent(Some(5)).await;
    let target = support::mdns::responder(support::mdns::Announce {
        agent_id: "mac-1".into(),
        name: "Studio".into(),
        port: agent.port,
        addr: std::net::Ipv4Addr::LOCALHOST,
    });
    std::env::set_var(iosway_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let (_gone, gone_port) = support::silent_port();
    let mut cfg = support::config(gone_port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(iosway_core::time::iso_string(std::time::SystemTime::now()));
    cfg.agent_id = Some("mac-1".into());
    cfg.mac_name = Some("Studio".into());
    cfg.wake = Some(wake_info());
    store.save(&cfg).unwrap();
    let mut notes = Vec::new();
    let ready = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(
        notes,
        [Note::Moved {
            from: format!("127.0.0.1:{}", cfg.port),
            to: format!("127.0.0.1:{}", agent.port)
        }]
    );
    assert_eq!(ready.port, agent.port);
    assert_eq!(store.load().unwrap().port, agent.port);
}

/// The saved address refuses connections (another device took it over via
/// DHCP). Discovery finds the Mac at the real agent's port.
#[tokio::test]
async fn ensure_ready_finds_a_mac_whose_old_address_refuses() {
    let _env = DISCOVERY_ENV.lock().await;
    let (agent, _) = mac_agent(Some(5)).await;
    let target = support::mdns::responder(support::mdns::Announce {
        agent_id: "mac-1".into(),
        name: "Studio".into(),
        port: agent.port,
        addr: std::net::Ipv4Addr::LOCALHOST,
    });
    std::env::set_var(iosway_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let refused_port = closed_port();
    let mut cfg = support::config(refused_port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(iosway_core::time::iso_string(std::time::SystemTime::now()));
    cfg.agent_id = Some("mac-1".into());
    cfg.mac_name = Some("Studio".into());
    cfg.wake = Some(wake_info());
    store.save(&cfg).unwrap();
    let mut notes = Vec::new();
    let ready = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(
        notes,
        [Note::Moved {
            from: format!("127.0.0.1:{}", refused_port),
            to: format!("127.0.0.1:{}", agent.port)
        }]
    );
    assert_eq!(ready.port, agent.port);
    assert_eq!(store.load().unwrap().port, agent.port);
}

/// A refusing port with discovery finding nothing (wrong agent id): no WoL
/// packet is sent, the config is returned unchanged. Not on Windows: a refused
/// loopback connect takes about 2 s there, past the 1.5 s `/health` timeout, so
/// it reads as a sleeping Mac (`is_asleep_error`'s unit test covers refusals).
#[tokio::test]
#[cfg_attr(windows, ignore = "refused loopback connects are slow on Windows")]
async fn ensure_ready_sends_no_wake_when_refused() {
    let _env = DISCOVERY_ENV.lock().await;
    // mDNS announces a different agent id so discovery won't match.
    let target = support::mdns::responder(support::mdns::Announce {
        agent_id: "mac-stranger".into(),
        name: "Other".into(),
        port: 9999,
        addr: std::net::Ipv4Addr::LOCALHOST,
    });
    std::env::set_var(iosway_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let refused_port = closed_port();
    let mut cfg = support::config(refused_port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(iosway_core::time::iso_string(std::time::SystemTime::now()));
    cfg.agent_id = Some("mac-1".into());
    cfg.mac_name = Some("Studio".into());
    cfg.wake = Some(WakeInfo {
        mac: "02:00:00:00:00:01".into(),
        ..wake_info()
    });
    store.save(&cfg).unwrap();
    let mut notes = Vec::new();
    let ready = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    // No Waking note: ECONNREFUSED must not trigger WoL.
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(ready.port, refused_port);
    assert_eq!(store.load().unwrap().port, refused_port);
}

/// The Mac "sleeps" through the first `/health` (it outlasts the 1.5 s
/// timeout), then answers. The magic packet goes to a local UDP socket through
/// `IOSWAY_WAKE_TARGET`, never the LAN.
#[tokio::test]
async fn ensure_ready_wakes_a_sleeping_mac() {
    let listener = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    listener
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    std::env::set_var(
        iosway_core::wake::TARGET_ENV,
        listener.local_addr().unwrap().to_string(),
    );
    let asleep = Arc::new(AtomicUsize::new(0));
    let rotations = Arc::new(AtomicUsize::new(0));
    let inner = mac(Some(5), rotations);
    let a = asleep.clone();
    let agent = MockAgent::http(move |req| {
        if req.path == "/health" && a.fetch_add(1, Ordering::SeqCst) == 0 {
            return inner(req).delayed(Duration::from_secs(3));
        }
        inner(req)
    })
    .await;
    let (_dir, store) = temp_store();
    let mut cfg = agent.config();
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(iosway_core::time::iso_string(std::time::SystemTime::now()));
    cfg.wake = Some(WakeInfo {
        mac: "02:00:00:00:00:01".into(),
        ..wake_info()
    });
    store.save(&cfg).unwrap();
    let mut notes = Vec::new();
    ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(notes, [Note::Waking]);
    assert!(asleep.load(Ordering::SeqCst) >= 2);
    let mut packet = [0u8; 256];
    let n = listener.recv(&mut packet).unwrap();
    assert_eq!(n, 102);
    assert_eq!(&packet[..6], &[0xff; 6]);
    assert_eq!(&packet[6..12], &[0x02, 0, 0, 0, 0, 1]);
}

#[tokio::test]
async fn unpair_tells_the_mac_and_forgets_it() {
    let (agent, _) = mac_agent(Some(5)).await;
    let (_dir, store) = temp_store();
    let mut cfg = agent.config();
    cfg.client_id = "kept-client-id-1".into();
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.agent_id = Some("mac-1".into());
    cfg.mac_name = Some("Studio".into());
    cfg.wake = Some(wake_info());
    cfg.extra.insert("someKey".into(), json!(1));
    store.save(&cfg).unwrap();
    tunnel_files::add_port(
        &store,
        "mac-1",
        iosway_core::tunnel::PortSpec {
            port: 8081,
            pc_port: 8081,
            name: iosway_core::tunnel::PortName::Metro,
        },
    )
    .unwrap();

    let out = unpair(&store, None).await.unwrap();
    assert_eq!(out.mac_name, "Studio");
    assert!(out.mac_forgot);
    let del = &requests_to(&agent, "DELETE", "/pair")[0];
    assert_eq!(del.header("authorization"), Some("Bearer test-token"));
    let v = saved(&store);
    assert_eq!(v, json!({ "clientId": "kept-client-id-1", "macs": [] }));
    assert!(matches!(store.require(), Err(Error::NotPaired)));
    // A running helper is told to stop, and the ports are gone.
    let t = tunnel_files::load(&store, "mac-1");
    assert!(t.stop && t.ports.is_empty());

    // Not paired any more.
    assert!(matches!(unpair(&store, None).await, Err(Error::NotPaired)));

    // A Mac that can't be reached: forgotten here only (the host is the name
    // when there's no macName).
    let (_dir, store) = temp_store();
    store.save(&support::config(closed_port())).unwrap();
    let out = unpair(&store, None).await.unwrap();
    assert_eq!(
        (out.mac_name.as_str(), out.mac_forgot),
        ("127.0.0.1", false)
    );
    assert!(tunnel_files::helper_macs(&store).is_empty());
}

fn metro_spec(port: u16) -> iosway_core::tunnel::PortSpec {
    iosway_core::tunnel::PortSpec {
        port,
        pc_port: port,
        name: iosway_core::tunnel::PortName::Metro,
    }
}

/// A second mock Mac ("mac-2", "Mini") that pairs with any code and forgets
/// this PC on `DELETE /pair`.
async fn second_mac() -> MockAgent {
    MockAgent::http(|req| match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => Reply::json(
            200,
            json!({ "ok": true, "name": "iosway-host", "version": "0.7.0", "platform": "darwin", "protocol": 5, "protocolMin": 5, "protocolMax": 5, "agentId": "mac-2", "macName": "Mini" }),
        ),
        ("POST", "/pair/code") => Reply::json(
            200,
            json!({ "ok": true, "token": "mini-token", "agentId": "mac-2", "macName": "Mini" }),
        ),
        ("GET", "/info") => Reply::json(200, json!({ "version": "0.7.0", "macos": "26.0" })),
        ("DELETE", "/pair") => Reply::json(200, json!({ "ok": true })),
        _ => support::not_found(req),
    })
    .await
}

#[tokio::test]
async fn pairing_a_second_mac_keeps_the_first() {
    let (studio, _) = mac_agent(Some(5)).await;
    let mini = second_mac().await;
    let (_dir, store) = temp_store();
    pair_with_code(&store, code_request(studio.port, "123456"))
        .await
        .unwrap();
    let id = store.client_id().unwrap();
    tunnel_files::add_port(&store, "mac-1", metro_spec(8081)).unwrap();
    pair_with_code(&store, code_request(mini.port, "123456"))
        .await
        .unwrap();
    // Pairing another Mac leaves the first Mac's tunnel alone.
    assert_eq!(
        tunnel_files::load(&store, "mac-1").ports,
        vec![metro_spec(8081)]
    );
    let macs = store.macs();
    assert_eq!(
        macs.iter()
            .map(|m| m.mac_name.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["Studio", "Mini"]
    );
    assert_eq!(macs[0].token, "own-code-token");
    assert_eq!(store.load().unwrap().token, "mini-token");
    assert_eq!(store.current_key().as_deref(), Some("mac-2"));
    // One client id for both Macs.
    let code = &requests_to(&mini, "POST", "/pair/code")[0];
    assert_eq!(code.header("x-iosway-client"), Some(id.as_str()));
    assert!(macs.iter().all(|m| m.client_id == id));

    // Rotation on the current Mac changes only its entry.
    let cfg = ensure_ready(&store, |_| {}).await.unwrap();
    assert_eq!(cfg.agent_id.as_deref(), Some("mac-2"));
    assert_eq!(store.macs()[0].token, "own-code-token");
}

#[tokio::test]
async fn unpair_by_name_removes_only_that_mac() {
    let (studio, _) = mac_agent(Some(5)).await;
    let mini = second_mac().await;
    let (_dir, store) = temp_store();
    pair_with_code(&store, code_request(studio.port, "123456"))
        .await
        .unwrap();
    pair_with_code(&store, code_request(mini.port, "123456"))
        .await
        .unwrap();
    tunnel_files::add_port(&store, "mac-1", metro_spec(8081)).unwrap();
    tunnel_files::add_port(&store, "mac-2", metro_spec(8081)).unwrap();
    let out = unpair(&store, Some("studio")).await.unwrap();
    // Studio isn't current, and its helper is still told to stop; Mini's isn't.
    let t = tunnel_files::load(&store, "mac-1");
    assert!(t.stop && t.ports.is_empty());
    assert_eq!(
        tunnel_files::load(&store, "mac-2"),
        tunnel_files::TunnelFile {
            ports: vec![metro_spec(8081)],
            stop: false
        }
    );
    assert_eq!((out.mac_name.as_str(), out.mac_forgot), ("Studio", true));
    let del = &requests_to(&studio, "DELETE", "/pair")[0];
    assert_eq!(del.header("authorization"), Some("Bearer own-code-token"));
    assert!(requests_to(&mini, "DELETE", "/pair").is_empty());
    let left: Vec<_> = store
        .macs()
        .into_iter()
        .map(|m| m.mac_name.unwrap())
        .collect();
    assert_eq!(left, ["Mini"]);
    assert_eq!(store.load().unwrap().agent_id.as_deref(), Some("mac-2"));
    let e = unpair(&store, Some("Studio")).await.unwrap_err();
    assert_eq!(e.to_string(), "No paired Mac called Studio. Paired: Mini.");
}

#[tokio::test]
async fn close_4001_is_refused_with_the_unpaired_message() {
    let agent = MockAgent::session(|n| match n {
        0 => SessionPlan::Close(4001, String::new()),
        1 => SessionPlan::Close(4001, "Unpaired by iosway-host unpair.".into()),
        _ => SessionPlan::Hello(
            hello(Some(5)),
            Then::CloseAfter(Duration::from_millis(300), 4001, String::new()),
        ),
    })
    .await;
    let unpaired = "This PC was unpaired on the Mac. Pair again: iosway pair";
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if m == unpaired), "{e:?}");
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert_eq!(e.to_string(), "Unpaired by iosway-host unpair.");
    // While online, with reconnects on: final, no retry.
    let s = Session::open(
        &agent.config(),
        iosway_core::session::Reconnect::Immediately,
    );
    let mut rx = s.watch();
    let state = tokio::time::timeout(
        Duration::from_secs(10),
        rx.wait_for(|s| matches!(s, SessionState::Refused(_))),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(state, SessionState::Refused(unpaired.into()));
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(agent.sessions.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn direct_host_uses_the_address_the_mac_reaches() {
    let metro = 8099;
    for (probe, problem) in [
        (json!({ "ok": true, "status": 200, "body": "packager-status:running" }), None),
        (
            json!({ "ok": false, "error": "connect EHOSTUNREACH 127.0.0.1:8099" }),
            Some("The Mac can't reach Metro at http://127.0.0.1:8099 (connect EHOSTUNREACH 127.0.0.1:8099).\n  macOS keeps the host off your network. On the Mac, turn on node in\n  System Settings › Privacy & Security › Local Network, then run: iosway-host install"),
        ),
        (
            json!({ "ok": false, "error": "connect ETIMEDOUT 127.0.0.1:8099" }),
            Some("The Mac can't reach Metro at http://127.0.0.1:8099 (connect ETIMEDOUT 127.0.0.1:8099).\n  Allow it in Windows Firewall (PowerShell as admin):\n  New-NetFirewallRule -DisplayName \"Metro 8099\" -Direction Inbound -Protocol TCP -LocalPort 8099 -Action Allow -Profile Private"),
        ),
        (
            json!({ "ok": false, "status": 500 }),
            Some("The Mac can't reach Metro at http://127.0.0.1:8099 (500).\n  Allow it in Windows Firewall (PowerShell as admin):\n  New-NetFirewallRule -DisplayName \"Metro 8099\" -Direction Inbound -Protocol TCP -LocalPort 8099 -Action Allow -Profile Private"),
        ),
    ] {
        let answer = probe.clone();
        let agent = MockAgent::http(move |req| match req.path.split('?').next().unwrap() {
            "/probe" => Reply::json(200, answer.clone()),
            _ => support::not_found(req),
        })
        .await;
        let cfg = agent.config();
        let host = metro::direct_host(&Client::new(cfg.clone()), &cfg, metro)
            .await
            .unwrap();
        assert_eq!(host.ip, "127.0.0.1");
        assert_eq!(host.reachable, Some(problem.is_none()), "{probe}");
        assert_eq!(host.problem.as_deref(), problem, "{probe}");
        // Probed at the route address (a loopback Mac has no subnet to search).
        let probes = requests_to(&agent, "GET", "/probe");
        assert_eq!(probes.len(), 1);
        assert_eq!(
            probes[0].path,
            "/probe?url=http%3A%2F%2F127.0.0.1%3A8099%2Fstatus"
        );
    }
    // An agent that can't probe: its error.
    let agent = MockAgent::http(support::not_found).await;
    let cfg = agent.config();
    let e = metro::direct_host(&Client::new(cfg.clone()), &cfg, metro)
        .await
        .unwrap_err();
    assert_eq!(e.status(), Some(404));
}

#[tokio::test]
async fn tunnel_ports_and_health_of_an_agent() {
    let (agent, _) = mac_agent(Some(5)).await;
    let ports = Client::new(agent.config()).tunnel_ports().await.unwrap();
    assert!(ports.connected);
    assert_eq!(ports.ports[0].mac_port, 8081);
    assert_eq!(ports.ports[0].connections, 1);
    let health = Client::new(agent.config()).health().await.unwrap();
    assert_eq!(health.agent_id.as_deref(), Some("mac-1"));
    assert!(health.pairing);
}

// ---------------------------------------------------------------------------
// M5: one run path (run_ios) for a named Mac
// ---------------------------------------------------------------------------

use iosway_core::config::key;
use iosway_core::pairing::ensure_ready_for;
use iosway_core::run_ios::{run_ios, IosOptions, RunLine};
use iosway_core::tunnel_files::HelperProcess;

/// No tunnel helper: these runs are direct.
struct NoHelpers;

impl HelperProcess for NoHelpers {
    fn alive(&self, _pid: u32) -> bool {
        false
    }
    fn spawn(&self, _store: &ConfigStore, _agent_id: &str) -> std::io::Result<u32> {
        Err(std::io::Error::other("no helpers in tests"))
    }
}

/// A saved Mac with a fresh own token, so `ensure_ready` makes no side calls.
fn fresh_mac(port: u16, agent_id: &str) -> iosway_core::Config {
    let mut cfg = support::config(port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(ISSUED_AT.clone());
    cfg.agent_id = Some(agent_id.into());
    cfg.mac_name = Some(agent_id.into());
    cfg
}

#[tokio::test]
async fn run_ios_uses_the_named_mac_not_the_current_one() {
    let mock_b = MockAgent::start(
        |req| match req.path.split('?').next().unwrap_or_default() {
            "/health" => Reply::json(
                200,
                json!({ "ok": true, "name": "iosway-host", "version": VERSION, "protocol": 5,
                        "platform": "darwin", "agentId": "mac-b", "macName": "mac-b" }),
            ),
            "/run" => Reply::stream(
                "application/x-ndjson",
                &[
                    (0, "{\"t\":\"step\",\"msg\":\"Launching\"}\n"),
                    (
                        10,
                        "{\"t\":\"done\",\"ok\":true,\"ms\":1500,\"logFile\":\"/l\"}\n",
                    ),
                ],
            ),
            _ => support::not_found(req),
        },
        |_| SessionPlan::Hello(hello(Some(5)), Then::Serve),
    )
    .await;
    let (_dir, store) = temp_store();
    let b = fresh_mac(mock_b.port, "mac-b");
    store.save(&b).unwrap();
    let a = fresh_mac(1, "mac-a"); // nothing there
    store.save(&a).unwrap(); // A is current
    let project = tempfile::tempdir().unwrap();
    let opts = IosOptions {
        direct: true,
        metro_host: Some("127.0.0.1".into()),
        skip_sync: true,
        metro_port: 8081,
        ..Default::default()
    };
    let mut lines: Vec<RunLine> = Vec::new();
    let r = run_ios(
        &store,
        Some(&key(&b)),
        project.path(),
        opts,
        &NoHelpers,
        &mut |l| lines.push(l),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(r.done.ok, "{lines:?}");
    assert_eq!(requests_to(&mock_b, "POST", "/run").len(), 1);
    assert_eq!(
        requests_to(&mock_b, "POST", "/run")[0].json()["devServerUrl"],
        "http://127.0.0.1:8081"
    );
    assert_eq!(r.mac_port, None);
    assert_eq!(store.current_key(), Some(key(&a))); // the current Mac is untouched
    assert!(lines.iter().any(|l| l.text == "▸ Launching"));
}

#[tokio::test]
async fn run_ios_is_send() {
    // The app spawns it on its runtime.
    fn send<T: Send>(_: T) {}
    let (_dir, store) = temp_store();
    send(run_ios(
        &store,
        None,
        std::path::Path::new("."),
        IosOptions::default(),
        &NoHelpers,
        &mut |_| {},
    ));
}

#[tokio::test]
async fn ensure_ready_for_saves_to_that_mac_only() {
    let _env = DISCOVERY_ENV.lock().await;
    let (agent, _) = mac_agent(Some(5)).await; // says it's "mac-1"
    let target = support::mdns::responder(support::mdns::Announce {
        agent_id: "mac-1".into(),
        name: "Studio".into(),
        port: agent.port,
        addr: std::net::Ipv4Addr::LOCALHOST,
    });
    std::env::set_var(iosway_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let (_gone, gone_port) = support::silent_port();
    let b = fresh_mac(gone_port, "mac-1");
    store.save(&b).unwrap();
    let a = fresh_mac(closed_port(), "mac-a");
    store.save(&a).unwrap(); // A is current
    let mut notes = Vec::new();
    let ready = ensure_ready_for(&store, store.find_mac("mac-1").unwrap(), |n| notes.push(n))
        .await
        .unwrap();
    assert_eq!(ready.port, agent.port);
    assert!(matches!(notes[..], [Note::Moved { .. }]));
    assert_eq!(store.find_mac("mac-1").unwrap().port, agent.port);
    let a_now = store.find_mac("mac-a").unwrap();
    assert_eq!((a_now.port, a_now.token), (a.port, a.token)); // untouched
    assert_eq!(store.current_key(), Some("mac-a".into()));
}
