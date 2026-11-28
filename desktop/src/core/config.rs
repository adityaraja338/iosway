// The pairing, from iosway-core: the same file the Node CLI and iosway.exe
// use (%APPDATA%\iosway\config.json, or $IOSWAY_CLIENT_HOME).

use std::path::PathBuf;

use iosway_core::ConfigStore;

pub use iosway_core::Config;

// Which windows are open and on which device, for `iosway view` to read.
pub fn windows_file() -> PathBuf {
    ConfigStore::from_env().windows_file()
}

// The saved pairing, with a client id created and saved if it has none.
pub fn load() -> Result<Config, String> {
    let store = ConfigStore::from_env();
    // The core treats a file that doesn't parse as "not paired"; say what's wrong instead.
    if let Ok(text) = std::fs::read_to_string(store.file()) {
        if let Err(e) = serde_json::from_str::<serde_json::Value>(&text) {
            return Err(format!("{} is not valid JSON: {e}", store.file().display()));
        }
    }
    store.require().map_err(|e| e.to_string())
}
