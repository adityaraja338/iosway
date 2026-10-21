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
/// details dim. Exits 0 whatever the checks say (decision Q3).
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let opts = DoctorOptions {
        metro_port: super::port_arg(p.value("metro-port"), "metro-port", DEFAULT_METRO_PORT)?,
        cwd: super::cwd()?,
    };
    doctor::doctor(&ConfigStore::from_env(), opts, print).await?;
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
