//! The upload body: a gzip tar of the files the Mac needs, which the agent
//! unpacks with node-tar (`tar.x({ strict: true })`).

use std::path::Path;

/// How many tar chunks may wait in the channel, so memory stays flat on a big upload.
pub const CHANNEL_CHUNKS: usize = 16;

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
    todo!()
}
