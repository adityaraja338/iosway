//! `windows.json`, which the window (devbridge-view.exe) writes so that
//! `devbridge view` knows which devices are open: `{ pid, windows: [{ udid, name, lastActive }] }`.

use serde::{Deserialize, Serialize};

use crate::config::ConfigStore;

/// One window. `udid` and `name` are null for a window with no device yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenWindow {
    #[serde(default)]
    pub udid: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Milliseconds; higher is more recent.
    #[serde(default)]
    pub last_active: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowsState {
    pub pid: u32,
    #[serde(default)]
    pub windows: Vec<OpenWindow>,
}

impl WindowsState {
    /// The file's contents, or None if it's missing or doesn't parse. Whether
    /// `pid` is still running is the caller's check (the CLI's `platform::pid_alive`),
    /// since that is Windows-only.
    pub fn read(store: &ConfigStore) -> Option<WindowsState> {
        todo!()
    }

    /// The windows that show a device (Node: `.filter((w) => w.udid)`).
    pub fn with_device(&self) -> Vec<&OpenWindow> {
        todo!()
    }

    /// The most recently active window that shows a device.
    pub fn most_recent(&self) -> Option<&OpenWindow> {
        todo!()
    }
}
