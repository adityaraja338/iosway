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
        let text = std::fs::read_to_string(store.windows_file()).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The windows that show a device (Node: `.filter((w) => w.udid)`, so an
    /// empty udid doesn't count either).
    pub fn with_device(&self) -> Vec<&OpenWindow> {
        self.windows
            .iter()
            .filter(|w| w.udid.as_deref().is_some_and(|u| !u.is_empty()))
            .collect()
    }

    /// The most recently active window that shows a device (see [`most_recent`]).
    pub fn most_recent(&self) -> Option<&OpenWindow> {
        most_recent(self.with_device())
    }
}

/// The most recently active of `windows`. Ties go to the first, as Node's
/// stable sort does.
pub fn most_recent<'a>(
    windows: impl IntoIterator<Item = &'a OpenWindow>,
) -> Option<&'a OpenWindow> {
    let mut best: Option<&OpenWindow> = None;
    for w in windows {
        if best.is_none_or(|b| w.last_active > b.last_active) {
            best = Some(w);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with(text: &str) -> (tempfile::TempDir, ConfigStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        std::fs::write(store.windows_file(), text).unwrap();
        (dir, store)
    }

    #[test]
    fn reads_what_the_window_writes() {
        // As app.rs `write_state` writes it (pretty JSON, null for a window with no device).
        let (_dir, store) = store_with(
            r#"{
  "pid": 4242,
  "windows": [
    { "udid": "AAAA", "name": "iPhone 17 Pro", "lastActive": 1700000000100 },
    { "udid": null, "name": null, "lastActive": 1700000000900 },
    { "udid": "BBBB", "name": "iPad Air", "lastActive": 1700000000500 },
    { "udid": "", "name": "", "lastActive": 1700000000999 }
  ]
}"#,
        );
        let state = WindowsState::read(&store).expect("parses");
        assert_eq!(state.pid, 4242);
        assert_eq!(state.windows.len(), 4);
        let open: Vec<&str> = state
            .with_device()
            .iter()
            .map(|w| w.udid.as_deref().unwrap())
            .collect();
        assert_eq!(open, ["AAAA", "BBBB"]);
        let recent = state.most_recent().unwrap();
        assert_eq!(recent.name.as_deref(), Some("iPad Air"));
        assert_eq!(recent.last_active, 1_700_000_000_500.0);
    }

    #[test]
    fn ties_go_to_the_first() {
        let (_dir, store) = store_with(
            r#"{"pid":1,"windows":[{"udid":"A","name":"a","lastActive":5},{"udid":"B","name":"b","lastActive":5}]}"#,
        );
        let state = WindowsState::read(&store).unwrap();
        assert_eq!(state.most_recent().unwrap().udid.as_deref(), Some("A"));
    }

    #[test]
    fn missing_fields_and_bad_files() {
        let (_dir, store) = store_with(r#"{"pid":7}"#);
        let state = WindowsState::read(&store).unwrap();
        assert!(state.windows.is_empty());
        assert!(state.with_device().is_empty());
        assert!(state.most_recent().is_none());

        let (_dir, store) = store_with(r#"{"pid":7,"windows":[{"udid":"A"}]}"#);
        let state = WindowsState::read(&store).unwrap();
        assert_eq!(state.most_recent().unwrap().last_active, 0.0);
        assert_eq!(state.most_recent().unwrap().name, None);

        let (_dir, store) = store_with("not json");
        assert!(WindowsState::read(&store).is_none());
        let (_dir, store) = store_with(r#"{"windows":[]}"#);
        assert!(WindowsState::read(&store).is_none());

        let dir = tempfile::tempdir().unwrap();
        assert!(WindowsState::read(&ConfigStore::at(dir.path().join("none"))).is_none());
    }
}
