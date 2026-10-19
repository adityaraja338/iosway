// The video thread: decodes H.264 with Windows' hardware decoder (Media
// Foundation, straight into D3D11 textures), converts and scales it with the
// GPU's video processor into a flip-model swap chain, and draws the phone
// frame and overlays with Direct2D. Fallback-mode JPEGs are decoded with WIC.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, Result};
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_FILL_MODE_ALTERNATE, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

use crate::chrome::{color, families, rect, rounded};
use crate::layout::{Layout, RectF, Rgb, Theme};
use crate::ui::{UiEvent, UiSink};

pub enum VideoCmd {
    // A new connection: forget the picture and decoder state; ignore older frames.
    Reset { gen: u64 },
    // [1 = keyframe | 0 = delta] followed by one H.264 Annex B access unit.
    Frame { gen: u64, data: Vec<u8> },
    Jpeg { gen: u64, data: Vec<u8> },
    Resize(u32, u32),
    Redraw,
    Quit,
}

#[derive(Debug)]
pub enum VideoEvent {
    FrameSize { gen: u64, width: u32, height: u32 },
    FirstFrame { gen: u64 },
    DecodeFailed { gen: u64, msg: String },
    InitFailed(String),
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub err: bool,
    pub until: Instant,
}

// What the window wants drawn around (and over) the picture.
#[derive(Clone, Debug)]
pub struct Overlay {
    pub theme: Theme,
    pub scale: f32,
    pub is_pad: bool,
    pub show_phone: bool,
    pub placeholder: Option<String>,
    pub banner: Option<String>,
    pub toast: Option<Toast>,
    pub touch: Option<(f32, f32)>,
    pub offline: bool,
}

#[derive(Default)]
pub struct Stats {
    pub presented: AtomicU32,
    pub decode_us: AtomicU32,
}

pub fn spawn(hwnd: HWND, win: u32, overlay: Arc<Mutex<Overlay>>, stats: Arc<Stats>, ui: UiSink) -> Sender<VideoCmd> {
    let (tx, rx) = channel();
    let raw = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("video".into())
        .spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
            match Renderer::new(HWND(raw as *mut _)) {
                Ok(mut r) => r.run(rx, win, &overlay, &stats, &ui),
                Err(e) => ui.send(UiEvent::Video { win, ev: VideoEvent::InitFailed(e.message().to_string()) }),
            }
        })
        .expect("video thread");
    tx
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

// ---- decoder ---------------------------------------------------------------------

struct Decoder {
    mft: IMFTransform,
    hardware: bool,
    provides_samples: bool,
    out_buffer_size: u32,
    size: (u32, u32),
    crop: RECT,
    stride: u32,
    ts: i64,
}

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

impl Decoder {
    unsafe fn new(manager: Option<&IMFDXGIDeviceManager>) -> Result<Decoder> {
        let mft: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
        if let Ok(attrs) = mft.GetAttributes() {
            // Output each frame as soon as it's decoded instead of buffering for reordering.
            let _ = attrs.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
        }
        let hardware = match manager {
            Some(m) => mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, m.as_raw() as usize).is_ok(),
            None => false,
        };
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mft.SetInputType(0, &input, 0)?;
        let mut d = Decoder {
            mft,
            hardware,
            provides_samples: false,
            out_buffer_size: 0,
            size: (0, 0),
            crop: RECT::default(),
            stride: 0,
            ts: 0,
        };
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

    // Feeds one access unit and returns whatever frames come out.
    unsafe fn decode(&mut self, au: &[u8]) -> Result<Vec<IMFSample>> {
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
            let mut db = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(None),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            };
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
                Ok(()) => {
                    if let Some(s) = sample {
                        out.push(s);
                    }
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.set_output_type()?,
                Err(e) => return Err(e),
            }
        }
    }
}

// ---- renderer --------------------------------------------------------------------

enum Picture {
    Video { tex: ID3D11Texture2D, index: u32, _sample: IMFSample, tex_size: (u32, u32), crop: RECT },
    Image { bmp: ID2D1Bitmap1, size: (u32, u32) },
}

