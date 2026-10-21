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
use crate::error::{Error, Result};

pub use project::{
    detect_cng, find_project_root, onedrive_root, onedrive_warning, project_id, ONEDRIVE_WARNING,
};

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
    mut on_event: impl FnMut(SyncEvent),
) -> Result<SyncResult> {
    let id = project_id(root);
    let root_buf = root.to_path_buf();
    let files = tokio::task::spawn_blocking(move || {
        let ignore = ignore::Ignore::load(&root_buf, opts.cng)?;
        walk::list_files(&root_buf, &ignore)
    })
    .await
    .map_err(|e| Error::Other(format!("listing files stopped: {e}")))??;

    // The hash cache lives outside the project so the repo stays clean.
    let cache = hash::HashCache::load(store, &id);
    let (manifest, next_cache) = hash::manifest(root, &files, &cache).await?;
    next_cache.save(store, &id)?;

    let mut res = client.sync_manifest(&id, &manifest).await?;
    // Only files from the manifest are sent, whatever the agent asks for, so a
    // path like "../x" or "C:\x" can't take a file from outside the project.
    res.need.retain(|rel| manifest.contains_key(rel));
    if !res.need.is_empty() {
        on_event(SyncEvent::Uploading {
            count: res.need.len(),
        });
        client
            .sync_upload(&id, upload::tar_gz_body(root, res.need.clone()))
            .await?;
    }
    Ok(SyncResult {
        id,
        total: files.len(),
        uploaded: res.need.len(),
        deleted: res.deleted,
    })
}
