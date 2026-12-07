// AI agents connected to the app's endpoint (`iosway mcp`, through
// iosway_core::app_link), and the session each one is attached to. The app
// (gpu/mod.rs on_agent) answers their requests; this keeps who is where, and
// the pieces of the answers that need no window.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iosway_core::app_link::{AgentId, AgentTx, Reply, SessionInfo, ToAgent};
use iosway_core::run_ios::RunLine;

use crate::core::SessionId;

use super::session::{Metro, Session};

pub const BUSY: &str = "A run is already going on this session (started in iosway). Wait for it to finish, then call run_app again.";
pub const NO_PROJECT: &str = "This session has no project yet; call run_app first.";
/// The banner stays this long after an agent's call ends, so quick calls don't flicker it.
pub const BANNER_LINGER: Duration = Duration::from_secs(3);

pub struct Agent {
    // MCP's clientInfo.name, e.g. "claude-code".
    pub client: String,
    pub tx: AgentTx,
    pub session: Option<SessionId>,
    // A tool call is in flight, and when the last one ended (for the banner).
    pub busy: bool,
    pub last_busy: Option<Instant>,
}

impl Agent {
    fn acting(&self, now: Instant) -> bool {
        self.busy || self.last_busy.is_some_and(|t| now < t + BANNER_LINGER)
    }
}

// Keyed by the endpoint's ids, which count up, so iteration is join order.
#[derive(Default)]
pub struct Agents(BTreeMap<AgentId, Agent>);

impl Agents {
    pub fn join(&mut self, id: AgentId, client: String, tx: AgentTx) {
        self.0.insert(id, Agent { client, tx, session: None, busy: false, last_busy: None });
    }

    /// The session it was on (to redraw).
    pub fn leave(&mut self, id: AgentId) -> Option<SessionId> {
        self.0.remove(&id).and_then(|a| a.session)
    }

    pub fn attach(&mut self, id: AgentId, s: SessionId) {
        if let Some(a) = self.0.get_mut(&id) {
            a.session = Some(s);
        }
    }

    /// The client names of the agents on `s`, in join order.
    pub fn names_on(&self, s: SessionId) -> Vec<String> {
        self.0.values().filter(|a| a.session == Some(s)).map(|a| a.client.clone()).collect()
    }

    /// The client names of the agents acting on `s` (a call in flight, or one
    /// that ended less than BANNER_LINGER ago), in join order: the banner.
    pub fn acting_on(&self, s: SessionId, now: Instant) -> Vec<String> {
        self.0.values().filter(|a| a.session == Some(s) && a.acting(now)).map(|a| a.client.clone()).collect()
    }

    /// A Busy message: the session to redraw, when the agent is on one. A
    /// call's end after Stop already cleared it changes nothing.
    pub fn set_busy(&mut self, id: AgentId, busy: bool, now: Instant) -> Option<SessionId> {
        let a = self.0.get_mut(&id)?;
        if !busy && !a.busy {
            return None;
        }
        a.busy = busy;
        if !busy {
            a.last_busy = Some(now);
        }
        a.session
    }

    /// When the next banner linger ends.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.0.values().filter(|a| !a.busy).filter_map(|a| a.last_busy).map(|t| t + BANNER_LINGER).min()
    }

    /// Lingers over by `now`, cleared: their sessions, to redraw.
    pub fn linger_over(&mut self, now: Instant) -> Vec<SessionId> {
        let mut over = Vec::new();
        for a in self.0.values_mut().filter(|a| !a.busy && a.last_busy.is_some_and(|t| t + BANNER_LINGER <= now)) {
            a.last_busy = None;
            over.extend(a.session);
        }
        over
    }

    /// Session `s` stopped: its agents stay connected, attached to nothing.
    pub fn forget_session(&mut self, s: SessionId) {
        for a in self.0.values_mut().filter(|a| a.session == Some(s)) {
            a.session = None;
        }
    }

    /// The banner's Stop: tells the agents on `s` and hides the banner (they
    /// stay attached); how many there were.
    pub fn stop(&mut self, s: SessionId, at: &str) -> usize {
        let mut n = 0;
        for a in self.0.values_mut().filter(|a| a.session == Some(s)) {
            let _ = a.tx.send(ToAgent::Stop { session: s.0, at: at.to_string() });
            a.busy = false;
            a.last_busy = None;
            n += 1;
        }
        n
    }

    pub fn reply(&self, id: AgentId, r: Reply) {
        if let Some(a) = self.0.get(&id) {
            let _ = a.tx.send(ToAgent::Reply(r));
        }
    }
}

