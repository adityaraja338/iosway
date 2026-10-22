//! The tunnel client (`devbridge_core::tunnel`) against a mock agent with
//! `/tunnel` and `/tunnel/data` (tests/support/tunnel.rs): bytes both ways,
//! the bytes after the 101, half-close, reset, `refused`, the allowlist,
//! reconnects with the ports sent again, and the final closes.

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use devbridge_core::tunnel::{
    connect_data, not_allowed, serve_one, OpenStream, PortName, PortSpec, Tunnel, TunnelState,
    AGENT_STOPPED, LOST, REPLACED_REASON,
};
use devbridge_core::version::pc_too_old;
use devbridge_core::ws::{OLDER_AGENT, UNPAIRED_REASON};
use devbridge_core::{Error, VERSION};
use serde_json::json;
use support::tunnel::{header, ControlPlan, TunnelAgent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

const WAIT: Duration = Duration::from_secs(10);

fn spec(port: u16) -> PortSpec {
    PortSpec {
        port,
        pc_port: port,
        name: PortName::Reverse,
    }
}

/// A tunnel to `agent` for `ports`, and the sender that changes them.
fn start(agent: &TunnelAgent, ports: Vec<PortSpec>) -> (Tunnel, watch::Sender<Vec<PortSpec>>) {
    let cfg = agent.config();
    let (tx, rx) = watch::channel(ports);
    (Tunnel::start(move || Ok(cfg.clone()), rx), tx)
}

/// Waits (up to 10 s) for a state matching `pred`.
async fn wait_state(t: &Tunnel, pred: impl Fn(&TunnelState) -> bool) -> TunnelState {
    let mut rx = t.watch();
    let state = tokio::time::timeout(WAIT, rx.wait_for(|s| pred(s)))
        .await
        .unwrap_or_else(|_| panic!("timed out; the state is {:?}", t.state()))
        .unwrap()
        .clone();
    state
}

fn online_with_ports(s: &TunnelState) -> bool {
    matches!(s, TunnelState::Online { ports } if !ports.is_empty())
}

/// A local server on 127.0.0.1 that echoes, then closes its side after the
/// client's FIN.
async fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = sock.into_split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
                let _ = w.shutdown().await;
            });
        }
    });
    port
}

/// A port with nothing listening on it.
fn closed_port() -> u16 {
    support::closed_port()
}

#[tokio::test]
async fn bytes_flow_both_ways_and_the_bytes_after_the_101_are_kept() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let echo = echo_server().await;
    let (t, _ports) = start(&agent, vec![spec(echo)]);
    let state = wait_state(&t, online_with_ports).await;
    let TunnelState::Online { ports } = state else {
        unreachable!()
    };
    assert_eq!((ports[0].port, ports[0].pc_port), (echo, echo));
    assert!(ports[0].listening);

    let mac = agent.mac_port(echo).await;
    let mut app = TcpStream::connect(("127.0.0.1", mac)).await.unwrap();
    // Sent before the PC's data stream exists: the mock sends it in the same
    // write as the 101, so it reaches the PC as bytes after the header.
    app.write_all(b"early bytes").await.unwrap();
    let mut back = [0u8; 11];
    tokio::time::timeout(WAIT, app.read_exact(&mut back))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&back, b"early bytes");
    assert_eq!(agent.bytes_with_101(), 11);

    // 4 MiB both ways, byte-exact, written and read at the same time.
    let data: Vec<u8> = (0..4 * 1024 * 1024u32)
        .map(|i| (i * 7 % 251) as u8)
        .collect();
    let (mut r, mut w) = app.into_split();
    let sent = data.clone();
    let writer = tokio::spawn(async move {
        w.write_all(&sent).await.unwrap();
        w.shutdown().await.unwrap();
    });
    let mut got = Vec::new();
    tokio::time::timeout(WAIT, r.read_to_end(&mut got))
        .await
        .unwrap()
        .unwrap();
    writer.await.unwrap();
    assert_eq!(got.len(), data.len());
    assert!(got == data, "the bytes differ");

    // The data upgrade carried the 4 headers.
    let req = &agent.data_requests()[0];
    assert_eq!(header(req, "upgrade"), Some("devbridge-tcp"));
    assert_eq!(header(req, "connection"), Some("Upgrade"));
    assert_eq!(header(req, "authorization"), Some("Bearer test-token"));
    assert_eq!(header(req, "x-devbridge-client"), Some(support::CLIENT_ID));
    assert_eq!(header(req, "x-devbridge-protocol"), Some("2"));
    assert_eq!(
        header(req, "host"),
        Some(format!("127.0.0.1:{}", agent.port).as_str())
    );
    // The PC said which ports it wants, right after the hello.
    let ports = agent.received_of("ports");
    assert_eq!(
        ports[0].1,
        json!({ "t": "ports", "ports": [ { "port": echo, "pcPort": echo, "name": "reverse" } ] })
    );
}

