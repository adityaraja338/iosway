//! `devbridge stream-test [-d <device>] [--seconds <n>]` (`streamTestCmd`).

use devbridge_core::Result;

/// Options: `-d/--device <d>`, `--seconds <n>` (default 10); no positionals.
/// Holds a session, then, with the Node wording:
/// 1. `client.screen(device)`: "✓ Device: {name} ({runtime}, {state})"; "✓ AXe {v} found on the Mac"
///    or "✗ AXe not found on the Mac; the stream will use slower simctl screenshots"
/// 2. `client.stream(device, 30)`: "✓ The Mac answered the stream request in {ms} ms",
///    dim "  Watching for {n}s…"; count frames with `mjpeg::PartParser` (first frame's
///    time and `jpeg_size`) for n seconds, then drop the stream
/// 3. "✓ Received {count} frames ({fps:.1} fps), first after {ms} ms[, {w}x{h}]" or
///    "✗ No frames arrived in {n}s ({bytes} bytes received)."
/// 4. `client.screen` again; dim "  Mac stream mode: {mode}, frames produced: {frames}" and
///    "  Last message from the Mac: {lastError}" when present
/// 5. no frames: the two dim AXe hints from cli.js, exit 1
pub async fn run(args: Vec<String>) -> Result<i32> {
    Err(super::not_yet("stream-test"))
}
