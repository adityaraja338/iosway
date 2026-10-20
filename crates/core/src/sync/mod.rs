//! Copying the project to the Mac (`src/client/sync.js`): list the files, hash
//! them (with the hash cache shared with Node), send the manifest, upload what
//! the Mac needs as a gzip tar. The parity rules are in the M2 plan, section 3.

pub mod hash;
pub mod ignore;
pub mod project;
pub mod upload;
pub mod walk;

use std::path::Path;

use serde::Serialize;

use crate::client::Client;
use crate::config::ConfigStore;
use crate::error::Result;

pub use project::{detect_cng, find_project_root, project_id};

/// How to sync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SyncOptions {
    /// Prebuild mode: `ios/` at the root is generated on the Mac, so not synced
    /// (`project::detect_cng`).
    pub cng: bool,
}

/// Progress, for the CLI to print.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum SyncEvent {
    /// Before the upload, when `count > 0`. The CLI prints dim
    /// "  Uploading {count} changed file" + "s" unless count is 1.
    Uploading { count: usize },
}

/// What a sync did. The CLI prints
/// "✓ Synced {total} files ({uploaded} uploaded, {deleted} removed) in {secs:.1}s".
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SyncResult {
    /// The project id (`project::project_id`).
    pub id: String,
    pub total: usize,
    pub uploaded: usize,
    pub deleted: u64,
}

/// Node's `syncProject`, in its order:
/// 1. `walk::list_files` with `ignore::Ignore::load(root, cng)` (in spawn_blocking)
/// 2. `hash::manifest` with the cache at `store.cache_dir()/<id>.json`, then save
///    the new cache (only the files seen this time), before talking to the Mac
/// 3. `Client::sync_manifest`
/// 4. if `need` isn't empty: `on_event(Uploading)`, then `Client::sync_upload`
///    with `upload::tar_gz_body(root, need)`
pub async fn sync_project(
    client: &Client,
    store: &ConfigStore,
    root: &Path,
    opts: SyncOptions,
    on_event: impl FnMut(SyncEvent),
) -> Result<SyncResult> {
    todo!()
}
