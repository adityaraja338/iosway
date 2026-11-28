//! The control session against a mock agent: holding it, noticing a loss within
//! about 3 s (the mock shortens the 20 s timeout), refusals while online, reconnecting, and closing.

mod support;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use simcast_core::session::{Offline, Reconnect, Session, SessionState};
use simcast_core::Error;
use support::{closed_port, hello, MockAgent, SessionPlan, Then};

/// Waits for a state other than `skip`, failing after `within`.
async fn next_state(
    rx: &mut tokio::sync::watch::Receiver<SessionState>,
    within: Duration,
    pred: impl FnMut(&SessionState) -> bool,
) -> SessionState {
    tokio::time::timeout(within, rx.wait_for(pred))
        .await
        .expect("state in time")
        .expect("session task alive")
        .clone()
}

#[tokio::test]
async fn hold_then_lost_when_the_agent_stops_answering() {
    let agent = MockAgent::session(|_| {
        SessionPlan::Hello(
            hello(Some(2)),
            Then::SilentAfter(Duration::from_millis(500)),
        )
    })
    .await;
    let cfg = agent.config();
    let session = Session::hold(&cfg).await.unwrap();
    assert_eq!(
        session.state(),
        SessionState::Online {
            version: Some("9.9.9".into()),
            protocol: 2
        }
    );
    let started = Instant::now();
    let state = tokio::time::timeout(Duration::from_secs(8), session.lost())
        .await
        .expect("lost in time");
    let took = started.elapsed();
    assert_eq!(state, SessionState::Offline(Offline::Lost));
    // Silent from 0.5 s, so lost about 3 s after the last pong.
    assert!(took >= Duration::from_millis(2500), "{took:?}");
    assert!(took <= Duration::from_millis(5000), "{took:?}");
    assert_eq!(
        state.node_message(&cfg.host, cfg.port, true).unwrap(),
        "Lost the connection to the Mac."
    );
    // lost() keeps answering once lost.
    assert_eq!(session.lost().await, SessionState::Offline(Offline::Lost));
}

#[tokio::test]
async fn silent_from_the_start_is_lost_within_about_3s() {
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(Some(2)), Then::Silent)).await;
    let started = Instant::now();
    let session = Session::hold(&agent.config()).await.unwrap();
    let state = tokio::time::timeout(Duration::from_secs(6), session.lost())
        .await
        .expect("lost in time");
    assert_eq!(state, SessionState::Offline(Offline::Lost));
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(2900) && took <= Duration::from_millis(4500),
        "{took:?}"
    );
}

#[tokio::test]
async fn lost_fires_when_the_agent_closes() {
    let agent = MockAgent::session(|_| {
        SessionPlan::Hello(
            hello(Some(2)),
            Then::CloseAfter(Duration::from_millis(300), 1001, "agent stopping".into()),
        )
    })
    .await;
    let session = Session::hold(&agent.config()).await.unwrap();
    let started = Instant::now();
    let state = tokio::time::timeout(Duration::from_secs(3), session.lost())
        .await
        .unwrap();
    assert_eq!(state, SessionState::Offline(Offline::Lost));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn paired_elsewhere_while_online() {
    let agent = MockAgent::session(|_| {
        SessionPlan::Hello(
            hello(Some(2)),
            Then::CloseAfter(
                Duration::from_millis(300),
                4003,
                "This Mac was paired with DESKTOP-2".into(),
            ),
        )
    })
    .await;
    let session = Session::hold(&agent.config()).await.unwrap();
    let state = tokio::time::timeout(Duration::from_secs(3), session.lost())
        .await
        .unwrap();
    assert_eq!(
        state,
        SessionState::Refused("This Mac was paired with DESKTOP-2".into())
    );
    assert_eq!(
        state.node_message("h", 1, true).as_deref(),
        Some("This Mac was paired with DESKTOP-2")
    );
}

#[tokio::test]
async fn hold_when_unreachable() {
    let port = closed_port();
    let cfg = support::config(port);
    let e = Session::hold(&cfg).await.err().unwrap();
    assert!(matches!(e, Error::Other(_)), "{e:?}");
    assert_eq!(
        e.to_string(),
        format!("Can't reach the Mac at 127.0.0.1:{port}.")
    );

    // Without reconnecting, the state stays offline with the window's detail.
    let s = Session::open(&cfg, Reconnect::Never);
    let mut rx = s.watch();
    let state = next_state(&mut rx, Duration::from_secs(5), |s| {
        *s != SessionState::Connecting
    })
    .await;
    assert_eq!(
        state,
        SessionState::Offline(Offline::Unreachable("the agent isn't running".into()))
    );
}

#[tokio::test]
async fn old_agent_without_protocol_is_refused() {
    // Protocol 0 (0.4.0 and older) is dropped in 0.7: "update the Mac".
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(None), Then::Serve)).await;
    let e = Session::hold(&agent.config()).await.err().unwrap();
    assert!(
        matches!(&e, Error::Refused(m) if m.starts_with("The Mac runs simcast 0.3.0 (protocol 0). Update it on the Mac")),
        "{e:?}"
    );
}

