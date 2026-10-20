//! `devbridge sim <action> [value]` (`simCmd`).

use devbridge_core::Result;

/// Options: `-d/--device <d>`, `--bundle <id>`; positionals `action`, `value`.
/// - no action: `Error::Usage("Usage: devbridge sim <boot|shutdown|erase|show|dark|light|url|location|push|screenshot> [value]")`
/// - requires the config; `project` is the project id when inside a project (else left out)
/// - `screenshot`: `client.screenshot(device)`, saved to the absolute path of
///   `value` or `time::screenshot_name()` in the current directory; prints "✓ Saved {file}"
/// - `push` with a value: the value is a JSON file to read and send as the payload
/// - else `client.sim(SimRequest{action, value, device, bundle_id, project})`;
///   prints "✓ {action} on {device name}"
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("sim"))
}
