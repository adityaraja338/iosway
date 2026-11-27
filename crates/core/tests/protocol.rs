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
            let mut v = json!({ "ok": true, "name": "devbridge-host", "version": "9.0.0", "platform": "darwin" });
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
    assert_eq!(h.name.as_deref(), Some("devbridge-host"));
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
        Hello::Mismatch("The Mac runs devbridge 0.3.0 (protocol 0). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash".into())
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
        Hello::Mismatch("The Mac runs devbridge 9.9.9 (protocol -1). Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash".into())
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
        "The Mac runs an older devbridge agent. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash"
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
            "/health" => Reply::json(200, json!({ "ok": true, "name": "devbridge-host", "version": VERSION, "protocol": 1, "platform": "darwin" })),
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

// ---------------------------------------------------------------------------
// M3: pairing by code, own tokens, ensure_ready, unpair, 4001, direct mode
// ---------------------------------------------------------------------------

use devbridge_core::config::{ConfigStore, TokenKind};
use devbridge_core::pairing::{
    ensure_ready, pair, pair_with_code, pairs_with_a_token, unpair, CodePairRequest, Note,
    PairRequest,
};
use devbridge_core::types::WakeInfo;
use devbridge_core::{tunnel_files, Features};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// When the mock Mac issued its tokens: now, so a fresh token is never already
// due for rotation (a fixed date turned this into a time bomb after 30 days).
static ISSUED_AT: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| devbridge_core::time::iso_string(std::time::SystemTime::now()));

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
/// "222222" locked, "333333" closed, "444444" in use unless `force`, anything
/// else pairs), `POST /token/rotate` hands out "own-1", "own-2"…, and `/info`
/// has `wake`. `rotations` counts the rotations.
fn mac(protocol: Option<i64>, rotations: Arc<AtomicUsize>) -> impl Fn(&support::Request) -> Reply {
    move |req| {
        let m3 = protocol.is_some_and(|p| p >= 2);
        let path = req.path.split('?').next().unwrap_or_default();
        match (req.method.as_str(), path) {
            ("GET", "/health") => {
                let mut v = json!({ "ok": true, "name": "devbridge-host", "version": if m3 { "0.7.0" } else { "0.6.2" }, "platform": "darwin" });
                if let Some(p) = protocol {
                    v["protocol"] = json!(p);
                }
                if m3 {
                    v["protocolMin"] = json!(1);
                    v["protocolMax"] = json!(2);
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
                        json!({ "code": "pairing-closed", "error": "Pairing isn't open on the Mac. Run devbridge-host pair on the Mac." }),
                    ),
                    "444444" if body["force"] != true => Reply::json(
                        409,
                        json!({ "code": "in-use", "by": "DESKTOP-2", "error": "This Mac is in use by DESKTOP-2 right now." }),
                    ),
                    _ => Reply::json(
                        200,
                        json!({ "ok": true, "token": "own-code-token", "agentId": "mac-1", "macName": "Studio", "previous": "OLD-PC", "active": true }),
                    ),
                }
            }
            ("POST", "/pair") => Reply::json(200, json!({ "ok": true, "previous": null })),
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

fn code_request(port: u16, code: &str, force: bool) -> CodePairRequest {
    CodePairRequest {
        host: "127.0.0.1".into(),
        port,
        code: code.into(),
        force,
    }
}

fn saved(store: &ConfigStore) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(store.file()).unwrap()).unwrap()
}

fn requests_to(agent: &MockAgent, method: &str, path: &str) -> Vec<support::Request> {
    agent
        .requests()
        .into_iter()
        .filter(|r| r.method == method && r.path.split('?').next() == Some(path))
        .collect()
}

