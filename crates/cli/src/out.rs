//! Terminal output as the Node CLI prints it (`color` in src/common.js).
//!
//! Colours only when stdout is a terminal and `NO_COLOR` is unset or empty
//! (Node: `process.stdout.isTTY && !process.env.NO_COLOR`), for stdout and
//! stderr alike. On Windows, `platform::enable_vt` must run first (main does it).

use std::fmt::Display;
use std::io::IsTerminal;
use std::sync::OnceLock;

use iosway_core::Error;

/// Prints `question` (no newline), reads one line from stdin and returns it
/// trimmed; None when stdin isn't a terminal (or at EOF). For `pair`'s "Which
/// Mac? [1-n]: ", "Code: " and "Take it over? [y/N] ", shared with the `view`
/// 1/2 prompt. It blocks this thread while it waits.
pub fn prompt(question: &str) -> Option<String> {
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return None;
    }
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    match stdin.lock().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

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
        marks(s)
    }
}

/// `s` with ASCII marks in place of ✓ ✗ → … when stdout isn't a console on
/// Windows: Windows PowerShell 5.1 decodes a native command's piped output with
/// the OEM code page, so "✓" shows as "Γ£ô". `paint` (every colour) does this;
/// plain lines that may hold a mark call it themselves. `IOSWAY_UNICODE_MARKS`
/// keeps the Unicode marks, for tests only (the e2e transcripts).
pub fn marks(s: impl Display) -> String {
    static CONSOLE: OnceLock<bool> = OnceLock::new();
    let console = *CONSOLE.get_or_init(|| {
        cfg!(test)
            || std::io::stdout().is_terminal()
            || std::env::var_os("IOSWAY_UNICODE_MARKS").is_some_and(|v| !v.is_empty())
    });
    marks_for(&s.to_string(), console, cfg!(windows))
}

fn marks_for(s: &str, console: bool, windows: bool) -> String {
    if console || !windows || s.is_ascii() {
        return s.to_string();
    }
    let mut r = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '✓' => r.push('+'),
            '✗' => r.push('x'),
            '→' => r.push_str("->"),
            '…' => r.push_str("..."),
            '▸' | '›' => r.push('>'),
            '—' | '–' => r.push('-'),
            // Names from the Mac: macOS writes "Aditya’s Mac mini".
            '’' | '‘' => r.push('\''),
            '“' | '”' => r.push('"'),
            c => r.push(c),
        }
    }
    r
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
    println!("{} {}", green("✓"), marks(m));
}

/// "✗ {m}" with a red ✗, on stdout.
pub fn bad(m: impl Display) {
    println!("{} {}", red("✗"), marks(m));
}

/// "! {m}" with a yellow !, on stdout.
pub fn warn(m: impl Display) {
    println!("{} {}", yellow("!"), marks(m));
}

/// JS `x.toFixed(digits)` for the non-negative numbers the CLI prints (seconds,
/// fps): Rust's `{:.N}` except at an exact tie, which JS rounds up ("pick the
/// larger n") and Rust rounds to even: `(1.25).toFixed(1)` is "1.3", not "1.2".
pub fn to_fixed(x: f64, digits: usize) -> String {
    if x.is_finite() && x >= 0.0 {
        // Every finite double has an exact decimal form of at most 1074
        // fractional digits, so this shows whether the dropped part is exactly 5.
        let exact = format!("{x:.1100}");
        if let Some((_, frac)) = exact.split_once('.') {
            let rest = &frac[digits..];
            if rest.starts_with('5') && rest[1..].bytes().all(|b| b == b'0') {
                let scale = 10f64.powi(digits as i32);
                return format!("{:.*}", digits, ((x * scale).floor() + 1.0) / scale);
            }
        }
    }
    format!("{x:.digits$}")
}

/// JS `s.padEnd(width)`: pads with spaces to `width` UTF-16 units.
pub fn pad_end(s: &str, width: usize) -> String {
    let len = utf16_len(s);
    format!("{s}{}", " ".repeat(width.saturating_sub(len)))
}

/// JS `s.length`.
pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// An optional string in a JS template: a value the agent sent as null prints "null".
pub fn js_opt(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("null")
}

/// A command's failure, as bin/iosway.js prints it on stderr: red "✗ {message}",
/// then the agent's tail lines (plain), then with `IOSWAY_DEBUG` set, the
/// error's Debug form and its source chain. (Node always colours this line;
/// here it follows `use_color` like everything else.)
pub fn print_error(err: &Error) {
    eprintln!("{}", red(format!("✗ {err}")));
    let tail = err.tail();
    if !tail.is_empty() {
        eprintln!("{}", tail.join("\n"));
    }
    if std::env::var_os("IOSWAY_DEBUG").is_some_and(|v| !v.is_empty()) {
        eprintln!("{err:?}");
        let mut source = std::error::Error::source(err);
        while let Some(s) = source {
            eprintln!("  caused by: {s}");
            source = s.source();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_fixed_matches_js() {
        // (x).toFixed(1) in Node 24
        for (x, want) in [
            (0.0, "0.0"),
            (1.25, "1.3"),
            (0.25, "0.3"),
            (0.75, "0.8"),
            (2.5, "2.5"),
            (1.15, "1.1"),
            (1.05, "1.1"),
            (12.345, "12.3"),
            (0.04, "0.0"),
            (0.05, "0.1"),
            (59.95, "60.0"),
            (3.0, "3.0"),
        ] {
            assert_eq!(to_fixed(x, 1), want, "{x}");
        }
        assert_eq!(to_fixed(0.125, 2), "0.13");
    }

    #[test]
    fn pads_by_utf16_units() {
        assert_eq!(pad_end("ab", 4), "ab  ");
        assert_eq!(pad_end("abcde", 4), "abcde");
        // One emoji is two UTF-16 units, as JS counts it.
        assert_eq!(pad_end("😀", 3), "😀 ");
        assert_eq!(utf16_len("é😀"), 3);
        assert_eq!(js_opt(&None), "null");
    }

    #[test]
    fn ascii_marks_in_windows_pipes() {
        let s = "✓ Paired → Aadi’s “Studio”… ✗ 😀";
        assert_eq!(
            marks_for(s, false, true),
            "+ Paired -> Aadi's \"Studio\"... x 😀"
        );
        assert_eq!(marks_for(s, true, true), s);
        assert_eq!(marks_for(s, false, false), s);
    }
}
