//! `devbridge run [ios|android]` (`runCmd`).

use devbridge_core::Result;

/// Options as Node: `-d/--device <d>`, `--rebuild`, `--clean`, `--metro-port <p>`,
/// `--metro-host <ip>`, `-v/--verbose`, `--skip-sync`, `--show-mac`; positionals allowed.
/// The platform is the first positional, default "ios". The project root is found
/// first (`Error::NoProject` even for android).
///
/// **android:** `platform::npx()` with `expo run:android` plus every argument after
/// "android" as given (more permissive than Node, which rejects unknown options),
/// in the project root, stdio inherited; the exit code is the child's.
///
/// **other platforms:** `Unknown platform "{p}". Use ios or android.`
///
/// **ios:**
/// 1. config; metro port (default 8081); metro host = `--metro-host` or `metro::local_address_to`
/// 2. if `!metro::metro_running(port)`: yellow
///    "! Metro isn't running on port {p}. Start it in another terminal: npx expo start --dev-client"
/// 3. `Session::hold`; on a later loss: red "\n✗ {msg}" then dim
///    "  If a build was running, it keeps going on the Mac; run \"devbridge run ios\" again to pick it up.", exit 1
/// 4. sync (as `devbridge sync`), unless `--skip-sync` (then `project_id`/`detect_cng` only)
/// 5. `client.run(RunRequest{…})`, events printed as documented on `RunEvent`, inside
///    `select!` with `session.lost()`
/// 6. close the session. Ok: green "✓ Running on the simulator ({secs:.1}s). Edit on this PC and Fast Refresh will update it."
///    Failed: red "✗ {error}", then (unless verbose) the tail or the last 25 recent lines dim
///    with 4 spaces, then dim "  Full log on the Mac: {logFile}", exit 1.
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("run"))
}
