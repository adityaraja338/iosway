//! The pairing file: `%APPDATA%\iosway\config.json`, or
//! `$IOSWAY_CLIENT_HOME/config.json`. It holds this PC's id and every paired
//! Mac, one of them current:
//! `{"clientId": "…", "current": "<key>", "macs": [{host, port, token, agentId, …}]}`.
//! Unknown keys in an entry survive a save.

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
    /// The folder Node uses: `IOSWAY_CLIENT_HOME`, else `%APPDATA%\iosway`,
    /// else `~/.config/iosway` (home from `HOME`, then `USERPROFILE`).
    pub fn from_env() -> ConfigStore {
        let non_empty = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let dir = if let Some(home) = non_empty("IOSWAY_CLIENT_HOME") {
            PathBuf::from(home)
        } else if let Some(appdata) = non_empty("APPDATA") {
            PathBuf::from(appdata).join("iosway")
        } else {
            let home = non_empty("HOME")
                .or_else(|| non_empty("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            home.join(".config").join("iosway")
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

    /// The current Mac, or None when the file is missing or unreadable, lists
    /// no Macs, or names none current. `client_id` comes from the file's top
    /// level and `client_name` is filled in with [`client_name`]. Reads the
    /// file on every call, so a Mac picked elsewhere is seen at once.
    pub fn load(&self) -> Option<Config> {
        let file = self.read();
        let current = file.current.as_deref()?;
        file.macs_of().into_iter().find(|m| key(m) == current)
    }

    /// The paired Macs, in the file's order.
    pub fn macs(&self) -> Vec<Config> {
        self.read().macs_of()
    }

    /// The current Mac's key (see [`key`]).
    pub fn current_key(&self) -> Option<String> {
        self.read().current
    }

    /// This PC's `clientId`, shared by every paired Mac (an old single-Mac
    /// file's is kept).
    pub fn client_id(&self) -> Option<String> {
        Some(self.read().client_id).filter(|id| !id.is_empty())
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
            self.update(&cfg)?;
        }
        Ok(cfg)
    }

    /// Adds `cfg`'s Mac, or replaces its entry (the same `agentId`, else the
    /// same address), and makes it the current Mac. Returns the file's path.
    pub fn save(&self, cfg: &Config) -> Result<PathBuf> {
        self.put(cfg, true)
    }

    /// As [`ConfigStore::save`], but leaves the current Mac as it is: for
    /// changes to a Mac a command already works with (a new token, address
    /// or wake details), which mustn't undo `iosway macs use` meanwhile.
    pub fn update(&self, cfg: &Config) -> Result<PathBuf> {
        self.put(cfg, false)
    }

    /// Makes the Mac called `name_or_key` current: its key, else its
    /// `macName` (any case), else its host.
    pub fn use_mac(&self, name_or_key: &str) -> Result<Config> {
        let mut file = self.read();
        let cfg = file.find(name_or_key)?;
        file.current = Some(key(&cfg));
        self.write(&file)?;
        Ok(cfg)
    }

    /// The Mac called `name_or_key` (as [`ConfigStore::use_mac`] finds it),
    /// without making it current.
    pub fn find_mac(&self, name_or_key: &str) -> Result<Config> {
        self.read().find(name_or_key)
    }

    /// The saved entry of `cfg`'s Mac (matched as [`ConfigStore::save`] does).
    pub fn saved_entry(&self, cfg: &Config) -> Option<Config> {
        let file = self.read();
        let parsed: Vec<_> = file
            .macs
            .iter()
            .map(|v| parse(v, &file.client_id))
            .collect();
        same_mac(&parsed, cfg).and_then(|i| parsed[i].clone())
    }

    /// Forgets the Mac with this key. When it was current, the first one left
    /// becomes current (or none).
    pub fn remove_mac(&self, mac_key: &str) -> Result<()> {
        let mut file = self.read();
        file.macs
            .retain(|v| parse(v, &file.client_id).is_none_or(|m| key(&m) != mac_key));
        if file.current.as_deref() == Some(mac_key) {
            file.current = file.macs_of().first().map(key);
        }
        self.write(&file)?;
        Ok(())
    }

    fn put(&self, cfg: &Config, make_current: bool) -> Result<PathBuf> {
        let mut file = self.read();
        if !cfg.client_id.is_empty() {
            file.client_id = cfg.client_id.clone();
        }
        let mut entry = serde_json::to_value(cfg)?;
        if let Some(o) = entry.as_object_mut() {
            o.remove("clientId");
        }
        let new_key = key(cfg);
        let parsed: Vec<_> = file.macs.iter().map(|v| parse(v, "")).collect();
        let at = same_mac(&parsed, cfg);
        match at {
            Some(i) => {
                let old = parsed[i].as_ref().map(key);
                if file.current.is_some() && file.current == old {
                    file.current = Some(new_key.clone());
                }
                file.macs[i] = entry;
            }
            None => file.macs.push(entry),
        }
        if make_current {
            file.current = Some(new_key);
        }
        self.write(&file)
    }

    /// The file, or an empty one when it's missing or unreadable. An old
    /// single-Mac file reads as no Macs, keeping its `clientId`.
    fn read(&self) -> ConfigFile {
        std::fs::read_to_string(self.file())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Writes the file as Node does (`JSON.stringify(cfg, null, 2)`, no trailing
    /// newline, mode 0600 on Unix), creating the folder. Returns the file's path.
    fn write(&self, cfg: &ConfigFile) -> Result<PathBuf> {
        let file = self.file();
        write_private(&file, &serde_json::to_string_pretty(cfg)?)?;
        Ok(file)
    }
}

/// Writes `text` to `path`, creating its folder, readable only by this user on
/// Unix (mode 0600). An older file with a looser mode is tightened too, since
/// `open` only applies the mode to a new file.
pub(crate) fn write_private(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(text.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, text)?;
    Ok(())
}

/// config.json: this PC's id, the current Mac's key and the paired Macs.
/// Entries are kept as JSON, so one this client can't read survives a save.
#[derive(Default, Serialize, Deserialize)]
struct ConfigFile {
    #[serde(rename = "clientId", default, skip_serializing_if = "String::is_empty")]
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current: Option<String>,
    #[serde(default)]
    macs: Vec<Value>,
}

impl ConfigFile {
    fn macs_of(&self) -> Vec<Config> {
        self.macs
            .iter()
            .filter_map(|v| parse(v, &self.client_id))
            .collect()
    }

    /// See [`ConfigStore::use_mac`].
    fn find(&self, name_or_key: &str) -> Result<Config> {
        let macs = self.macs_of();
        if macs.is_empty() {
            return Err(Error::NotPaired);
        }
        if let Some(m) = macs.iter().find(|m| key(m) == name_or_key) {
            return Ok(m.clone());
        }
        let named: Vec<&Config> = macs
            .iter()
            .filter(|m| {
                m.mac_name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name_or_key))
            })
            .collect();
        match named[..] {
            [one] => return Ok(one.clone()),
            [_, _, ..] => {
                let list: Vec<String> = named
                    .iter()
                    .map(|m| format!("{} ({})", name_of(m), m.host))
                    .collect();
                return Err(Error::Other(format!(
                    "Several Macs are called {name_or_key}: {}. Use the address instead.",
                    list.join(", ")
                )));
            }
            [] => {}
        }
        if let Some(m) = macs.iter().find(|m| m.host == name_or_key) {
            return Ok(m.clone());
        }
        let names: Vec<&str> = macs.iter().map(name_of).collect();
        Err(Error::Other(format!(
            "No paired Mac called {name_or_key}. Paired: {}.",
            names.join(", ")
        )))
    }
}

/// An entry as a [`Config`] with this PC's `client_id`, or None if it doesn't read.
fn parse(entry: &Value, client_id: &str) -> Option<Config> {
    let mut cfg: Config = serde_json::from_value(entry.clone()).ok()?;
    cfg.client_id = client_id.to_string();
    cfg.client_name = client_name();
    Some(cfg)
}

/// Where `cfg`'s Mac is among `macs`: the same agentId, else the same address
/// when one side has no agentId.
fn same_mac(macs: &[Option<Config>], cfg: &Config) -> Option<usize> {
    let find = |f: &dyn Fn(&Config) -> bool| macs.iter().position(|m| m.as_ref().is_some_and(f));
    find(&|m| id(m).is_some() && id(m) == id(cfg)).or_else(|| {
        find(&|m| {
            (id(m).is_none() || id(cfg).is_none()) && m.host == cfg.host && m.port == cfg.port
        })
    })
}

fn id(cfg: &Config) -> Option<&str> {
    cfg.agent_id.as_deref().filter(|s| !s.is_empty())
}

/// The Mac's name, else its host.
fn name_of(cfg: &Config) -> &str {
    cfg.mac_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.host)
}

/// A Mac's key in config.json: its `agentId`, else `"<host>:<port>"`.
pub fn key(cfg: &Config) -> String {
    match id(cfg) {
        Some(id) => id.to_string(),
        None => format!("{}:{}", cfg.host, cfg.port),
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
    /// Which kind of token `token` is; only `pc` since 0.8. An unknown value
    /// (such as an old "shared") reads as None, and the Mac then refuses the
    /// token with "isn't paired. Pair again".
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
    /// Sent as `x-iosway-client-name`; never saved. See [`client_name`].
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
    /// A fresh config, as `iosway pair` builds it before saving.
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
    /// `agentHeaders` in http.js, plus `x-iosway-protocol: {PROTOCOL}`.
    pub fn headers(&self) -> [(&'static str, String); 4] {
        [
            ("authorization", format!("Bearer {}", self.token)),
            ("x-iosway-client", self.client_id.clone()),
            ("x-iosway-client-name", self.client_name.clone()),
            (PROTOCOL_HEADER, PROTOCOL.to_string()),
        ]
    }
}

/// A new client id in Node's format: 16 random bytes, base64url without padding
/// (22 characters), like `crypto.randomBytes(16).toString('base64url')`.
pub fn new_client_id() -> String {
    // base64url can start with "-", which `iosway-host unpair <id>` would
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

    /// Writes config.json with these Mac entries, the first one current.
    fn write_macs(store: &ConfigStore, macs: Value) {
        std::fs::create_dir_all(store.dir()).unwrap();
        let current = key(&serde_json::from_value(macs[0].clone()).unwrap());
        let file = json!({ "clientId": "abc", "current": current, "macs": macs });
        std::fs::write(store.file(), serde_json::to_string_pretty(&file).unwrap()).unwrap();
    }

    fn saved(store: &ConfigStore) -> Value {
        serde_json::from_str(&std::fs::read_to_string(store.file()).unwrap()).unwrap()
    }

    fn mac(host: &str, id: Option<&str>, name: Option<&str>) -> Config {
        let mut cfg = Config::new(host, 7878, "t", "abc");
        cfg.agent_id = id.map(String::from);
        cfg.mac_name = name.map(String::from);
        cfg
    }

    #[test]
    fn round_trip_keeps_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        let entry = json!({ "host": "10.0.0.5", "port": 7979, "token": "t0k", "future": { "x": [1, 2] }, "note": "hi" });
        write_macs(&store, json!([entry]));
        let original = saved(&store);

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
        assert!(text.starts_with("{\n  \"clientId\": \"abc\",\n  \"current\": \"10.0.0.5:7979\",\n  \"macs\": [\n    {\n"));
        assert!(!text.contains("client_name"));
        assert_eq!(saved(&store), original);
    }

    #[test]
    fn the_m3_keys_round_trip_and_bad_values_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());

        // An entry without the newer keys.
        write_macs(
            &store,
            json!([{ "host": "mac", "port": 7878, "token": "t" }]),
        );
        let cfg = store.load().unwrap();
        assert_eq!(cfg.token_kind, None);
        assert_eq!((cfg.agent_id.as_deref(), cfg.wake.as_ref()), (None, None));
        store.save(&cfg).unwrap();
        let text = std::fs::read_to_string(store.file()).unwrap();
        assert!(!text.contains("agentId") && !text.contains("tokenKind") && !text.contains("wake"));

        let full = json!({
            "host": "10.0.0.5", "port": 7878, "token": "own",
            "agentId": "AGENT", "macName": "Studio", "tokenKind": "pc",
            "tokenIssuedAt": "2026-10-21T10:00:00.000Z",
            "wake": { "mac": "aa:bb:cc:dd:ee:ff", "interface": "en0", "address": "10.0.0.5", "netmask": "255.255.255.0" },
            "later": 1
        });
        write_macs(&store, json!([full]));
        let original = saved(&store);
        let cfg = store.load().unwrap();
        assert_eq!(cfg.token_kind, Some(TokenKind::Pc));
        assert_eq!(cfg.agent_id.as_deref(), Some("AGENT"));
        assert_eq!(cfg.mac_name.as_deref(), Some("Studio"));
        assert_eq!(cfg.wake.as_ref().unwrap().interface, "en0");
        store.save(&cfg).unwrap();
        assert_eq!(saved(&store), original);

        // Bad values of the new keys don't make the pairing unreadable.
        write_macs(
            &store,
            json!([{ "host": "mac", "token": "t", "tokenKind": "future", "wake": "x" }]),
        );
        let cfg = store.load().expect("still loads");
        assert_eq!((cfg.token_kind, cfg.wake), (None, None));
        // A 0.6 shared token: still loads; the Mac refuses the token, so the PC pairs again.
        let shared: Config =
            serde_json::from_str(r#"{"host":"m","token":"t","tokenKind":"shared"}"#).unwrap();
        assert_eq!(shared.token_kind, None);
    }

    #[test]
    fn missing_or_bad_config() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("nested"));
        assert!(store.load().is_none());
        assert!(store.macs().is_empty());
        assert!(matches!(store.require(), Err(Error::NotPaired)));
        std::fs::create_dir_all(store.dir()).unwrap();
        std::fs::write(store.file(), "not json").unwrap();
        assert!(store.load().is_none());
        write_macs(&store, json!([{ "host": "mac" }]));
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
            r#"{"current":"mac:7878","macs":[{"host":"mac","port":7878,"token":"t","other":true}]}"#,
        )
        .unwrap();
        let cfg = store.require().unwrap();
        assert_eq!(cfg.client_id.len(), 22);
        let saved = saved(&store);
        assert_eq!(saved["clientId"], cfg.client_id.as_str());
        assert_eq!(saved["macs"][0]["other"], true);
        assert!(saved["macs"][0].get("clientId").is_none());
        assert_eq!(store.require().unwrap().client_id, cfg.client_id);
    }

    #[test]
    fn two_macs_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        let a = mac("10.0.0.1", Some("A"), Some("Studio"));
        let b = mac("10.0.0.2", Some("B"), Some("Mini"));
        store.save(&a).unwrap();
        store.save(&b).unwrap();
        let macs = store.macs();
        assert_eq!(
            macs.iter().map(|m| m.host.as_str()).collect::<Vec<_>>(),
            ["10.0.0.1", "10.0.0.2"]
        );
        assert!(macs.iter().all(|m| m.client_id == "abc"));
        assert_eq!(store.load().unwrap().host, "10.0.0.2");
        assert_eq!(store.current_key().as_deref(), Some("B"));
        let v = saved(&store);
        assert_eq!(v["clientId"], "abc");
        assert_eq!(v["current"], "B");
        assert!(v["macs"][0].get("clientId").is_none());
    }

    #[test]
    fn save_with_known_agent_id_replaces_the_old_address() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        store
            .save(&mac("10.0.0.1", Some("A"), Some("Studio")))
            .unwrap();
        store
            .save(&mac("10.0.0.2", Some("B"), Some("Mini")))
            .unwrap();
        store
            .save(&mac("10.0.0.9", Some("A"), Some("Studio")))
            .unwrap();
        let hosts: Vec<_> = store.macs().into_iter().map(|m| m.host).collect();
        assert_eq!(hosts, ["10.0.0.9", "10.0.0.2"]);
        assert_eq!(store.current_key().as_deref(), Some("A"));
        // An entry saved by address that later learns its agentId stays one entry.
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        store.save(&mac("10.0.0.1", None, None)).unwrap();
        assert_eq!(store.current_key().as_deref(), Some("10.0.0.1:7878"));
        store
            .save(&mac("10.0.0.1", Some("A"), Some("Studio")))
            .unwrap();
        assert_eq!(store.macs().len(), 1);
        assert_eq!(store.current_key().as_deref(), Some("A"));
    }

    #[test]
    fn update_keeps_the_current_mac() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        let mut a = mac("10.0.0.1", Some("A"), Some("Studio"));
        store.save(&a).unwrap();
        store
            .save(&mac("10.0.0.2", Some("B"), Some("Mini")))
            .unwrap();
        a.token = "rotated".into();
        store.update(&a).unwrap();
        assert_eq!(store.current_key().as_deref(), Some("B"));
        assert_eq!(store.macs()[0].token, "rotated");
        assert_eq!(store.load().unwrap().token, "t");
    }

    #[test]
    fn use_mac_by_name_host_and_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        store
            .save(&mac("10.0.0.1", Some("A"), Some("Studio")))
            .unwrap();
        store
            .save(&mac("10.0.0.2", Some("B"), Some("Mini")))
            .unwrap();
        assert_eq!(store.use_mac("studio").unwrap().host, "10.0.0.1");
        assert_eq!(store.load().unwrap().host, "10.0.0.1");
        assert_eq!(
            store.use_mac("10.0.0.2").unwrap().agent_id.as_deref(),
            Some("B")
        );
        assert_eq!(store.current_key().as_deref(), Some("B"));
        assert_eq!(store.use_mac("A").unwrap().host, "10.0.0.1");
        assert_eq!(
            store.use_mac("Nope").unwrap_err().to_string(),
            "No paired Mac called Nope. Paired: Studio, Mini."
        );
        assert_eq!(store.current_key().as_deref(), Some("A"));
    }

    #[test]
    fn use_mac_ambiguous_name_lists_both() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        store
            .save(&mac("10.0.0.1", Some("A"), Some("Studio")))
            .unwrap();
        store
            .save(&mac("10.0.0.2", Some("B"), Some("Studio")))
            .unwrap();
        let e = store.use_mac("Studio").unwrap_err().to_string();
        assert_eq!(
            e,
            "Several Macs are called Studio: Studio (10.0.0.1), Studio (10.0.0.2). Use the address instead."
        );
        assert_eq!(store.current_key().as_deref(), Some("B"));
        assert_eq!(
            store.use_mac("10.0.0.1").unwrap().agent_id.as_deref(),
            Some("A")
        );
    }

    #[test]
    fn remove_current_makes_first_current() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        store.save(&mac("10.0.0.1", Some("A"), None)).unwrap();
        store.save(&mac("10.0.0.2", Some("B"), None)).unwrap();
        store.save(&mac("10.0.0.3", Some("C"), None)).unwrap();
        store.remove_mac("A").unwrap();
        assert_eq!(store.current_key().as_deref(), Some("C"));
        store.remove_mac("C").unwrap();
        assert_eq!(store.current_key().as_deref(), Some("B"));
        store.remove_mac("B").unwrap();
        assert_eq!(store.current_key(), None);
        assert!(store.load().is_none());
        assert_eq!(saved(&store)["clientId"], "abc");
    }

    #[test]
    fn old_flat_file_reads_as_no_macs_but_keeps_client_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        std::fs::write(
            store.file(),
            r#"{"host":"mac","port":7878,"token":"t","clientId":"old-id"}"#,
        )
        .unwrap();
        assert!(store.load().is_none());
        assert!(store.macs().is_empty());
        assert!(matches!(store.require(), Err(Error::NotPaired)));
        assert_eq!(store.client_id().as_deref(), Some("old-id"));
        store.save(&mac("10.0.0.1", Some("A"), None)).unwrap();
        let cfg = store.load().unwrap();
        assert_eq!(cfg.client_id, "abc");
        let v = saved(&store);
        assert!(v.get("host").is_none() && v.get("token").is_none(), "{v}");
        // Pairing keeps the old id: it saves with the id client_id() gave.
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        std::fs::write(store.file(), r#"{"host":"mac","clientId":"old-id"}"#).unwrap();
        store.save(&Config::new("10.0.0.1", 7878, "t", "")).unwrap();
        assert_eq!(store.load().unwrap().client_id, "old-id");
    }

    #[test]
    fn unknown_keys_in_an_entry_survive_save() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path());
        write_macs(
            &store,
            json!([
                { "host": "10.0.0.1", "port": 7878, "token": "t", "agentId": "A", "later": [1] },
                { "host": "10.0.0.2", "port": 7878, "token": "t", "agentId": "B", "other": "x" }
            ]),
        );
        let mut a = store.load().unwrap();
        a.token = "new".into();
        store.save(&a).unwrap();
        let v = saved(&store);
        assert_eq!(v["macs"][0]["later"], json!([1]));
        assert_eq!(v["macs"][0]["token"], "new");
        assert_eq!(v["macs"][1]["other"], "x");
    }

    #[test]
    fn load_reads_the_file_each_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = ConfigStore::at(dir.path());
        first
            .save(&mac("10.0.0.1", Some("A"), Some("Studio")))
            .unwrap();
        first
            .save(&mac("10.0.0.2", Some("B"), Some("Mini")))
            .unwrap();
        assert_eq!(first.load().unwrap().host, "10.0.0.2");
        let second = ConfigStore::at(dir.path());
        second.use_mac("Studio").unwrap();
        assert_eq!(first.load().unwrap().host, "10.0.0.1");
        assert_eq!(first.require().unwrap().host, "10.0.0.1");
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
        let store = ConfigStore::at("/x/iosway");
        assert_eq!(store.file(), Path::new("/x/iosway").join("config.json"));
        assert_eq!(store.cache_dir(), Path::new("/x/iosway").join("cache"));
    }

    #[test]
    fn normalize_like_node() {
        let n = |p: &str| normalize(Path::new(p));
        assert_eq!(n("/x//y/./z/../w"), Path::new("/x/y/w"));
        assert_eq!(n("/.."), Path::new("/"));
        assert_eq!(n("../a/../../b"), Path::new("../../b"));
        assert_eq!(n("a/.."), Path::new("."));
        if cfg!(windows) {
            // IOSWAY_CLIENT_HOME=C:/x/y: "Saved to C:\x\y\config.json", as in Node.
            let store = ConfigStore::at(n("C:/x/y/"));
            assert_eq!(store.file().to_str(), Some(r"C:\x\y\config.json"));
            assert_eq!(n(r"C:\x/..\y"), Path::new(r"C:\y"));
        }
    }

    // The only test that touches the process environment (tests run in parallel).
    #[test]
    fn from_env_uses_iosway_client_home() {
        let dir = tempfile::tempdir().unwrap();
        // Forward slashes, as a shell or a script may set it on Windows.
        let home = dir.path().to_str().unwrap().replace('\\', "/");
        std::env::set_var("IOSWAY_CLIENT_HOME", &home);
        let store = ConfigStore::from_env();
        std::env::remove_var("IOSWAY_CLIENT_HOME");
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
                ("x-iosway-client", "cid".to_string()),
                ("x-iosway-client-name", "DESKTOP-1".to_string()),
                ("x-iosway-protocol", "5".to_string()),
            ]
        );
        let name = client_name();
        assert!(!name.is_empty() && name.chars().all(|c| (' '..='~').contains(&c)));
    }
}
