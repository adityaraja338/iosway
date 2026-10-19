use embed_manifest::manifest::DpiAwareness;
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        // Common Controls v6 (themed controls) and per-monitor DPI awareness.
        embed_manifest(new_manifest("devbridge.view").dpi_awareness(DpiAwareness::PerMonitorV2))
            .expect("unable to embed manifest");
        // The app icon (regenerate icon.ico with assets/make-icon.mjs).
        embed_resource::compile("assets/icon.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("unable to embed the icon");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
}