#[tokio::test]
async fn protocol_2_agent_is_online() {
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(Some(2)), Then::Serve)).await;
    let session = Session::hold(&agent.config()).await.unwrap();
    assert_eq!(
        session.state(),
        SessionState::Online {
            version: Some("9.9.9".into()),
            protocol: 2
        }
    );
    // Served (pongs flow): still online after more than the heartbeat timeout.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(matches!(session.state(), SessionState::Online { .. }));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), session.lost())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reconnects_immediately_after_a_loss() {
    let agent = MockAgent::session(|n| match n {
        0 => SessionPlan::Hello(
            hello(Some(2)),
            Then::CloseAfter(Duration::from_millis(200), 1000, String::new()),
        ),
        _ => SessionPlan::Hello(hello(Some(2)), Then::Serve),
    })
    .await;
    let session = Session::open(&agent.config(), Reconnect::Immediately);
    let mut rx = session.watch();
    next_state(&mut rx, Duration::from_secs(3), |s| {
        matches!(s, SessionState::Online { .. })
    })
    .await;
    next_state(&mut rx, Duration::from_secs(3), |s| {
        *s == SessionState::Offline(Offline::Lost)
    })
    .await;
    next_state(&mut rx, Duration::from_secs(3), |s| {
        matches!(s, SessionState::Online { .. })
    })
    .await;
    assert_eq!(agent.sessions.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn retries_every_second_while_unreachable() {
    let port = closed_port();
    let session = Session::open(&support::config(port), Reconnect::Immediately);
    let mut rx = session.watch();
    let state = next_state(&mut rx, Duration::from_secs(5), |s| {
        *s != SessionState::Connecting
    })
    .await;
    assert_eq!(
        state,
        SessionState::Offline(Offline::Unreachable("the agent isn't running".into()))
    );
    // An agent starts on that port: the next retry finds it.
    let agent = MockAgent::start_at(port, support::not_found, |_| {
        SessionPlan::Hello(hello(Some(2)), Then::Serve)
    })
    .await;
    next_state(&mut rx, Duration::from_secs(4), |s| {
        matches!(s, SessionState::Online { .. })
    })
    .await;
    assert_eq!(agent.sessions.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn close_sends_a_close_frame_and_reports_nothing_more() {
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(Some(2)), Then::Serve)).await;
    let mut session = Session::hold(&agent.config()).await.unwrap();
    let mut rx = session.watch();
    rx.borrow_and_update();
    session.close();
    session.close(); // idempotent
                     // The mock sees the Close frame.
    let deadline = Instant::now() + Duration::from_secs(3);
    while agent.client_closes.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no Close frame");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // No state change after close, and lost() stays pending.
    assert!(matches!(session.state(), SessionState::Online { .. }));
    assert!(!rx.has_changed().unwrap_or(false));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), session.lost())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn dropping_the_session_closes_it() {
    let agent = MockAgent::session(|_| SessionPlan::Hello(hello(Some(2)), Then::Serve)).await;
    let session = Session::hold(&agent.config()).await.unwrap();
    drop(session);
    let deadline = Instant::now() + Duration::from_secs(3);
    while agent.client_closes.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no Close frame");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
