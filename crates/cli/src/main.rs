//! devbridge.exe: the Windows CLI, a drop-in for the Node CLI (`src/cli.js`) with
//! the same commands, flags, wording and exit codes.
//!
//! Exit codes, as Node:
//! - 0: success, `--help` / no command / an unknown command (all print the help),
//!   `-v` / `--version`, and `doctor` whatever it finds
//! - 1: any error (printed as red "âœ— {msg}" on stderr, plus the tail), a failed
//!   run, a lost session, no frames in stream-test, the Mac-only commands
//! - `run android`: the child's exit code

mod args;
mod cmd;
mod help;
mod out;
mod platform;

use std::future::Future;
use std::io::Write;

use devbridge_core::{Result, VERSION};

fn main() {
    platform::enable_vt();
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let code = match dispatch(argv) {
        Ok(code) => code,
        Err(err) => {
            out::print_error(&err);
            1
        }
    };
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    std::process::exit(code);
}

/// Runs an async command on a fresh multi-threaded runtime.
fn block_on<F: Future<Output = Result<i32>>>(f: F) -> Result<i32> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(f)
}

/// `main(argv)` of cli.js: the first word picks the command.
fn dispatch(argv: Vec<String>) -> Result<i32> {
    let mut it = argv.into_iter();
    let cmd = it.next().unwrap_or_default();
    let rest: Vec<String> = it.collect();
    match cmd.as_str() {
        "agent" | "install-agent" | "uninstall-agent" | "token" => cmd::mac::run(&cmd, &rest),
        "pair" => block_on(cmd::pair::run(rest)),
        "unpair" => block_on(cmd::unpair::run(rest)),
        "reverse" => block_on(cmd::reverse::run(rest)),
        "tunnel" => block_on(cmd::tunnel::run(rest)),
        "wake" => block_on(cmd::wake::run(rest)),
        "doctor" => block_on(cmd::doctor::run(rest)),
        "devices" => block_on(cmd::devices::run(rest)),
        "sync" => block_on(cmd::sync::run(rest)),
        "run" => block_on(cmd::run::run(rest)),
        "sim" => block_on(cmd::sim::run(rest)),
        "logs" => block_on(cmd::logs::run(rest)),
        "view" => block_on(cmd::view::run(rest)),
        "stream-test" => block_on(cmd::stream_test::run(rest)),
        "-v" | "--version" => {
            println!("{VERSION}");
            Ok(0)
        }
        _ => {
            println!("{}", help::help());
            Ok(0)
        }
    }
}
