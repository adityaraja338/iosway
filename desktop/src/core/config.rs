// The pairing, from iosway-core: the same file the Node CLI and iosway.exe
// use (%APPDATA%\iosway\config.json, or $IOSWAY_CLIENT_HOME).

use std::path::PathBuf;

use iosway_core::ConfigStore;

pub use iosway_core::Config;

// Which windows are open and on which device, for `iosway view` to read.
pub fn windows_file() -> PathBuf {
    ConfigStore::from_env().windows_file()
}

// The current Mac (None: no file, no Mac, an old single-Mac file), with a
// client id created and saved if it has none. Err: the file can't be read.
pub fn load() -> Result<Option<Config>, String> {
    load_from(&ConfigStore::from_env())
}

fn load_from(store: &ConfigStore) -> Result<Option<Config>, String> {
    // The core treats a file that doesn't parse as "not paired"; say what's wrong instead.
    match std::fs::read_to_string(store.file()) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Couldn't read {}: {e}", store.file().display())),
        Ok(text) => {
            if let Err(e) = serde_json::from_str::<serde_json::Value>(&text) {
                return Err(format!("{} is not valid JSON: {e}", store.file().display()));
            }
        }
    }
    match store.require() {
        Ok(cfg) => Ok(Some(cfg)),
        Err(iosway_core::Error::NotPaired) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> ConfigStore {
        let dir = std::env::temp_dir().join(format!("iosway-agent-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        ConfigStore::at(dir)
    }

    #[test]
    fn load_with_no_file_is_ok_none() {
        assert_eq!(load_from(&temp("none")), Ok(None));
    }

    #[test]
    fn load_with_bad_json_is_err_with_the_path() {
        let store = temp("bad");
        std::fs::write(store.file(), "{ not json").unwrap();
        let e = load_from(&store).unwrap_err();
        assert!(e.contains(&store.file().display().to_string()), "{e}");
    }
}
