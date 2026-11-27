// Fallback mode's JPEG pictures, decoded by the OS: ImageIO on macOS.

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

#[cfg(not(target_os = "macos"))]
pub fn decode_jpeg(_data: &[u8]) -> Result<Frame, String> {
    Err("no JPEG decoder on this platform yet".into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use crate::decode::FrameData;

    // A 16x8 JPEG, red on the left and blue on the right.
    #[test]
    fn decodes_a_tiny_jpeg() {
        let f = super::decode_jpeg(include_bytes!("../../tests/data/tiny.jpg")).unwrap();
        assert_eq!((f.width, f.height), (16, 8));
        let FrameData::Bgra(p) = &f.data else { panic!() };
        // Left half red, right half blue (BGRX), allowing for JPEG loss.
        let px = |x: usize| &p.data[4 * x..4 * x + 3];
        assert!(px(2)[2] > 200 && px(2)[0] < 60, "{:?}", px(2));
        assert!(px(13)[0] > 200 && px(13)[2] < 60, "{:?}", px(13));
    }
}
