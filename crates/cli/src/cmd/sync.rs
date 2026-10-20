//! `devbridge sync` (`syncCmd`).

use devbridge_core::Result;

/// Takes no options and ignores its arguments, as in Node. Requires the config,
/// finds the project from the current directory, then `doSync`:
/// - `cng = detect_cng(root)`; `sync_project`, printing `SyncEvent::Uploading` dim
/// - then "✓ Synced {total} files ({uploaded} uploaded, {deleted} removed) in {secs:.1}s"
///   (green ✓; secs is the wall time of the sync)
///
/// `run ios` uses the same steps; share them as a helper here.
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("sync"))
}
