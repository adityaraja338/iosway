//! The upload body: a gzip tar of the files the Mac needs, which the agent
//! unpacks with node-tar (`tar.x({ strict: true })`).

use std::fs::Metadata;
use std::io::{self, Read, Write};
use std::path::Path;

use flate2::write::GzEncoder;
use flate2::Compression;
use tokio::sync::mpsc;

/// How many tar chunks may wait in the channel, so memory stays flat on a big upload.
pub const CHANNEL_CHUNKS: usize = 16;

/// The size of one chunk sent down the channel.
const CHUNK: usize = 64 * 1024;

/// A streamed `reqwest::Body` with the gzip tar of `need` (rel paths under `root`).
/// Like node-tar's `tar.c({ gzip: true, portable: true })`:
/// - `/`-separated names, regular files only, in `need`'s order
/// - mode 0o644, the file's own mtime (whole seconds), no uid/gid/uname/gname
/// - names that don't fit ustar (over 100 bytes, or non-ASCII) use GNU or PAX
///   long-name headers that node-tar reads
///
/// The tar is written on a blocking thread into a bounded channel
/// ([`CHANNEL_CHUNKS`]); a read error ends the body with that error, so the
/// upload fails instead of sending a short tar.
pub fn tar_gz_body(root: &Path, need: Vec<String>) -> reqwest::Body {
    reqwest::Body::wrap_stream(tar_gz_stream(root, need))
}

/// The chunks of [`tar_gz_body`], as a stream.
pub fn tar_gz_stream(
    root: &Path,
    need: Vec<String>,
) -> impl futures_util::Stream<Item = io::Result<Vec<u8>>> + Send + 'static {
    let (tx, rx) = mpsc::channel::<io::Result<Vec<u8>>>(CHANNEL_CHUNKS);
    let root = root.to_path_buf();
    // A plain thread rather than spawn_blocking: `blocking_send` must not run on
    // a runtime thread, and this works whether or not a runtime is current.
    std::thread::spawn(move || {
        let writer = ChannelWriter {
            tx: tx.clone(),
            buf: Vec::with_capacity(CHUNK),
        };
        let result = write_tar_gz(&root, &need, writer).and_then(|mut w| w.send_buf());
        if let Err(e) = result {
            // The receiver may be gone (the request was dropped); nothing to do then.
            let _ = tx.blocking_send(Err(e));
        }
    });
    futures_util::stream::unfold(rx, |mut rx| async move {
        let item = rx.recv().await?;
        Some((item, rx))
    })
}

/// Sends what it's given down the channel in [`CHUNK`]-sized pieces.
struct ChannelWriter {
    tx: mpsc::Sender<io::Result<Vec<u8>>>,
    buf: Vec<u8>,
}

impl ChannelWriter {
    fn send_buf(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(CHUNK));
        self.tx
            .blocking_send(Ok(chunk))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "upload stopped"))
    }
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= CHUNK {
            self.send_buf()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Writes the gzip tar of `need` into `w` and returns it, finished. Blocking.
pub fn write_tar_gz<W: Write>(root: &Path, need: &[String], w: W) -> io::Result<W> {
    let gz = GzEncoder::new(w, Compression::default());
    let mut tar = tar::Builder::new(gz);
    for rel in need {
        append_file(&mut tar, root, rel)?;
    }
    tar.into_inner()?.finish()
}

fn append_file<W: Write>(tar: &mut tar::Builder<W>, root: &Path, rel: &str) -> io::Result<()> {
    let path = root.join(rel);
    let mut file = std::fs::File::open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other(format!("Not a file: {rel}")));
    }
    let size = meta.len();
    let name = rel.as_bytes();
    let fits = name.len() <= 100 && name.is_ascii();
    if !fits {
        let records = pax_record("path", rel);
        let mut pax = tar::Header::new_ustar();
        set_name(&mut pax, &format!("PaxHeader/{rel}"));
        pax.set_entry_type(tar::EntryType::XHeader);
        pax.set_mode(0o644);
        pax.set_mtime(mtime_secs(&meta));
        pax.set_size(records.len() as u64);
        pax.set_cksum();
        tar.append(&pax, records.as_slice())?;
    }
    let mut header = tar::Header::new_ustar();
    // With a PAX path the ustar name is only a fallback: keep what fits as ASCII.
    set_name(&mut header, rel);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_mode(portable_mode(&meta));
    header.set_mtime(mtime_secs(&meta));
    header.set_size(size);
    header.set_cksum();
    let exact = ExactReader {
        inner: (&mut file).take(size),
        left: size,
        rel,
    };
    tar.append(&header, exact)
}

