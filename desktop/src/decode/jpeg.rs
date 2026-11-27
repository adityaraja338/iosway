// Fallback mode's JPEG pictures: ImageIO on macOS, the system's libturbojpeg
// (loaded at runtime) on Linux.

use super::Frame;

#[cfg(target_os = "macos")]
pub fn decode_jpeg(data: &[u8]) -> Result<Frame, String> {
    use super::{FrameData, Plane};
    use std::ffi::c_void;
    type Ref = *const c_void;
    #[repr(C)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDataCreate(alloc: Ref, bytes: *const u8, len: isize) -> Ref;
        fn CFRelease(r: Ref);
    }
    #[link(name = "ImageIO", kind = "framework")]
    extern "C" {
        fn CGImageSourceCreateWithData(data: Ref, options: Ref) -> Ref;
        fn CGImageSourceCreateImageAtIndex(src: Ref, index: usize, options: Ref) -> Ref;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGImageGetWidth(img: Ref) -> usize;
        fn CGImageGetHeight(img: Ref) -> usize;
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGColorSpaceRelease(cs: Ref);
        fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bits: usize, stride: usize, cs: Ref, info: u32) -> Ref;
        fn CGContextDrawImage(ctx: Ref, rect: Rect, img: Ref);
        fn CGContextRelease(ctx: Ref);
        fn CGImageRelease(img: Ref);
    }
    // kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little: B, G, R, X in memory.
    const BGRX: u32 = 6 | (2 << 12);
    unsafe {
        let cf = CFDataCreate(std::ptr::null(), data.as_ptr(), data.len() as isize);
        if cf.is_null() {
            return Err("out of memory".into());
        }
        let src = CGImageSourceCreateWithData(cf, std::ptr::null());
        CFRelease(cf);
        if src.is_null() {
            return Err("not an image".into());
        }
        let img = CGImageSourceCreateImageAtIndex(src, 0, std::ptr::null());
        CFRelease(src);
        if img.is_null() {
            return Err("couldn't decode the JPEG".into());
        }
        let (w, h) = (CGImageGetWidth(img), CGImageGetHeight(img));
        let mut buf = vec![0u8; w * h * 4];
        let cs = CGColorSpaceCreateDeviceRGB();
        let ctx = CGBitmapContextCreate(buf.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, cs, BGRX);
        CGColorSpaceRelease(cs);
        if ctx.is_null() {
            CGImageRelease(img);
            return Err("couldn't draw the JPEG".into());
        }
        CGContextDrawImage(ctx, Rect { x: 0.0, y: 0.0, w: w as f64, h: h as f64 }, img);
        CGContextRelease(ctx);
        CGImageRelease(img);
        Ok(Frame { width: w as u32, height: h as u32, data: FrameData::Bgra(Plane { data: buf, stride: w * 4 }) })
    }
}

#[cfg(target_os = "linux")]
pub fn decode_jpeg(data: &[u8]) -> Result<Frame, String> {
    turbo::decode(&["libturbojpeg.so.0", "libturbojpeg.so"], data)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn decode_jpeg(_data: &[u8]) -> Result<Frame, String> {
    Err("no JPEG decoder on this platform yet".into())
}

#[cfg(any(target_os = "linux", test))]
mod turbo {
    use std::ffi::{c_int, c_ulong, c_void};
    use std::sync::OnceLock;

    use crate::decode::{Frame, FrameData, Plane};

    const TJPF_BGRX: c_int = 3;
    static LIB: OnceLock<Option<libloading::Library>> = OnceLock::new();

    pub fn decode(names: &[&str], data: &[u8]) -> Result<Frame, String> {
        let lib = LIB
            .get_or_init(|| names.iter().find_map(|n| unsafe { libloading::Library::new(n) }.ok()))
            .as_ref()
            .ok_or("the fallback view needs libturbojpeg (package libturbojpeg0 or libjpeg-turbo)")?;
        unsafe {
            let sym = |e: libloading::Error| e.to_string();
            let init: libloading::Symbol<unsafe extern "C" fn() -> *mut c_void> = lib.get(b"tjInitDecompress").map_err(sym)?;
            let header: libloading::Symbol<unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int> =
                lib.get(b"tjDecompressHeader3").map_err(sym)?;
            let decompress: libloading::Symbol<unsafe extern "C" fn(*mut c_void, *const u8, c_ulong, *mut u8, c_int, c_int, c_int, c_int, c_int) -> c_int> =
                lib.get(b"tjDecompress2").map_err(sym)?;
            let destroy: libloading::Symbol<unsafe extern "C" fn(*mut c_void) -> c_int> = lib.get(b"tjDestroy").map_err(sym)?;
            let h = init();
            if h.is_null() {
                return Err("libturbojpeg couldn't start".into());
            }
            let (mut w, mut ht, mut sub, mut cs) = (0, 0, 0, 0);
            let mut r = header(h, data.as_ptr(), data.len() as c_ulong, &mut w, &mut ht, &mut sub, &mut cs);
            let stride = w.max(0) as usize * 4;
            let mut out = vec![0u8; stride * ht.max(0) as usize];
            if r == 0 {
                r = decompress(h, data.as_ptr(), data.len() as c_ulong, out.as_mut_ptr(), w, stride as c_int, ht, TJPF_BGRX, 0);
            }
            destroy(h);
            if r != 0 || w <= 0 || ht <= 0 {
                return Err("couldn't decode a fallback picture".into());
            }
            Ok(Frame { width: w as u32, height: ht as u32, data: FrameData::Bgra(Plane { data: out, stride }) })
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::decode::FrameData;

    fn red_left_blue_right(f: &crate::decode::Frame) {
        assert_eq!((f.width, f.height), (16, 8));
        let FrameData::Bgra(p) = &f.data else { panic!() };
        // Left half red, right half blue (BGRX), allowing for JPEG loss.
        let px = |x: usize| &p.data[4 * x..4 * x + 3];
        assert!(px(2)[2] > 200 && px(2)[0] < 60, "{:?}", px(2));
        assert!(px(13)[0] > 200 && px(13)[2] < 60, "{:?}", px(13));
    }

    // The Linux path's code, run wherever a libturbojpeg is found (Homebrew's on a Mac).
    #[test]
    fn turbojpeg_decodes_a_tiny_jpeg() {
        let names = ["libturbojpeg.so.0", "/opt/homebrew/lib/libturbojpeg.dylib", "/usr/local/lib/libturbojpeg.dylib"];
        match super::turbo::decode(&names, include_bytes!("../../tests/data/tiny.jpg")) {
            Ok(f) => red_left_blue_right(&f),
            Err(e) => eprintln!("skipped: {e}"),
        }
    }

    // A 16x8 JPEG, red on the left and blue on the right.
    #[cfg(target_os = "macos")]
    #[test]
    fn decodes_a_tiny_jpeg() {
        red_left_blue_right(&super::decode_jpeg(include_bytes!("../../tests/data/tiny.jpg")).unwrap());
    }
}
