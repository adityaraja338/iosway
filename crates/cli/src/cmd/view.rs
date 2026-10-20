//! `devbridge view` (`viewCmd`, native window only). Owned by W5.

use devbridge_core::Result;

/// Options: `-d/--device <d>`, `--quality <q>`, `--new-window`, `--replace`,
/// `--port <p>` (accepted and unused, as in Node). `--browser` / `--no-open` are
/// recognised only to say the browser window is gone and to use the native window
/// (decision Q1).
/// 1. off Windows: say the window is Windows-only, exit 1
/// 2. the exe: `DEVBRIDGE_VIEW_EXE`, else `devbridge-view.exe` next to `current_exe`;
///    missing: an error with install hints
/// 3. with `--device` and open windows (`WindowsState::read` + `platform::pid_alive`):
///    `client.devices(false)` (5 s timeout; failure skips this step), `match_device`
///    (none: `No simulator matches "{d}". Run "devbridge devices" to list them.`),
///    and unless `--new-window`/`--replace` or already open, the 1/2 prompt of
///    `askWhere` on a TTY ("Cancelled." on anything else)
/// 4. `platform::spawn_detached(exe, [--device udid] [--quality q] [--action new|replace])`
/// 5. "✓ Opened the simulator window[ ({name})]."
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("view"))
}
