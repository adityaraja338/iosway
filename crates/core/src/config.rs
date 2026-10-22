//! The pairing file shared with the Node CLI (`src/client/config.js`):
//! `%APPDATA%\devbridge\config.json`, or `$DEVBRIDGE_CLIENT_HOME/config.json`.
//! Both clients read and write it, so unknown keys must survive a save.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Error, Result};
use crate::types::WakeInfo;
use crate::version::{DEFAULT_PORT, PROTOCOL, PROTOCOL_HEADER};

/// Where the client keeps its files: config.json, the hash cache and windows.json.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    /// The folder Node uses: `DEVBRIDGE_CLIENT_HOME`, else `%APPDATA%\devbridge`,
    /// else `~/.config/devbridge` (home from `HOME`, then `USERPROFILE`).
    pub fn from_env() -> ConfigStore {
        let non_empty = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let dir = if let Some(home) = non_empty("DEVBRIDGE_CLIENT_HOME") {
            PathBuf::from(home)
        } else if let Some(appdata) = non_empty("APPDATA") {
            PathBuf::from(appdata).join("devbridge")
        } else {
            let home = non_empty("HOME")
                .or_else(|| non_empty("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            home.join(".config").join("devbridge")
        };
        ConfigStore {
            dir: normalize(&dir),
        }
    }

    /// A store in a given folder (tests, and anything that already knows it).
    pub fn at(dir: impl Into<PathBuf>) -> ConfigStore {
        ConfigStore { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `<dir>/config.json`
    pub fn file(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    /// `<dir>/cache`, holding the hash caches (`<project id>.json`) shared with Node.
    pub fn cache_dir(&self) -> PathBuf {
        self.dir.join("cache")
    }

    /// `<dir>/windows.json`, which the window writes and `devbridge view` reads.
    pub fn windows_file(&self) -> PathBuf {
        self.dir.join("windows.json")
    }

    /// The saved config, or None when the file is missing or isn't a JSON object
    /// with the expected types (Node's `loadConfig` returns null on any error).
    /// `client_name` is filled in with [`client_name`].
    pub fn load(&self) -> Option<Config> {
        let text = std::fs::read_to_string(self.file()).ok()?;
        let mut cfg: Config = serde_json::from_str(&text).ok()?;
        cfg.client_name = client_name();
        Some(cfg)
    }

    /// Like Node's `requireConfig`: [`Error::NotPaired`] without a host or token,
    /// and a missing `clientId` is created and saved.
    pub fn require(&self) -> Result<Config> {
        let mut cfg = self.load().ok_or(Error::NotPaired)?;
        if cfg.host.is_empty() || cfg.token.is_empty() {
            return Err(Error::NotPaired);
        }
        if cfg.client_id.is_empty() {
            cfg.client_id = new_client_id();
            self.save(&cfg)?;
        }
        Ok(cfg)
    }

    /// Writes the config as Node does (`JSON.stringify(cfg, null, 2)`, no trailing
    /// newline, mode 0600 on Unix), creating the folder. Returns the file's path.
    pub fn save(&self, cfg: &Config) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        let file = self.file();
        let text = serde_json::to_string_pretty(cfg)?;
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&file)?;
            f.write_all(text.as_bytes())?;
        }
        #[cfg(not(unix))]
        std::fs::write(&file, text)?;
        Ok(file)
    }
}

/// The pairing: which Mac, its token, and who this PC is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub token: String,
    /// Identifies this PC to the Mac, which only works with the PC it's paired
    /// with. Empty until `require` or `pair` creates one.
    #[serde(rename = "clientId", default)]
    pub client_id: String,
    /// The Mac's identity (`agentId` from `/health`), saved at pairing against a
    /// protocol-2 agent. Discovery re-finds a Mac whose address changed by it.
    #[serde(rename = "agentId", default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The Mac's name (`macName`), for messages ("Unpaired from {mac_name}.").
    #[serde(rename = "macName", default, skip_serializing_if = "Option::is_none")]
    pub mac_name: Option<String>,
    /// Which kind of token `token` is. None (a file from before 0.7, or one the
    /// Node CLI wrote) means "maybe shared": `ensure_ready` swaps it for this PC's
    /// own token on a protocol-2 agent. An unknown value reads as None.
    #[serde(
        rename = "tokenKind",
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub token_kind: Option<TokenKind>,
    /// When the Mac issued this PC's own token (ISO time); rotated after 30 days.
    #[serde(
        rename = "tokenIssuedAt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub token_issued_at: Option<String>,
    /// The Mac's Wake-on-LAN details (`GET /info` `wake`). A malformed value reads as None.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub wake: Option<WakeInfo>,
    /// Sent as `x-devbridge-client-name`; never saved. See [`client_name`].
    #[serde(skip)]
    pub client_name: String,
    /// Keys this client doesn't know, kept so a save doesn't drop them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Node's `path.normalize`, which its `path.join` applies: one separator style
/// (`C:/x/y` is `C:\x\y` on Windows), no doubled separators, and `.` and `..`
/// worked out by hand. A relative path keeps its leading `..`s, as in Node.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::Prefix(_) | Component::RootDir) => {}
                _ => out.push(".."),
            },
            c => out.push(c.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

/// Which token config.json holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenKind {
    /// The Mac's shared token (`devbridge pair <ip> <token>`), legacy in 0.7 and
    /// removed in 0.8.
    Shared,
    /// This PC's own token, issued by the Mac (code pairing or `POST /token/rotate`).
    Pc,
}

