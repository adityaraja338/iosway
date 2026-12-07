//! Finding the iosway app (or starting it) and picking the session an agent's
//! calls act on. Every tool runs through the app's sessions.

use std::path::Path;
use std::time::Duration;

use iosway_core::app_link::{describe, AppLink, SessionInfo};
use iosway_core::{ConfigStore, Error, Result};

use crate::platform::{pid_alive, spawn_detached};

pub const APP_WAIT: Duration = Duration::from_secs(15);
const APP_POLL: Duration = Duration::from_millis(100);

/// `iosway-agent start`, detached, no output (stdout is the MCP channel).
#[cfg_attr(test, allow(dead_code))] // tests never start the real app
pub fn start_app() -> Result<()> {
    let exe = crate::cmd::view::agent_exe()?;
    spawn_detached(&exe, &["start"], None)
        .map(|_| ())
        .map_err(|e| Error::Other(format!("Couldn't start {}: {e}", exe.display())))
}

/// The running app; else `start()` once and AppLink::connect every APP_POLL for up to `wait`.
pub async fn find_or_start(
    store: &ConfigStore,
    client: &str,
    wait: Duration,
    start: impl FnOnce() -> Result<()>,
) -> Result<AppLink> {
    if let Some(link) = AppLink::connect(store, client, pid_alive).await {
        return Ok(link);
    }
    let no_app = |why: Option<Error>| {
        let mut text = "iosway didn't open within 15 s, and iosway mcp works through it. \
             Open it with `iwa start` (it needs a desktop session) and try again."
            .to_string();
        if let Some(e) = why {
            text.push_str(&format!("\n  {e}"));
        }
        Error::Other(text)
    };
    // stderr only: stdout is the MCP channel.
    eprintln!("Opening iosway…");
    start().map_err(|e| no_app(Some(e)))?;
    let until = tokio::time::Instant::now() + wait;
    loop {
        tokio::time::sleep(APP_POLL).await;
        if let Some(link) = AppLink::connect(store, client, pid_alive).await {
            return Ok(link);
        }
        if tokio::time::Instant::now() >= until {
            return Err(no_app(None));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Attached {
    None,
    To(SessionInfo),
    /// The error to repeat until attach_session or start_session.
    Gone(String),
}

#[derive(Debug, PartialEq)]
pub enum Pick {
    Use(u64),
    Start,
    Error(String),
}

/// Attached::None only: one session → Use; none → Start (or Error under read-only); several → Error listing them.
pub fn pick(sessions: &[SessionInfo], can_start: bool) -> Pick {
    match sessions {
        [s] => Pick::Use(s.id),
        [] if can_start => Pick::Start,
        [] => Pick::Error(
            "iosway has no sessions, and --read-only can't start one. \
             Start one in the iosway app (New session)."
                .into(),
        ),
        _ => Pick::Error(format!(
            "iosway has {} sessions. Pick one with attach_session {{id}}:\n{}",
            sessions.len(),
            describe(sessions)
        )),
    }
}

/// `why`: "was stopped in iosway" or "is gone: iosway was closed".
pub fn gone_text(was: &SessionInfo, why: &str, now: &[SessionInfo]) -> String {
    format!(
        "The session you were using ({} on {}) {why}. Sessions now:\n{}\n\
         Call attach_session {{id}} or start_session.",
        was.simulator,
        was.mac_name,
        describe(now)
    )
}

/// Canonical paths (else as given); case-insensitive on Windows.
pub fn same_project(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (a, b) = (canon(a), canon(b));
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iosway_core::app_link::fake::FakeApp;
    use std::cell::Cell;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    fn temp_store() -> (tempfile::TempDir, ConfigStore) {
        let d = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(d.path());
        (d, store)
    }

    fn info(id: u64) -> SessionInfo {
        SessionInfo {
            id,
            mac: "mac-1".into(),
            mac_name: "Mac mini".into(),
            udid: format!("UDID-{id}"),
            simulator: "iPhone 17".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn find_or_start_uses_a_running_app_without_starting_one() {
        let (_d, store) = temp_store();
        let _app = FakeApp::start(&store, vec![info(1)], None);
        find_or_start(&store, "t", APP_WAIT, || panic!("started"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn waits_for_the_app_then_gives_up() {
        let (_d, store) = temp_store();
        let started = Cell::new(0);
        let e = find_or_start(&store, "t", Duration::from_millis(300), || {
            started.set(started.get() + 1);
            Ok(())
        })
        .await
        .err()
        .expect("no app");
        assert_eq!(started.get(), 1);
        assert_eq!(
            e.to_string(),
            "iosway didn't open within 15 s, and iosway mcp works through it. \
             Open it with `iwa start` (it needs a desktop session) and try again."
        );

        // start() failing: its error is in the text, and no waiting.
        let t = Instant::now();
        let e = find_or_start(&store, "t", Duration::from_millis(300), || {
            Err(Error::Other("no exe".into()))
        })
        .await
        .err()
        .expect("no app");
        assert!(
            t.elapsed() < Duration::from_millis(200),
            "{:?}",
            t.elapsed()
        );
        assert!(e.to_string().ends_with("try again.\n  no exe"), "{e}");
    }

    #[tokio::test]
    async fn a_late_app_is_found_within_the_wait() {
        let (_d, store) = temp_store();
        let app = Arc::new(Mutex::new(None));
        let (a, s) = (app.clone(), store.clone());
        let t = Instant::now();
        find_or_start(&store, "t", APP_WAIT, move || {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                *a.lock().unwrap() = Some(FakeApp::start(&s, vec![info(1)], None));
            });
            Ok(())
        })
        .await
        .unwrap();
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert!(app.lock().unwrap().is_some());
    }

    #[test]
    fn session_rules() {
        assert_eq!(pick(&[info(4)], true), Pick::Use(4));
        assert_eq!(pick(&[], true), Pick::Start);
        assert_eq!(
            pick(&[], false),
            Pick::Error(
                "iosway has no sessions, and --read-only can't start one. \
                 Start one in the iosway app (New session)."
                    .into()
            )
        );
        assert_eq!(
            pick(&[info(1), info(2)], true),
            Pick::Error(
                "iosway has 2 sessions. Pick one with attach_session {id}:\n\
                 1: iPhone 17 on Mac mini\n\
                 2: iPhone 17 on Mac mini"
                    .into()
            )
        );
    }

    #[test]
    fn gone_text_names_the_session_and_lists_the_rest() {
        let mut was = info(1);
        was.simulator = "iPad Air".into();
        assert_eq!(
            gone_text(&was, "was stopped in iosway", &[info(2)]),
            "The session you were using (iPad Air on Mac mini) was stopped in iosway. Sessions now:\n\
             2: iPhone 17 on Mac mini\n\
             Call attach_session {id} or start_session."
        );
        assert!(gone_text(&was, "is gone: iosway was closed", &[]).contains("\n(no sessions)\n"));
    }

    #[test]
    fn same_project_compares_canonical_paths() {
        let d = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        assert!(same_project(d.path(), &d.path().join(".")));
        assert!(!same_project(d.path(), other.path()));
        #[cfg(windows)]
        {
            let s = d.path().to_string_lossy();
            assert!(same_project(
                Path::new(&s.to_uppercase()),
                Path::new(&s.to_lowercase())
            ));
        }
    }
}