/// platform::timestamp()'s "2026-12-06 at 14.02.33" as "14:02"; anything else as it is.
pub fn clock(timestamp: &str) -> String {
    let time = timestamp.split(" at ").nth(1).unwrap_or_default();
    match time.split('.').collect::<Vec<_>>()[..] {
        [h, m, _] => format!("{h}:{m}"),
        _ => timestamp.to_string(),
    }
}

pub fn session_info(s: &Session, mac_name: &str, agents: Vec<String>) -> SessionInfo {
    SessionInfo {
        id: s.id.0,
        mac: s.mac.clone(),
        mac_name: mac_name.to_string(),
        udid: s.udid.clone(),
        simulator: s.name.clone(),
        project: s.metro.as_ref().map(|m| m.root.clone()),
        metro_port: s.metro.as_ref().map(|m| m.port),
        mac_port: s.metro.as_ref().and_then(|m| m.mac_port),
        agents,
    }
}

/// Session `session` when it's among `infos`; else it's gone and the reply lists them.
pub fn attach_reply(id: u64, infos: Vec<SessionInfo>, session: u64) -> Reply {
    match infos.iter().find(|i| i.id == session) {
        Some(i) => Reply { id, session: Some(i.clone()), ..Default::default() },
        None => Reply { id, sessions: Some(infos), ..Default::default() },
    }
}

/// The agent's Metro becomes the session's only when it has none (true when set).
/// The agent compares the project in the reply, so another project's Metro is never replaced.
pub fn metro_for_agent(s: &mut Session, port: u16, root: PathBuf) -> bool {
    if s.metro.is_some() {
        return false;
    }
    s.metro = Some(Metro { port, root, mac_port: None });
    true
}

/// A run an agent asked for: who to answer, and the run's lines so far.
pub struct AgentRun {
    pub agent: AgentId,
    pub id: u64,
    pub lines: Vec<RunLine>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::net::Device;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    const S1: SessionId = SessionId(1);
    const S2: SessionId = SessionId(2);
    const A: AgentId = AgentId(1);
    const B: AgentId = AgentId(2);
    const C: AgentId = AgentId(3);

    fn join(agents: &mut Agents, id: AgentId, client: &str) -> UnboundedReceiver<ToAgent> {
        let (tx, rx) = unbounded_channel();
        agents.join(id, client.into(), tx);
        rx
    }

    fn session(metro: Option<Metro>) -> Session {
        let d = Device { udid: "UDID-1".into(), name: "iPhone 17".into(), state: "Booted".into(), runtime: "iOS 26.0".into(), rank: 0, in_use_by: None };
        let mut s = Session::new(S1, "mac-a".into(), &d, "balanced".into());
        s.metro = metro;
        s
    }

    #[test]
    fn agents_attach_name_and_leave() {
        let mut agents = Agents::default();
        let _a = join(&mut agents, A, "claude-code");
        let _b = join(&mut agents, B, "cursor");
        agents.attach(B, S1);
        agents.attach(A, S1);
        assert_eq!(agents.names_on(S1), ["claude-code", "cursor"]);
        assert!(agents.names_on(S2).is_empty());
        assert_eq!(agents.leave(A), Some(S1));
        assert_eq!(agents.names_on(S1), ["cursor"]);
        assert_eq!(agents.leave(A), None);
    }

    #[test]
    fn stop_reaches_only_that_sessions_agents() {
        let mut agents = Agents::default();
        let mut a = join(&mut agents, A, "a");
        let mut b = join(&mut agents, B, "b");
        let mut c = join(&mut agents, C, "c");
        agents.attach(A, S1);
        agents.attach(B, S2);
        assert_eq!(agents.stop(S1, "14:02"), 1);
        assert_eq!(a.try_recv().unwrap(), ToAgent::Stop { session: 1, at: "14:02".into() });
        assert!(b.try_recv().is_err());
        assert!(c.try_recv().is_err());
    }

