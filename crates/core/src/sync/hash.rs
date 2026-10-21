//! File hashes and the hash cache shared with Node (`<client home>/cache/<id>.json`,
//! `{ rel: { size, mtimeMs, sha1 } }`).

use std::collections::{BTreeMap, HashMap};
use std::fs::Metadata;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use super::project::hex;
use crate::config::ConfigStore;
use crate::error::{Error, Result};

/// How many files are hashed at once (Node's `mapLimit(files, 16)`).
pub const HASH_LIMIT: usize = 16;

/// One cached file. A cache hit needs `size` and `mtime_ms` both equal to the
/// file's stat now (f64 equality, as Node's `===`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CacheEntry {
    pub size: u64,
    #[serde(rename = "mtimeMs")]
    pub mtime_ms: f64,
    pub sha1: String,
}

/// A project's hash cache.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HashCache {
    pub entries: HashMap<String, CacheEntry>,
}

impl HashCache {
    /// `store.cache_dir()/<project id>.json`
    pub fn path(store: &ConfigStore, project_id: &str) -> PathBuf {
        store.cache_dir().join(format!("{project_id}.json"))
    }

    /// The cache, or an empty one when the file is missing or doesn't parse (first sync).
    pub fn load(store: &ConfigStore, project_id: &str) -> HashCache {
        match std::fs::read(Self::path(store, project_id)) {
            Ok(bytes) => HashCache::parse(&String::from_utf8_lossy(&bytes)),
            Err(_) => HashCache::default(),
        }
    }

    /// The cache from its JSON. An entry that isn't `{size, mtimeMs, sha1}` can
    /// never be a hit in Node (`hit.size === st.size` fails), so it's dropped
    /// rather than losing the whole cache.
    pub fn parse(text: &str) -> HashCache {
        let Ok(map) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(text)
        else {
            return HashCache::default();
        };
        let entries = map
            .into_iter()
            .filter_map(|(rel, v)| Some((rel, serde_json::from_value::<CacheEntry>(v).ok()?)))
            .collect();
        HashCache { entries }
    }

    /// Whether `entry` is a hit for a file with this stat (Node's
    /// `hit.size === st.size && hit.mtimeMs === st.mtimeMs`).
    pub fn hit(&self, rel: &str, size: u64, mtime_ms: f64) -> Option<&CacheEntry> {
        self.entries
            .get(rel)
            .filter(|e| e.size == size && e.mtime_ms == mtime_ms)
    }

    /// Writes the cache as compact JSON (Node's `JSON.stringify(nextCache)`),
    /// creating the folder. Node must read what this writes: an integral mtime is
    /// written as `123.0` by serde_json, which JS parses to the same number.
    pub fn save(&self, store: &ConfigStore, project_id: &str) -> Result<()> {
        let path = Self::path(store, project_id);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, serde_json::to_vec(&self.entries)?)?;
        Ok(())
    }
}

/// Node's `stat.mtimeMs`: `secs * 1000 + nanos / 1e6` since the Unix epoch, as f64
/// (negative before 1970).
///
/// libuv hands Node the time as whole seconds (floored) and nanoseconds in
/// `0..1e9`, and Node's `msFromTimeSpec` does exactly this f64 arithmetic, so the
/// result is bit-for-bit Node's. A missing mtime counts as 0.
pub fn mtime_ms(meta: &Metadata) -> f64 {
    let Ok(t) = meta.modified() else { return 0.0 };
    let (secs, nanos): (i64, u32) = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.subsec_nanos()),
        Err(e) => {
            let d = e.duration();
            if d.subsec_nanos() == 0 {
                (-(d.as_secs() as i64), 0)
            } else {
                (-(d.as_secs() as i64) - 1, 1_000_000_000 - d.subsec_nanos())
            }
        }
    };
    secs as f64 * 1e3 + nanos as f64 / 1e6
}

/// Lower-case hex SHA-1 of the file's bytes, streamed. Blocking.
pub fn sha1_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

/// One file's manifest line and cache entry (Node's loop body: stat, then the
/// cached sha1 on a hit, else hash the file).
fn hash_one(root: &Path, rel: &str, cache: &HashCache) -> Result<CacheEntry> {
    let abs = root.join(rel);
    let meta = std::fs::metadata(&abs)?;
    let size = meta.len();
    let mtime = mtime_ms(&meta);
    let sha1 = match cache.hit(rel, size, mtime) {
        Some(e) => e.sha1.clone(),
        None => sha1_file(&abs)?,
    };
    Ok(CacheEntry {
        size,
        mtime_ms: mtime,
        sha1,
    })
}

