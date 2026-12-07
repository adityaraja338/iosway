//! `iosway devices [--all]` (`devicesCmd`).

use iosway_core::config::ConfigStore;
use iosway_core::types::Device;
use iosway_core::{Client, Result};

use crate::out;

/// No option parsing, as in Node: `--all` anywhere in the args asks for all
/// devices (`?all=1`); anything else is ignored.
/// - none: "No simulators found."
/// - else one line each: `{name padded to the longest name}  {runtime padded to 10}  {state}  {dim udid}`,
///   where state is green "Booted " (with a trailing space) or dim "Shutdown"
///   (anything not "Booted" shows "Shutdown"). Padding counts UTF-16 units (`padEnd`).
pub async fn run(args: Vec<String>) -> Result<i32> {
    let cfg = super::ready(&ConfigStore::from_env()).await?;
    let all = args.iter().any(|a| a == "--all");
    let devices = Client::new(cfg).devices(all).await?;
    for line in lines(&devices) {
        println!("{line}");
    }
    Ok(0)
}

/// What `devices` prints, one string per line.
fn lines(devices: &[Device]) -> Vec<String> {
    if devices.is_empty() {
        return vec!["No simulators found.".into()];
    }
    let w = devices
        .iter()
        .map(|d| out::utf16_len(&d.name))
        .max()
        .unwrap_or(0);
    devices
        .iter()
        .map(|d| {
            let state = if d.state == "Booted" {
                out::green("Booted ")
            } else {
                out::dim("Shutdown")
            };
            format!(
                "{}  {}  {state}  {}",
                out::pad_end(&d.name, w),
                out::pad_end(&d.runtime, 10),
                out::dim(&d.udid)
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, runtime: &str, state: &str, udid: &str) -> Device {
        Device {
            udid: udid.into(),
            name: name.into(),
            state: state.into(),
            runtime: runtime.into(),
            rank: 0,
            in_use_by: None,
        }
    }

    #[test]
    fn table() {
        // Tests don't run on a terminal, so there are no colours.
        assert_eq!(lines(&[]), ["No simulators found."]);
        let got = lines(&[
            dev("iPhone 17 Pro", "iOS 26.0", "Booted", "AAA"),
            dev("iPad", "iOS 18.2", "Shutting Down", "BBB"),
            dev("😀", "watchOS 11.22", "Shutdown", "CCC"),
        ]);
        assert_eq!(
            got,
            [
                "iPhone 17 Pro  iOS 26.0    Booted   AAA",
                "iPad           iOS 18.2    Shutdown  BBB",
                "😀             watchOS 11.22  Shutdown  CCC",
            ]
        );
    }
}
