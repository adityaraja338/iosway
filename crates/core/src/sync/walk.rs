//! Listing the project's files (`listFiles` in sync.js).

use std::fs::DirEntry;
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
    list_files_with(root, |rel, name| ignore.is_ignored(rel, name))
}

/// [`list_files`] with any ignore test (the golden test records what it skips).
pub fn list_files_with(
    root: &Path,
    mut ignore: impl FnMut(&str, &str) -> bool,
) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        let dir = if rel.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&rel)
        };
        for ent in std::fs::read_dir(&dir)? {
            let ent = ent?;
            let name = ent.file_name().to_string_lossy().into_owned();
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if ignore(&child, &name) {
                continue;
            }
            if is_reparse_point(&ent) {
                continue;
            }
            let ft = ent.file_type()?;
            if ft.is_dir() {
                stack.push(child);
            } else if ft.is_file() {
                files.push(child);
            }
        }
    }
    Ok(files)
}

/// Whether Node's `readdir(withFileTypes)` reports this entry as neither a file
/// nor a folder although Rust's `file_type()` might say it is one.
///
/// Decision Q7 (match Node): libuv's scandir on Windows reports every entry with
/// `FILE_ATTRIBUTE_REPARSE_POINT` as a link, whatever its reparse tag, and sync
/// only keeps files and folders. Rust's `file_type()` calls only symlinks and
/// junctions (name-surrogate tags) links, so other reparse points, such as
/// OneDrive cloud placeholders, dedup files or app execution aliases, would look
/// like plain files here. Seen on Windows 11 with Node 24: a junction
/// (`mklink /J`) and an app execution alias (tag 0x8000001B) both read as
/// `isSymbolicLink()`, neither file nor folder; a hard link is a plain file.
///
/// To sync reparse points that are files or folders instead (for OneDrive), make
/// this return false for the tags to keep; Node would then upload fewer files
/// than Rust, so change both clients together.
#[cfg(windows)]
fn is_reparse_point(ent: &DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    // On Windows a DirEntry's metadata comes from the directory listing itself
    // (no extra open, no following the link).
    ent.metadata()
        .map(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
        .unwrap_or(false)
}

/// Off Windows, `file_type()` (d_type, or lstat when unknown) already agrees
/// with Node: symlinks are neither files nor folders.
#[cfg(not(windows))]
fn is_reparse_point(_ent: &DirEntry) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walks_and_ignores() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for d in [
            "src/deep",
            "node_modules/x",
            "android",
            "src/android",
            "ios",
        ] {
            fs::create_dir_all(r.join(d)).unwrap();
        }
        for f in [
            "package.json",
            "src/a.ts",
            "src/deep/b.ts",
            "node_modules/x/i.js",
            "android/g",
            "src/android/k",
            "ios/p",
            "Thumbs.db",
            "empty",
        ] {
            fs::write(r.join(f), "x").unwrap();
        }
        fs::create_dir(r.join("emptydir")).unwrap();
        let ig = Ignore::new(true, None);
        let mut files = list_files(r, &ig).unwrap();
        files.sort();
        assert_eq!(
            files,
            [
                "empty",
                "package.json",
                "src/a.ts",
                "src/android/k",
                "src/deep/b.ts"
            ]
        );
    }

    #[test]
    fn ignore_sees_children_before_type() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir_all(r.join("a/b")).unwrap();
        fs::write(r.join("a/b/c"), "").unwrap();
        let mut seen = Vec::new();
        let files = list_files_with(r, |rel, name| {
            seen.push((rel.to_string(), name.to_string()));
            false
        })
        .unwrap();
        assert_eq!(files, ["a/b/c"]);
        assert_eq!(
            seen,
            [
                ("a".to_string(), "a".to_string()),
                ("a/b".to_string(), "b".to_string()),
                ("a/b/c".to_string(), "c".to_string())
            ]
        );
    }

    #[test]
    fn missing_root_is_an_error() {
        let t = tempfile::tempdir().unwrap();
        assert!(list_files(&t.path().join("nope"), &Ignore::new(false, None)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir(r.join("real")).unwrap();
        fs::write(r.join("real/f"), "").unwrap();
        std::os::unix::fs::symlink(r.join("real"), r.join("dirlink")).unwrap();
        std::os::unix::fs::symlink(r.join("real/f"), r.join("filelink")).unwrap();
        let files = list_files(r, &Ignore::new(false, None)).unwrap();
        assert_eq!(files, ["real/f"]);
    }

    /// App execution aliases (reparse tag 0x8000001B) are reparse points that
    /// Rust's `file_type()` calls plain files and Node calls links. Uses the
    /// aliases Windows keeps in `%LOCALAPPDATA%\Microsoft\WindowsApps`, if any.
    #[cfg(windows)]
    #[test]
    fn non_link_reparse_points_are_skipped() {
        let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| {
            std::path::PathBuf::from(d)
                .join("Microsoft")
                .join("WindowsApps")
        }) else {
            return;
        };
        let Ok(rd) = fs::read_dir(&dir) else { return };
        let alias = rd
            .flatten()
            .find(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false) && is_reparse_point(e));
        let Some(alias) = alias else {
            eprintln!("skipped: no app execution alias to look at");
            return;
        };
        let name = alias.file_name().to_string_lossy().into_owned();
        let files = list_files_with(&dir, |rel, _| rel.contains('/')).unwrap();
        assert!(!files.contains(&name), "{name} should be skipped");
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_skipped() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir(r.join("real")).unwrap();
        fs::write(r.join("real/f"), "").unwrap();
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(r.join("junc"))
            .arg(r.join("real"))
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("skipped: mklink /J failed");
            return;
        }
        let files = list_files(r, &Ignore::new(false, None)).unwrap();
        assert_eq!(files, ["real/f"]);
    }
}