/// A field that reads as None when its JSON doesn't fit, so a bad value of a
/// new key never makes the whole pairing unreadable.
fn lenient<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = Option::<Value>::deserialize(d)?;
    Ok(v.and_then(|v| serde_json::from_value(v).ok()))
}

impl Config {
    /// A fresh config, as `devbridge pair` builds it before saving.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        token: impl Into<String>,
        client_id: impl Into<String>,
    ) -> Config {
        Config {
            host: host.into(),
            port,
            token: token.into(),
            client_id: client_id.into(),
            agent_id: None,
            mac_name: None,
            token_kind: None,
            token_issued_at: None,
            wake: None,
            client_name: client_name(),
            extra: Map::new(),
        }
    }

    /// `http://host:port`
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    /// `ws://host:port<path>`
    pub fn ws_url(&self, path: &str) -> String {
        format!("ws://{}:{}{}", self.host, self.port, path)
    }

    /// Sent with every request and upgrade: the token and which PC this is, as
    /// `agentHeaders` in http.js, plus `x-devbridge-protocol: {PROTOCOL}`, which
    /// the Node client doesn't send (so the agent treats it as protocol 1).
    pub fn headers(&self) -> [(&'static str, String); 4] {
        [
            ("authorization", format!("Bearer {}", self.token)),
            ("x-devbridge-client", self.client_id.clone()),
            ("x-devbridge-client-name", self.client_name.clone()),
            (PROTOCOL_HEADER, PROTOCOL.to_string()),
        ]
    }
}

