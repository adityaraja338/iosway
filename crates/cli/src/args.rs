//! Option parsing that mirrors Node's `util.parseArgs` in strict mode, on top of
//! lexopt, with Node's error messages word for word (checked with Node 24):
//! - `--opt v`, `--opt=v`, `-o v`, `-ov`, short groups `-vd x`; the last value wins
//! - `--` ends the options; everything after it is positional
//! - errors are `Error::Usage`, printed as "✗ {msg}" with exit 1
//!
//! Known difference: `-d=foo` gives "foo" here (lexopt) and "=foo" in Node.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;

use devbridge_core::Error;
use lexopt::Arg;

/// Whether an option takes a value (Node's `type: 'string'`) or not (`'boolean'`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Flag,
    Value,
}

/// One option of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opt {
    pub long: &'static str,
    pub short: Option<char>,
    pub kind: Kind,
}

/// `--long` without a value.
pub const fn flag(long: &'static str) -> Opt {
    Opt {
        long,
        short: None,
        kind: Kind::Flag,
    }
}

/// `--long <value>`.
pub const fn value(long: &'static str) -> Opt {
    Opt {
        long,
        short: None,
        kind: Kind::Value,
    }
}

impl Opt {
    /// The same option with a short form (`-d`).
    pub const fn short(self, c: char) -> Opt {
        Opt {
            short: Some(c),
            ..self
        }
    }

    /// Node's name for it in "argument missing": "-d, --device <value>" or "--port <value>".
    fn usage(&self) -> String {
        match self.short {
            Some(c) => format!("-{c}, --{} <value>", self.long),
            None => format!("--{} <value>", self.long),
        }
    }
}

/// What [`parse`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    values: HashMap<&'static str, String>,
    flags: HashSet<&'static str>,
    pub positionals: Vec<String>,
}

impl Parsed {
    /// Whether the flag `long` was given.
    pub fn flag(&self, long: &str) -> bool {
        self.flags.contains(long)
    }

    /// The value of `long`, if given.
    pub fn value(&self, long: &str) -> Option<&str> {
        self.values.get(long).map(String::as_str)
    }
}

pub fn usage(msg: String) -> Error {
    Error::Usage(msg)
}

fn lossy(s: OsString) -> String {
    s.to_string_lossy().into_owned()
}

/// Node's `isOptionLikeValue`: longer than one character and starting with '-'.
fn option_like(s: &str) -> bool {
    s.len() > 1 && s.starts_with('-')
}