impl Picture {
    fn size(&self) -> (u32, u32) {
        match self {
            Picture::Video { crop, .. } => ((crop.right - crop.left) as u32, (crop.bottom - crop.top) as u32),
            Picture::Image { size, .. } => *size,
        }
    }
}

struct Processor {
    enumerator: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
    out_view: ID3D11VideoProcessorOutputView,
    in_size: (u32, u32),
    views: HashMap<(usize, u32), ID3D11VideoProcessorInputView>,
}

struct Formats {
    scale: f32,
    // Centred horizontally, from the top: placeholder, toast, and the banner (semibold).
    panel: IDWriteTextFormat,
    banner: IDWriteTextFormat,
    // The placeholder's phone glyph.
    icon: IDWriteTextFormat,
}

struct Renderer {
    device: ID3D11Device,
    vdevice: Option<ID3D11VideoDevice>,
    vcontext: Option<ID3D11VideoContext1>,
    manager: Option<IMFDXGIDeviceManager>,
    swapchain: IDXGISwapChain1,
    d2d_factory: ID2D1Factory1,
    d2d: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
    brush: ID2D1SolidColorBrush,
    target: Option<ID2D1Bitmap1>,
    size: (u32, u32),
    processor: Option<Processor>,
    software_tex: Option<(ID3D11Texture2D, (u32, u32))>,
    formats: Option<Formats>,
    decoder: Option<Decoder>,
    picture: Option<Picture>,
    gen: u64,
}

