//! File hashes and the hash cache shared with Node (`<client home>/cache/<id>.json`,
//! `{ rel: { size, mtimeMs, sha1 } }`).

use std::collections::{BTreeMap, HashMap};
use std::fs::Metadata;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::ConfigStore;
use crate::error::Result;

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
        todo!()
    }

    /// Writes the cache as compact JSON (Node's `JSON.stringify(nextCache)`),
    /// creating the folder. Node must read what this writes: an integral mtime is
    /// written as `123.0` by serde_json, which JS parses to the same number.
    pub fn save(&self, store: &ConfigStore, project_id: &str) -> Result<()> {
        todo!()
    }
}

/// Node's `stat.mtimeMs`: `secs * 1000 + nanos / 1e6` since the Unix epoch, as f64
/// (negative before 1970).
pub fn mtime_ms(meta: &Metadata) -> f64 {
    todo!()
}

/// Lower-case hex SHA-1 of the file's bytes, streamed. Blocking.
pub fn sha1_file(path: &Path) -> Result<String> {
    todo!()
}

/// Hashes `files` under `root` (16 at a time in spawn_blocking, like Node's
/// `mapLimit(files, 16)`), reusing `cache` hits. Returns the manifest
/// `{ rel: sha1 }` and the next cache, which holds exactly these files.
pub async fn manifest(
    root: &Path,
    files: &[String],
    cache: &HashCache,
) -> Result<(BTreeMap<String, String>, HashCache)> {
    todo!()
}
