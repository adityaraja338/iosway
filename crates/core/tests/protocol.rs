//! The core against a mock agent: health and protocol checks, error mapping,
//! WebSocket refusals, the request shapes Node sends, and the /run stream.

mod support;

use std::collections::BTreeMap;
use std::time::Duration;

use devbridge_core::client::{Client, OLD_AGENT};
use devbridge_core::mjpeg::PartParser;
use devbridge_core::run::{RunDone, RunEvent, RunRequest};
use devbridge_core::session::{Session, SessionState};
use devbridge_core::types::{LogsQuery, SimRequest};
use devbridge_core::version::{mac_too_old, pc_too_old, protocol_problem};
use devbridge_core::ws::{self, check_hello, connect_ws, ConnectError, Hello, OLDER_AGENT};
use devbridge_core::{metro, Error, VERSION};
use serde_json::json;
use support::{closed_port, hello, MockAgent, Reply, SessionPlan, Then};

fn health(protocol: Option<i64>) -> impl Fn(&support::Request) -> Reply {
    move |req| match req.path.as_str() {
        "/health" => {
            let mut v = json!({ "ok": true, "name": "devbridge-agent", "version": "9.0.0", "platform": "darwin" });
            if let Some(p) = protocol {
                v["protocol"] = json!(p);
            }
            Reply::json(200, v)
        }
        _ => support::not_found(req),
    }
}

#[tokio::test]
async fn health_with_protocol_3_is_pc_too_old() {
    let agent = MockAgent::http(health(Some(3))).await;
    let h = Client::new(agent.config()).health().await.unwrap();
    assert_eq!(h.name.as_deref(), Some("devbridge-agent"));
    let problem = protocol_problem(&h).expect("a problem");
    assert_eq!(problem, pc_too_old(&h));
    assert_eq!(
        problem,
        format!("This PC runs devbridge {VERSION} but the Mac expects protocol 3. Update devbridge on this PC.")
    );
}

#[tokio::test]
async fn health_with_protocol_1_or_2_is_fine_and_0_or_none_is_mac_too_old() {
    for protocol in [Some(1), Some(2)] {
        let agent = MockAgent::http(health(protocol)).await;
        let h = Client::new(agent.config()).health().await.unwrap();
        assert_eq!(protocol_problem(&h), None, "{protocol:?}");
    }
    for protocol in [Some(0), None] {
        let agent = MockAgent::http(health(protocol)).await;
        let h = Client::new(agent.config()).health().await.unwrap();
        assert_eq!(protocol_problem(&h), Some(mac_too_old(&h)), "{protocol:?}");
    }
}

#[tokio::test]
async fn requests_carry_the_devbridge_headers() {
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
    assert_eq!(req.header("x-devbridge-client"), Some(support::CLIENT_ID));
    assert_eq!(req.header("x-devbridge-client-name"), Some("TEST-PC"));
    assert_eq!(req.header("x-devbridge-protocol"), Some("2"));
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
    let e = client.pair(false).await.unwrap_err();
    assert_eq!(e.status(), Some(404));
    assert_eq!(e.to_string(), "No route POST /pair");
    let e = client.record("u", true).await.unwrap_err();
    assert_eq!(e.status(), Some(404));
    // The window words a 404 here itself.
    assert!(OLD_AGENT.starts_with("The devbridge agent on the Mac is too old"));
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
        format!("Can't reach the Mac agent at 127.0.0.1:{port} (ECONNREFUSED). Is it running?")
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
            ("POST", "/pair") => Reply::json(200, json!({ "ok": true, "previous": null })),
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

    assert_eq!(client.pair(true).await.unwrap().previous, None);
    assert_eq!(agent.last_request().json(), json!({ "force": true }));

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
                "multipart/x-mixed-replace; boundary=devbridgeframe",
                &[
                    (0, "--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Len"),
                    (20, "gth: 3\r\n\r\nab"),
                    (20, "c\r\n--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: 2\r\n\r\nxy\r\n"),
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
        metro_url: "http://10.0.0.2:8081".into(),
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
        (30, "{\"t\":\"done\",\"ok\":true,\"ms\":4200,\"logFile\":\"/Users/m/.devbridge/logs/run.log\"}"),
    ])
    .await;
    let client = Client::new(agent.config());
    let mut stream = client.run(&run_request()).await.unwrap();
    let req = agent.last_request();
    assert_eq!(req.method, "POST");
    assert_eq!(
        req.json(),
        json!({ "project": "app-1a2b3c4d", "device": "iPhone 16", "metroUrl": "http://10.0.0.2:8081", "rebuild": false, "clean": false, "cng": true, "showUI": true })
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
                log_file: Some("/Users/m/.devbridge/logs/run.log".into()),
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
async fn hello_with_protocol_3_is_a_mismatch() {
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(Some(3)), Then::Serve)).await;
    let mut ws = connect_ws(&agent.config(), "/session").await.unwrap();
    let expected = format!("This PC runs devbridge {VERSION} but the Mac expects protocol 3. Update devbridge on this PC.");
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Mismatch(expected.clone())
    );

    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if *m == expected), "{e:?}");

    let s = Session::open(
        &agent.config(),
        devbridge_core::session::Reconnect::Immediately,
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
        0 => SessionPlan::Hello(hello(Some(1)), Then::Serve),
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
            protocol: 1
        }
    );
    let mut ws = connect_ws(&cfg, "/session").await.unwrap();
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Mismatch("The Mac runs devbridge 0.3.0 (protocol 0). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent".into())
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
        Hello::Mismatch("The Mac runs devbridge 9.9.9 (protocol -1). Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent".into())
    );
}

