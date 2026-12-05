//! iosway-core: the iosway client, shared by `iosway.exe` (crates/cli)
//! and the simulator window (desktop/).
//!
//! It talks to the iosway agent on the Mac over HTTP and WebSockets (see
//! docs/protocol.md) and keeps every behaviour and message of the Node client in
//! `src/client/` and `src/cli.js`, word for word: the two clients share the
//! config file, the client id, the hash cache and the project ids.
//!
//! Async on tokio. Nothing here is Windows-only, so it builds and tests on Linux.
//! Every result and event type derives `Serialize`, ready for `--json` (M5).
//!
//! Module owners in M2: W1 (connection: config, error, version, types, client,
//! devices, ws, session, mjpeg, run, metro, time), W2 (`sync`), W4 (pairing,
//! doctor), W5 (windows_state). M3 (docs/plans/m3-connect.md) adds discovery,
//! netif and wake (W3), and tunnel and tunnel_files (W4).

pub mod client;
pub mod config;
pub mod devices;
pub mod discovery;
pub mod doctor;
pub mod error;
pub mod link;
pub mod macs;
pub mod metro;
pub mod mjpeg;
pub mod netif;
pub mod pairing;
pub mod run;
pub mod run_ios;
pub mod session;
pub mod sync;
pub mod time;
pub mod tunnel;
pub mod tunnel_files;
pub mod types;
pub mod version;
pub mod wake;
pub mod windows_state;
pub mod ws;

pub use client::Client;
pub use config::{Config, ConfigStore, TokenKind};
pub use error::{Error, Result};
pub use version::{
    DEFAULT_METRO_PORT, DEFAULT_PORT, MIN_AGENT_PROTOCOL, PROTOCOL, PROTOCOL_HEADER, VERSION,
};
