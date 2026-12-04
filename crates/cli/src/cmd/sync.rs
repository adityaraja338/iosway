//! `iosway sync` (`syncCmd`).

use std::path::Path;
use std::time::Instant;

use iosway_core::config::ConfigStore;
use iosway_core::sync::{
    detect_cng, find_project_root, onedrive_root, onedrive_warning, sync_project, SyncEvent,
    SyncOptions, SyncResult,
};
use iosway_core::{Client, Result};

use super::run::{print, RunLine, Sink, Style};
use crate::out;

/// Takes no options and ignores its arguments, as in Node. Requires the config,
/// finds the project from the current directory, then `doSync`:
/// - `cng = detect_cng(root)`; `sync_project`, printing `SyncEvent::Uploading` dim
/// - then "✓ Synced {total} files ({uploaded} uploaded, {deleted} removed) in {secs:.1}s"
///   (green ✓; secs is the wall time of the sync)
///
/// `run ios` uses the same steps ([`do_sync`]).
pub async fn run(_args: Vec<String>) -> Result<i32> {
    let store = ConfigStore::from_env();
    let cfg = super::ready(&store).await?;
    let root = find_project_root(&super::cwd()?)?;
    do_sync(&Client::new(cfg), &store, &root, &mut print).await?;
    Ok(0)
}

/// Node's `doSync`, plus a yellow warning first when the project is inside
/// OneDrive (its online-only files are skipped). Returns the result and `cng`.
/// Its lines go to `sink`.
pub(crate) async fn do_sync(
    client: &Client,
    store: &ConfigStore,
    root: &Path,
    sink: &mut Sink<'_>,
) -> Result<(SyncResult, bool)> {
    if let Some(onedrive) = onedrive_root(root) {
        sink(RunLine::new(Style::Yellow, onedrive_warning(&onedrive)));
    }
    let cng = detect_cng(root);
    let t = Instant::now();
    let r = sync_project(client, store, root, SyncOptions { cng }, |ev| match ev {
        SyncEvent::Uploading { count } => sink(RunLine::new(Style::Dim, uploading(count))),
    })
    .await?;
    // Node: Date.now() differences, so whole milliseconds.
    let secs = t.elapsed().as_millis() as f64 / 1000.0;
    sink(RunLine::new(Style::Ok, format!("✓ {}", synced(&r, secs))));
    Ok((r, cng))
}

/// "  Uploading {n} changed file[s]"
fn uploading(count: usize) -> String {
    format!(
        "  Uploading {count} changed file{}",
        if count == 1 { "" } else { "s" }
    )
}

/// "Synced {total} files ({uploaded} uploaded, {deleted} removed) in {secs}s"
fn synced(r: &SyncResult, secs: f64) -> String {
    format!(
        "Synced {} files ({} uploaded, {} removed) in {}s",
        r.total,
        r.uploaded,
        r.deleted,
        out::to_fixed(secs, 1)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wording() {
        assert_eq!(uploading(1), "  Uploading 1 changed file");
        assert_eq!(uploading(3), "  Uploading 3 changed files");
        let r = SyncResult {
            id: "app-12345678".into(),
            total: 120,
            uploaded: 3,
            deleted: 1,
        };
        assert_eq!(
            synced(&r, 1.25),
            "Synced 120 files (3 uploaded, 1 removed) in 1.3s"
        );
    }
}