#[tokio::test]
async fn a_half_close_keeps_the_other_direction_open() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    // Reads to the end, then answers how much it got, then closes.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut all = Vec::new();
        sock.read_to_end(&mut all).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        sock.write_all(format!("got {} bytes", all.len()).as_bytes())
            .await
            .unwrap();
        sock.shutdown().await.unwrap();
    });
    let (t, _ports) = start(&agent, vec![spec(local)]);
    wait_state(&t, online_with_ports).await;
    let mac = agent.mac_port(local).await;
    let mut app = TcpStream::connect(("127.0.0.1", mac)).await.unwrap();
    app.write_all(b"abc").await.unwrap();
    app.shutdown().await.unwrap();
    let mut answer = String::new();
    tokio::time::timeout(WAIT, app.read_to_string(&mut answer))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer, "got 3 bytes");
}

#[tokio::test]
async fn a_reset_on_the_pc_side_reaches_the_mac() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut one = [0u8; 1];
        let _ = sock.read_exact(&mut one).await;
        let _ = sock.set_zero_linger();
    });
    let (t, _ports) = start(&agent, vec![spec(local)]);
    wait_state(&t, online_with_ports).await;
    let mac = agent.mac_port(local).await;
    let mut app = TcpStream::connect(("127.0.0.1", mac)).await.unwrap();
    app.write_all(b"x").await.unwrap();
    let mut buf = [0u8; 16];
    let r = tokio::time::timeout(WAIT, app.read(&mut buf))
        .await
        .unwrap();
    assert!(
        matches!(r, Ok(0) | Err(_)),
        "the Mac side should be closed, got {r:?}"
    );
}

#[tokio::test]
async fn a_local_port_that_doesnt_answer_is_refused() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let dead = closed_port();
    let (t, _ports) = start(&agent, vec![spec(dead)]);
    wait_state(&t, online_with_ports).await;
    let mac = agent.mac_port(dead).await;
    let mut app = TcpStream::connect(("127.0.0.1", mac)).await.unwrap();
    agent
        .wait_for("refused", |m| m.iter().any(|(_, v)| v["t"] == "refused"))
        .await;
    let refused = agent.received_of("refused").remove(0).1;
    assert_eq!(refused["id"], "stream-0");
    let msg = refused["msg"].as_str().unwrap();
    assert!(
        msg.starts_with(&format!("Nothing answers on port {dead} on this PC (")),
        "{msg}"
    );
    // The Mac side is reset. (The data upgrade runs alongside the local
    // connect, so it may have been made, and reset, too: on Windows a refused
    // loopback connect takes about 2 s.)
    let mut buf = [0u8; 4];
    let r = tokio::time::timeout(WAIT, app.read(&mut buf))
        .await
        .unwrap();
    assert!(matches!(r, Ok(0) | Err(_)), "{r:?}");
}

