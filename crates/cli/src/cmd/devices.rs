//! `devbridge devices [--all]` (`devicesCmd`).

use devbridge_core::Result;

/// No option parsing, as in Node: `--all` anywhere in the args asks for all
/// devices (`?all=1`); anything else is ignored.
/// - none: "No simulators found."
/// - else one line each: `{name padded to the longest name}  {runtime padded to 10}  {state}  {dim udid}`,
///   where state is green "Booted " (with a trailing space) or dim "Shutdown"
///   (anything not "Booted" shows "Shutdown"). Padding counts UTF-16 units (`padEnd`).
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("devices"))
}
