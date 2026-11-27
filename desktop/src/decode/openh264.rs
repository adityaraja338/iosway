// Only tests use it outside Linux.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

// Cisco's openh264, for Linux machines without libavcodec. Cisco pays the H.264
// licence for its own binary only when each user downloads it from Cisco, so
// it's fetched on first use into ~/.local/share/devbridge/ and checked against
// the SHA-256 Cisco publishes for it (pinned below).

use std::ffi::{c_char, c_long, c_uchar, c_void};
use std::path::{Path, PathBuf};

use super::{Decoder, Frame, FrameData, Plane};

// From https://github.com/cisco/openh264/releases/tag/v2.7.0 (the
// .signed.sha256.txt next to each binary): hashes of the unpacked .so.
#[cfg(target_arch = "aarch64")]
const BUILD: (&str, &str) = ("libopenh264-2.7.0-linux-arm64.8.so", "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82");
#[cfg(not(target_arch = "aarch64"))]
const BUILD: (&str, &str) = ("libopenh264-2.7.0-linux64.8.so", "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3");

pub fn dir() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    data.join("devbridge")
}

// Downloads `url` (plain HTTP: the checksum is what's trusted).
pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
        let res = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("HTTP {}", res.status()));
        }
        res.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
    })
}

// ponytail: unpacks with the system's bunzip2 (in every distro's base image);
// a bzip2 decoder in Rust if a machine without it turns up.
fn bunzip2(data: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new("bunzip2").arg("-c").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("bunzip2: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let data = data.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&data));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    if !out.status.success() {
        return Err("bunzip2 failed".into());
    }
    Ok(out.stdout)
}

// Saves the library only if it is the one Cisco published.
pub fn save_checked(dir: &Path, so: &[u8], sha256: &str) -> Result<PathBuf, String> {
    let got = hex(&sha256_digest(so));
    if got != sha256 {
        return Err(format!("openh264 download failed: checksum mismatch (expected {sha256}, got {got})"));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("openh264: {e}"))?;
    let path = dir.join(BUILD.0);
    let tmp = path.with_extension(format!("part.{}", std::process::id()));
    std::fs::write(&tmp, so).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| format!("openh264: {e}"))?;
    Ok(path)
}

// The library's path, downloading it first if it isn't there (or isn't right).
pub fn ensure(dir: &Path, fetch: impl FnOnce(&str) -> Result<Vec<u8>, String>) -> Result<PathBuf, String> {
    let path = dir.join(BUILD.0);
    if std::fs::read(&path).is_ok_and(|b| hex(&sha256_digest(&b)) == BUILD.1) {
        return Ok(path);
    }
    let url = format!("http://ciscobinary.openh264.org/{}.bz2", BUILD.0);
    let bz = fetch(&url).map_err(|e| format!("openh264 download failed: {e}"))?;
    let so = bunzip2(&bz).map_err(|e| format!("openh264 download failed: couldn't unpack it ({e})"))?;
    save_checked(dir, &so, BUILD.1)
}

pub fn load(dir: &Path, fetch: impl FnOnce(&str) -> Result<Vec<u8>, String>) -> Result<Box<dyn Decoder>, String> {
    let path = ensure(dir, fetch)?;
    Ok(Box::new(OpenH264::new(&path)?))
}

// ---- the C API (codec_api.h) ---------------------------------------------------

type Dec = *mut *const Vtbl;

#[repr(C)]
struct Vtbl {
    initialize: unsafe extern "C" fn(Dec, *const DecodingParam) -> c_long,
    uninitialize: unsafe extern "C" fn(Dec) -> c_long,
    decode_frame: *const c_void,
    decode_frame_no_delay: unsafe extern "C" fn(Dec, *const c_uchar, i32, *mut *mut c_uchar, *mut BufferInfo) -> i32,
    decode_frame2: *const c_void,
    flush_frame: unsafe extern "C" fn(Dec, *mut *mut c_uchar, *mut BufferInfo) -> i32,
    // DecodeParser, DecodeFrameEx, SetOption, GetOption follow.
}

#[repr(C)]
struct DecodingParam {
    file_name_restructed: *mut c_char,
    cpu_load: u32,
    target_dq_layer: u8,
    ec_active_idc: i32,
    parse_only: bool,
    video_size: u32,
    video_bs_type: i32,
}

