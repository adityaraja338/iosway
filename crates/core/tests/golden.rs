//! Golden parity: the Rust sync must see a project exactly as the Node client
//! does (same project id, root, prebuild mode, files, hashes, mtimes, ignore
//! decisions and glob results), and each must read the other's hash cache. The
//! Node side is `scripts/client-golden.mjs`, which imports `src/client/sync.js`.
//!
//! Needs `node` and the repo's `node_modules` (`npm ci`). Without them the tests
//! skip with a message, unless `DEVBRIDGE_E2E=1`, when they fail.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use devbridge_core::sync::hash::{self, mtime_ms, HashCache};
use devbridge_core::sync::ignore::{Glob, Ignore};
use devbridge_core::sync::{detect_cng, find_project_root, project_id, upload, walk};
use devbridge_core::{ConfigStore, PROTOCOL, VERSION};
use serde_json::Value;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The repo root when node and `node_modules` are there; otherwise None after
/// saying why (or a panic under `DEVBRIDGE_E2E=1`).
fn node_ready() -> Option<PathBuf> {
    let repo = repo();
    let node = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let why = if !node {
        Some("node isn't on PATH")
    } else if !repo.join("node_modules/tar/package.json").exists() {
        Some("node_modules is missing (run npm ci)")
    } else {
        None
    };
    match why {
        None => Some(repo),
        Some(why) if std::env::var("DEVBRIDGE_E2E").as_deref() == Ok("1") => {
            panic!("golden tests need node and node_modules: {why}")
        }
        Some(why) => {
            eprintln!("skipped: {why}");
            None
        }
    }
}

