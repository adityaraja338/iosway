//! `iosway sync` (`syncCmd`).

use iosway_core::config::ConfigStore;
use iosway_core::run_ios::do_sync;
use iosway_core::sync::find_project_root;
use iosway_core::{Client, Result};

use super::run::print;

/// Takes no options and ignores its arguments, as in Node. Requires the config,
/// finds the project from the current directory, then `doSync`:
/// - `cng = detect_cng(root)`; `sync_project`, printing `SyncEvent::Uploading` dim
/// - then "✓ Synced {total} files ({uploaded} uploaded, {deleted} removed) in {secs:.1}s"
///   (green ✓; secs is the wall time of the sync)
///
/// `run ios` uses the same steps (`run_ios::do_sync`).
pub async fn run(_args: Vec<String>) -> Result<i32> {
    let store = ConfigStore::from_env();
    let cfg = super::ready(&store).await?;
    let root = find_project_root(&super::cwd()?)?;
    do_sync(&Client::new(cfg), &store, &root, &mut print).await?;
    Ok(0)
}