#[tokio::test]
async fn only_ports_in_the_allowlist_are_connected_to() {
    // A local port that would answer, but isn't in the allowlist.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let secret = listener.local_addr().unwrap().port();
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let open = OpenStream {
        id: "stream-x".into(),
        port: secret,
        pc_port: secret,
    };
    let other = spec(secret.wrapping_add(1).max(1024));
    assert_eq!(
        serve_one(&agent.config(), &open, &[other]).await,
        Err(not_allowed(secret))
    );
    assert_eq!(
        not_allowed(3000),
        "Port 3000 isn't one of this PC's tunnel ports."
    );

    // Through the tunnel: an `open` for a port the PC didn't ask for.
    let echo = echo_server().await;
    let (t, _ports) = start(&agent, vec![spec(echo)]);
    wait_state(&t, online_with_ports).await;
    agent.send(json!({ "t": "open", "id": "sneaky", "port": secret, "pcPort": secret }));
    agent
        .wait_for("refused", |m| m.iter().any(|(_, v)| v["t"] == "refused"))
        .await;
    assert_eq!(
        agent.received_of("refused")[0].1,
        json!({ "t": "refused", "id": "sneaky", "msg": not_allowed(secret) })
    );
    // Nothing ever connected to the secret port, and no data stream was opened.
    let accepted = tokio::time::timeout(Duration::from_millis(300), listener.accept()).await;
    assert!(
        accepted.is_err(),
        "the PC connected to a port it doesn't allow"
    );
    assert!(agent.data_requests().is_empty());
}

#[tokio::test]
async fn data_upgrade_errors_carry_the_status() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let e = connect_data(&agent.config(), "no-such-stream")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "The Mac answered HTTP 404: Unknown stream");
    let e = connect_data(&support::config(closed_port()), "x")
        .await
        .unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn it_reconnects_after_a_loss_and_sends_the_ports_again() {
    let agent = TunnelAgent::start(|n| match n {
        0 => ControlPlan::DropAfter(Duration::from_millis(300)),
        1 => ControlPlan::CloseAfter(Duration::from_millis(300), 1001, "agent stopping".into()),
        _ => ControlPlan::Serve,
    })
    .await;
    let echo = echo_server().await;
    let (t, ports) = start(&agent, vec![spec(echo)]);
    let mut rx = t.watch();
    let mut seen = vec![rx.borrow().clone()];
    tokio::time::timeout(Duration::from_secs(20), async {
        while agent.controls() < 3 || !matches!(seen.last(), Some(TunnelState::Online { .. })) {
            rx.changed().await.unwrap();
            seen.push(rx.borrow_and_update().clone());
        }
    })
    .await
    .unwrap_or_else(|_| panic!("states: {seen:#?}"));
    let offline: Vec<&TunnelState> = seen
        .iter()
        .filter(|s| matches!(s, TunnelState::Offline(_)))
        .collect();
    assert_eq!(
        offline,
        [
            &TunnelState::Offline(LOST.into()),
            &TunnelState::Offline(AGENT_STOPPED.into())
        ],
        "{seen:#?}"
    );
    // Each control connection got the wanted ports.
    agent
        .wait_for("ports on the third connection", |m| {
            m.iter().any(|(n, v)| *n == 2 && v["t"] == "ports")
        })
        .await;
    let per_connection: Vec<usize> = agent.received_of("ports").iter().map(|(n, _)| *n).collect();
    assert_eq!(per_connection, [0, 1, 2]);

    // A change of ports is sent at once on the current connection.
    let echo2 = echo_server().await;
    ports.send(vec![spec(echo), spec(echo2)]).unwrap();
    agent
        .wait_for("the new ports", |m| {
            m.iter()
                .filter(|(_, v)| v["t"] == "ports")
                .any(|(_, v)| v["ports"].as_array().is_some_and(|p| p.len() == 2))
        })
        .await;
    // ...and the new port works.
    let mac = agent.mac_port(echo2).await;
    let mut app = TcpStream::connect(("127.0.0.1", mac)).await.unwrap();
    app.write_all(b"hi").await.unwrap();
    let mut back = [0u8; 2];
    tokio::time::timeout(WAIT, app.read_exact(&mut back))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&back, b"hi");
}

