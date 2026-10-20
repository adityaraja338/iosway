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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glob {
    units: Vec<u16>,
}

impl Glob {
    pub fn new(pattern: &str) -> Glob {
        Glob {
            units: pattern.encode_utf16().collect(),
        }
    }

    /// Whether the whole of `s` matches (backtracking).
    pub fn is_match(&self, s: &str) -> bool {
        todo!()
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
        todo!()
    }

    /// The same from the file's text (None: no file). Lines: split on `\n`, then
    /// [`js_trim`] (which also removes `\r` and a BOM); skip empty and `#` lines;
    /// strip one leading and one trailing `/` for the glob.
    pub fn new(cng: bool, devbridgeignore: Option<&str>) -> Ignore {
        todo!()
    }

    /// Whether to skip `rel` (`/`-separated, relative to the root) whose last
    /// part is `name`: `IGNORE_ANYWHERE` has the name; or rel has no `/` and the
    /// root list has the name; or a rule matches.
    pub fn is_ignored(&self, rel: &str, name: &str) -> bool {
        todo!()
    }
}

/// JS `String.prototype.trim`: strips JS whitespace from both ends (Unicode
/// White_Space plus U+FEFF, the BOM, and the line terminators).
pub fn js_trim(s: &str) -> &str {
    todo!()
}