impl Renderer {
    unsafe fn new(hwnd: HWND) -> Result<Renderer> {
        let mut device = None;
        let mut context = None;
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        if D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).is_err() {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
        }
        let device = device.expect("device");
        let context = context.expect("context");
        // The decoder may touch the device from Media Foundation's own threads.
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }

        let dxgi_device: IDXGIDevice = device.cast()?;
        let factory: IDXGIFactory2 = dxgi_device.GetAdapter()?.GetParent()?;
        let mut rc = RECT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
        let size = ((rc.right - rc.left).max(8) as u32, (rc.bottom - rc.top).max(8) as u32);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            // Flip model: presenting with sync interval 0 lets the compositor show the
            // newest frame at each refresh without blocking or tearing.
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        let swapchain = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

        let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d = d2d_factory.CreateDevice(&dxgi_device)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let brush = d2d.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, None)?;

        let mut token = 0u32;
        let mut manager = None;
        if MFCreateDXGIDeviceManager(&mut token, &mut manager).is_ok() {
            if let Some(m) = &manager {
                if m.ResetDevice(&device, token).is_err() {
                    manager = None;
                }
            }
        }

        Ok(Renderer {
            vdevice: device.cast().ok(),
            vcontext: context.cast().ok(),
            device,
            manager,
            swapchain,
            d2d_factory,
            d2d,
            dwrite,
            wic,
            brush,
            target: None,
            size,
            processor: None,
            software_tex: None,
            formats: None,
            decoder: None,
            picture: None,
            gen: 0,
        })
    }

    fn run(&mut self, rx: Receiver<VideoCmd>, win: u32, overlay: &Mutex<Overlay>, stats: &Stats, ui: &UiSink) {
        let mut waiting_key = true;
        let mut errors = 0;
        let mut shown_first = false;
        loop {
            let toast_until = overlay.lock().unwrap().toast.as_ref().map(|t| t.until);
            let wait = if toast_until.is_some() { Duration::from_millis(50) } else { Duration::from_millis(500) };
            let mut cmds = Vec::new();
            match rx.recv_timeout(wait) {
                Ok(c) => cmds.push(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            // Decode everything that's queued, but draw only once, with the newest frame.
            while let Ok(c) = rx.try_recv() {
                cmds.push(c);
            }
            let mut dirty = false;
            let mut new_frame = false;
            for cmd in cmds {
                match cmd {
                    VideoCmd::Quit => return,
                    VideoCmd::Reset { gen } => {
                        self.gen = gen;
                        self.picture = None;
                        self.decoder = None;
                        waiting_key = true;
                        errors = 0;
                        shown_first = false;
                        dirty = true;
                    }
                    VideoCmd::Resize(w, h) => {
                        unsafe { self.resize(w, h) };
                        dirty = true;
                    }
                    VideoCmd::Redraw => dirty = true,
                    VideoCmd::Frame { gen, data } if gen == self.gen => {
                        let key = data[0] == 1;
                        if waiting_key && !key {
                            continue;
                        }
                        let t0 = Instant::now();
                        match unsafe { self.decode(&data[1..]) } {
                            Ok(got) => {
                                waiting_key = false;
                                errors = 0;
                                if got {
                                    new_frame = true;
                                    let us = t0.elapsed().as_micros() as u32;
                                    let prev = stats.decode_us.load(Ordering::Relaxed);
                                    stats.decode_us.store(if prev == 0 { us } else { (prev * 9 + us) / 10 }, Ordering::Relaxed);
                                }
                            }
                            Err(e) => {
                                errors += 1;
                                waiting_key = true;
                                self.decoder = None;
                                if errors >= 3 {
                                    ui.send(UiEvent::Video { win, ev: VideoEvent::DecodeFailed { gen, msg: e.message().to_string() } });
                                }
                            }
                        }
                    }
                    VideoCmd::Jpeg { gen, data } if gen == self.gen => {
                        if unsafe { self.decode_jpeg(&data) }.is_ok() {
                            new_frame = true;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(until) = toast_until {
                if Instant::now() >= until {
                    overlay.lock().unwrap().toast = None;
                    dirty = true;
                }
            }
            if new_frame {
                stats.presented.fetch_add(1, Ordering::Relaxed);
                if let Some(p) = &self.picture {
                    let (width, height) = p.size();
                    ui.send(UiEvent::Video { win, ev: VideoEvent::FrameSize { gen: self.gen, width, height } });
                }
                if !shown_first {
                    shown_first = true;
                    ui.send(UiEvent::Video { win, ev: VideoEvent::FirstFrame { gen: self.gen } });
                }
            }
            if dirty || new_frame {
                let ov = overlay.lock().unwrap().clone();
                if let Err(e) = unsafe { self.render(&ov) } {
                    eprintln!("render failed: {e}");
                }
            }
        }
    }

    // Returns whether a new picture came out.
    unsafe fn decode(&mut self, au: &[u8]) -> Result<bool> {
        if self.decoder.is_none() {
            self.decoder = Some(Decoder::new(self.manager.as_ref())?);
        }
        let dec = self.decoder.as_mut().unwrap();
        let Some(sample) = dec.decode(au)?.pop() else { return Ok(false) };
        let (tex_size, crop, hardware, stride) = (dec.size, dec.crop, dec.hardware, dec.stride);
        let (tex, index) = if hardware {
            let dx: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let mut raw = std::ptr::null_mut();
            dx.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            (ID3D11Texture2D::from_raw(raw), dx.GetSubresourceIndex()?)
        } else {
            (self.upload_nv12(&sample, tex_size, stride)?, 0)
        };
        self.picture = Some(Picture::Video { tex, index, _sample: sample, tex_size, crop });
        Ok(true)
    }

    // Software decoding (no hardware decoder): copy the NV12 frame into a texture.
    unsafe fn upload_nv12(&mut self, sample: &IMFSample, size: (u32, u32), stride: u32) -> Result<ID3D11Texture2D> {
        if self.software_tex.as_ref().map(|(_, s)| *s) != Some(size) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut tex))?;
            self.software_tex = Some((tex.unwrap(), size));
            self.processor = None;
        }
        let tex = self.software_tex.as_ref().unwrap().0.clone();
        let buf = sample.ConvertToContiguousBuffer()?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        if let Ok(ctx) = self.device.GetImmediateContext() {
            ctx.UpdateSubresource(&tex, 0, None, ptr as *const _, stride, 0);
        }
        buf.Unlock()?;
        Ok(tex)
    }

    unsafe fn decode_jpeg(&mut self, data: &[u8]) -> Result<()> {
        let stream = self.wic.CreateStream()?;
        stream.InitializeFromMemory(data)?;
        let decoder = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let converter = self.wic.CreateFormatConverter()?;
        converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let bmp = self.d2d.CreateBitmapFromWicBitmap(&converter, None)?;
        self.picture = Some(Picture::Image { bmp, size: (w, h) });
        Ok(())
    }

    unsafe fn resize(&mut self, w: u32, h: u32) {
        if (w, h) == self.size || w == 0 || h == 0 {
            return;
        }
        self.d2d.SetTarget(None);
        self.target = None;
        self.processor = None;
        if self.swapchain.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).is_ok() {
            self.size = (w, h);
        }
    }

    unsafe fn ensure_target(&mut self) -> Result<()> {
        if self.target.is_none() {
            let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: ManuallyDrop::new(None),
            };
            let bmp = self.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.d2d.SetTarget(&bmp);
            self.target = Some(bmp);
        }
        Ok(())
    }

    unsafe fn ensure_formats(&mut self, scale: f32) -> Result<()> {
        if self.formats.as_ref().map(|f| f.scale) != Some(scale) {
            let (text, icons) = families(&self.dwrite);
            let make = |family, px: f32, weight| -> Result<IDWriteTextFormat> {
                let f = self.dwrite.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, px * scale, w!("en-us"))?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                Ok(f)
            };
            self.formats = Some(Formats {
                scale,
                panel: make(text, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                banner: make(text, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                icon: make(icons, 40.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            });
        }
        Ok(())
    }

    // Converts NV12 (BT.709, video range) to RGB, scales it and writes it into
    // the back buffer at `dest`; fills the rest of the buffer with `bg`.
    unsafe fn blit(&mut self, tex: &ID3D11Texture2D, index: u32, tex_size: (u32, u32), crop: RECT, dest: RECT, bg: Rgb) -> Result<()> {
        let (Some(vdevice), Some(vcontext)) = (self.vdevice.clone(), self.vcontext.clone()) else {
            return Err(windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL));
        };
        if self.processor.as_ref().map(|p| p.in_size) != Some(tex_size) {
            self.processor = None;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: tex_size.0,
                InputHeight: tex_size.1,
                OutputFrameRate: rate,
                OutputWidth: self.size.0,
                OutputHeight: self.size.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            let enumerator = vdevice.CreateVideoProcessorEnumerator(&desc)?;
            let vp = vdevice.CreateVideoProcessor(&enumerator, 0)?;
            vcontext.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            vcontext.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            vcontext.VideoProcessorSetStreamColorSpace1(&vp, 0, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            vcontext.VideoProcessorSetOutputColorSpace1(&vp, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            let backbuffer: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let ov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
            };
            let mut out_view = None;
            vdevice.CreateVideoProcessorOutputView(&backbuffer, &enumerator, &ov_desc, Some(&mut out_view))?;
            self.processor = Some(Processor { enumerator, vp, out_view: out_view.unwrap(), in_size: tex_size, views: HashMap::new() });
        }
        let p = self.processor.as_mut().unwrap();
        let key = (tex.as_raw() as usize, index);
        if !p.views.contains_key(&key) {
            if p.views.len() > 64 {
                p.views.clear();
            }
            let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: index } },
            };
            let mut view = None;
            vdevice.CreateVideoProcessorInputView(tex, &p.enumerator, &iv_desc, Some(&mut view))?;
            p.views.insert(key, view.unwrap());
        }
        let view = p.views[&key].clone();
        let [r, g, b] = bg.f();
        vcontext.VideoProcessorSetOutputBackgroundColor(&p.vp, false, &D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: r, G: g, B: b, A: 1.0 } },
        });
        vcontext.VideoProcessorSetStreamSourceRect(&p.vp, 0, true, Some(&crop));
        vcontext.VideoProcessorSetStreamDestRect(&p.vp, 0, true, Some(&dest));
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(view)),
            ..Default::default()
        };
        let r = vcontext.VideoProcessorBlt(&p.vp, &p.out_view, 0, std::slice::from_ref(&stream));
        ManuallyDrop::drop(&mut stream.pInputSurface);
        r
    }

    unsafe fn render(&mut self, ov: &Overlay) -> Result<()> {
        self.ensure_target()?;
        self.ensure_formats(ov.scale)?;
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let frame = self.picture.as_ref().map(|p| p.size()).unwrap_or((0, 0));
        let l = Layout::compute(w, h, frame, ov.is_pad, ov.scale);
        let t = ov.theme;
        let s = ov.scale;

        let mut blitted = false;
        if ov.show_phone {
            if let Some(Picture::Video { tex, index, tex_size, crop, .. }) = &self.picture {
                let (tex, index, tex_size, crop) = (tex.clone(), *index, *tex_size, *crop);
                let dest = RECT { left: l.screen.left as i32, top: l.screen.top as i32, right: l.screen.right as i32, bottom: l.screen.bottom as i32 };
                blitted = self.blit(&tex, index, tex_size, crop, dest, t.bg).is_ok();
            }
        }

        let d2d = self.d2d.clone();
        let brush = self.brush.clone();
        d2d.BeginDraw();
        if !blitted {
            d2d.Clear(Some(&color(t.bg, 1.0)));
        }
        if ov.show_phone {
            match &self.picture {
                Some(Picture::Image { bmp, .. }) => {
                    d2d.DrawBitmap(bmp, Some(&rect(l.screen)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
                }
                Some(Picture::Video { .. }) if blitted => {}
                _ => {
                    brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
                    d2d.FillRectangle(&rect(l.screen), &brush);
                }
            }
            // The video processor draws a square picture; put the background back
            // outside the frame's rounded corners...
            let bounds: ID2D1Geometry = self.d2d_factory.CreateRectangleGeometry(&rect(l.outer.inflate(2.0, 2.0)))?.cast()?;
            let frame: ID2D1Geometry = self.d2d_factory.CreateRoundedRectangleGeometry(&rounded(l.outer, l.outer_radius))?.cast()?;
            let outside = self.d2d_factory.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(bounds), Some(frame)])?;
            brush.SetColor(&color(t.bg, 1.0));
            d2d.FillGeometry(&outside, &brush, None);
            // A soft shadow under the phone on the light background: rings around the
            // frame, each a little bigger and lower, that add up towards the edge.
            if !t.dark {
                brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.016 });
                for i in 1..=10 {
                    let k = i as f32 * 2.0 * s;
                    let mut r = l.outer.inflate(k, k);
                    (r.top, r.bottom) = (r.top + k * 0.5, r.bottom + k * 0.5);
                    let around: ID2D1Geometry = self.d2d_factory.CreateRoundedRectangleGeometry(&rounded(r, l.outer_radius + k))?.cast()?;
                    let frame: ID2D1Geometry = self.d2d_factory.CreateRoundedRectangleGeometry(&rounded(l.outer, l.outer_radius))?.cast()?;
                    let ring = self.d2d_factory.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(around), Some(frame)])?;
                    d2d.FillGeometry(&ring, &brush, None);
                }
            }
            // ...and draw the bezel as a ring between the frame and the rounded screen.
            let outer: ID2D1Geometry = self.d2d_factory.CreateRoundedRectangleGeometry(&rounded(l.outer, l.outer_radius))?.cast()?;
            let inner: ID2D1Geometry = self.d2d_factory.CreateRoundedRectangleGeometry(&rounded(l.screen, l.screen_radius))?.cast()?;
            let ring = self.d2d_factory.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &[Some(outer), Some(inner)])?;
            brush.SetColor(&color(t.bezel, 1.0));
            d2d.FillGeometry(&ring, &brush, None);
            // The metal band around it, and the side buttons in the same metal.
            let band = 2.5 * s;
            brush.SetColor(&color(t.rim, 1.0));
            d2d.DrawRoundedRectangle(&rounded(l.outer.inflate(-band / 2.0, -band / 2.0), l.outer_radius - band / 2.0), &brush, band, None);
            for b in [l.side, l.vol_up, l.vol_down] {
                d2d.FillRoundedRectangle(&rounded(b, 2.0 * s), &brush);
            }
            if let Some((x, y)) = ov.touch {
                let r = 17.0 * s;
                let dot = rounded(RectF::new(x - r, y - r, 2.0 * r, 2.0 * r), r);
                brush.SetColor(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.55 });
                d2d.FillRoundedRectangle(&dot, &brush);
                brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.35 });
                d2d.DrawRoundedRectangle(&dot, &brush, 1.0 * s, None);
            }
            if ov.offline {
                brush.SetColor(&color(t.bg, 0.65));
                d2d.FillRectangle(&rect(l.outer.inflate(10.0 * s, 10.0 * s)), &brush);
            }
        }
        let f = self.formats.as_ref().unwrap();
        let (panel_format, banner_format, icon_format) = (f.panel.clone(), f.banner.clone(), f.icon.clone());
        if !ov.show_phone {
            if let Some(text) = &ov.placeholder {
                // A phone glyph over the message, the pair centred in the window.
                let box_w = (280.0 * s).min(w - 32.0 * s).max(1.0);
                let layout = self.dwrite.CreateTextLayout(&wide(text), &panel_format, box_w, h)?;
                let mut m = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut m)?;
                let (icon, gap) = (52.0 * s, 10.0 * s);
                let top = ((h - icon - gap - m.height) / 2.0).round();
                brush.SetColor(&color(t.muted, 0.55));
                let r = D2D_RECT_F { left: 0.0, top, right: w, bottom: top + icon };
                // Segoe Fluent Icons: CellPhone.
                d2d.DrawText(&wide("\u{E8EA}"), &icon_format, &r, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                brush.SetColor(&color(t.muted, 1.0));
                d2d.DrawTextLayout(D2D_POINT_2F { x: (w - box_w) / 2.0, y: top + icon + gap }, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        if let Some(text) = &ov.banner {
            self.panel(text, &banner_format, w * 0.5, 12.0 * s, false, t.danger, Rgb(255, 255, 255), true, s, w)?;
        }
        if let Some(toast) = &ov.toast {
            let fg = if toast.err { t.danger } else { t.text };
            self.panel(&toast.text, &panel_format, w * 0.5, h - 16.0 * s, true, t.card, fg, !t.dark, s, w)?;
        }
        d2d.EndDraw(None, None)?;
        self.swapchain.Present(0, DXGI_PRESENT(0)).ok()
    }

    // A capsule with centred text (rounded box when it wraps), anchored at the top
    // or bottom centre, like an iOS notification or HUD.
    #[allow(clippy::too_many_arguments)]
    unsafe fn panel(&self, text: &str, format: &IDWriteTextFormat, cx: f32, y: f32, from_bottom: bool, fill: Rgb, fg: Rgb, shadow: bool, s: f32, w: f32) -> Result<()> {
        let text = wide(text);
        let max_w = (w * 0.9 - 32.0 * s).max(40.0);
        let layout = self.dwrite.CreateTextLayout(&text, format, max_w, 400.0 * s)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m)?;
        let (pw, ph) = (m.width + 32.0 * s, m.height + 16.0 * s);
        let top = if from_bottom { y - ph } else { y };
        let r = RectF::new(cx - pw / 2.0, top, pw, ph);
        let radius = (ph / 2.0).min(18.0 * s);
        if shadow {
            self.brush.SetColor(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.035 });
            for i in 1..=4 {
                let k = i as f32 * 1.5 * s;
                let mut sr = r.inflate(k, k);
                (sr.top, sr.bottom) = (sr.top + k * 0.6, sr.bottom + k * 0.6);
                self.d2d.FillRoundedRectangle(&rounded(sr, radius + k), &self.brush);
            }
        }
        self.brush.SetColor(&color(fill, 0.98));
        self.d2d.FillRoundedRectangle(&rounded(r, radius), &self.brush);
        self.brush.SetColor(&color(fg, 1.0));
        let origin = D2D_POINT_2F { x: cx - max_w / 2.0, y: top + 8.0 * s };
        self.d2d.DrawTextLayout(origin, &layout, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(())
    }
}
