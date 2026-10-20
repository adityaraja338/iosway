//! `devbridge doctor [--metro-port <p>]` (`doctorCmd`).

use devbridge_core::Result;

/// Options: `--metro-port <p>` (default 8081); no positionals.
/// Runs `devbridge_core::doctor::doctor` with the current directory, printing
/// each line as it comes with `out::ok` / `out::bad` / `out::warn` and its
/// details dim. Exits 0 whatever the checks say (decision Q3).
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("doctor"))
}