/// Parses `args` (the words after the command) against `spec`, like
/// `parseArgs({ args, options, allowPositionals, strict: true })`.
pub fn parse(args: &[String], spec: &[Opt], allow_positionals: bool) -> Result<Parsed, Error> {
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    let mut out = Parsed::default();
    loop {
        let arg = match parser.next() {
            Ok(Some(arg)) => arg,
            Ok(None) => break,
            Err(e) => return Err(usage(e.to_string())),
        };
        let (opt, raw) = match arg {
            Arg::Value(v) => {
                let v = lossy(v);
                if !allow_positionals {
                    return Err(usage(format!("Unexpected argument '{v}'. This command does not take positional arguments")));
                }
                out.positionals.push(v);
                continue;
            }
            Arg::Long(name) => {
                let raw = format!("--{name}");
                (spec.iter().find(|o| o.long == name), raw)
            }
            Arg::Short(c) => {
                let raw = format!("-{c}");
                (spec.iter().find(|o| o.short == Some(c)), raw)
            }
        };
        let Some(opt) = opt else {
            let hint = if allow_positionals {
                format!(". To specify a positional argument starting with a '-', place it at the end of the command after '--', as in '-- \"{raw}\"")
            } else {
                String::new()
            };
            return Err(usage(format!("Unknown option '{raw}'{hint}")));
        };
        match opt.kind {
            Kind::Flag => {
                // Only `--flag=x` has a value; after a short flag, lexopt's
                // optional_value would take the rest of the group (`-vd`).
                if raw.starts_with("--") && parser.optional_value().is_some() {
                    return Err(usage(format!(
                        "Option '--{}' does not take an argument",
                        opt.long
                    )));
                }
                out.flags.insert(opt.long);
            }
            Kind::Value => {
                let v = match parser.optional_value() {
                    Some(v) => lossy(v),
                    None => {
                        let next = parser.raw_args().map_err(|e| usage(e.to_string()))?.next();
                        match next.map(lossy) {
                            None => {
                                return Err(usage(format!(
                                    "Option '{}' argument missing",
                                    opt.usage()
                                )))
                            }
                            Some(v) if option_like(&v) => {
                                // Node offers the short form only when that's what was typed.
                                let alt = match opt.short {
                                    Some(c) if !raw.starts_with("--") => format!(" or '-{c}-XYZ'"),
                                    _ => String::new(),
                                };
                                return Err(usage(format!(
                                    "Option '{raw}' argument is ambiguous.\nDid you forget to specify the option argument for '{raw}'?\nTo specify an option argument starting with a dash use '--{}=-XYZ'{alt}.",
                                    opt.long
                                )));
                            }
                            Some(v) => v,
                        }
                    }
                };
                out.values.insert(opt.long, v);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &[Opt] = &[
        value("device").short('d'),
        flag("rebuild"),
        flag("verbose").short('v'),
        value("port"),
    ];

    fn ok(args: &[&str], pos: bool) -> Parsed {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse(&args, SPEC, pos).unwrap()
    }

    fn err(args: &[&str], pos: bool) -> String {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse(&args, SPEC, pos).unwrap_err().to_string()
    }

    #[test]
    fn values_and_flags() {
        let p = ok(&["ios", "--device", "iPhone 17", "--rebuild", "-v"], true);
        assert_eq!(p.positionals, ["ios"]);
        assert_eq!(p.value("device"), Some("iPhone 17"));
        assert!(p.flag("rebuild") && p.flag("verbose"));
        assert_eq!(ok(&["-dfoo"], false).value("device"), Some("foo"));
        assert_eq!(ok(&["-vd", "x"], false).value("device"), Some("x"));
        assert_eq!(ok(&["--device=--x"], false).value("device"), Some("--x"));
        assert_eq!(ok(&["--device", "-"], false).value("device"), Some("-"));
        assert_eq!(
            ok(&["-d", "a", "-d", "b"], false).value("device"),
            Some("b")
        );
        assert_eq!(ok(&["--", "--x"], true).positionals, ["--x"]);
        assert_eq!(ok(&["-"], true).positionals, ["-"]);
        assert!(!ok(&[], false).flag("rebuild"));
    }

    // The messages are Node 24's, from running parseArgs with the same spec.
    #[test]
    fn node_messages() {
        assert_eq!(
            err(&["--x"], true),
            "Unknown option '--x'. To specify a positional argument starting with a '-', place it at the end of the command after '--', as in '-- \"--x\""
        );
        assert_eq!(err(&["--x"], false), "Unknown option '--x'");
        assert_eq!(err(&["-x"], false), "Unknown option '-x'");
        assert_eq!(err(&["-vx"], false), "Unknown option '-x'");
        assert_eq!(
            err(&["-v", "-d"], false),
            "Option '-d, --device <value>' argument missing"
        );
        assert_eq!(
            err(&["--device"], false),
            "Option '-d, --device <value>' argument missing"
        );
        assert_eq!(
            err(&["--port"], false),
            "Option '--port <value>' argument missing"
        );
        assert_eq!(
            err(&["--device", "--rebuild"], true),
            "Option '--device' argument is ambiguous.\nDid you forget to specify the option argument for '--device'?\nTo specify an option argument starting with a dash use '--device=-XYZ'."
        );
        assert_eq!(
            err(&["-d", "-v"], false),
            "Option '-d' argument is ambiguous.\nDid you forget to specify the option argument for '-d'?\nTo specify an option argument starting with a dash use '--device=-XYZ' or '-d-XYZ'."
        );
        assert_eq!(
            err(&["--port", "-1"], false),
            "Option '--port' argument is ambiguous.\nDid you forget to specify the option argument for '--port'?\nTo specify an option argument starting with a dash use '--port=-XYZ'."
        );
        assert_eq!(
            err(&["--rebuild=1"], false),
            "Option '--rebuild' does not take an argument"
        );
        assert_eq!(
            err(&["pos"], false),
            "Unexpected argument 'pos'. This command does not take positional arguments"
        );
        assert_eq!(
            err(&["--", "--x"], false),
            "Unexpected argument '--x'. This command does not take positional arguments"
        );
    }
}
