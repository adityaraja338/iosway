//! Terminal output as the Node CLI prints it (`color` in src/common.js).
//!
//! Colours only when stdout is a terminal and `NO_COLOR` is unset or empty
//! (Node: `process.stdout.isTTY && !process.env.NO_COLOR`), for stdout and
//! stderr alike. On Windows, `platform::enable_vt` must run first (main does it).

use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

use devbridge_core::Error;

/// Whether to colour, decided once.
pub fn use_color() -> bool {
    static USE: OnceLock<bool> = OnceLock::new();
    *USE.get_or_init(|| {
        std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
    })
}

fn paint(code: &str, s: impl Display) -> String {
    if use_color() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

pub fn bold(s: impl Display) -> String {
    paint("1", s)
}
pub fn dim(s: impl Display) -> String {
    paint("2", s)
}
pub fn red(s: impl Display) -> String {
    paint("31", s)
}
pub fn green(s: impl Display) -> String {
    paint("32", s)
}
pub fn yellow(s: impl Display) -> String {
    paint("33", s)
}
pub fn cyan(s: impl Display) -> String {
    paint("36", s)
}

/// "✓ {m}" with a green ✓, on stdout.
pub fn ok(m: impl Display) {
    println!("{} {m}", green("✓"));
}

/// "✗ {m}" with a red ✗, on stdout.
pub fn bad(m: impl Display) {
    println!("{} {m}", red("✗"));
}

/// "! {m}" with a yellow !, on stdout.
pub fn warn(m: impl Display) {
    println!("{} {m}", yellow("!"));
}

/// A command's failure, as bin/devbridge.js prints it on stderr: red "✗ {message}",
/// then the agent's tail lines (plain), then with `DEVBRIDGE_DEBUG` set, the
/// error's Debug form and its source chain. (Node always colours this line;
/// here it follows `use_color` like everything else.)
pub fn print_error(err: &Error) {
    eprintln!("{}", red(format!("✗ {err}")));
    let tail = err.tail();
    if !tail.is_empty() {
        eprintln!("{}", tail.join("\n"));
    }
    if std::env::var_os("DEVBRIDGE_DEBUG").is_some_and(|v| !v.is_empty()) {
        eprintln!("{err:?}");
        let mut source = std::error::Error::source(err);
        while let Some(s) = source {
            eprintln!("  caused by: {s}");
            source = s.source();
        }
    }
}
