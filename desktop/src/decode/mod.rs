// H.264 decoding for the winit + wgpu window, one decoder per OS: VideoToolbox
// on macOS, Media Foundation on Windows, and on Linux the system's libavcodec
// or else Cisco's openh264, both loaded at runtime (nothing H.264 is compiled in).

#[cfg(target_os = "macos")]
pub mod videotoolbox;
pub mod jpeg;
#[cfg(windows)]
pub mod mediafoundation;
#[cfg(target_os = "linux")]
pub mod ffmpeg;
#[cfg(any(target_os = "linux", test))]
pub mod openh264;

// One image plane: rows of `stride` bytes.
pub struct Plane {
    pub data: Vec<u8>,
    pub stride: usize,
}

pub enum FrameData {
    // Luma, then interleaved Cb/Cr at half resolution (BT.709, video range).
    Nv12 { y: Plane, uv: Plane },
    // Luma, Cb and Cr planes, chroma at half resolution (BT.709, video range).
    // From the software decoders on Linux.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    I420 { y: Plane, u: Plane, v: Plane },
    // 8-bit BGRA (fallback-mode JPEGs).
    Bgra(Plane),
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub data: FrameData,
}

pub trait Decoder: Send {
    // Feeds one Annex B access unit; returns the picture it completes, if any.
    fn decode(&mut self, au: &[u8], keyframe: bool) -> Result<Option<Frame>, String>;
}

// The H.264 decoder for this machine, or why there is none (the window then
// uses fallback mode and says so). A failure is remembered for the process, so
// a stalled download isn't retried per keyframe or per window.
pub fn pick() -> Result<Box<dyn Decoder>, String> {
    static FAILED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    pick_once(&FAILED, pick_new)
}

// Holds the lock while picking, so windows never download openh264 at once.
fn pick_once(failed: &std::sync::Mutex<Option<String>>, pick: impl FnOnce() -> Result<Box<dyn Decoder>, String>) -> Result<Box<dyn Decoder>, String> {
    let mut failed = failed.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(msg) = &*failed {
        return Err(msg.clone());
    }
    pick().inspect_err(|msg| *failed = Some(msg.clone()))
}

fn pick_new() -> Result<Box<dyn Decoder>, String> {
    // Debug builds: IOSWAY_VIEW_FORCE_JPEG=1 fails the H.264 decoder, so the
    // window takes its JPEG fallback (for checking it where the decoder works).
    #[cfg(debug_assertions)]
    if std::env::var_os("IOSWAY_VIEW_FORCE_JPEG").is_some() {
        return Err("forced by IOSWAY_VIEW_FORCE_JPEG".into());
    }
    #[cfg(target_os = "macos")]
    return Ok(Box::new(videotoolbox::VideoToolbox::new()));
    #[cfg(target_os = "linux")]
    return pick_soft(ffmpeg::load, || openh264::load(&openh264::dir(), openh264::fetch));
    #[cfg(windows)]
    return Ok(Box::new(mediafoundation::MediaFoundation::new()?));
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    Err("no H.264 decoder on this platform yet".into())
}

// Linux: libavcodec if the system has it, else Cisco's openh264.
#[cfg(any(target_os = "linux", test))]
fn pick_soft(ffmpeg: impl FnOnce() -> Option<Box<dyn Decoder>>, openh264: impl FnOnce() -> Result<Box<dyn Decoder>, String>) -> Result<Box<dyn Decoder>, String> {
    match ffmpeg() {
        Some(d) => Ok(d),
        None => openh264().map_err(|e| format!("libavcodec not found; {e}")),
    }
}

// The NAL units of an Annex B buffer (without their start codes).
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map(|&n| n - 3).unwrap_or(data.len());
        // A 4-byte start code leaves a zero at the end of the previous unit.
        while end > s && data[end - 1] == 0 && k + 1 < starts.len() {
            end -= 1;
        }
        if end > s {
            out.push(&data[s..end]);
        }
    }
    out
}

// Splits a recorded Annex B stream into access units: a new one starts at the
// first unit that follows a picture's slices (AUD, SPS, PPS, SEI or the next
// picture's first slice).
#[cfg(test)]
pub fn access_units(data: &[u8]) -> Vec<(Vec<u8>, bool)> {
    let mut out: Vec<(Vec<u8>, bool)> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let (mut has_slice, mut key) = (false, false);
    for nal in nal_units(data) {
        let t = nal[0] & 0x1f;
        let is_slice = t == 1 || t == 5;
        // first_mb_in_slice == 0 (the first bit of the slice header is 1) starts a picture.
        let first_slice = is_slice && nal.len() > 1 && nal[1] & 0x80 != 0;
        if has_slice && (!is_slice || first_slice) {
            out.push((std::mem::take(&mut cur), key));
            (has_slice, key) = (false, false);
        }
        cur.extend_from_slice(&[0, 0, 0, 1]);
        cur.extend_from_slice(nal);
        has_slice |= is_slice;
        key |= t == 5;
    }
    if has_slice {
        out.push((cur, key));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_annex_b() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 0x88, 9, 0, 0, 1, 0x41, 0x9a, 7];
        let nals = nal_units(&data);
        assert_eq!(nals, [&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 0x88, 9], &[0x41, 0x9a, 7]]);
        let aus = access_units(&data);
        assert_eq!(aus.len(), 2);
        assert!(aus[0].1 && !aus[1].1);
    }

    #[test]
    fn a_failed_pick_is_not_retried() {
        let cache = std::sync::Mutex::new(None);
        let mut calls = 0;
        for _ in 0..3 {
            let err = pick_once(&cache, || {
                calls += 1;
                Err("no network".into())
            })
            .err()
            .expect("no decoder");
            assert_eq!(err, "no network");
        }
        assert_eq!(calls, 1);
    }

    #[test]
    fn pick_falls_back_to_jpeg() {
        let dir = std::env::temp_dir().join(format!("iosway-pick-test-{}", std::process::id()));
        let err = pick_soft(|| None, || openh264::load(&dir, |_| Err("no network".into()))).err().expect("no decoder");
        assert_eq!(err, "libavcodec not found; openh264 download failed: no network");
    }

    // Linux: the recorded sample through a software decoder gives 4:2:0 pictures.
    #[cfg(target_os = "linux")]
    fn decodes_sample(mut d: Box<dyn Decoder>) {
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/sample.h264")).unwrap();
        let mut frames = Vec::new();
        for (au, key) in access_units(&data) {
            frames.extend(d.decode(&au, key).unwrap());
        }
        assert_eq!(frames.len(), 5);
        for f in &frames {
            assert_eq!((f.width, f.height), (604, 1312));
            let FrameData::I420 { y, u, .. } = &f.data else { panic!("not I420") };
            assert!(y.stride >= 604 && u.stride >= 302);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ffmpeg_decodes_sample() {
        match ffmpeg::load() {
            Some(d) => decodes_sample(d),
            None => eprintln!("skipped: no libavcodec on this machine"),
        }
    }

    // Downloads Cisco's library: `cargo test -p iosway-agent -- --ignored`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn openh264_decodes_sample() {
        let dir = std::env::temp_dir().join("iosway-openh264-test");
        decodes_sample(openh264::load(&dir, openh264::fetch).unwrap());
    }
}
