//! `devbridge unpair`: `pairing::unpair`, then "Unpaired from {macName}. Run
//! devbridge pair to pair again." or, when the Mac couldn't be reached, "Forgot
//! {macName} on this PC; the Mac still lists it (devbridge-agent unpair on the
//! Mac removes it)." (docs/plans/m3-connect.md section 5; W5 writes it.)

use devbridge_core::{Error, Result};

pub async fn run(args: Vec<String>) -> Result<i32> {
    let _ = args;
    Err(Error::Other(
        "devbridge unpair is not implemented yet.".into(),
    ))
}