    #[test]
    fn the_banner_shows_while_acting_and_lingers() {
        let mut agents = Agents::default();
        let _a = join(&mut agents, A, "claude-code");
        let _b = join(&mut agents, B, "cursor");
        agents.attach(A, S1);
        agents.attach(B, S1);
        let t0 = Instant::now();
        // Attached but idle: badge, no banner.
        assert!(agents.acting_on(S1, t0).is_empty());
        assert_eq!(agents.set_busy(A, true, t0), Some(S1));
        assert_eq!(agents.acting_on(S1, t0), ["claude-code"]);
        assert_eq!(agents.next_deadline(), None);
        let end = t0 + Duration::from_secs(1);
        agents.set_busy(A, false, end);
        assert_eq!(agents.next_deadline(), Some(end + BANNER_LINGER));
        assert_eq!(agents.acting_on(S1, end + BANNER_LINGER - Duration::from_millis(1)), ["claude-code"]);
        assert!(agents.linger_over(end + Duration::from_secs(1)).is_empty());
        assert!(agents.acting_on(S1, end + BANNER_LINGER).is_empty());
        assert_eq!(agents.linger_over(end + BANNER_LINGER), [S1]);
        assert_eq!(agents.next_deadline(), None);
        assert!(agents.acting_on(S2, t0).is_empty());
        assert_eq!(agents.names_on(S1), ["claude-code", "cursor"]);
    }

    #[test]
    fn stop_hides_the_banner_at_once_and_keeps_the_agent() {
        let mut agents = Agents::default();
        let _a = join(&mut agents, A, "claude-code");
        agents.attach(A, S1);
        let t0 = Instant::now();
        agents.set_busy(A, true, t0);
        assert_eq!(agents.stop(S1, "14:02"), 1);
        assert!(agents.acting_on(S1, t0).is_empty());
        // The stopped call's end doesn't bring it back.
        assert_eq!(agents.set_busy(A, false, t0), None);
        assert!(agents.acting_on(S1, t0).is_empty());
        assert_eq!(agents.names_on(S1), ["claude-code"]);
        // A next call that acts shows it again.
        agents.set_busy(A, true, t0);
        assert_eq!(agents.acting_on(S1, t0), ["claude-code"]);
    }

    #[test]
    fn a_stopped_session_detaches_its_agents() {
        let mut agents = Agents::default();
        let mut a = join(&mut agents, A, "a");
        agents.attach(A, S1);
        agents.forget_session(S1);
        assert!(agents.names_on(S1).is_empty());
        // Still joined: a reply still reaches it.
        agents.reply(A, Reply { id: 7, ..Default::default() });
        assert_eq!(a.try_recv().unwrap(), ToAgent::Reply(Reply { id: 7, ..Default::default() }));
    }

    #[test]
    fn attach_reply_lists_sessions_when_gone() {
        let infos = vec![SessionInfo { id: 1, ..Default::default() }, SessionInfo { id: 3, ..Default::default() }];
        let r = attach_reply(5, infos.clone(), 3);
        assert_eq!((r.id, r.session, r.sessions), (5, Some(infos[1].clone()), None));
        let r = attach_reply(6, infos.clone(), 9);
        assert_eq!((r.id, r.session, r.sessions), (6, None, Some(infos)));
    }

    #[test]
    fn agent_metro_is_set_only_when_the_session_has_none() {
        let mut s = session(None);
        assert!(metro_for_agent(&mut s, 8081, "/a".into()));
        assert_eq!(s.metro.as_ref().map(|m| (m.port, m.root.clone())), Some((8081, PathBuf::from("/a"))));
        assert!(!metro_for_agent(&mut s, 8082, "/b".into()));
        assert_eq!(s.metro.as_ref().map(|m| (m.port, m.root.clone())), Some((8081, PathBuf::from("/a"))));
    }

    #[test]
    fn clock_reads_the_timestamp() {
        assert_eq!(clock("2026-12-06 at 14.02.33"), "14:02");
        assert_eq!(clock("junk"), "junk");
    }

    #[test]
    fn session_info_carries_metro_and_agents() {
        let s = session(Some(Metro { port: 8081, root: "/p/app".into(), mac_port: Some(18081) }));
        let i = session_info(&s, "Mac mini", vec!["claude-code".into()]);
        assert_eq!(
            i,
            SessionInfo {
                id: 1,
                mac: "mac-a".into(),
                mac_name: "Mac mini".into(),
                udid: "UDID-1".into(),
                simulator: "iPhone 17".into(),
                project: Some("/p/app".into()),
                metro_port: Some(8081),
                mac_port: Some(18081),
                agents: vec!["claude-code".into()],
            }
        );
    }
}