/// A new client id in Node's format: 16 random bytes, base64url without padding
/// (22 characters), like `crypto.randomBytes(16).toString('base64url')`.
pub fn new_client_id() -> String {
    // base64url can start with "-", which `devbridge-agent unpair <id>` would
    // read as an option, so draw again until it doesn't (as Node's newClientId).
    loop {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).expect("no system random source");
        let id = base64url(&bytes);
        if !id.starts_with('-') {
            return id;
        }
    }
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// This PC's name for the Mac, as in Node's `agentHeaders`: the hostname with
/// everything outside printable ASCII removed, or "PC" if nothing is left.
pub fn client_name() -> String {
    let host = gethostname::gethostname();
    let name: String = host
        .to_string_lossy()
        .chars()
        .filter(|c| (' '..='~').contains(c))
        .collect();
    if name.is_empty() {
        "PC".into()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_keeps_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        let original = json!({ "host": "10.0.0.5", "port": 7979, "token": "t0k", "clientId": "abc", "future": { "x": [1, 2] }, "note": "hi" });
        std::fs::write(
            store.file(),
            serde_json::to_string_pretty(&original).unwrap(),
        )
        .unwrap();

        let cfg = store.load().expect("loads");
        assert_eq!(cfg.host, "10.0.0.5");
        assert_eq!(cfg.port, 7979);
        assert_eq!(cfg.token, "t0k");
        assert_eq!(cfg.client_id, "abc");
        assert!(!cfg.client_name.is_empty());
        assert_eq!(cfg.extra["note"], "hi");

        store.save(&cfg).unwrap();
        let text = std::fs::read_to_string(store.file()).unwrap();
        assert!(!text.ends_with('\n'));
        assert!(text.starts_with("{\n  \"host\": \"10.0.0.5\",\n  \"port\": 7979,\n  \"token\": \"t0k\",\n  \"clientId\": \"abc\""));
        assert!(!text.contains("client_name"));
        let saved: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(saved, original);
    }

    #[test]
    fn the_m3_keys_round_trip_and_old_files_read_as_maybe_shared() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());

        // A 0.6 file (or one the Node CLI wrote): none of the new keys.
        std::fs::write(
            store.file(),
            r#"{"host":"mac","port":7878,"token":"t","clientId":"abc"}"#,
        )
        .unwrap();
        let cfg = store.load().unwrap();
        assert_eq!(cfg.token_kind, None);
        assert_eq!((cfg.agent_id.as_deref(), cfg.wake.as_ref()), (None, None));
        store.save(&cfg).unwrap();
        let text = std::fs::read_to_string(store.file()).unwrap();
        assert!(!text.contains("agentId") && !text.contains("tokenKind") && !text.contains("wake"));

        let full = json!({
            "host": "10.0.0.5", "port": 7878, "token": "own", "clientId": "abc",
            "agentId": "AGENT", "macName": "Studio", "tokenKind": "pc",
            "tokenIssuedAt": "2026-10-21T10:00:00.000Z",
            "wake": { "mac": "aa:bb:cc:dd:ee:ff", "interface": "en0", "address": "10.0.0.5", "netmask": "255.255.255.0" },
            "later": 1
        });
        std::fs::write(store.file(), full.to_string()).unwrap();
        let cfg = store.load().unwrap();
        assert_eq!(cfg.token_kind, Some(TokenKind::Pc));
        assert_eq!(cfg.agent_id.as_deref(), Some("AGENT"));
        assert_eq!(cfg.mac_name.as_deref(), Some("Studio"));
        assert_eq!(cfg.wake.as_ref().unwrap().interface, "en0");
        store.save(&cfg).unwrap();
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(store.file()).unwrap()).unwrap();
        assert_eq!(saved, full);

        // Bad values of the new keys don't make the pairing unreadable.
        std::fs::write(
            store.file(),
            r#"{"host":"mac","token":"t","tokenKind":"future","wake":"x"}"#,
        )
        .unwrap();
        let cfg = store.load().expect("still loads");
        assert_eq!((cfg.token_kind, cfg.wake), (None, None));
        let shared: Config =
            serde_json::from_str(r#"{"host":"m","token":"t","tokenKind":"shared"}"#).unwrap();
        assert_eq!(shared.token_kind, Some(TokenKind::Shared));
    }

    #[test]
    fn missing_or_bad_config() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("nested"));
        assert!(store.load().is_none());
        assert!(matches!(store.require(), Err(Error::NotPaired)));
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.file(), "not json").unwrap();
        assert!(store.load().is_none());
        std::fs::write(store.file(), r#"{"host":"mac"}"#).unwrap();
        let cfg = store.load().expect("an object loads");
        assert_eq!(cfg.port, DEFAULT_PORT);
        assert!(matches!(store.require(), Err(Error::NotPaired)));
    }

    #[test]
    fn require_creates_and_saves_a_client_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        std::fs::write(
            store.file(),
            r#"{"host":"mac","port":7878,"token":"t","other":true}"#,
        )
        .unwrap();
        let cfg = store.require().unwrap();
        assert_eq!(cfg.client_id.len(), 22);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(store.file()).unwrap()).unwrap();
        assert_eq!(saved["clientId"], cfg.client_id.as_str());
        assert_eq!(saved["other"], true);
        assert_eq!(store.require().unwrap().client_id, cfg.client_id);
    }

    #[test]
    fn save_creates_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("a").join("b"));
        let file = store.save(&Config::new("mac", 7878, "t", "id")).unwrap();
        assert_eq!(file, store.file());
        assert_eq!(store.load().unwrap().host, "mac");
    }

    #[test]
    fn paths() {
        let store = ConfigStore::at("/x/devbridge");
        assert_eq!(store.file(), Path::new("/x/devbridge").join("config.json"));
        assert_eq!(store.cache_dir(), Path::new("/x/devbridge").join("cache"));
        assert_eq!(
            store.windows_file(),
            Path::new("/x/devbridge").join("windows.json")
        );
    }

    #[test]
    fn normalize_like_node() {
        let n = |p: &str| normalize(Path::new(p));
        assert_eq!(n("/x//y/./z/../w"), Path::new("/x/y/w"));
        assert_eq!(n("/.."), Path::new("/"));
        assert_eq!(n("../a/../../b"), Path::new("../../b"));
        assert_eq!(n("a/.."), Path::new("."));
        if cfg!(windows) {
            // DEVBRIDGE_CLIENT_HOME=C:/x/y: "Saved to C:\x\y\config.json", as in Node.
            let store = ConfigStore::at(n("C:/x/y/"));
            assert_eq!(store.file().to_str(), Some(r"C:\x\y\config.json"));
            assert_eq!(n(r"C:\x/..\y"), Path::new(r"C:\y"));
        }
    }

    // The only test that touches the process environment (tests run in parallel).
    #[test]
    fn from_env_uses_devbridge_client_home() {
        let dir = tempfile::tempdir().unwrap();
        // Forward slashes, as a shell or a script may set it on Windows.
        let home = dir.path().to_str().unwrap().replace('\\', "/");
        std::env::set_var("DEVBRIDGE_CLIENT_HOME", &home);
        let store = ConfigStore::from_env();
        std::env::remove_var("DEVBRIDGE_CLIENT_HOME");
        assert_eq!(store, ConfigStore::at(dir.path()));
        assert_eq!(store.file(), dir.path().join("config.json"));
    }

    #[test]
    fn client_ids_look_like_node() {
        let id = new_client_id();
        assert_eq!(id.len(), 22);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(id, new_client_id());
        // Never a leading "-", which a command line would read as an option.
        assert!((0..2000).all(|_| !new_client_id().starts_with('-')));
        // Known vectors: Buffer.from(x).toString('base64url')
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff, 0xfe]), "-__-");
        assert_eq!(base64url(&[0u8; 16]), "AAAAAAAAAAAAAAAAAAAAAA");
    }

    #[test]
    fn headers_and_urls() {
        let mut cfg = Config::new("10.0.0.5", 7878, "tok", "cid");
        cfg.client_name = "DESKTOP-1".into();
        assert_eq!(cfg.base_url(), "http://10.0.0.5:7878");
        assert_eq!(cfg.ws_url("/session"), "ws://10.0.0.5:7878/session");
        assert_eq!(
            cfg.headers(),
            [
                ("authorization", "Bearer tok".to_string()),
                ("x-devbridge-client", "cid".to_string()),
                ("x-devbridge-client-name", "DESKTOP-1".to_string()),
                ("x-devbridge-protocol", "2".to_string()),
            ]
        );
        let name = client_name();
        assert!(!name.is_empty() && name.chars().all(|c| (' '..='~').contains(&c)));
    }
}
