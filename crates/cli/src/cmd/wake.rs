//! `simcast wake`: `wake::send` with the saved `wake` details, then
//! `wake::wait_awake` (30 s). It reads the config with `require`, not
//! `ensure_ready` (which would wake the Mac itself, with its own note).

use simcast_core::{wake, ConfigStore, Error, Result};

use crate::args;
use crate::out;

const NO_ADDRESS: &str =
    "No Wake-on-LAN address for the Mac yet. Run any simcast command once while the Mac is awake.";

const NO_ANSWER: &str = "No answer after 30 s. Wake-on-LAN needs the Mac on Ethernet with \"Wake for network access\" on.";

pub async fn run(args: Vec<String>) -> Result<i32> {
    args::parse(&args, &[], false)?;
    let cfg = ConfigStore::from_env().require()?;
    let Some(info) = cfg.wake.clone().filter(|w| !w.mac.is_empty()) else {
        return Err(Error::Other(NO_ADDRESS.into()));
    };
    wake::send(&info).await?;
    let name = cfg
        .mac_name
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| cfg.host.clone());
    println!(
        "{}",
        out::marks(format!(
            "Sent Wake-on-LAN to {name} ({}). Waiting…",
            info.mac
        ))
    );
    if wake::wait_awake(&cfg, wake::WAIT).await {
        out::ok("The Mac is awake.");
        Ok(0)
    } else {
        Err(Error::Other(NO_ANSWER.into()))
    }
}