/// `DEVBRIDGE_MDNS_TARGET` is process-wide: one test at a time.
static DISCOVERY_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn pair_with_code_saves_this_pcs_own_token() {
    let (agent, _) = mac_agent(Some(2)).await;
    let (_dir, store) = temp_store();
    // The client id of an earlier pairing is kept.
    let mut old = support::config(1);
    old.client_id = "kept-client-id-1".into();
    store.save(&old).unwrap();

    let out = pair_with_code(&store, code_request(agent.port, "482 913", false))
        .await
        .unwrap();
    assert_eq!(out.mac_name.as_deref(), Some("Studio"));
    assert_eq!(out.agent_id.as_deref(), Some("mac-1"));
    assert_eq!(out.agent_version, "0.7.0");
    assert_eq!(out.previous.as_deref(), Some("OLD-PC"));
    assert_eq!(out.info.macos.as_deref(), Some("26.0"));
    assert_eq!(out.file, store.file());

    let v = saved(&store);
    assert_eq!(v["host"], "127.0.0.1");
    assert_eq!(v["port"], agent.port);
    assert_eq!(v["token"], "own-code-token");
    assert_eq!(v["tokenKind"], "pc");
    assert_eq!(v["clientId"], "kept-client-id-1");
    assert_eq!(v["agentId"], "mac-1");
    assert_eq!(v["macName"], "Studio");
    assert_eq!(v["wake"], serde_json::to_value(wake_info()).unwrap());
    assert!(v["tokenIssuedAt"].as_str().unwrap().ends_with('Z'));

    // /health with the protocol header; the code as typed, with the client id.
    let health = &requests_to(&agent, "GET", "/health")[0];
    assert_eq!(health.header("x-devbridge-protocol"), Some("2"));
    let code = &requests_to(&agent, "POST", "/pair/code")[0];
    assert_eq!(code.json(), json!({ "code": "482 913", "force": false }));
    assert_eq!(code.header("x-devbridge-client"), Some("kept-client-id-1"));
    // /info with the new token.
    let info = &requests_to(&agent, "GET", "/info")[0];
    assert_eq!(info.header("authorization"), Some("Bearer own-code-token"));
    // tunnel.json is for this Mac now.
    assert_eq!(
        tunnel_files::load(&store).agent_id.as_deref(),
        Some("mac-1")
    );
}

#[tokio::test]
async fn pair_with_code_errors_keep_their_codes() {
    let (agent, _) = mac_agent(Some(2)).await;
    let (_dir, store) = temp_store();
    let e = pair_with_code(&store, code_request(agent.port, "111111", false))
        .await
        .unwrap_err();
    assert_eq!((e.status(), e.code()), (Some(403), Some("wrong-code")));
    assert_eq!(e.details()["attemptsLeft"], 2);
    let e = pair_with_code(&store, code_request(agent.port, "222222", false))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("pairing-locked"));
    let e = pair_with_code(&store, code_request(agent.port, "333333", false))
        .await
        .unwrap_err();
    assert_eq!(e.code(), Some("pairing-closed"));
    assert_eq!(
        e.to_string(),
        "Pairing isn't open on the Mac. Run devbridge-host pair on the Mac."
    );
    let e = pair_with_code(&store, code_request(agent.port, "444444", false))
        .await
        .unwrap_err();
    assert_eq!((e.status(), e.code()), (Some(409), Some("in-use")));
    assert_eq!(e.details()["by"], "DESKTOP-2");
    assert!(!store.file().exists(), "a failed pairing saved a config");
    // In use: resent with force, it pairs.
    pair_with_code(&store, code_request(agent.port, "444444", true))
        .await
        .unwrap();
    assert_eq!(saved(&store)["token"], "own-code-token");
}

#[tokio::test]
async fn pair_with_code_against_other_agents() {
    let (_dir, store) = temp_store();
    // A 0.6 agent pairs with a token.
    let (old, _) = mac_agent(Some(1)).await;
    let e = pair_with_code(&store, code_request(old.port, "123456", false))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, Error::Protocol(m) if *m == pairs_with_a_token("0.6.2")),
        "{e:?}"
    );
    assert!(e.to_string().starts_with(
        "The Mac runs devbridge 0.6.2, which pairs with a token. Update it on the Mac"
    ));
    assert!(requests_to(&old, "POST", "/pair/code").is_empty());
    // Protocol 0 (or none): update the Mac. Protocol 3: update this PC.
    for (protocol, start) in [
        (
            Some(0),
            "The Mac runs devbridge 0.6.2 (protocol 0). Update it on the Mac",
        ),
        (
            None,
            "The Mac runs devbridge 0.6.2 (protocol 0). Update it on the Mac",
        ),
        (Some(3), "This PC runs devbridge"),
    ] {
        let (agent, _) = mac_agent(protocol).await;
        let e = pair_with_code(&store, code_request(agent.port, "123456", false))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, Error::Protocol(m) if m.starts_with(start)),
            "{protocol:?}: {e:?}"
        );
    }
    // A protocol-2 agent without the route (404 without a code): pairs with a token.
    let health_only = MockAgent::http(|req| match req.path.as_str() {
        "/health" => Reply::json(
            200,
            json!({ "ok": true, "version": "0.7.0", "protocol": 2 }),
        ),
        _ => support::not_found(req),
    })
    .await;
    let e = pair_with_code(&store, code_request(health_only.port, "123456", false))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, Error::Protocol(m) if *m == pairs_with_a_token("0.7.0")),
        "{e:?}"
    );
    // Nothing answers. (On Windows a refused loopback connect takes about 2 s,
    // longer than the 1.5 s health check, so it can be a timeout there.)
    let e = pair_with_code(&store, code_request(closed_port(), "123456", false))
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Unreachable { .. } | Error::Timeout { .. }),
        "{e:?}"
    );
    assert!(!store.file().exists());
}

