// Windows: Microsoft's H.264 decoder (a Media Foundation transform), run in
// software so frames come out as NV12 in system memory like the other decoders.

use std::mem::ManuallyDrop;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

use super::{Decoder, Frame, FrameData, Plane};

pub struct MediaFoundation {
    mft: IMFTransform,
    provides_samples: bool,
    out_buffer_size: u32,
    // The coded size, the part of it to show, and the row pitch from the media type.
    size: (u32, u32),
    crop: RECT,
    stride: u32,
    ts: i64,
    // Whether this thread has joined the multithreaded apartment.
    com_ready: bool,
}

// The MFT is made in the multithreaded apartment and is only used from the
// thread that owns the decoder (which joins that apartment on first use).
unsafe impl Send for MediaFoundation {}

unsafe fn aperture(t: &IMFMediaType) -> Option<RECT> {
    let mut area = MFVideoArea::default();
    let bytes = std::slice::from_raw_parts_mut(&mut area as *mut MFVideoArea as *mut u8, std::mem::size_of::<MFVideoArea>());
    t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, bytes, None).ok()?;
    let (x, y) = (area.OffsetX.value as i32, area.OffsetY.value as i32);
    if area.Area.cx <= 0 || area.Area.cy <= 0 {
        return None;
    }
    Some(RECT { left: x, top: y, right: x + area.Area.cx, bottom: y + area.Area.cy })
}

// `rows` rows of `pitch` bytes from `buf`, starting `skip` bytes in; zero-filled
// past the end of the buffer.
fn plane(buf: &[u8], skip: usize, pitch: usize, rows: usize) -> Plane {
    let start = skip.min(buf.len());
    let mut data = buf[start..(start + pitch * rows).min(buf.len())].to_vec();
    data.resize(pitch * rows, 0);
    Plane { data, stride: pitch }
}

impl MediaFoundation {
    pub fn new() -> std::result::Result<Self, String> {
        unsafe { Self::start() }.map_err(|e| format!("Media Foundation couldn't start a decoder ({})", e.message()))
    }

    unsafe fn start() -> Result<Self> {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
        if let Ok(attrs) = mft.GetAttributes() {
            // Output each frame as soon as it's decoded instead of buffering for reordering.
            let _ = attrs.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
        }
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mft.SetInputType(0, &input, 0)?;
        let mut d = MediaFoundation { mft, provides_samples: false, out_buffer_size: 0, size: (0, 0), crop: RECT::default(), stride: 0, ts: 0, com_ready: false };
        d.set_output_type()?;
        d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(d)
    }

