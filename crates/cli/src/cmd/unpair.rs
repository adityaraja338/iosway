//! `iosway unpair [<name>]`: `pairing::unpair` of the current Mac, or the one
//! called `<name>` (`DELETE /pair`, then this PC forgets the Mac), and that
//! Mac's tunnel helper is stopped. Prints "Unpaired from
//! {macName}. Run iosway pair to pair again." or, when the Mac couldn't be
//! reached, "Forgot {macName} on this PC; the Mac still lists it
//! (iosway-host unpair on the Mac removes it)."

use iosway_core::pairing::{self, Unpaired};
use iosway_core::{ConfigStore, Error, Result};

use crate::args;
use crate::out;

pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, &[], true)?;
    let name = match p.positionals.as_slice() {
        [] => None,
        [name] => Some(name.as_str()),
        _ => return Err(Error::Usage("Usage: iosway unpair [<name>]".into())),
    };
    let store = ConfigStore::from_env();
    // Each Mac has its own tunnel helper; this one's stops.
    let agent_id = match name {
        Some(n) => store.find_mac(n).ok(),
        None => store.load(),
    }
    .and_then(|c| c.agent_id)
    .filter(|id| !id.is_empty());
    let done = pairing::unpair(&store, name).await?;
    if let Some(id) = agent_id {
        super::tunnel::stop_helper(&store, &id).await?;
    }
    println!("{}", message(&done));
    Ok(0)
}

fn message(u: &Unpaired) -> String {
    if u.mac_forgot {
        out::green(format!(
            "Unpaired from {}. Run iosway pair to pair again.",
            u.mac_name
        ))
    } else {
        out::yellow(format!(
            "Forgot {} on this PC; the Mac still lists it (iosway-host unpair on the Mac removes it).",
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
            "Unpaired from Studio. Run iosway pair to pair again."
        );
        u.mac_forgot = false;
        assert_eq!(
            message(&u),
            "Forgot Studio on this PC; the Mac still lists it (iosway-host unpair on the Mac removes it)."
        );
    }
}
