use std::path::PathBuf;

use serde_json::Value;

// The same pairing file the Node CLI writes: %APPDATA%\devbridge\config.json.
#[derive(Clone, Debug)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub token: String,
    pub client_id: String,
    pub client_name: String,
}

impl Config {
    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }
    pub fn ws_url(&self, path: &str) -> String {
        format!("ws://{}:{}{}", self.host, self.port, path)
    }
    pub fn headers(&self) -> [(&'static str, String); 3] {
        [
            ("authorization", format!("Bearer {}", self.token)),
            ("x-devbridge-client", self.client_id.clone()),
            ("x-devbridge-client-name", self.client_name.clone()),
        ]
    }
}

fn config_dir() -> PathBuf {
    std::env::var_os("DEVBRIDGE_CLIENT_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("devbridge")))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

// Which windows are open and on which device, for `devbridge view` to read.
pub fn windows_file() -> PathBuf {
    config_dir().join("windows.json")
}

fn new_client_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("no system random source");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn load() -> Result<Config, String> {
    let file = config_file();
    let text = std::fs::read_to_string(&file)
        .map_err(|_| "Not paired with a Mac yet. Run: devbridge pair <mac-ip> <token>".to_string())?;
    let mut json: Value = serde_json::from_str(&text).map_err(|e| format!("{} is not valid JSON: {e}", file.display()))?;
    let host = json["host"].as_str().unwrap_or_default().to_string();
    let token = json["token"].as_str().unwrap_or_default().to_string();
    if host.is_empty() || token.is_empty() {
        return Err("Not paired with a Mac yet. Run: devbridge pair <mac-ip> <token>".into());
    }
    let port = json["port"].as_u64().unwrap_or(7878) as u16;
    let client_id = match json["clientId"].as_str() {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => {
            let id = new_client_id();
            json["clientId"] = Value::String(id.clone());
            let _ = std::fs::write(&file, serde_json::to_string_pretty(&json).unwrap_or_default());
            id
        }
    };
    let client_name: String = std::env::var("COMPUTERNAME")
        .unwrap_or_else(|_| "PC".into())
        .chars()
        .filter(|c| (' '..='~').contains(c))
        .collect();
    Ok(Config { host, port, token, client_id, client_name })
}
