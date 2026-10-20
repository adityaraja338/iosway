//! What sync leaves out (`makeIgnore` in sync.js, the lists in common.js).
//! No regex crate: [`Glob`] is a hand-written matcher.

use std::collections::BTreeSet;
use std::path::Path;

use crate::error::Result;

/// Never synced, at any depth (by name, case-sensitive). Same as common.js.
pub const IGNORE_ANYWHERE: &[&str] = &[
    "node_modules",
    ".git",
    ".expo",
    ".devbridge",
    ".turbo",
    ".next",
    "coverage",
    "Pods",
    ".DS_Store",
    "Thumbs.db",
    ".gradle",
    ".idea",
];

/// Never synced at the project root (no `/` in the rel path). `ios` is added in
/// prebuild mode.
pub const IGNORE_AT_ROOT: &[&str] = &["android", "dist", "web-build"];

/// A `.devbridgeignore` glob (`globToRegExp` in common.js), matched over UTF-16
/// units and anchored at both ends: `**` any run, `*` any run without `/`, `?`
/// one unit that isn't `/`, everything else literal (case-sensitive).
///
/// Two details of the JS regex are kept on purpose:
/// - `**` becomes `.*`, and `.` (no `s` flag) doesn't match the line terminators
///   `\n`, `\r`, U+2028 and U+2029; `*` and `?` (`[^/]`) do match them.
/// - `globToRegExp` swaps `**` for U+0000 before the other rules and back to `.*`
///   after, so a literal U+0000 in the glob also means `**`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glob {
    units: Vec<u16>,
}

/// One step of a compiled glob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok {
    /// One unit, exactly.
    Lit(u16),
    /// `?`: one unit that isn't `/`.
    One,
    /// `*`: any run of units without `/`.
    Star,
    /// `**`: any run of units without line terminators.
    Any,
}

const SLASH: u16 = b'/' as u16;

fn is_line_terminator(u: u16) -> bool {
    matches!(u, 0x0a | 0x0d | 0x2028 | 0x2029)
}

impl Glob {
    pub fn new(pattern: &str) -> Glob {
        Glob {
            units: pattern.encode_utf16().collect(),
        }
    }

    /// The tokens, in the order `globToRegExp` rewrites them: `**` pairs left
    /// to right first, then single `*`, then `?`.
    fn tokens(&self) -> Vec<Tok> {
        let star = b'*' as u16;
        let mut out = Vec::with_capacity(self.units.len());
        let mut i = 0;
        while i < self.units.len() {
            let u = self.units[i];
            if u == star && self.units.get(i + 1) == Some(&star) {
                out.push(Tok::Any);
                i += 2;
                continue;
            }
            out.push(match u {
                0 => Tok::Any,
                _ if u == star => Tok::Star,
                _ if u == b'?' as u16 => Tok::One,
                _ => Tok::Lit(u),
            });
            i += 1;
        }
        out
    }

    /// Whether the whole of `s` matches. This explores every way the regex
    /// could backtrack, but as a table of (token, position) states, so it gives
    /// the same answer as the JS regex without its exponential worst case.
    pub fn is_match(&self, s: &str) -> bool {
        let toks = self.tokens();
        let text: Vec<u16> = s.encode_utf16().collect();
        // reach[j]: tokens[..j] can match text[..i] for the current i.
        let mut reach = vec![false; toks.len() + 1];
        reach[0] = true;
        close_stars(&toks, &mut reach);
        for &u in &text {
            let mut next = vec![false; toks.len() + 1];
            for (j, t) in toks.iter().enumerate() {
                if !reach[j] {
                    continue;
                }
                match *t {
                    Tok::Lit(c) if c == u => next[j + 1] = true,
                    Tok::One if u != SLASH => next[j + 1] = true,
                    // A run token stays on itself after eating a unit.
                    Tok::Star if u != SLASH => next[j] = true,
                    Tok::Any if !is_line_terminator(u) => next[j] = true,
                    _ => {}
                }
            }
            close_stars(&toks, &mut next);
            if !next.iter().any(|&b| b) {
                return false;
            }
            reach = next;
        }
        reach[toks.len()]
    }
}

