//! `devbridge unpair`: `pairing::unpair` (`DELETE /pair`, then this PC forgets
//! the Mac), then the tunnel helper is stopped. Prints "Unpaired from
//! {macName}. Run devbridge pair to pair again." or, when the Mac couldn't be
//! reached, "Forgot {macName} on this PC; the Mac still lists it
//! (devbridge-agent unpair on the Mac removes it)."

use devbridge_core::pairing::{self, Unpaired};
use devbridge_core::{ConfigStore, Result};

use crate::args;
use crate::out;

pub async fn run(args: Vec<String>) -> Result<i32> {
    args::parse(&args, &[], false)?;
    let store = ConfigStore::from_env();
    let done = pairing::unpair(&store).await?;
    super::tunnel::stop_helper(&store).await?;
    println!("{}", message(&done));
    Ok(0)
}

fn message(u: &Unpaired) -> String {
    if u.mac_forgot {
        out::green(format!(
            "Unpaired from {}. Run devbridge pair to pair again.",
            u.mac_name
        ))
    } else {
        out::yellow(format!(
            "Forgot {} on this PC; the Mac still lists it (devbridge-agent unpair on the Mac removes it).",
            u.mac_name
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wording() {
        let mut u = Unpaired {
            mac_name: "Studio".into(),
            mac_forgot: true,
        };
        assert_eq!(
            message(&u),
            "Unpaired from Studio. Run devbridge pair to pair again."
        );
        u.mac_forgot = false;
        assert_eq!(
            message(&u),
            "Forgot Studio on this PC; the Mac still lists it (devbridge-agent unpair on the Mac removes it)."
        );
    }
}
