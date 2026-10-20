//! Finding the project and naming it the way Node does, so both clients use the
//! same folder on the Mac.

use std::path::{Component, Path, PathBuf};

use sha1::{Digest, Sha1};

use super::ignore::js_trim;
use crate::error::{Error, Result};

/// The nearest folder at or above `start` with a package.json (`findProjectRoot`).
/// `start` is used as given (callers pass `std::env::current_dir()`), made
/// absolute but not canonicalised, so the id matches Node's `path.resolve`.
/// None found: [`crate::Error::NoProject`].
pub fn find_project_root(start: &Path) -> Result<PathBuf> {
    let mut dir = resolve(start)?;
    loop {
        if dir.join("package.json").exists() {
            return Ok(dir);
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => return Err(Error::NoProject),
        }
    }
}

/// Node's `path.resolve(p)`: absolute, with `.` and `..` folded lexically and
/// no trailing separator. Symlinks are not followed (no canonicalising).
fn resolve(p: &Path) -> Result<PathBuf> {
    let abs = std::path::absolute(p)?;
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir => {
                // `..` at the root stays at the root, as in Node.
                if out.file_name().is_some() {
                    out.pop();
                }
            }
        }
    }
    Ok(out)
}

/// Node's `projectId`: `<name>-<hash>`.
/// - name: the basename's UTF-16 units, each outside `[A-Za-z0-9._-]` becomes
///   `-` (so an emoji, two units, becomes `--`), the first 60 units, "app" if empty
/// - hash: the first 8 hex chars of sha1 of the full path lowercased (JS
///   `toLowerCase` on `path.resolve(root)`, as UTF-8)
pub fn project_id(root: &Path) -> String {
    let base = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Every kept unit is ASCII and everything else becomes `-`, so the name is
    // ASCII and one char per UTF-16 unit.
    let mut name: String = base
        .encode_utf16()
        .take(60)
        .map(|u| match u {
            0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 0x2e | 0x5f | 0x2d => u as u8 as char,
            _ => '-',
        })
        .collect();
    if name.is_empty() {
        name = "app".to_string();
    }
    let full = resolve(root).unwrap_or_else(|_| root.to_path_buf());
    let lower = full.to_string_lossy().to_lowercase();
    let hash = hex(&Sha1::digest(lower.as_bytes()));
    format!("{name}-{}", &hash[..8])
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Prebuild mode (Continuous Native Generation): ios/ is generated on the Mac.
/// True without an `ios` entry; otherwise true only if `.gitignore` (split on
/// `\r?\n`, each line trimmed) has a line `ios`, `/ios`, `ios/` or `/ios/`.
/// An unreadable .gitignore means false.
pub fn detect_cng(root: &Path) -> bool {
    if !root.join("ios").exists() {
        return true;
    }
    match std::fs::read(root.join(".gitignore")) {
        Ok(bytes) => String::from_utf8_lossy(&bytes)
            .split('\n')
            .map(js_trim)
            .any(|l| matches!(l, "ios" | "/ios" | "ios/" | "/ios/")),
        Err(_) => false,
    }
}

/// The OneDrive folder that holds `root`, if any: `%OneDrive%`,
/// `%OneDriveConsumer%` or `%OneDriveCommercial%`. Files there can be cloud
/// placeholders (reparse points), which sync skips as Node does, so the CLI
/// warns about it.
pub fn onedrive_root(root: &Path) -> Option<PathBuf> {
    onedrive_root_in(root, |k| std::env::var_os(k))
}

/// The warning printed (in yellow) before a sync when [`onedrive_root`] finds
/// the project inside OneDrive; `{root}` is that OneDrive folder. Shared by the
/// CLI and the GUI. Fill it in with [`onedrive_warning`].
pub const ONEDRIVE_WARNING: &str = "! This project is inside OneDrive ({root}). Files that are online-only there are skipped. Right-click the project folder → Always keep on this device, or move it out of OneDrive.";

/// [`ONEDRIVE_WARNING`] for the OneDrive folder `onedrive`.
pub fn onedrive_warning(onedrive: &Path) -> String {
    ONEDRIVE_WARNING.replace("{root}", &onedrive.display().to_string())
}

pub(crate) fn onedrive_root_in(
    root: &Path,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let root = resolve(root).ok()?;
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(|k| env(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .find(|od| is_within(&root, od))
}

/// Whether `path` is `dir` or under it, component by component (ignoring case on
/// Windows, where paths are case-insensitive).
fn is_within(path: &Path, dir: &Path) -> bool {
    let norm = |c: Component| {
        let s = c.as_os_str().to_string_lossy().into_owned();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    let dir: Vec<String> = dir.components().map(norm).collect();
    let path: Vec<String> = path.components().map(norm).collect();
    !dir.is_empty() && path.len() >= dir.len() && path[..dir.len()] == dir[..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sha8(s: &str) -> String {
        hex(&Sha1::digest(s.as_bytes()))[..8].to_string()
    }

    #[test]
    fn id_name_rules() {
        let base = std::env::temp_dir();
        let id = |name: &str| project_id(&base.join(name));
        let tail = |name: &str| {
            let p = base.join(name);
            sha8(&p.to_string_lossy().to_lowercase())
        };
        assert_eq!(id("my app"), format!("my-app-{}", tail("my app")));
        assert_eq!(id("a.b_c-d"), format!("a.b_c-d-{}", tail("a.b_c-d")));
        assert_eq!(id("Café"), format!("Caf--{}", tail("Café")));
        // An emoji is two UTF-16 units, so two dashes.
        assert_eq!(id("😀proj"), format!("--proj-{}", tail("😀proj")));
        let long = "x".repeat(70);
        assert_eq!(id(&long), format!("{}-{}", "x".repeat(60), tail(&long)));
        // The cut is on UTF-16 units: 59 x's then an emoji keeps one of its dashes.
        let cut = format!("{}😀", "x".repeat(59));
        assert_eq!(id(&cut), format!("{}--{}", "x".repeat(59), tail(&cut)));
    }

    #[test]
    fn id_of_a_root_folder_is_app() {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        let id = project_id(Path::new(root));
        assert!(id.starts_with("app-"), "{id}");
    }

    #[test]
    fn id_hash_lowercases_like_js() {
        let base = resolve(&std::env::temp_dir()).unwrap();
        let p = base.join("ÀΣΑΣ İ");
        // JS: "ÀΣΑΣ İ".toLowerCase() === "àσας i̇" (final sigma, dotted I).
        let expect = sha8(&format!(
            "{}{}àσας i\u{307}",
            base.to_string_lossy().to_lowercase(),
            std::path::MAIN_SEPARATOR
        ));
        assert!(project_id(&p).ends_with(&expect));
    }

    #[test]
    fn root_search_and_resolve() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("proj");
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join("package.json"), "{}").unwrap();
        assert_eq!(find_project_root(&root.join("src/deep")).unwrap(), root);
        assert_eq!(
            find_project_root(&root.join("src/./deep/../deep")).unwrap(),
            root
        );
        assert_eq!(find_project_root(&root).unwrap(), root);
    }

    #[test]
    fn no_project() {
        // A folder with no package.json above it is hard to guarantee; the
        // filesystem root itself usually has none.
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        if !Path::new(root).join("package.json").exists() {
            assert!(matches!(
                find_project_root(Path::new(root)),
                Err(Error::NoProject)
            ));
        }
    }

    #[test]
    fn cng() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        assert!(detect_cng(r));
        fs::create_dir(r.join("ios")).unwrap();
        assert!(!detect_cng(r));
        fs::write(r.join(".gitignore"), "node_modules\r\n  /ios/ \r\n").unwrap();
        assert!(detect_cng(r));
        fs::write(r.join(".gitignore"), "\u{feff}ios\n").unwrap();
        assert!(detect_cng(r));
        fs::write(r.join(".gitignore"), "ios/*\nios.txt\n").unwrap();
        assert!(!detect_cng(r));
    }

    #[test]
    fn onedrive() {
        let base = std::env::temp_dir().join("OneDrive - Org");
        let env = |k: &str| (k == "OneDriveCommercial").then(|| base.clone().into_os_string());
        assert_eq!(
            onedrive_root_in(&base.join("proj"), env),
            Some(base.clone())
        );
        assert_eq!(onedrive_root_in(&base, env), Some(base.clone()));
        let sibling = std::env::temp_dir().join("OneDrive - Org2").join("p");
        assert_eq!(onedrive_root_in(&sibling, env), None);
        assert_eq!(onedrive_root_in(&base, |_| None), None);
        assert_eq!(
            onedrive_root_in(&base, |_| Some(std::ffi::OsString::new())),
            None
        );
        if cfg!(windows) {
            let upper = PathBuf::from(base.to_string_lossy().to_uppercase()).join("x");
            assert_eq!(onedrive_root_in(&upper, env), Some(base.clone()));
        }
        assert_eq!(
            onedrive_warning(Path::new("D:/OneDrive")),
            "! This project is inside OneDrive (D:/OneDrive). Files that are online-only there are skipped. Right-click the project folder → Always keep on this device, or move it out of OneDrive."
        );
    }
}
