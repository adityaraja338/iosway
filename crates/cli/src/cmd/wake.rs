//! `devbridge wake`: `wake::send` with the saved `wake` details, then
//! `wake::wait_awake` (30 s). (docs/plans/m3-connect.md section 5; W5 writes it.)

use devbridge_core::{Error, Result};

pub async fn run(args: Vec<String>) -> Result<i32> {
    let _ = args;
    Err(Error::Other(
        "devbridge wake is not implemented yet.".into(),
    ))
}
