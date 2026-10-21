//! The agent's `multipart/x-mixed-replace` JPEG stream (`GET /stream`): each part
//! is `--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: N\r\n\r\n<N bytes>\r\n`.

use serde::Serialize;

/// With no part head in sight and more than this buffered, the buffer is dropped.
const MAX_HEAD: usize = 65536;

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
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            let Some(h) = find(&self.buf, b"\r\n\r\n") else {
                if self.buf.len() > MAX_HEAD {
                    self.buf.clear();
                }
                break;
            };
            let head = String::from_utf8_lossy(&self.buf[..h]).to_ascii_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok());
            let Some(len) = len else {
                self.buf.drain(..h + 4);
                continue;
            };
            if self.buf.len() < h + 4 + len {
                break;
            }
            out.push(self.buf[h + 4..h + 4 + len].to_vec());
            self.buf.drain(..h + 4 + len);
        }
        out
    }
}

fn find(buf: &[u8], needle: &[u8]) -> Option<usize> {
    buf.windows(needle.len()).position(|w| w == needle)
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
    if jpeg.len() < 2 || jpeg[0] != 0xff || jpeg[1] != 0xd8 {
        return None;
    }
    let be16 = |i: usize| u32::from(jpeg[i]) << 8 | u32::from(jpeg[i + 1]);
    let mut i = 2;
    while i + 9 < jpeg.len() {
        if jpeg[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = jpeg[i + 1];
        let len = be16(i + 2) as usize;
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            return Some(JpegSize {
                height: be16(i + 5),
                width: be16(i + 7),
            });
        }
        i += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(jpeg: &[u8]) -> Vec<u8> {
        let mut p = format!(
            "--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            jpeg.len()
        )
        .into_bytes();
        p.extend_from_slice(jpeg);
        p.extend_from_slice(b"\r\n");
        p
    }

    /// A minimal JPEG: SOI, an APP0 segment, a DHT (C4, not a frame), then SOF0.
    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut j = vec![0xff, 0xd8];
        j.extend_from_slice(&[0xff, 0xe0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        j.extend_from_slice(&[0xff, 0xc4, 0x00, 0x04, 0x00, 0x00]);
        j.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08]);
        j.extend_from_slice(&height.to_be_bytes());
        j.extend_from_slice(&width.to_be_bytes());
        j.extend_from_slice(&[0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01]);
        j.extend_from_slice(&[0xff, 0xd9]);
        j
    }

    #[test]
    fn sizes() {
        assert_eq!(
            jpeg_size(&jpeg(1179, 2556)),
            Some(JpegSize {
                width: 1179,
                height: 2556
            })
        );
        assert_eq!(jpeg_size(b""), None);
        assert_eq!(jpeg_size(b"\x89PNG\r\n\x1a\n0000000000"), None);
        // SOI and no frame header
        assert_eq!(
            jpeg_size(&[0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0, 0, 0, 0, 0xff, 0xd9]),
            None
        );
        // a progressive frame (SOF2) counts too
        let mut p = jpeg(10, 20);
        let at = p.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        p[at + 1] = 0xc2;
        assert_eq!(
            jpeg_size(&p),
            Some(JpegSize {
                width: 10,
                height: 20
            })
        );
    }

    #[test]
    fn parts_in_one_chunk() {
        let a = jpeg(1, 2);
        let b = b"second frame".to_vec();
        let mut data = part(&a);
        data.extend(part(&b));
        let mut p = PartParser::new();
        assert_eq!(p.push(&data), vec![a, b]);
        assert_eq!(p.push(b""), Vec::<Vec<u8>>::new());
    }

    #[test]
    fn parts_split_across_chunks() {
        let frames: Vec<Vec<u8>> = (0..5u8).map(|n| vec![n; 100 + n as usize]).collect();
        let data: Vec<u8> = frames.iter().flat_map(|f| part(f)).collect();
        for size in [1, 2, 3, 7, 50, 99, 1000] {
            let mut p = PartParser::new();
            let got: Vec<Vec<u8>> = data.chunks(size).flat_map(|c| p.push(c)).collect();
            assert_eq!(got, frames, "chunk size {size}");
        }
    }

    #[test]
    fn heads_without_length_and_junk() {
        let mut p = PartParser::new();
        let mut data = b"--devbridgeframe\r\nContent-Type: image/jpeg\r\n\r\n".to_vec();
        data.extend(b"--x\r\nCONTENT-LENGTH:  3 \r\n\r\nabc\r\n");
        assert_eq!(p.push(&data), vec![b"abc".to_vec()]);
        // Over 64 KiB without a part head: dropped, then parsing goes on.
        assert!(p.push(&vec![b'x'; 70_000]).is_empty());
        assert!(p.buf.is_empty());
        assert_eq!(p.push(&part(b"ok")), vec![b"ok".to_vec()]);
    }
}