#[repr(C)]
struct BufferInfo {
    status: i32,
    in_ts: u64,
    out_ts: u64,
    width: i32,
    height: i32,
    format: i32,
    stride: [i32; 2],
    dst: [*mut c_uchar; 3],
}

pub struct OpenH264 {
    dec: Dec,
    destroy: unsafe extern "C" fn(Dec),
    _lib: libloading::Library,
}

// The decoder is only used from the window's decode thread.
unsafe impl Send for OpenH264 {}

impl OpenH264 {
    pub fn new(path: &Path) -> Result<OpenH264, String> {
        unsafe {
            let lib = libloading::Library::new(path).map_err(|e| format!("openh264: {e}"))?;
            let create: libloading::Symbol<unsafe extern "C" fn(*mut Dec) -> i32> = lib.get(b"WelsCreateDecoder").map_err(|e| format!("openh264: {e}"))?;
            let destroy: unsafe extern "C" fn(Dec) = *lib.get(b"WelsDestroyDecoder").map_err(|e| format!("openh264: {e}"))?;
            let mut dec: Dec = std::ptr::null_mut();
            if create(&mut dec) != 0 || dec.is_null() {
                return Err("openh264: couldn't create a decoder".into());
            }
            // AVC stream, error concealment off, every layer.
            let param = DecodingParam { file_name_restructed: std::ptr::null_mut(), cpu_load: 0, target_dq_layer: 0xff, ec_active_idc: 0, parse_only: false, video_size: 0, video_bs_type: 0 };
            if ((**dec).initialize)(dec, &param) != 0 {
                destroy(dec);
                return Err("openh264: couldn't start the decoder".into());
            }
            Ok(OpenH264 { dec, destroy, _lib: lib })
        }
    }
}

impl Drop for OpenH264 {
    fn drop(&mut self) {
        unsafe {
            ((**self.dec).uninitialize)(self.dec);
            (self.destroy)(self.dec);
        }
    }
}

impl Decoder for OpenH264 {
    fn decode(&mut self, au: &[u8], _keyframe: bool) -> Result<Option<Frame>, String> {
        unsafe {
            let mut dst = [std::ptr::null_mut(); 3];
            let mut info: BufferInfo = std::mem::zeroed();
            let mut state = ((**self.dec).decode_frame_no_delay)(self.dec, au.as_ptr(), au.len() as i32, dst.as_mut_ptr(), &mut info);
            if info.status != 1 && state == 0 {
                // 2.x keeps a picture back for reordering (seen with the first IDR of
                // a simulator stream); a live view wants it now.
                state = ((**self.dec).flush_frame)(self.dec, dst.as_mut_ptr(), &mut info);
            }
            if info.status != 1 {
                return if state != 0 { Err(format!("openh264 error {state:#x}")) } else { Ok(None) };
            }
            let (w, h) = (info.width as usize, info.height as usize);
            let plane = |p: *mut u8, stride: i32, rows: usize| {
                let stride = stride as usize;
                Plane { data: std::slice::from_raw_parts(p, stride * rows).to_vec(), stride }
            };
            let ch = h.div_ceil(2);
            Ok(Some(Frame {
                width: w as u32,
                height: h as u32,
                data: FrameData::I420 { y: plane(info.dst[0], info.stride[0], h), u: plane(info.dst[1], info.stride[1], ch), v: plane(info.dst[2], info.stride[1], ch) },
            }))
        }
    }
}

// ---- SHA-256 (FIPS 180-4), for the one check above --------------------------------

pub fn sha256_digest(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[4 * i..4 * i + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[4 * i..4 * i + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_standard_vectors() {
        assert_eq!(hex(&sha256_digest(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // Two blocks of padding.
        assert_eq!(hex(&sha256_digest(&[b'a'; 64])), "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
    }

    #[test]
    fn openh264_checksum_mismatch_rejected() {
        let dir = std::env::temp_dir().join(format!("devbridge-oh264-test-{}", std::process::id()));
        let err = save_checked(&dir, b"not the library", BUILD.1).expect_err("rejected");
        assert!(err.starts_with("openh264 download failed: checksum mismatch"), "{err}");
        assert!(!dir.join(BUILD.0).exists());
    }
}
