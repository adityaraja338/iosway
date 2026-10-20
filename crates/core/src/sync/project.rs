//! Finding the project and naming it the way Node does, so both clients use the
//! same folder on the Mac.

use std::path::{Path, PathBuf};

use crate::error::Result;

/// The nearest folder at or above `start` with a package.json (`findProjectRoot`).
/// `start` is used as given (callers pass `std::env::current_dir()`), made
/// absolute but not canonicalised, so the id matches Node's `path.resolve`.
/// None found: [`crate::Error::NoProject`].
pub fn find_project_root(start: &Path) -> Result<PathBuf> {
    todo!()
}

/// Node's `projectId`: `<name>-<hash>`.
/// - name: the basename's UTF-16 units, each outside `[A-Za-z0-9._-]` becomes
///   `-` (so an emoji, two units, becomes `--`), the first 60 units, "app" if empty
/// - hash: the first 8 hex chars of sha1 of the full path lowercased (JS
///   `toLowerCase` on `path.resolve(root)`, as UTF-8)
pub fn project_id(root: &Path) -> String {
    todo!()
}

/// Prebuild mode (Continuous Native Generation): ios/ is generated on the Mac.
/// True without an `ios` entry; otherwise true only if `.gitignore` (split on
/// `\r?\n`, each line trimmed) has a line `ios`, `/ios`, `ios/` or `/ios/`.
/// An unreadable .gitignore means false.
pub fn detect_cng(root: &Path) -> bool {
    todo!()
}
