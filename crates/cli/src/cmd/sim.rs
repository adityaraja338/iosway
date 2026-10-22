//! `devbridge sim <action> [value]` (`simCmd`).

use std::path::{Path, PathBuf};

use devbridge_core::config::ConfigStore;
use devbridge_core::sync::{find_project_root, project_id};
use devbridge_core::time::screenshot_name;
use devbridge_core::types::SimRequest;
use devbridge_core::{Client, Error, Result};
use serde_json::Value;

use crate::args::{self, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("device").short('d'), value("bundle")];

const USAGE: &str = "Usage: devbridge sim <boot|shutdown|erase|show|dark|light|url|location|push|screenshot> [value]";

/// Options: `-d/--device <d>`, `--bundle <id>`; positionals `action`, `value`.
/// - no action: `Error::Usage("Usage: devbridge sim <boot|shutdown|erase|show|dark|light|url|location|push|screenshot> [value]")`
/// - requires the config; `project` is the project id when inside a project (else left out)
/// - `screenshot`: `client.screenshot(device)`, saved to the absolute path of
///   `value` or `time::screenshot_name()` in the current directory; prints "✓ Saved {file}"
/// - `push` with a value: the value is a JSON file to read and send as the payload
/// - else `client.sim(SimRequest{action, value, device, bundle_id, project})`;
///   prints "✓ {action} on {device name}"
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, true)?;
    let action = match p.positionals.first() {
        Some(a) if !a.is_empty() => a.clone(),
        _ => return Err(Error::Usage(USAGE.into())),
    };
    let val = p.positionals.get(1).cloned();
    let device = p.value("device").map(str::to_string);
    let client = Client::new(super::ready(&ConfigStore::from_env()).await?);
    let cwd = super::cwd()?;
    // Not in a project is fine for most actions.
    let project = find_project_root(&cwd).ok().map(|root| project_id(&root));

    if action == "screenshot" {
        // Node reads only the body's `error` here, so no tail is printed.
        let png = client
            .screenshot(device.as_deref())
            .await
            .map_err(super::without_tail)?;
        let name = match val {
            Some(v) if !v.is_empty() => PathBuf::from(v),
            _ => PathBuf::from(screenshot_name()),
        };
        let file = resolve(&std::path::absolute(&cwd)?, &name);
        std::fs::write(&file, png).map_err(|e| open_error(&e, &file))?;
        out::ok(format!("Saved {}", file.display()));
        return Ok(0);
    }

    let payload = match val {
        Some(v) if action == "push" && !v.is_empty() => Some(read_payload(&v)?),
        v => v.map(Value::String),
    };
    let r = client
        .sim(&SimRequest {
            action: action.clone(),
            value: payload,
            device,
            bundle_id: p.value("bundle").map(str::to_string),
            project,
        })
        .await?;
    out::ok(format!("{action} on {}", r.device.name));
    Ok(0)
}

/// A file that couldn't be written, in Node's words (`fs.writeFileSync`'s error
/// message): "ENOENT: no such file or directory, open '<file>'".
/// Node's `path.resolve(cwd, name)`: `name` against the absolute `cwd`, with
/// `.` and `..` worked out by hand (`std::path::absolute` keeps `..` on Unix).
fn resolve(cwd: &Path, name: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in cwd.join(name).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn open_error(e: &std::io::Error, file: &Path) -> Error {
    use std::io::ErrorKind;
    let what = match e.kind() {
        ErrorKind::NotFound => "ENOENT: no such file or directory".to_string(),
        ErrorKind::PermissionDenied => "EPERM: operation not permitted".to_string(),
        ErrorKind::IsADirectory => "EISDIR: illegal operation on a directory".to_string(),
        _ => e.to_string(),
    };
    Error::Other(format!("{what}, open '{}'", file.display()))
}

/// The push payload: the JSON in file `path`. Node's messages here are its own
/// ("ENOENT: no such file or directory, open '…'"); these name the file too.
fn read_payload(path: &str) -> Result<Value> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::Other(format!("Couldn't read {path}: {e}")))?;
    serde_json::from_str(&text).map_err(|e| Error::Other(format!("{path} isn't valid JSON: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_like_node() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let cwd = Path::new(root).join("app").join("sub");
        let at = |parts: &[&str]| parts.iter().fold(PathBuf::from(root), |p, s| p.join(s));
        assert_eq!(
            resolve(&cwd, Path::new("../up.png")),
            at(&["app", "up.png"])
        );
        assert_eq!(
            resolve(&cwd, Path::new("./a/./b.png")),
            at(&["app", "sub", "a", "b.png"])
        );
        assert_eq!(
            resolve(&cwd, Path::new("../../../../x.png")),
            at(&["x.png"])
        );
        let abs = at(&["other", "y.png"]);
        assert_eq!(resolve(&cwd, &abs), abs);
    }

    #[test]
    fn write_errors_as_node_says_them() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("no").join("x.png");
        let e = std::fs::write(&file, b"x").unwrap_err();
        assert_eq!(
            open_error(&e, &file).to_string(),
            format!(
                "ENOENT: no such file or directory, open '{}'",
                file.display()
            )
        );
    }

    #[test]
    fn payload_files() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("p.json");
        std::fs::write(&f, r#"{"aps":{"alert":"hi"}}"#).unwrap();
        let f = f.to_string_lossy().into_owned();
        assert_eq!(read_payload(&f).unwrap()["aps"]["alert"], "hi");
        std::fs::write(&f, "{nope").unwrap();
        assert!(read_payload(&f)
            .unwrap_err()
            .to_string()
            .contains("isn't valid JSON"));
        let missing = dir
            .path()
            .join("missing.json")
            .to_string_lossy()
            .into_owned();
        assert!(read_payload(&missing)
            .unwrap_err()
            .to_string()
            .starts_with(&format!("Couldn't read {missing}: ")));
    }
}