/// The ustar name field: the name's first 100 bytes, with anything that isn't
/// printable ASCII as `_` (only used as is when the name fits; otherwise a PAX
/// `path` record before it has the real name). uid, gid, uname and gname stay
/// empty, as node-tar's portable mode leaves them.
fn set_name(header: &mut tar::Header, name: &str) {
    let field = &mut header.as_old_mut().name;
    field.fill(0);
    for (dst, b) in field.iter_mut().zip(name.bytes()) {
        *dst = if (0x20..0x7f).contains(&b) { b } else { b'_' };
    }
}

/// One PAX record, `"<len> <key>=<value>\n"`, where len counts the whole record.
fn pax_record(key: &str, value: &str) -> Vec<u8> {
    let rest = key.len() + value.len() + 3; // ' ', '=', '\n'
    let mut len = rest + 1;
    while len != rest + len.to_string().len() {
        len = rest + len.to_string().len();
    }
    format!("{len} {key}={value}\n").into_bytes()
}

/// Whole seconds of the file's mtime (0 before 1970).
fn mtime_secs(meta: &Metadata) -> u64 {
    (super::hash::mtime_ms(meta) / 1000.0).floor().max(0.0) as u64
}

/// node-tar's `modeFix(mode, false, portable = true)`: `(mode | 0o600) & ~0o22`.
/// On Windows Node reports 0o666 (0o444 when read-only), so it's always 0o644.
#[cfg(unix)]
fn portable_mode(meta: &Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    ((meta.permissions().mode() & 0o7777) | 0o600) & !0o22
}

#[cfg(not(unix))]
fn portable_mode(_meta: &Metadata) -> u32 {
    0o644
}

/// Reads exactly `left` bytes, failing if the file got shorter after its header
/// was written (a short entry would corrupt the rest of the tar).
struct ExactReader<'a, R> {
    inner: R,
    left: u64,
    rel: &'a str,
}

impl<R: Read> Read for ExactReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 && self.left > 0 && !buf.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("{} changed while uploading", self.rel),
            ));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use futures_util::StreamExt;
    use std::fs;

    fn entries(tgz: &[u8]) -> Vec<(String, Vec<u8>, u32)> {
        let mut ar = tar::Archive::new(GzDecoder::new(tgz));
        ar.entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let path = e.path().unwrap().to_string_lossy().replace('\\', "/");
                let mode = e.header().mode().unwrap();
                let mut data = Vec::new();
                e.read_to_end(&mut data).unwrap();
                (path, data, mode)
            })
            .collect()
    }

    #[test]
    fn pax_record_lengths() {
        assert_eq!(pax_record("path", "a"), b"9 path=a\n");
        let r = pax_record("path", &"x".repeat(90));
        assert_eq!(r.len(), 99);
        assert!(r.starts_with(b"99 path="));
        // 98 bytes without the length: "100" would make it 101, so it's 101.
        let r = pax_record("path", &"x".repeat(91));
        assert_eq!(r.len(), 101);
        assert!(r.starts_with(b"101 path="));
    }

    #[test]
    fn tar_has_the_files() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        let long = format!("{}/{}.txt", "d".repeat(60), "f".repeat(70));
        let names = vec![
            "a.txt".to_string(),
            "sub/é😀.txt".to_string(),
            long.clone(),
            "empty".to_string(),
        ];
        for n in &names {
            let p = r.join(n);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, if n == "empty" { "" } else { n.as_str() }).unwrap();
        }
        let tgz = write_tar_gz(r, &names, Vec::new()).unwrap();
        let got = entries(&tgz);
        assert_eq!(got.len(), 4);
        for ((path, data, mode), n) in got.iter().zip(&names) {
            assert_eq!(path, n);
            assert_eq!(
                data,
                if n == "empty" {
                    b"" as &[u8]
                } else {
                    n.as_bytes()
                }
            );
            assert_eq!(*mode, 0o644);
        }
    }

    #[test]
    fn missing_file_fails() {
        let t = tempfile::tempdir().unwrap();
        assert!(write_tar_gz(t.path(), &["nope".to_string()], Vec::new()).is_err());
    }

    #[tokio::test]
    async fn stream_matches_and_ends_with_errors() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        // Bigger than a few chunks, so the bounded channel has to wait.
        // Bytes that don't compress (xorshift).
        let mut x = 0x2545_f491_u32;
        let big: Vec<u8> = (0..3_000_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect();
        fs::write(r.join("big.bin"), &big).unwrap();
        let mut s = Box::pin(tar_gz_stream(r, vec!["big.bin".into()]));
        let mut all = Vec::new();
        let mut chunks = 0;
        while let Some(c) = s.next().await {
            all.extend(c.unwrap());
            chunks += 1;
        }
        assert!(chunks > 1);
        let got = entries(&all);
        assert_eq!(got[0].0, "big.bin");
        assert_eq!(got[0].1, big);

        let mut s = Box::pin(tar_gz_stream(r, vec!["big.bin".into(), "gone".into()]));
        let mut last = None;
        while let Some(c) = s.next().await {
            last = Some(c);
        }
        assert!(last.unwrap().is_err());
    }
}