/// Runs `node scripts/client-golden.mjs <args>` with `stdin`, returning its JSON
/// (or Null when it prints nothing).
fn golden(repo: &Path, args: &[&str], stdin: Option<&Value>) -> Value {
    let mut child = Command::new("node")
        .arg(repo.join("scripts/client-golden.mjs"))
        .args(args)
        .current_dir(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn node");
    {
        let mut si = child.stdin.take().unwrap();
        if let Some(v) = stdin {
            si.write_all(v.to_string().as_bytes()).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "client-golden.mjs {args:?} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    if out.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&out.stdout).expect("golden JSON")
}

fn write(root: &Path, rel: &str, data: impl AsRef<[u8]>) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

/// Bytes that don't compress (xorshift), for the 3 MB file.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_u32;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect()
}

const DEVBRIDGEIGNORE: &str = "\u{feff}bom-rule.txt\r\n\
# comment line\r\n\
\r\n\
   \r\n\
/anchored\r\n\
builddir/\r\n\
**/*.log\r\n\
?.txt\r\n\
a+b(1).txt\r\n\
[x].md\r\n\
{a,b}\r\n\
  # an indented comment\r\n\
sub/only-here.txt\r\n\
\t/trimmed.txt  \r\n";

/// A project tree with everything sync has to get right. `native`: ios/ is
/// checked in (not CNG); otherwise .gitignore lists `/ios/`.
fn build_project(root: &Path, native: bool) {
    fs::create_dir_all(root).unwrap();
    write(root, "package.json", r#"{"name":"golden"}"#);
    write(root, "App.tsx", "export default 1;\n");
    write(root, "README.MD", "upper");
    write(root, "with space.txt", "space");
    write(
        root,
        ".gitignore",
        if native {
            "node_modules\r\n# ios is checked in\r\n"
        } else {
            "node_modules\r\n  /ios/  \r\n"
        },
    );
    write(root, ".devbridgeignore", DEVBRIDGEIGNORE);
    // Built-in names, at the root and nested.
    for dir in ["", "src/", "src/deep/"] {
        for name in [
            "node_modules/x/index.js",
            ".git/HEAD",
            "Pods/P/a.h",
            ".expo/s.json",
        ] {
            write(root, &format!("{dir}{name}"), name);
        }
        for name in ["Thumbs.db", ".DS_Store"] {
            write(root, &format!("{dir}{name}"), name);
        }
        for name in [
            "android/build.gradle",
            "dist/a.js",
            "web-build/i.html",
            "ios/Podfile",
        ] {
            write(root, &format!("{dir}{name}"), name);
        }
    }
    // .devbridgeignore rules, each with a near miss that is kept.
    for rel in [
        "bom-rule.txt",
        "src/bom-rule.txt",
        "anchored",
        "src/anchored",
        "builddir/f.js",
        "src/builddir/f.js",
        "a.log",
        "src/a.log",
        "src/deep/b.log",
        "x.txt",
        "xy.txt",
        "src/y.txt",
        "a+b(1).txt",
        "ab(1).txt",
        "[x].md",
        "x.md",
        "{a,b}",
        "a",
        "sub/only-here.txt",
        "other/sub/only-here.txt",
        "trimmed.txt",
        "src/trimmed.txt",
    ] {
        write(root, rel, rel);
    }
    // Names and sizes.
    write(root, "ünïcødé/文件.txt", "unicode");
    write(root, "emoji/😀🎉.txt", "emoji");
    write(root, "Café.txt", "nfc");
    let long = format!(
        "long/{}/{}.txt",
        "segment-of-a-long-path".repeat(3),
        "and-a-long-file-name-ü".repeat(3)
    );
    assert!(long.len() > 100);
    write(root, &long, "long");
    write(root, "empty.txt", "");
    write(root, "assets/big.bin", noise(3 * 1024 * 1024));
    write(root, "src/deep/leaf.ts", "leaf");
    fs::create_dir_all(root.join("emptydir/inner")).unwrap();
    // A hard link is a plain file to both.
    fs::hard_link(root.join("App.tsx"), root.join("hard.tsx")).unwrap();
    links(root);
}

/// A junction on Windows (and a file symlink when allowed), symlinks elsewhere.
#[cfg(windows)]
fn links(root: &Path) {
    let ok = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(root.join("junc"))
        .arg(root.join("src"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    assert!(ok, "mklink /J failed");
    // Needs Developer Mode or admin; skipped quietly without.
    let _ = std::os::windows::fs::symlink_file(root.join("App.tsx"), root.join("filelink.tsx"));
    let _ = std::os::windows::fs::symlink_dir(root.join("src"), root.join("dirlink"));
}

#[cfg(unix)]
fn links(root: &Path) {
    std::os::unix::fs::symlink(root.join("src"), root.join("dirlink")).unwrap();
    std::os::unix::fs::symlink(root.join("App.tsx"), root.join("filelink.tsx")).unwrap();
    std::os::unix::fs::symlink("missing", root.join("dangling")).unwrap();
}

fn str_map(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect()
}

fn str_set(v: &Value) -> BTreeSet<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// What the Rust core sees in `root`, shaped like the golden script's output.
struct RustView {
    files: BTreeMap<String, String>,
    mtime_ms: BTreeMap<String, f64>,
    ignored: BTreeSet<String>,
    cache: HashCache,
}

async fn rust_view(root: &Path) -> RustView {
    let cng = detect_cng(root);
    let ig = Ignore::load(root, cng).unwrap();
    let mut ignored = BTreeSet::new();
    let files = walk::list_files_with(root, |rel, name| {
        let skip = ig.is_ignored(rel, name);
        if skip {
            ignored.insert(rel.to_string());
        }
        skip
    })
    .unwrap();
    assert_eq!(files, walk::list_files(root, &ig).unwrap());
    let (manifest, cache) = hash::manifest(root, &files, &HashCache::default())
        .await
        .unwrap();
    let mtime_ms = files
        .iter()
        .map(|f| (f.clone(), mtime_ms(&fs::metadata(root.join(f)).unwrap())))
        .collect();
    RustView {
        files: manifest,
        mtime_ms,
        ignored,
        cache,
    }
}

async fn check_project(repo: &Path, home: &Path, root: &Path, native: bool) {
    let root_s = root.to_str().unwrap();
    let node = golden(repo, &[root_s], None);
    let rust = rust_view(root).await;

    assert_eq!(node["version"], VERSION);
    assert_eq!(node["protocol"], PROTOCOL);
    assert_eq!(node["root"], root_s);
    let found = find_project_root(root).unwrap();
    assert_eq!(found, root);
    assert_eq!(node["projectId"], project_id(&found));
    assert_eq!(node["cng"], !native);
    assert_eq!(node["cng"], detect_cng(root));

    assert_eq!(str_map(&node["files"]), rust.files, "files and sha1");
    assert_eq!(str_set(&node["ignored"]), rust.ignored, "ignored");
    // mtimeMs: exact f64 equality (serde_json's float_roundtrip reads Node's
    // shortest round-trip numbers exactly).
    let node_mtimes: BTreeMap<String, f64> = node["mtimeMs"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_f64().unwrap()))
        .collect();
    for (rel, ms) in &rust.mtime_ms {
        assert_eq!(
            node_mtimes[rel].to_bits(),
            ms.to_bits(),
            "mtimeMs of {rel}: node {} rust {ms}",
            node_mtimes[rel]
        );
    }
    assert_eq!(node_mtimes.len(), rust.mtime_ms.len());

    // Spot checks, so a bug shared by both sides would still show.
    let files = &rust.files;
    for kept in [
        "package.json",
        "src/anchored",
        "a.log",
        "xy.txt",
        "ab(1).txt",
        "x.md",
        "a",
        "other/sub/only-here.txt",
        "src/trimmed.txt",
        "src/android/build.gradle",
        "src/dist/a.js",
        "src/web-build/i.html",
        "src/ios/Podfile",
        "ünïcødé/文件.txt",
        "emoji/😀🎉.txt",
        "Café.txt",
        "empty.txt",
        "assets/big.bin",
        "hard.tsx",
        "with space.txt",
        "README.MD",
        ".devbridgeignore",
    ] {
        assert!(files.contains_key(kept), "{kept} should be synced");
    }
    for gone in [
        "bom-rule.txt",
        "src/bom-rule.txt",
        "anchored",
        "builddir/f.js",
        "src/builddir/f.js",
        "src/a.log",
        "src/deep/b.log",
        "x.txt",
        "src/y.txt",
        "a+b(1).txt",
        "[x].md",
        "{a,b}",
        "sub/only-here.txt",
        "trimmed.txt",
        "android/build.gradle",
        "Thumbs.db",
        "src/.DS_Store",
        "junc/leaf.ts",
        "dirlink/deep/leaf.ts",
        "filelink.tsx",
    ] {
        assert!(!files.contains_key(gone), "{gone} should not be synced");
    }
    assert!(!files.keys().any(|f| f.contains("node_modules")
        || f.contains(".git/")
        || f.contains("Pods/")
        || f.contains(".expo/")));
    assert_eq!(files.contains_key("ios/Podfile"), native);
    assert!(files
        .keys()
        .any(|f| f.starts_with("long/") && f.len() > 100));
    assert_eq!(
        files["empty.txt"],
        "da39a3ee5e6b4b0d3255bfef95601890afd80709"
    );

    // The root from a subfolder.
    let deep = root.join("src").join("deep");
    let node_from = golden(repo, &[root_s, "--from", deep.to_str().unwrap()], None);
    assert_eq!(node_from["root"], root_s);
    assert_eq!(find_project_root(&deep).unwrap(), root);
    assert_eq!(node_from["projectId"], node["projectId"]);

    // The hash cache, both ways. Rust's cache read by Node: every file a hit.
    let store = ConfigStore::at(home);
    let id = project_id(root);
    rust.cache.save(&store, &id).unwrap();
    let cache_file = HashCache::path(&store, &id);
    let node_hits = golden(
        repo,
        &[root_s, "--cache", cache_file.to_str().unwrap()],
        None,
    );
    assert_eq!(
        str_set(&node_hits["cacheHits"]),
        rust.files.keys().cloned().collect::<BTreeSet<_>>(),
        "Node should hit every entry of the Rust cache"
    );
    // Node's cache read by Rust: every file a hit, with Node's hash.
    let node_cache = home.join("node-cache.json");
    golden(
        repo,
        &[root_s, "--write-cache", node_cache.to_str().unwrap()],
        None,
    );
    let parsed = HashCache::parse(&fs::read_to_string(&node_cache).unwrap());
    assert_eq!(parsed.entries.len(), rust.files.len());
    for (rel, sha) in &rust.files {
        let meta = fs::metadata(root.join(rel)).unwrap();
        let hit = parsed
            .hit(rel, meta.len(), mtime_ms(&meta))
            .unwrap_or_else(|| panic!("Rust should hit Node's cache entry for {rel}"));
        assert_eq!(&hit.sha1, sha);
    }
    assert_eq!(parsed, rust.cache);

    // The upload: node-tar's strict extract (as the agent runs it) takes the
    // Rust tar and gives back every file byte for byte.
    let need: Vec<String> = rust.files.keys().cloned().collect();
    let tgz = home.join(format!("{id}.tgz"));
    upload::write_tar_gz(root, &need, fs::File::create(&tgz).unwrap()).unwrap();
    let dest = home.join(format!("{id}-mirror"));
    golden(
        repo,
        &["--untar", tgz.to_str().unwrap(), dest.to_str().unwrap()],
        None,
    );
    let mirrored = walk::list_files(&dest, &Ignore::new(false, None)).unwrap();
    assert_eq!(
        mirrored.iter().cloned().collect::<BTreeSet<_>>(),
        need.iter().cloned().collect::<BTreeSet<_>>()
    );
    for rel in &need {
        assert_eq!(
            fs::read(dest.join(rel)).unwrap(),
            fs::read(root.join(rel)).unwrap(),
            "{rel} after node-tar"
        );
    }
}

#[tokio::test]
async fn project_trees_match_node() {
    let Some(repo) = node_ready() else { return };
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cng = t.path().join("Golden CNG");
    build_project(&cng, false);
    check_project(&repo, &home, &cng, false).await;
    let native = t.path().join("golden-native");
    build_project(&native, true);
    check_project(&repo, &home, &native, true).await;
}

#[tokio::test]
async fn project_ids_match_node() {
    let Some(repo) = node_ready() else { return };
    let t = tempfile::tempdir().unwrap();
    let names = [
        "my app".to_string(),
        "Café".to_string(),
        "😀proj".to_string(),
        "x".repeat(70),
        format!("{}😀tail", "y".repeat(59)),
        "a.b_c-d".to_string(),
        "MyApp UPPER Case".to_string(),
        "ΣΑΣ İstanbul".to_string(),
        "日本語".to_string(),
    ];
    let mut dirs = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let dir = t.path().join(name);
        write(&dir, "package.json", "{}");
        // Every third one has a checked-in ios/, one of those gitignored.
        if i % 3 == 0 {
            fs::create_dir_all(dir.join("ios")).unwrap();
        }
        if i == 3 {
            write(&dir, ".gitignore", "\u{feff}ios/\r\n");
        }
        dirs.push(dir);
    }
    // Found from a subfolder too.
    let sub = dirs[0].join("src").join("deep");
    fs::create_dir_all(&sub).unwrap();
    let mut asked: Vec<PathBuf> = dirs.clone();
    asked.push(sub);
    let input = Value::from(
        asked
            .iter()
            .map(|d| Value::from(d.to_str().unwrap()))
            .collect::<Vec<_>>(),
    );
    let node = golden(&repo, &["--ids"], Some(&input));
    let node = node.as_array().unwrap();
    assert_eq!(node.len(), asked.len());
    for (dir, n) in asked.iter().zip(node) {
        let root = find_project_root(dir).unwrap();
        assert_eq!(n["root"], root.to_str().unwrap(), "root of {dir:?}");
        assert_eq!(n["projectId"], project_id(&root), "id of {dir:?}");
        assert_eq!(n["cng"], detect_cng(&root), "cng of {dir:?}");
    }
    assert!(project_id(&dirs[2]).starts_with("--proj-"));
}

#[test]
fn globs_match_node() {
    let Some(repo) = node_ready() else { return };
    let pairs: &[(&str, &str)] = &[
        ("*.log", "a.log"),
        ("*.log", "dir/a.log"),
        ("**/*.log", "dir/a.log"),
        ("**/*.log", "a.log"),
        ("**/*.log", "a/b/c.log"),
        ("**", ""),
        ("**", "a/b"),
        ("**", "a\nb"),
        ("*", "a\nb"),
        ("***", "a/b"),
        ("a**b", "a/x/b"),
        ("a*b", "a/b"),
        ("?.txt", "a.txt"),
        ("?.txt", "ab.txt"),
        ("?.txt", "/.txt"),
        ("?", "😀"),
        ("??", "😀"),
        ("?", "é"),
        ("a+b(1).txt", "a+b(1).txt"),
        ("a+b(1).txt", "aab(1).txt"),
        ("[x].md", "[x].md"),
        ("[x].md", "x.md"),
        ("{a,b}", "{a,b}"),
        ("{a,b}", "a"),
        ("a.b", "axb"),
        ("a.b", "a.b"),
        ("^start$", "^start$"),
        ("a|b", "a"),
        ("a|b", "a|b"),
        ("back\\slash", "back\\slash"),
        ("", ""),
        ("", "a"),
        ("Café*", "Café.txt"),
        ("cafe*", "Café.txt"),
        ("src/*", "src/a"),
        ("src/*", "src/a/b"),
        ("src/**", "src/a/b"),
        ("*a*a*a*a*a*b", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ("a?b", "a\u{2028}b"),
        ("a**b", "a\u{2029}b"),
        ("a\u{0}", "a/b/c"),
        ("x*", "x\r"),
        ("x**", "x\r"),
        ("\u{1F600}*", "\u{1F600}proj"),
    ];
    let input = Value::from(
        pairs
            .iter()
            .map(|(g, p)| Value::from(vec![Value::from(*g), Value::from(*p)]))
            .collect::<Vec<_>>(),
    );
    let node = golden(&repo, &["--globs"], Some(&input));
    let node = node.as_array().unwrap();
    assert_eq!(node.len(), pairs.len());
    for ((g, p), n) in pairs.iter().zip(node) {
        assert_eq!(
            n.as_bool().unwrap(),
            Glob::new(g).is_match(p),
            "glob {g:?} on {p:?}"
        );
    }
}