/// A run token can also match nothing: carry each reachable state past it.
fn close_stars(toks: &[Tok], reach: &mut [bool]) {
    for j in 0..toks.len() {
        if reach[j] && matches!(toks[j], Tok::Star | Tok::Any) {
            reach[j + 1] = true;
        }
    }
}

/// One `.devbridgeignore` rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub glob: Glob,
    /// The line started with `/` or the glob has a `/`: match the rel path only.
    /// Otherwise the rel path or the name.
    pub anchored: bool,
}

/// The ignore rules for one sync.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ignore {
    at_root: BTreeSet<String>,
    rules: Vec<Rule>,
}

impl Ignore {
    /// The rules for `root`: the built-in lists (plus `ios` at the root when
    /// `cng`) and `<root>/.devbridgeignore` if it exists (read as lossy UTF-8).
    pub fn load(root: &Path, cng: bool) -> Result<Ignore> {
        let file = root.join(".devbridgeignore");
        // Node: existsSync, then readFileSync, which throws on e.g. a folder.
        let text = if file.exists() {
            Some(String::from_utf8_lossy(&std::fs::read(&file)?).into_owned())
        } else {
            None
        };
        Ok(Ignore::new(cng, text.as_deref()))
    }

    /// The same from the file's text (None: no file). Lines: split on `\n`, then
    /// [`js_trim`] (which also removes `\r` and a BOM); skip empty and `#` lines;
    /// strip one leading and one trailing `/` for the glob.
    pub fn new(cng: bool, devbridgeignore: Option<&str>) -> Ignore {
        let mut at_root: BTreeSet<String> = IGNORE_AT_ROOT.iter().map(|s| s.to_string()).collect();
        if cng {
            at_root.insert("ios".to_string());
        }
        let mut rules = Vec::new();
        for raw in devbridgeignore.unwrap_or("").split('\n') {
            let line = js_trim(raw);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let glob = line.strip_prefix('/').unwrap_or(line);
            let glob = glob.strip_suffix('/').unwrap_or(glob);
            rules.push(Rule {
                glob: Glob::new(glob),
                anchored: line.starts_with('/') || glob.contains('/'),
            });
        }
        Ignore { at_root, rules }
    }

    /// Whether to skip `rel` (`/`-separated, relative to the root) whose last
    /// part is `name`: `IGNORE_ANYWHERE` has the name; or rel has no `/` and the
    /// root list has the name; or a rule matches.
    pub fn is_ignored(&self, rel: &str, name: &str) -> bool {
        if IGNORE_ANYWHERE.contains(&name) {
            return true;
        }
        if !rel.contains('/') && self.at_root.contains(name) {
            return true;
        }
        self.rules
            .iter()
            .any(|r| r.glob.is_match(rel) || (!r.anchored && r.glob.is_match(name)))
    }
}