#[tokio::test]
async fn pair_with_the_shared_token_swaps_it_on_protocol_2_only() {
    let (agent, rotations) = mac_agent(Some(2)).await;
    let (_dir, store) = temp_store();
    let req = PairRequest {
        host: "127.0.0.1".into(),
        port: agent.port,
        token: "shared-token".into(),
        force: false,
    };
    let out = pair(&store, req.clone()).await.unwrap();
    assert_eq!(out.mac_name.as_deref(), Some("Studio"));
    assert_eq!(rotations.load(Ordering::SeqCst), 1);
    let rotate = &requests_to(&agent, "POST", "/token/rotate")[0];
    assert_eq!(rotate.header("authorization"), Some("Bearer shared-token"));
    let v = saved(&store);
    assert_eq!(v["token"], "own-1");
    assert_eq!(v["tokenKind"], "pc");
    assert_eq!(v["tokenIssuedAt"], *ISSUED_AT);
    assert_eq!(v["agentId"], "mac-1");
    assert_eq!(v["wake"]["mac"], "aa:bb:cc:dd:ee:ff");

    // A 0.6 agent: saved as before, with no M3 keys.
    let (old, rotations) = mac_agent(Some(1)).await;
    let (_dir, store) = temp_store();
    let out = pair(
        &store,
        PairRequest {
            port: old.port,
            ..req
        },
    )
    .await
    .unwrap();
    assert_eq!((out.mac_name, out.agent_id), (None, None));
    assert_eq!(rotations.load(Ordering::SeqCst), 0);
    let v = saved(&store);
    assert_eq!(v["token"], "shared-token");
    for key in ["tokenKind", "tokenIssuedAt", "agentId", "macName", "wake"] {
        assert!(v.get(key).is_none(), "{key} in {v}");
    }
}

/// A store paired with `agent` through the shared token (a 0.6 pairing).
fn shared_pairing(agent: &MockAgent) -> (tempfile::TempDir, ConfigStore) {
    let (dir, store) = temp_store();
    store.save(&agent.config()).unwrap();
    (dir, store)
}

