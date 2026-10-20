//! `devbridge logs [--all] [-d <device>]` (`logsCmd`).

use devbridge_core::Result;

/// Options: `-d/--device <d>`, `--all`; no positionals. Requires the config and a
/// project (its id is sent). Holds a session (a loss prints red "\n✗ {msg}" and
/// exits 1, no hint), then streams `client.logs(…)` to stdout byte for byte until
/// the body ends or Ctrl+C.
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("logs"))
}
