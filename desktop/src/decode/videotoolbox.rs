// macOS: Apple's hardware decoder through VideoToolbox's C API, called
// directly (no bindings crate). Frames come out as NV12 in system memory.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

use super::{nal_units, Decoder, Frame, FrameData, Plane};

type CFTypeRef = *const c_void;
type OSStatus = i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

#[repr(C)]
struct CallbackRecord {
    callback: extern "C" fn(*mut c_void, *mut c_void, OSStatus, u32, CFTypeRef, CMTime, CMTime),
    refcon: *mut c_void,
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFAllocatorNull: CFTypeRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(cf: CFTypeRef);
    fn CFNumberCreate(alloc: CFTypeRef, kind: isize, value: *const c_void) -> CFTypeRef;
    fn CFDictionaryCreate(alloc: CFTypeRef, keys: *const CFTypeRef, values: *const CFTypeRef, n: isize, kcb: *const c_void, vcb: *const c_void) -> CFTypeRef;
}

#[link(name = "CoreVideo", kind = "framework")]
extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: CFTypeRef;
    fn CVPixelBufferLockBaseAddress(pb: CFTypeRef, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(pb: CFTypeRef, flags: u64) -> i32;
    fn CVPixelBufferGetWidth(pb: CFTypeRef) -> usize;
    fn CVPixelBufferGetHeight(pb: CFTypeRef) -> usize;
    fn CVPixelBufferGetBaseAddressOfPlane(pb: CFTypeRef, plane: usize) -> *const u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(pb: CFTypeRef, plane: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(pb: CFTypeRef, plane: usize) -> usize;
}

#[link(name = "CoreMedia", kind = "framework")]
extern "C" {
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        alloc: CFTypeRef,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_header_len: i32,
        out: *mut CFTypeRef,
    ) -> OSStatus;
    fn CMBlockBufferCreateWithMemoryBlock(
        alloc: CFTypeRef,
        memory: *mut c_void,
        len: usize,
        block_alloc: CFTypeRef,
        custom: *const c_void,
        offset: usize,
        data_len: usize,
        flags: u32,
        out: *mut CFTypeRef,
    ) -> OSStatus;
    fn CMSampleBufferCreateReady(
        alloc: CFTypeRef,
        data: CFTypeRef,
        format: CFTypeRef,
        num_samples: isize,
        num_timing: isize,
        timing: *const c_void,
        num_sizes: isize,
        sizes: *const usize,
        out: *mut CFTypeRef,
    ) -> OSStatus;
}

#[link(name = "VideoToolbox", kind = "framework")]
extern "C" {
    fn VTDecompressionSessionCreate(
        alloc: CFTypeRef,
        format: CFTypeRef,
        decoder_spec: CFTypeRef,
        image_attrs: CFTypeRef,
        callback: *const CallbackRecord,
        out: *mut CFTypeRef,
    ) -> OSStatus;
    fn VTDecompressionSessionDecodeFrame(session: CFTypeRef, sample: CFTypeRef, flags: u32, frame_refcon: *mut c_void, info: *mut u32) -> OSStatus;
    fn VTDecompressionSessionWaitForAsynchronousFrames(session: CFTypeRef) -> OSStatus;
    fn VTDecompressionSessionInvalidate(session: CFTypeRef);
}

const NV12_VIDEO_RANGE: i32 = 0x3432_3076; // '420v'
const CF_NUMBER_SINT32: isize = 3;
const LOCK_READ_ONLY: u64 = 1;

// Where the callback leaves the decoded frame (it runs before DecodeFrame returns).
struct Output {
    frame: Option<Frame>,
    error: Option<OSStatus>,
}

extern "C" fn on_frame(refcon: *mut c_void, _src: *mut c_void, status: OSStatus, _flags: u32, image: CFTypeRef, _pts: CMTime, _dur: CMTime) {
    let out = unsafe { &mut *(refcon as *mut Output) };
    if status != 0 || image.is_null() {
        out.error = Some(status);
        return;
    }
    unsafe {
        if CVPixelBufferLockBaseAddress(image, LOCK_READ_ONLY) != 0 {
            out.error = Some(-1);
            return;
        }
        let plane = |i: usize| {
            let stride = CVPixelBufferGetBytesPerRowOfPlane(image, i);
            let rows = CVPixelBufferGetHeightOfPlane(image, i);
            let base = CVPixelBufferGetBaseAddressOfPlane(image, i);
            Plane { data: std::slice::from_raw_parts(base, stride * rows).to_vec(), stride }
        };
        let (y, uv) = (plane(0), plane(1));
        out.frame = Some(Frame { width: CVPixelBufferGetWidth(image) as u32, height: CVPixelBufferGetHeight(image) as u32, data: FrameData::Nv12 { y, uv } });
        CVPixelBufferUnlockBaseAddress(image, LOCK_READ_ONLY);
    }
}

pub struct VideoToolbox {
    format: CFTypeRef,
    session: CFTypeRef,
    // The SPS and PPS the session was made for.
    params: (Vec<u8>, Vec<u8>),
    out: Box<Output>,
}

// The CF objects are only touched from the thread that owns the decoder.
unsafe impl Send for VideoToolbox {}

