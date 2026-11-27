// Fallback mode's JPEG pictures, decoded in Rust (zune-jpeg) so they need no
// system library on macOS or Linux. Windows' Win32 window decodes them with WIC.

use super::Frame;

#[cfg(not(windows))]
pub fn decode_jpeg(data: &[u8]) -> Result<Frame, String> {
    use super::{FrameData, Plane};
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(data, options);
    let pixels = d.decode().map_err(|e| format!("couldn't decode a fallback picture: {e:?}"))?;
    let info = d.info().ok_or("couldn't decode a fallback picture")?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return Err("couldn't decode a fallback picture".into());
    }
    Ok(Frame { width: w as u32, height: h as u32, data: FrameData::Bgra(Plane { data: pixels, stride: w * 4 }) })
}

#[cfg(windows)]
#[allow(dead_code)]
pub fn decode_jpeg(_data: &[u8]) -> Result<Frame, String> {
    Err("the Windows window decodes JPEGs with WIC".into())
}

#[cfg(all(test, not(windows)))]
mod tests {
    use crate::decode::FrameData;

    // A 16x8 JPEG, red on the left and blue on the right.
    #[test]
    fn decodes_a_tiny_jpeg() {
        let f = super::decode_jpeg(include_bytes!("../../tests/data/tiny.jpg")).unwrap();
        assert_eq!((f.width, f.height), (16, 8));
        let FrameData::Bgra(p) = &f.data else { panic!() };
        assert_eq!(p.stride, 64);
        // BGRX, allowing for JPEG loss.
        let px = |x: usize| &p.data[4 * x..4 * x + 3];
        assert!(px(2)[2] > 200 && px(2)[0] < 60, "{:?}", px(2));
        assert!(px(13)[0] > 200 && px(13)[2] < 60, "{:?}", px(13));
    }

    #[test]
    fn rejects_a_broken_jpeg() {
        let tiny = include_bytes!("../../tests/data/tiny.jpg");
        assert!(super::decode_jpeg(&tiny[..40]).is_err());
        assert!(super::decode_jpeg(b"not a jpeg").is_err());
    }
}