#[tokio::test]
async fn ensure_ready_swaps_a_shared_token_once() {
    let (agent, rotations) = mac_agent(Some(2)).await;
    let (_dir, store) = shared_pairing(&agent);
    let mut notes = Vec::new();
    let cfg = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(notes, [Note::OwnToken]);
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
    let (agent, rotations) = mac_agent(Some(2)).await;
    let (_dir, store) = shared_pairing(&agent);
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
    let (agent, rotations) = mac_agent(Some(2)).await;
    let (_dir, store) = temp_store();
    let mut cfg = agent.config();
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.agent_id = Some("mac-1".into());
    cfg.mac_name = Some("Studio".into());
    cfg.wake = Some(wake_info());
    let days_ago = |d: u64| {
        devbridge_core::time::iso_string(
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
async fn ensure_ready_leaves_a_0_6_pairing_alone_and_refuses_other_protocols() {
    let (agent, rotations) = mac_agent(Some(1)).await;
    let (_dir, store) = shared_pairing(&agent);
    let before = std::fs::read_to_string(store.file()).unwrap();
    let mut notes = Vec::new();
    let cfg = ensure_ready(&store, |n| notes.push(n)).await.unwrap();
    assert_eq!(cfg.token, "test-token");
    assert!(notes.is_empty());
    assert_eq!(rotations.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read_to_string(store.file()).unwrap(), before);
    // Features are all off for a 0.6 agent: no tunnel, no reverse.
    let health = Client::new(agent.config()).health().await.unwrap();
    assert_eq!(Features::of(&health), Features::default());
    let e = Client::new(agent.config())
        .tunnel_ports()
        .await
        .unwrap_err();
    assert_eq!(e.status(), Some(404));

    for (protocol, start) in [
        (Some(0), "The Mac runs devbridge 0.6.2 (protocol 0)."),
        (Some(3), "This PC runs devbridge"),
    ] {
        let (agent, _) = mac_agent(protocol).await;
        let (_dir, store) = shared_pairing(&agent);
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
    let (agent, _) = mac_agent(Some(2)).await;
    let target = support::mdns::responder(support::mdns::Announce {
        agent_id: "mac-1".into(),
        name: "Studio".into(),
        port: agent.port,
        addr: std::net::Ipv4Addr::LOCALHOST,
    });
    std::env::set_var(devbridge_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let (_gone, gone_port) = support::silent_port();
    let mut cfg = support::config(gone_port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(devbridge_core::time::iso_string(
        std::time::SystemTime::now(),
    ));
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
    let (agent, _) = mac_agent(Some(2)).await;
    let target = support::mdns::responder(support::mdns::Announce {
        agent_id: "mac-1".into(),
        name: "Studio".into(),
        port: agent.port,
        addr: std::net::Ipv4Addr::LOCALHOST,
    });
    std::env::set_var(devbridge_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let refused_port = closed_port();
    let mut cfg = support::config(refused_port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(devbridge_core::time::iso_string(
        std::time::SystemTime::now(),
    ));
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
    std::env::set_var(devbridge_core::discovery::TARGET_ENV, &target);
    let (_dir, store) = temp_store();
    let refused_port = closed_port();
    let mut cfg = support::config(refused_port);
    cfg.token_kind = Some(TokenKind::Pc);
    cfg.token_issued_at = Some(devbridge_core::time::iso_string(
        std::time::SystemTime::now(),
    ));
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
/// `DEVBRIDGE_WAKE_TARGET`, never the LAN.
#[tokio::test]
async fn ensure_ready_wakes_a_sleeping_mac() {
    let listener = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    listener
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    std::env::set_var(
        devbridge_core::wake::TARGET_ENV,
        listener.local_addr().unwrap().to_string(),
    );
    let asleep = Arc::new(AtomicUsize::new(0));
    let rotations = Arc::new(AtomicUsize::new(0));
    let inner = mac(Some(2), rotations);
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
    cfg.token_issued_at = Some(devbridge_core::time::iso_string(
        std::time::SystemTime::now(),
    ));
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
    let (agent, _) = mac_agent(Some(2)).await;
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
        devbridge_core::tunnel::PortSpec {
            port: 8081,
            pc_port: 8081,
            name: devbridge_core::tunnel::PortName::Metro,
        },
    )
    .unwrap();

    let out = unpair(&store).await.unwrap();
    assert_eq!(out.mac_name, "Studio");
    assert!(out.mac_forgot);
    let del = &requests_to(&agent, "DELETE", "/pair")[0];
    assert_eq!(del.header("authorization"), Some("Bearer test-token"));
    let v = saved(&store);
    assert_eq!(
        v,
        json!({ "host": "", "port": agent.port, "token": "", "clientId": "kept-client-id-1", "someKey": 1 })
    );
    assert!(matches!(store.require(), Err(Error::NotPaired)));
    // A running helper is told to stop, and the ports are gone.
    let t = tunnel_files::load(&store);
    assert!(t.stop && t.ports.is_empty());

    // Not paired any more.
    assert!(matches!(unpair(&store).await, Err(Error::NotPaired)));

    // A Mac that can't be reached: forgotten here only (the host is the name
    // when there's no macName).
    let (_dir, store) = temp_store();
    store.save(&support::config(closed_port())).unwrap();
    let out = unpair(&store).await.unwrap();
    assert_eq!(
        (out.mac_name.as_str(), out.mac_forgot),
        ("127.0.0.1", false)
    );
    assert!(!tunnel_files::tunnel_file(&store).exists());
}

#[tokio::test]
async fn close_4001_is_refused_with_the_unpaired_message() {
    let agent = MockAgent::session(|n| match n {
        0 => SessionPlan::Close(4001, String::new()),
        1 => SessionPlan::Close(4001, "The Mac's shared token was revoked.".into()),
        _ => SessionPlan::Hello(
            hello(Some(2)),
            Then::CloseAfter(Duration::from_millis(300), 4001, String::new()),
        ),
    })
    .await;
    let unpaired = "This PC was unpaired on the Mac. Pair again: devbridge pair";
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if m == unpaired), "{e:?}");
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert_eq!(e.to_string(), "The Mac's shared token was revoked.");
    // While online, with reconnects on: final, no retry.
    let s = Session::open(
        &agent.config(),
        devbridge_core::session::Reconnect::Immediately,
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
            Some("The Mac can't reach Metro at http://127.0.0.1:8099 (connect EHOSTUNREACH 127.0.0.1:8099).\n  macOS keeps the agent off your network. On the Mac, turn on node in\n  System Settings › Privacy & Security › Local Network, then run: devbridge-host install"),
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
async fn tunnel_ports_of_a_0_7_agent() {
    let (agent, _) = mac_agent(Some(2)).await;
    let ports = Client::new(agent.config()).tunnel_ports().await.unwrap();
    assert!(ports.connected);
    assert_eq!(ports.ports[0].mac_port, 8081);
    assert_eq!(ports.ports[0].connections, 1);
    let health = Client::new(agent.config()).health().await.unwrap();
    assert!(Features::of(&health).tunnel && Features::of(&health).reverse);
    assert_eq!(health.agent_id.as_deref(), Some("mac-1"));
    assert!(health.pairing);
}