impl VideoToolbox {
    pub fn new() -> VideoToolbox {
        VideoToolbox { format: null(), session: null(), params: (Vec::new(), Vec::new()), out: Box::new(Output { frame: None, error: None }) }
    }

    fn release(&mut self) {
        unsafe {
            if !self.session.is_null() {
                VTDecompressionSessionInvalidate(self.session);
                CFRelease(self.session);
            }
            if !self.format.is_null() {
                CFRelease(self.format);
            }
        }
        (self.session, self.format) = (null(), null());
    }

    fn start(&mut self, sps: &[u8], pps: &[u8]) -> Result<(), String> {
        self.release();
        unsafe {
            let ptrs = [sps.as_ptr(), pps.as_ptr()];
            let sizes = [sps.len(), pps.len()];
            let mut format = null();
            let s = CMVideoFormatDescriptionCreateFromH264ParameterSets(null(), 2, ptrs.as_ptr(), sizes.as_ptr(), 4, &mut format);
            if s != 0 {
                return Err(format!("the video's parameters were rejected (CoreMedia error {s})"));
            }
            self.format = format;
            let pixel = CFNumberCreate(null(), CF_NUMBER_SINT32, &NV12_VIDEO_RANGE as *const i32 as *const c_void);
            let keys = [kCVPixelBufferPixelFormatTypeKey];
            let values = [pixel];
            let attrs = CFDictionaryCreate(null(), keys.as_ptr(), values.as_ptr(), 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            CFRelease(pixel);
            let record = CallbackRecord { callback: on_frame, refcon: &mut *self.out as *mut Output as *mut c_void };
            let mut session = null();
            let s = VTDecompressionSessionCreate(null(), format, null(), attrs, &record, &mut session);
            CFRelease(attrs);
            if s != 0 {
                return Err(format!("VideoToolbox couldn't start a decoder (error {s})"));
            }
            self.session = session;
        }
        self.params = (sps.to_vec(), pps.to_vec());
        Ok(())
    }
}

impl Drop for VideoToolbox {
    fn drop(&mut self) {
        self.release();
    }
}

impl Decoder for VideoToolbox {
    fn decode(&mut self, au: &[u8], _keyframe: bool) -> Result<Option<Frame>, String> {
        let nals = nal_units(au);
        let find = |t: u8| nals.iter().find(|n| n[0] & 0x1f == t).copied();
        if let (Some(sps), Some(pps)) = (find(7), find(8)) {
            if self.session.is_null() || self.params.0 != sps || self.params.1 != pps {
                self.start(sps, pps)?;
            }
        }
        if self.session.is_null() {
            return Ok(None); // nothing to decode against until a keyframe
        }
        // The picture's units as 4-byte length-prefixed (AVCC) data.
        let mut avcc = Vec::with_capacity(au.len() + 16);
        for n in nals.iter().filter(|n| !matches!(n[0] & 0x1f, 7 | 8 | 9)) {
            avcc.extend_from_slice(&(n.len() as u32).to_be_bytes());
            avcc.extend_from_slice(n);
        }
        if avcc.is_empty() {
            return Ok(None);
        }
        self.out.frame = None;
        self.out.error = None;
        unsafe {
            let mut block = null();
            let s = CMBlockBufferCreateWithMemoryBlock(null(), avcc.as_mut_ptr() as *mut c_void, avcc.len(), kCFAllocatorNull, null(), 0, avcc.len(), 0, &mut block);
            if s != 0 {
                return Err(format!("CoreMedia error {s}"));
            }
            let mut sample = null();
            let size = avcc.len();
            let s = CMSampleBufferCreateReady(null(), block, self.format, 1, 0, null(), 1, &size, &mut sample);
            if s != 0 {
                CFRelease(block);
                return Err(format!("CoreMedia error {s}"));
            }
            let mut info = 0u32;
            let s = VTDecompressionSessionDecodeFrame(self.session, sample, 0, null_mut(), &mut info);
            VTDecompressionSessionWaitForAsynchronousFrames(self.session);
            CFRelease(sample);
            CFRelease(block);
            if s != 0 {
                return Err(format!("VideoToolbox couldn't decode a frame (error {s})"));
            }
        }
        if let Some(e) = self.out.error {
            return Err(format!("VideoToolbox couldn't decode a frame (error {e})"));
        }
        Ok(self.out.frame.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn videotoolbox_decodes_sample() {
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/sample.h264")).unwrap();
        let aus = super::super::access_units(&data);
        assert_eq!(aus.len(), 5);
        assert!(aus[0].1, "starts with a keyframe");
        let mut d = VideoToolbox::new();
        let mut frames = Vec::new();
        for (au, key) in &aus {
            frames.extend(d.decode(au, *key).unwrap());
        }
        assert_eq!(frames.len(), 5);
        for f in &frames {
            assert_eq!((f.width, f.height), SAMPLE_SIZE);
            let FrameData::Nv12 { y, uv } = &f.data else { panic!("not NV12") };
            assert!(y.stride >= f.width as usize && y.data.len() >= y.stride * f.height as usize);
            assert!(uv.data.len() >= uv.stride * (f.height as usize / 2));
        }
    }

    // iPhone 17 Pro at "light" quality (half of 1206x2622, rounded to even).
    const SAMPLE_SIZE: (u32, u32) = (604, 1312);
}