#[tokio::test]
async fn close_4003_is_refused_with_its_reason() {
    let agent = MockAgent::session(|n| match n {
        0 => SessionPlan::Close(4003, "This Mac was paired with DESKTOP-2".into()),
        _ => SessionPlan::Close(4003, String::new()),
    })
    .await;
    let mut ws = connect_ws(&agent.config(), "/session").await.unwrap();
    assert_eq!(
        check_hello(&mut ws).await,
        Hello::Closed(4003, "This Mac was paired with DESKTOP-2".into())
    );
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(
        matches!(&e, Error::Refused(m) if m == "This Mac was paired with another PC."),
        "{e:?}"
    );
}

#[tokio::test]
async fn close_4003_on_hold_says_who() {
    let agent = MockAgent::session(|_| {
        SessionPlan::Close(4003, "This Mac was paired with DESKTOP-2".into())
    })
    .await;
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(
        matches!(&e, Error::Refused(m) if m == "This Mac was paired with DESKTOP-2"),
        "{e:?}"
    );
    assert_eq!(e.to_string(), "This Mac was paired with DESKTOP-2");
}

#[tokio::test]
async fn upgrade_401_with_header_is_refused_with_the_decoded_text() {
    let header = "Bad%20or%20missing%20token.%20Pair%20again%20with%20%22devbridge%20pair%22.";
    let agent = MockAgent::session(move |_| SessionPlan::Refuse(401, Some(header.into()))).await;
    let decoded = "Bad or missing token. Pair again with \"devbridge pair\".";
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
        "The Mac runs an older devbridge agent. Update it on the Mac: brew upgrade devbridge-agent && brew services restart devbridge-agent"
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
        ConnectError::Unreachable("the agent isn't running".into())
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
    assert_eq!(req.header("x-devbridge-client"), None);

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
    let store = devbridge_core::ConfigStore::at(dir.path().join("client"));
    let r = devbridge_core::sync::sync_project(
        &client,
        &store,
        &project,
        devbridge_core::sync::SyncOptions { cng: true },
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
    use devbridge_core::doctor::{doctor, DoctorOptions, Level};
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
            "/health" => Reply::json(200, json!({ "ok": true, "name": "devbridge-agent", "version": VERSION, "protocol": 1, "platform": "darwin" })),
            "/info" => Reply::json(200, json!({ "version": VERSION, "macos": "26.0", "arch": "arm64", "node": "v24", "memoryGB": 16, "freeMemoryGB": 4, "freeDiskGB": 100 })),
            "/probe" => Reply::json(200, json!({ "ok": false, "error": error })),
            _ => support::not_found(req),
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let store = devbridge_core::ConfigStore::at(dir.path().join("client"));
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
