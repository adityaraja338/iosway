//! Listing the project's files (`listFiles` in sync.js).

use std::path::Path;

use super::ignore::Ignore;
use crate::error::Result;

/// Every file under `root` that `ignore` keeps, as `/`-separated paths relative
/// to `root`, in Node's order (a stack of folders: pop one, read it, push its
/// subfolders; files in read order).
/// - a child is checked with `ignore.is_ignored(rel, name)` before anything else
/// - only `file_type()`'s is_dir / is_file count; symlinks are skipped
/// - on Windows, reparse points (junctions) are treated as libuv does; the golden
///   test decides (plan section 3, rule 6, and decision Q7)
/// - an unreadable folder is an error, as `readdir` throws
///
/// Blocking: run it in `spawn_blocking`.
pub fn list_files(root: &Path, ignore: &Ignore) -> Result<Vec<String>> {
    todo!()
}
