use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::net::{Device, LiveEvent, MacState};
use super::video::VideoEvent;

#[derive(Debug)]
pub enum UiEvent {
    // Tagged with the Mac's epoch (Shared::epoch): events from a Mac the window
    // has since left are dropped.
    Mac(u64, MacState),
    Devices(u64, Result<Vec<Device>, String>),
    // The home screen's list of Macs.
    Macs(iosway_core::macs::MacList),
    // A pairing from window `win`'s home screen finished.
    Paired { win: u32, force: bool, result: Result<(), iosway_core::Error> },
    // A line for the server's terminal; dropped without one.
    Log(String),
    // Metros found by the poll (gpu/mod.rs, while a Mac is current).
    Metros(Vec<iosway_core::metro::FoundMetro>),
    // A line from the server (`--link`), and its stdin closing (the server is gone).
    Link(iosway_core::link::ToWindow),
    LinkClosed,
    // Live and fallback streams are told apart by their generation, unique per process.
    Live { gen: u64, ev: LiveEvent },
    FallbackError { gen: u64, msg: String },
    // `win` is the window it's about; None means whichever window was used last.
    Toast { win: Option<u32>, text: String, err: bool },
    Video { win: u32, ev: VideoEvent },
    // A window's screen recording didn't start, or ended on the Mac's side.
    RecordingEnded { win: u32 },
    // The simulator's pasteboard, read for a window, to go on this computer's clipboard.
    // `copied`: read because the user just copied in the window.
    Pasteboard { win: u32, text: String, copied: bool },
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

    pub fn toast(&self, win: Option<u32>, text: impl Into<String>, err: bool) {
        self.send(UiEvent::Toast { win, text: text.into(), err });
    }
}
