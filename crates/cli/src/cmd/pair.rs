//! `devbridge pair <mac-ip> <token> [--port 7878] [--force]` (`pairCmd`).

use devbridge_core::Result;

/// Options: `--port <p>`, `--force`; positionals allowed.
/// - without host and token: `Error::Usage("Usage: devbridge pair <mac-ip> <token> [--port 7878] [--force]")`
/// - port: `Number(--port || 7878)`
/// - then `devbridge_core::pairing::pair`, printing its `PairOutcome` as documented there
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("pair"))
}
