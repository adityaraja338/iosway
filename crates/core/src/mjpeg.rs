//! The agent's `multipart/x-mixed-replace` JPEG stream (`GET /stream`): each part
//! is `--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: N\r\n\r\n<N bytes>\r\n`.

use serde::Serialize;

/// Splits the stream into JPEGs by each part's Content-Length, as the window's
/// fallback view does (`spawn_fallback` in desktop/src/net.rs):
/// - find the end of the part head ("\r\n\r\n"); with none and more than 64 KiB
///   buffered, drop the buffer
/// - look for a `content-length:` header (case-insensitive); without one, drop
///   the head and go on
/// - wait until all N bytes are there, then emit them
#[derive(Debug, Default)]
pub struct PartParser {
    buf: Vec<u8>,
}

impl PartParser {
    pub fn new() -> PartParser {
        PartParser::default()
    }

    /// Adds a chunk and returns the JPEGs it completed, in order.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        todo!()
    }
}

/// A JPEG's pixel size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct JpegSize {
    pub width: u32,
    pub height: u32,
}

/// The size from the first SOFn marker (as `jpegSize` in src/agent/screen.js),
/// or None if the data isn't a JPEG or has no frame header.
pub fn jpeg_size(jpeg: &[u8]) -> Option<JpegSize> {
    todo!()
}
