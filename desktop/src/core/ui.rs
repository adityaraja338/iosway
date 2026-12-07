use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::net::{Device, LiveEvent, MacState};
use super::video::VideoEvent;
use super::SessionId;

#[derive(Debug)]
pub enum UiEvent {
    // Tagged with the Mac's key and its connection's epoch (gpu/conn.rs):
    // events from another Mac's connection, or an older one, are dropped.
    Mac { mac: String, epoch: u64, state: MacState },
    Devices { mac: String, epoch: u64, result: Result<Vec<Device>, String> },
    // The home screen's list of Macs.
    Macs(iosway_core::macs::MacList),
    // A pairing from New session's home screen finished.
    Paired { result: Result<(), iosway_core::Error> },
    // Metros found by the poll (gpu/mod.rs, always while the app runs).
    Metros(Vec<iosway_core::metro::FoundMetro>),
    // Live and fallback streams are told apart by their generation, unique per process.
    Live { gen: u64, ev: LiveEvent },
    FallbackError { gen: u64, msg: String },
    // `session` is the session it's about; None means whichever window was used last.
    Toast { session: Option<SessionId>, text: String, err: bool },
    Video { session: SessionId, ev: VideoEvent },
    // A session's screen recording didn't start, or ended on the Mac's side.
    RecordingEnded { session: SessionId },
    // The simulator's pasteboard, read for a session, to go on this computer's clipboard.
    // `copied`: read because the user just copied in a window showing it.
    Pasteboard { session: SessionId, text: String, copied: bool },
    // A line of a session's run (gpu/mod.rs start_run), for its output panel.
    RunLine { session: SessionId, line: iosway_core::run_ios::RunLine },
    // A session's run ended (its `lines` empty: they came as RunLine).
    RunDone { session: SessionId, run: iosway_core::app_link::RunReply },
    // From the endpoint for AI agents (gpu/mod.rs start_endpoint).
    Agent(iosway_core::app_link::ServerEvent),
    // A later launch (`iosway view`) handed its request to this process.
    Request(super::Request),
}

// Sends events to the window thread from network tasks and video threads.
// `wake` nudges the window thread's event loop (an event-loop proxy with winit).
#[derive(Clone)]
pub struct UiSink {
    tx: Sender<UiEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl UiSink {
    pub fn new(tx: Sender<UiEvent>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        UiSink { tx, wake }
    }

    pub fn send(&self, ev: UiEvent) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }

    pub fn toast(&self, session: Option<SessionId>, text: impl Into<String>, err: bool) {
        self.send(UiEvent::Toast { session, text: text.into(), err });
    }
}