/// JS whitespace for `trim`: WhiteSpace (TAB, VT, FF, SP, NBSP, ZWNBSP/BOM and
/// the Zs category) and LineTerminator (LF, CR, LS, PS). Not U+0085 or U+180E,
/// which Rust's `char::is_whitespace` differs on.
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// JS `String.prototype.trim`: strips JS whitespace from both ends (Unicode
/// White_Space plus U+FEFF, the BOM, and the line terminators).
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(g: &str, s: &str) -> bool {
        Glob::new(g).is_match(s)
    }

    #[test]
    fn glob_basics() {
        assert!(m("*.log", "a.log"));
        assert!(!m("*.log", "dir/a.log"));
        assert!(m("**/*.log", "dir/a.log"));
        assert!(!m("**/*.log", "a.log"));
        assert!(m("**.log", "a/b.log"));
        assert!(m("?.txt", "a.txt"));
        assert!(!m("?.txt", "ab.txt"));
        assert!(!m("?", "/"));
        assert!(m("a+b(1).txt", "a+b(1).txt"));
        assert!(m("[x].md", "[x].md"));
        assert!(!m("[x].md", "x.md"));
        assert!(m("{a,b}", "{a,b}"));
        assert!(!m("{a,b}", "a"));
        assert!(m("a.b", "a.b"));
        assert!(!m("a.b", "axb"));
        assert!(m("^$|\\", "^$|\\"));
        assert!(m("", ""));
        assert!(!m("", "a"));
        assert!(m("***", "a/b"));
        assert!(m("a*b*c", "aXbYbZc"));
        assert!(!m("a*b*c", "aXb/c"));
        assert!(m("Café*", "Café.txt"));
        assert!(!m("cafe", "Cafe"));
    }

    #[test]
    fn glob_utf16_units() {
        // An emoji is two units: `?` takes one, `??` takes it whole.
        assert!(!m("?", "😀"));
        assert!(m("??", "😀"));
        assert!(m("?*", "😀"));
    }

    #[test]
    fn glob_line_terminators() {
        assert!(!m("**", "a\nb"));
        assert!(m("*", "a\nb"));
        assert!(m("a?b", "a\u{2028}b"));
        assert!(!m("a**b", "a\u{2029}b"));
        // A literal NUL means `**`.
        assert!(m("a\0", "a/b/c"));
    }

    #[test]
    fn glob_no_blowup() {
        let g = "*a*a*a*a*a*a*a*a*a*a*a*a*b";
        assert!(!m(g, &"a".repeat(200)));
    }

    #[test]
    fn trim_like_js() {
        assert_eq!(js_trim("\u{feff} a \r"), "a");
        assert_eq!(js_trim("\u{3000}\u{2028}x\u{a0}"), "x");
        assert_eq!(js_trim("\u{85}x\u{180e}"), "\u{85}x\u{180e}");
        assert_eq!(js_trim("   "), "");
    }

    #[test]
    fn ignore_rules() {
        let text = "\u{feff}# comment\r\n\r\n/anchored\r\nbuild/\r\n**/*.log\r\n?.txt\r\nsub/x.md\r\n  #not-a-comment-after-trim\r\n/\r\n";
        let ig = Ignore::new(true, Some(text));
        // Built-ins.
        assert!(ig.is_ignored("node_modules", "node_modules"));
        assert!(ig.is_ignored("a/b/node_modules", "node_modules"));
        assert!(ig.is_ignored("android", "android"));
        assert!(!ig.is_ignored("src/android", "android"));
        assert!(ig.is_ignored("ios", "ios"));
        assert!(!ig.is_ignored("src/ios", "ios"));
        assert!(!ig.is_ignored("Node_modules", "Node_modules"));
        // Rules.
        assert!(ig.is_ignored("anchored", "anchored"));
        assert!(!ig.is_ignored("src/anchored", "anchored"));
        assert!(ig.is_ignored("build", "build"));
        assert!(ig.is_ignored("src/build", "build"));
        assert!(ig.is_ignored("src/a.log", "a.log"));
        // `**/*.log` has a `/`, so it's anchored and a root a.log is kept.
        assert!(!ig.is_ignored("a.log", "a.log"));
        assert!(ig.is_ignored("deep/b.txt", "b.txt"));
        assert!(ig.is_ignored("sub/x.md", "x.md"));
        assert!(!ig.is_ignored("other/sub/x.md", "x.md"));
        // "#not..." after trim starts with '#', so it's a comment.
        assert!(!ig.is_ignored("#not-a-comment-after-trim", "#not-a-comment-after-trim"));
        let plain = Ignore::new(false, None);
        assert!(!plain.is_ignored("ios", "ios"));
        assert!(!plain.is_ignored("anchored", "anchored"));
    }
}
