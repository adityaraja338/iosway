//! `devbridge tunnel` (status), `tunnel stop`, and the hidden `tunnel serve`:
//! the background helper (single instance through `tunnel.lock`, logs to
//! `tunnel.log`, reads `tunnel.json` every 500 ms, writes `tunnel-state.json`).
//! (docs/plans/m3-connect.md section 5; W5 writes it.)

use devbridge_core::{Error, Result};

pub async fn run(args: Vec<String>) -> Result<i32> {
    let _ = args;
    Err(Error::Other(
        "devbridge tunnel is not implemented yet.".into(),
    ))
}
