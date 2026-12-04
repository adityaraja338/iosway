//! iosway: the client CLI on Windows, macOS and Linux.
//!
//! Exit codes:
//! - 0: success, `--help` / no command outside a project or a terminal (both
//!   print the help), the session (`iosway` alone), `-v` / `--version`, and
//!   `doctor` whatever it finds
//! - 1: any error (printed as red "✗ {msg}" on stderr, plus the tail), an
//!   unknown command, a failed run, a lost session, no frames in stream-test
//! - `run android`: the child's exit code

mod args;
mod cmd;
mod help;
mod mcp;
mod out;
mod platform;

use std::future::Future;
use std::io::Write;

use iosway_core::{Result, VERSION};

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

/// `iosway` alone opens the key-driven session when a person is at a
/// terminal inside a project; otherwise it prints the help, as before.
fn wants_session() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::current_dir().is_ok_and(|d| iosway_core::sync::find_project_root(&d).is_ok())
}

/// `main(argv)` of cli.js: the first word picks the command.
fn dispatch(argv: Vec<String>) -> Result<i32> {
    if argv.is_empty() && wants_session() {
        return block_on(cmd::session::run());
    }
    let mut it = argv.into_iter();
    let cmd = it.next().unwrap_or_default();
    let rest: Vec<String> = it.collect();
    match cmd.as_str() {
        "pair" => block_on(cmd::pair::run(rest)),
        "unpair" => block_on(cmd::unpair::run(rest)),
        "macs" => block_on(cmd::macs::run(rest)),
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
        "mcp" => block_on(mcp::run(rest)),
        "stream-test" => block_on(cmd::stream_test::run(rest)),
        "-v" | "--version" => {
            println!("{VERSION}");
            Ok(0)
        }
        "" | "help" | "-h" | "--help" => {
            println!("{}", out::marks(help::help()));
            Ok(0)
        }
        other => Err(args::usage(format!(
            "Unknown command '{other}'. Run iosway --help for the list."
        ))),
    }
}