    unsafe fn set_output_type(&mut self) -> Result<()> {
        let mut i = 0;
        loop {
            let t = self.mft.GetOutputAvailableType(0, i)?;
            if t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                self.mft.SetOutputType(0, &t, 0)?;
                let packed = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let (w, h) = ((packed >> 32) as u32, packed as u32);
                self.size = (w, h);
                self.crop = aperture(&t).unwrap_or(RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 });
                self.stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| (s as i32).unsigned_abs()).unwrap_or(w);
                let info = self.mft.GetOutputStreamInfo(0)?;
                let flags = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
                self.provides_samples = info.dwFlags & flags != 0;
                self.out_buffer_size = info.cbSize;
                return Ok(());
            }
            i += 1;
        }
    }

    // Feeds one access unit and returns whatever pictures come out.
    unsafe fn feed(&mut self, au: &[u8]) -> Result<Vec<IMFSample>> {
        let buf = MFCreateMemoryBuffer(au.len() as u32)?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        std::ptr::copy_nonoverlapping(au.as_ptr(), ptr, au.len());
        buf.Unlock()?;
        buf.SetCurrentLength(au.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buf)?;
        sample.SetSampleTime(self.ts)?;
        sample.SetSampleDuration(166_667)?;
        self.ts += 166_667;

        let mut out = Vec::new();
        if let Err(e) = self.mft.ProcessInput(0, &sample, 0) {
            if e.code() != MF_E_NOTACCEPTING {
                return Err(e);
            }
            self.drain(&mut out)?;
            self.mft.ProcessInput(0, &sample, 0)?;
        }
        self.drain(&mut out)?;
        Ok(out)
    }

    unsafe fn drain(&mut self, out: &mut Vec<IMFSample>) -> Result<()> {
        loop {
            let mut db = MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(None), dwStatus: 0, pEvents: ManuallyDrop::new(None) };
            if !self.provides_samples {
                let s = MFCreateSample()?;
                let size = self.out_buffer_size.max(self.stride * self.size.1 * 3 / 2);
                s.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
                db.pSample = ManuallyDrop::new(Some(s));
            }
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, std::slice::from_mut(&mut db), &mut status);
            let sample = ManuallyDrop::take(&mut db.pSample);
            drop(ManuallyDrop::take(&mut db.pEvents));
            match r {
                Ok(()) => out.extend(sample),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.set_output_type()?,
                Err(e) => return Err(e),
            }
        }
    }

    // Copies a decoded NV12 sample out, cropped to the display aperture.
    unsafe fn frame(&self, sample: &IMFSample) -> Result<Frame> {
        let buf = sample.ConvertToContiguousBuffer()?;
        let coded_h = self.size.1 as usize;
        let (left, top) = (self.crop.left.max(0) as usize, self.crop.top.max(0) as usize);
        let (w, h) = ((self.crop.right - self.crop.left) as u32, (self.crop.bottom - self.crop.top) as u32);
        let copy = |bytes: &[u8], pitch: usize| {
            let y = plane(bytes, top * pitch + left, pitch, h as usize);
            let uv = plane(bytes, pitch * coded_h + top / 2 * pitch + left, pitch, h.div_ceil(2) as usize);
            Frame { width: w, height: h, data: FrameData::Nv12 { y, uv } }
        };
        // The 2D buffer knows the real row pitch; plain buffers use the media type's.
        if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
            let (mut scan0, mut pitch) = (std::ptr::null_mut(), 0i32);
            b2.Lock2D(&mut scan0, &mut pitch)?;
            let pitch = pitch.unsigned_abs() as usize;
            let f = copy(std::slice::from_raw_parts(scan0, pitch * coded_h * 3 / 2), pitch);
            b2.Unlock2D()?;
            return Ok(f);
        }
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0u32);
        buf.Lock(&mut ptr, None, Some(&mut len))?;
        let f = copy(std::slice::from_raw_parts(ptr, len as usize), self.stride as usize);
        buf.Unlock()?;
        Ok(f)
    }
}

impl Decoder for MediaFoundation {
    fn decode(&mut self, au: &[u8], _keyframe: bool) -> std::result::Result<Option<Frame>, String> {
        unsafe {
            if !self.com_ready {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                self.com_ready = true;
            }
            let err = |e: windows::core::Error| format!("Media Foundation couldn't decode a frame ({})", e.message());
            let Some(sample) = self.feed(au).map_err(err)?.pop() else { return Ok(None) };
            self.frame(&sample).map(Some).map_err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_sample() {
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/sample.h264")).unwrap();
        let mut d = MediaFoundation::new().unwrap();
        let mut frames = Vec::new();
        for (au, key) in super::super::access_units(&data) {
            frames.extend(d.decode(&au, key).unwrap());
        }
        assert!(!frames.is_empty());
        for f in &frames {
            assert_eq!((f.width, f.height), SAMPLE_SIZE);
            let FrameData::Nv12 { y, uv } = &f.data else { panic!("not NV12") };
            assert!(y.stride >= f.width as usize && y.data.len() >= y.stride * f.height as usize);
            assert!(uv.data.len() >= uv.stride * (f.height as usize / 2));
        }
    }

    // Same as the VideoToolbox test: iPhone 17 Pro at "light" quality.
    const SAMPLE_SIZE: (u32, u32) = (604, 1312);
}
