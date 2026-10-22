//! `devbridge doctor [--metro-port <p>]` (`doctorCmd`).

use devbridge_core::config::ConfigStore;
use devbridge_core::doctor::{self, DoctorLine, DoctorOptions, Level};
use devbridge_core::{Result, DEFAULT_METRO_PORT};

use crate::args::{self, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("metro-port")];

/// Options: `--metro-port <p>` (default 8081); no positionals.
/// Runs `devbridge_core::doctor::doctor` with the current directory, printing
/// each line as it comes with `out::ok` / `out::bad` / `out::warn` and its
/// details dim. Exits 0 whatever the checks say (decision Q3). When paired,
/// `ensure_ready` runs first, so its notes come before the lines.
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let opts = DoctorOptions {
        metro_port: super::port_arg(p.value("metro-port"), "metro-port", DEFAULT_METRO_PORT)?,
        cwd: super::cwd()?,
    };
    let store = ConfigStore::from_env();
    // The usual checks of every command (a moved Mac, the shared-token swap,
    // waking the Mac); their failures are doctor's to report.
    if store
        .load()
        .is_some_and(|c| !c.host.is_empty() && !c.token.is_empty())
    {
        let _ = super::ready(&store).await;
    }
    doctor::doctor(&store, opts, print).await?;
    Ok(0)
}

fn print(line: &DoctorLine) {
    match line.level {
        Level::Ok => out::ok(&line.text),
        Level::Bad => out::bad(&line.text),
        Level::Warn => out::warn(&line.text),
    }
    for d in &line.details {
        println!("{}", out::dim(d));
    }
}