#[tokio::test]
async fn it_stops_for_good_on_4001_4003_and_4009() {
    let case = |code: u16, reason: &'static str, expected: String| async move {
        let agent = TunnelAgent::start(move |_| {
            ControlPlan::CloseAfter(Duration::from_millis(200), code, reason.into())
        })
        .await;
        let (t, _ports) = start(&agent, vec![spec(3000)]);
        let state = wait_state(&t, |s| matches!(s, TunnelState::Refused(_))).await;
        assert_eq!(state, TunnelState::Refused(expected), "{code}");
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(agent.controls(), 1, "{code}: it reconnected");
    };
    tokio::join!(
        case(4001, "", UNPAIRED_REASON.into()),
        case(
            4001,
            "This PC was unpaired on the Mac. Pair again: devbridge pair",
            UNPAIRED_REASON.into()
        ),
        case(
            4003,
            "This Mac was paired with DESKTOP-2",
            "This Mac was paired with DESKTOP-2".into()
        ),
        case(4003, "", "This Mac was paired with another PC.".into()),
        case(4009, "", REPLACED_REASON.into()),
    );
}

#[tokio::test]
async fn refused_upgrades_and_protocol_mismatches_are_final() {
    let header =
        "This%20PC%20isn%27t%20paired%20with%20this%20Mac.%20Pair%20again%3A%20devbridge%20pair";
    let cases = [
        (
            ControlPlan::Refuse(401, Some(header.into())),
            "This PC isn't paired with this Mac. Pair again: devbridge pair".to_string(),
        ),
        (
            ControlPlan::Refuse(403, None),
            "The Mac answered HTTP 403.".to_string(),
        ),
        (ControlPlan::Refuse(404, None), OLDER_AGENT.to_string()),
        (
            ControlPlan::Hello(json!({ "t": "hello", "version": "9.0.0", "protocol": 3 })),
            format!("This PC runs devbridge {VERSION} but the Mac expects protocol 3. Update devbridge on this PC."),
        ),
    ];
    for (plan, expected) in cases {
        let agent = TunnelAgent::start(move |_| plan.clone()).await;
        let (t, _ports) = start(&agent, vec![]);
        let state = wait_state(&t, |s| matches!(s, TunnelState::Refused(_))).await;
        assert_eq!(state, TunnelState::Refused(expected));
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(agent.controls(), 1);
    }
    let h = serde_json::from_value(json!({ "ok": true, "protocol": 3 })).unwrap();
    assert!(pc_too_old(&h).contains("protocol 3"));
}

#[tokio::test]
async fn stop_sends_a_close_frame() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let (mut t, _ports) = start(&agent, vec![spec(3000)]);
    wait_state(&t, online_with_ports).await;
    t.stop();
    t.stop();
    for _ in 0..300 {
        if agent.client_closes() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(agent.client_closes(), 1);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(agent.controls(), 1, "it reconnected after stop");
}

#[tokio::test]
async fn config_errors_and_an_unreachable_mac_are_offline_and_retried() {
    let agent = TunnelAgent::start(|_| ControlPlan::Serve).await;
    let cfg = agent.config();
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let (_tx, rx) = watch::channel(vec![]);
    let t = Tunnel::start(
        move || {
            if c.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(Error::NotPaired)
            } else {
                Ok(cfg.clone())
            }
        },
        rx,
    );
    wait_state(&t, |s| {
        *s == TunnelState::Offline(Error::NotPaired.to_string())
    })
    .await;
    wait_state(&t, |s| matches!(s, TunnelState::Online { .. })).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let port = closed_port();
    let cfg = support::config(port);
    let (_tx, rx) = watch::channel(vec![]);
    let t = Tunnel::start(move || Ok(cfg.clone()), rx);
    let state = wait_state(&t, |s| matches!(s, TunnelState::Offline(_))).await;
    assert_eq!(
        state,
        TunnelState::Offline(format!(
            "Can't reach the Mac at 127.0.0.1:{port} (the agent isn't running)."
        ))
    );
    // It keeps trying: the state moves on (to Connecting) about a second later.
    let mut rx = t.watch();
    rx.borrow_and_update();
    tokio::time::timeout(Duration::from_secs(3), rx.changed())
        .await
        .expect("it tried again")
        .unwrap();
}
