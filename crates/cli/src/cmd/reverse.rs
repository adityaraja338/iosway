//! `devbridge reverse <port>[:<pc-port>]`, `--list`, `--remove <port>` and
//! `--remove-all`: a port on this PC reachable as `localhost:<port>` on the
//! Mac, through the tunnel helper (`tunnel_files::add_port`). Needs a
//! protocol-2 agent. (docs/plans/m3-connect.md section 5; W5 writes it.)

use devbridge_core::{Error, Result};

pub async fn run(args: Vec<String>) -> Result<i32> {
    let _ = args;
    Err(Error::Other(
        "devbridge reverse is not implemented yet.".into(),
    ))
}