/// Hashes `files` under `root` (16 at a time in spawn_blocking, like Node's
/// `mapLimit(files, 16)`), reusing `cache` hits. Returns the manifest
/// `{ rel: sha1 }` and the next cache, which holds exactly these files.
pub async fn manifest(
    root: &Path,
    files: &[String],
    cache: &HashCache,
) -> Result<(BTreeMap<String, String>, HashCache)> {
    let root = Arc::new(root.to_path_buf());
    let files: Arc<Vec<String>> = Arc::new(files.to_vec());
    let cache = Arc::new(cache.clone());
    let next = Arc::new(AtomicUsize::new(0));
    let out: Arc<Mutex<Vec<Option<CacheEntry>>>> = Arc::new(Mutex::new(vec![None; files.len()]));
    // Like mapLimit: up to 16 workers, each taking the next file until none are
    // left. A failure stops that worker's loop; the others stop at their next pick.
    let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let workers: Vec<_> = (0..HASH_LIMIT.min(files.len()))
        .map(|_| {
            let (root, files, cache, next, out, failed) = (
                root.clone(),
                files.clone(),
                cache.clone(),
                next.clone(),
                out.clone(),
                failed.clone(),
            );
            tokio::task::spawn_blocking(move || -> Result<()> {
                while !failed.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(rel) = files.get(i) else { break };
                    match hash_one(&root, rel, &cache) {
                        Ok(e) => out.lock().unwrap()[i] = Some(e),
                        Err(e) => {
                            failed.store(true, Ordering::Relaxed);
                            return Err(e);
                        }
                    }
                }
                Ok(())
            })
        })
        .collect();
    let mut first_err = None;
    for w in workers {
        let r = w
            .await
            .map_err(|e| Error::Other(format!("hashing stopped: {e}")))
            .and_then(|r| r);
        if let Err(e) = r {
            first_err.get_or_insert(e);
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }
    let results = std::mem::take(&mut *out.lock().unwrap());
    let mut manifest = BTreeMap::new();
    let mut entries = HashMap::with_capacity(files.len());
    for (rel, e) in files.iter().zip(results) {
        let e = e.expect("every file hashed");
        manifest.insert(rel.clone(), e.sha1.clone());
        entries.insert(rel.clone(), e);
    }
    Ok((manifest, HashCache { entries }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn sha1_of_files() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("e"), "").unwrap();
        fs::write(t.path().join("a"), "abc").unwrap();
        assert_eq!(
            sha1_file(&t.path().join("e")).unwrap(),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            sha1_file(&t.path().join("a")).unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        let big = vec![7u8; 200_000];
        fs::write(t.path().join("big"), &big).unwrap();
        assert_eq!(
            sha1_file(&t.path().join("big")).unwrap(),
            hex(&Sha1::digest(&big))
        );
    }

    #[test]
    fn mtime_arithmetic() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("f");
        fs::write(&f, "").unwrap();
        let file = fs::File::options().write(true).open(&f).unwrap();
        let when = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
        file.set_modified(when).unwrap();
        let got = mtime_ms(&fs::metadata(&f).unwrap());
        assert_eq!(got, 1_700_000_000f64 * 1e3 + 123_456_700f64 / 1e6);
        let before = UNIX_EPOCH - Duration::new(10, 250_000_000);
        if file.set_modified(before).is_ok() {
            // -10.25 s is secs -11, nanos 750_000_000, as libuv reports it.
            let got = mtime_ms(&fs::metadata(&f).unwrap());
            assert_eq!(got, -11f64 * 1e3 + 750_000_000f64 / 1e6);
        }
    }

    #[test]
    fn cache_json_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(t.path());
        assert_eq!(HashCache::load(&store, "p"), HashCache::default());
        let mut c = HashCache::default();
        c.entries.insert(
            "a/b.txt".into(),
            CacheEntry {
                size: 3,
                mtime_ms: 1729430000123.4567,
                sha1: "x".into(),
            },
        );
        c.entries.insert(
            "é".into(),
            CacheEntry {
                size: 0,
                mtime_ms: 1700000000000.0,
                sha1: "y".into(),
            },
        );
        c.save(&store, "p").unwrap();
        assert!(HashCache::path(&store, "p").ends_with("cache/p.json"));
        assert_eq!(HashCache::load(&store, "p"), c);
        // Node's own output: shortest round-trip numbers, integral ones bare.
        let node = r#"{"a":{"size":3,"mtimeMs":1729430000123.4568,"sha1":"s"},"b":{"size":1,"mtimeMs":1700000000000,"sha1":"t"},"bad":{"size":"1"}}"#;
        let c = HashCache::parse(node);
        assert_eq!(c.entries.len(), 2);
        assert_eq!(c.entries["a"].mtime_ms, 1729430000123.4568);
        assert_eq!(c.entries["b"].mtime_ms, 1700000000000.0);
        assert_eq!(HashCache::parse("not json"), HashCache::default());
        assert_eq!(HashCache::parse("null"), HashCache::default());
    }

    #[tokio::test]
    async fn manifest_uses_hits() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let files: Vec<String> = (0..40).map(|i| format!("f{i}")).collect();
        for f in &files {
            fs::write(r.join(f), f).unwrap();
        }
        let (m, cache) = manifest(r, &files, &HashCache::default()).await.unwrap();
        assert_eq!(m.len(), 40);
        assert_eq!(m["f3"], hex(&Sha1::digest(b"f3")));
        assert_eq!(cache.entries.len(), 40);
        // A hit keeps the cached sha1 without reading the file.
        let mut fake = cache.clone();
        fake.entries.get_mut("f3").unwrap().sha1 = "cached".into();
        fake.entries
            .insert("gone".into(), cache.entries["f3"].clone());
        let (m2, next) = manifest(r, &files, &fake).await.unwrap();
        assert_eq!(m2["f3"], "cached");
        assert!(!next.entries.contains_key("gone"));
        // A size change is a miss.
        fs::write(r.join("f3"), "longer").unwrap();
        let (m3, _) = manifest(r, &files, &fake).await.unwrap();
        assert_eq!(m3["f3"], hex(&Sha1::digest(b"longer")));
        // A missing file fails the manifest, as Node's stat throws.
        let mut with_missing = files.clone();
        with_missing.push("missing".into());
        assert!(manifest(r, &with_missing, &cache).await.is_err());
        let (empty, c) = manifest(r, &[], &cache).await.unwrap();
        assert!(empty.is_empty() && c.entries.is_empty());
    }
}
