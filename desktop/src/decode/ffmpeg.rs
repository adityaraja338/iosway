// The system's libavcodec (FFmpeg 4 to 8), loaded at runtime: nothing is
// linked, so machines without it still run (and fall back to openh264).
// Only the leading fields of AVPacket and AVFrame are touched; they haven't
// moved in those versions.

use std::ffi::{c_char, c_int, c_void};

use super::{Decoder, Frame, FrameData, Plane};

const NAMES: &[&str] = &["libavcodec.so.62", "libavcodec.so.61", "libavcodec.so.60", "libavcodec.so.59", "libavcodec.so.58", "libavcodec.so"];
const AV_CODEC_ID_H264: c_int = 27;
const AV_PIX_FMT_YUV420P: c_int = 0;
const AV_PIX_FMT_YUVJ420P: c_int = 12;

type P = *mut c_void;

pub struct Ffmpeg {
    ctx: P,
    pkt: P,
    frame: P,
    send: unsafe extern "C" fn(P, P) -> c_int,
    receive: unsafe extern "C" fn(P, P) -> c_int,
    free_ctx: unsafe extern "C" fn(*mut P),
    free_pkt: unsafe extern "C" fn(*mut P),
    free_frame: unsafe extern "C" fn(*mut P),
    _lib: libloading::Library,
}

// Used only from the window's decode thread.
unsafe impl Send for Ffmpeg {}

pub fn load() -> Option<Box<dyn Decoder>> {
    NAMES.iter().find_map(|n| unsafe { libloading::Library::new(n) }.ok()).and_then(|lib| Ffmpeg::new(lib).ok()).map(|d| Box::new(d) as Box<dyn Decoder>)
}

impl Ffmpeg {
    fn new(lib: libloading::Library) -> Result<Ffmpeg, String> {
        unsafe {
            // av_frame_* and av_opt_set live in libavutil, which libavcodec loads; dlsym finds them through it.
            macro_rules! sym {
                ($name:literal, $t:ty) => {
                    *lib.get::<$t>($name).map_err(|e| e.to_string())?
                };
            }
            let find = sym!(b"avcodec_find_decoder", unsafe extern "C" fn(c_int) -> P);
            let alloc_ctx = sym!(b"avcodec_alloc_context3", unsafe extern "C" fn(P) -> P);
            let open = sym!(b"avcodec_open2", unsafe extern "C" fn(P, P, P) -> c_int);
            let opt_set = sym!(b"av_opt_set", unsafe extern "C" fn(P, *const c_char, *const c_char, c_int) -> c_int);
            let codec = find(AV_CODEC_ID_H264);
            if codec.is_null() {
                return Err("libavcodec has no H.264 decoder".into());
            }
            let d = Ffmpeg {
                ctx: alloc_ctx(codec),
                pkt: sym!(b"av_packet_alloc", unsafe extern "C" fn() -> P)(),
                frame: sym!(b"av_frame_alloc", unsafe extern "C" fn() -> P)(),
                send: sym!(b"avcodec_send_packet", unsafe extern "C" fn(P, P) -> c_int),
                receive: sym!(b"avcodec_receive_frame", unsafe extern "C" fn(P, P) -> c_int),
                free_ctx: sym!(b"avcodec_free_context", unsafe extern "C" fn(*mut P)),
                free_pkt: sym!(b"av_packet_free", unsafe extern "C" fn(*mut P)),
                free_frame: sym!(b"av_frame_free", unsafe extern "C" fn(*mut P)),
                _lib: lib,
            };
            if d.ctx.is_null() || d.pkt.is_null() || d.frame.is_null() {
                return Err("libavcodec: out of memory".into());
            }
            // Live video: no frame-threading delay; slices may still use threads.
            opt_set(d.ctx, c"thread_type".as_ptr(), c"slice".as_ptr(), 1);
            opt_set(d.ctx, c"flags".as_ptr(), c"+low_delay".as_ptr(), 1);
            if open(d.ctx, codec, std::ptr::null_mut()) < 0 {
                return Err("libavcodec couldn't open its H.264 decoder".into());
            }
            Ok(d)
        }
    }
}

impl Drop for Ffmpeg {
    fn drop(&mut self) {
        unsafe {
            (self.free_frame)(&mut self.frame);
            (self.free_pkt)(&mut self.pkt);
            (self.free_ctx)(&mut self.ctx);
        }
    }
}

impl Decoder for Ffmpeg {
    fn decode(&mut self, au: &[u8], _keyframe: bool) -> Result<Option<Frame>, String> {
        unsafe {
            // AVPacket { buf, pts, dts, data, size, ... }: an unowned packet, which libavcodec copies.
            let pkt = self.pkt as *mut u8;
            *(pkt.add(24) as *mut *const u8) = au.as_ptr();
            *(pkt.add(32) as *mut c_int) = au.len() as c_int;
            let r = (self.send)(self.ctx, self.pkt);
            *(pkt.add(24) as *mut *const u8) = std::ptr::null();
            *(pkt.add(32) as *mut c_int) = 0;
            if r < 0 {
                return Err(format!("libavcodec error {r}"));
            }
            let mut out = None;
            while (self.receive)(self.ctx, self.frame) >= 0 {
                out = Some(self.take()?);
            }
            Ok(out)
        }
    }
}

impl Ffmpeg {
    // AVFrame { data[8], linesize[8], extended_data, width, height, nb_samples, format, ... }
    unsafe fn take(&self) -> Result<Frame, String> {
        let f = self.frame as *const u8;
        let data = f as *const [*const u8; 8];
        let linesize = f.add(64) as *const [c_int; 8];
        let (w, h, format) = (*(f.add(104) as *const c_int), *(f.add(108) as *const c_int), *(f.add(116) as *const c_int));
        if format != AV_PIX_FMT_YUV420P && format != AV_PIX_FMT_YUVJ420P {
            return Err(format!("libavcodec gave pixel format {format}, not 4:2:0"));
        }
        let plane = |i: usize, rows: usize| {
            let stride = (*linesize)[i] as usize;
            Plane { data: std::slice::from_raw_parts((*data)[i], stride * rows).to_vec(), stride }
        };
        let (w, h) = (w as usize, h as usize);
        let ch = h.div_ceil(2);
        Ok(Frame { width: w as u32, height: h as u32, data: FrameData::I420 { y: plane(0, h), u: plane(1, ch), v: plane(2, ch) } })
    }
}
