// Draws a window with wgpu: the simulator's picture, then anti-aliased shapes
// and text on top in two layers (the chrome, then tooltips), then egui (the
// device menu and the question, gpu/ui.rs). Colours are the
// theme's sRGB values written straight to a non-sRGB surface, so they blend
// like Direct2D does on Windows and match the Win32 window.

use std::sync::Arc;

use glyphon::cosmic_text::{Ellipsize, EllipsizeHeightLimit};
use glyphon::{
    Attrs, Buffer, Cache, Color, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping, SwashCache, TextArea, TextAtlas,
    TextBounds, TextRenderer, Viewport, Weight, Wrap,
};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::core::layout::{RectF, Rgb};
use crate::decode::{Frame, FrameData, Plane};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Font {
    Body,
    Strong,
    Small,
    Badge,
    // Lucide icons (desktop/assets/lucide-subset.ttf), by size.
    Icon,
    IconSmall,
    IconLarge,
}

impl Font {
    fn px(self) -> f32 {
        match self {
            Font::Body | Font::Strong => 13.0,
            Font::Small => 12.0,
            Font::Badge => 10.0,
            Font::Icon => 18.0,
            Font::IconSmall => 13.0,
            Font::IconLarge => 44.0,
        }
    }
    fn weight(self) -> Weight {
        match self {
            Font::Body | Font::Small | Font::Icon | Font::IconSmall | Font::IconLarge => Weight::NORMAL,
            Font::Strong | Font::Badge => Weight::SEMIBOLD,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub fn rgba(c: Rgb, a: f32) -> [f32; 4] {
    let [r, g, b] = c.f();
    [r, g, b, a]
}

// One shape for the shader (see shapes.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    rect: [f32; 4],
    hole: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
    kind: u32,
}

struct TextItem {
    text: String,
    font: Font,
    rect: RectF,
    color: [f32; 4],
    align: Align,
    wrap: bool,
}

#[derive(Default)]
pub struct Layer {
    shapes: Vec<Shape>,
    texts: Vec<TextItem>,
}

// What to draw this frame, in physical pixels.
pub struct Scene {
    pub bg: Rgb,
    // Where the picture goes, with its corner radius.
    pub screen: Option<(RectF, f32)>,
    pub layers: [Layer; 2],
    // Which layer the drawing calls below add to.
    pub layer: usize,
}

impl Scene {
    pub fn new(bg: Rgb) -> Scene {
        Scene { bg, screen: None, layers: Default::default(), layer: 0 }
    }

    fn push(&mut self, s: Shape) {
        self.layers[self.layer].shapes.push(s);
    }

    pub fn rect(&mut self, r: RectF, c: [f32; 4]) {
        self.round(r, 0.0, c);
    }

    pub fn round(&mut self, r: RectF, radius: f32, c: [f32; 4]) {
        self.push(Shape { rect: [r.left, r.top, r.right, r.bottom], hole: [0.0; 4], color: c, params: [radius, 0.0, 0.0, 0.0], kind: 0 });
    }

    // An outline `width` wide, inside `r`.
    pub fn stroke(&mut self, r: RectF, radius: f32, width: f32, c: [f32; 4]) {
        self.push(Shape { rect: [r.left, r.top, r.right, r.bottom], hole: [0.0; 4], color: c, params: [radius, 0.0, width, 0.0], kind: 0 });
    }

    // `r` with the rounded rectangle `hole` cut out.
    pub fn ring(&mut self, r: RectF, radius: f32, hole: RectF, hole_radius: f32, c: [f32; 4]) {
        self.push(Shape {
            rect: [r.left, r.top, r.right, r.bottom],
            hole: [hole.left, hole.top, hole.right, hole.bottom],
            color: c,
            params: [radius, hole_radius, 0.0, 0.0],
            kind: 0,
        });
    }

    // A blurred rounded rectangle (shadows), optionally not drawn inside `hole`.
    pub fn soft(&mut self, r: RectF, radius: f32, blur: f32, hole: Option<(RectF, f32)>, c: [f32; 4]) {
        let (h, hr) = hole.map(|(h, hr)| ([h.left, h.top, h.right, h.bottom], hr)).unwrap_or(([0.0; 4], 0.0));
        self.push(Shape { rect: [r.left, r.top, r.right, r.bottom], hole: h, color: c, params: [radius, hr, 0.0, blur], kind: 0 });
    }

    // One line, centred vertically in `r`, ending in "…" if it doesn't fit.
    pub fn text(&mut self, s: &str, font: Font, r: RectF, c: [f32; 4], align: Align) {
        if !s.is_empty() && r.width() > 0.0 {
            self.layers[self.layer].texts.push(TextItem { text: s.into(), font, rect: r, color: c, align, wrap: false });
        }
    }

    // Wrapped text from the top of `r`.
    pub fn para(&mut self, s: &str, font: Font, r: RectF, c: [f32; 4], align: Align) {
        if !s.is_empty() && r.width() > 0.0 {
            self.layers[self.layer].texts.push(TextItem { text: s.into(), font, rect: r, color: c, align, wrap: true });
        }
    }
}

// Text shaping and measuring, shared by every window.
pub struct Fonts {
    pub system: FontSystem,
    swash: SwashCache,
    family: String,
    pub scale: f32,
}

impl Fonts {
    fn new() -> Fonts {
        let mut system = FontSystem::new();
        // Lucide (ISC, desktop/assets/LICENSE-lucide.txt), cut to the glyphs in
        // gpu/chrome.rs; add a codepoint there and to the subset together.
        system.db_mut().load_font_data(include_bytes!("../../assets/lucide-subset.ttf").to_vec());
        // The platform's UI font, if fontdb finds it by name.
        let wanted = ["SF Pro Text", "SF Pro", ".SF NS", "System Font", "Segoe UI Variable Text", "Segoe UI", "Cantarell", "Ubuntu", "Noto Sans", "DejaVu Sans"];
        let family = wanted
            .iter()
            .find(|w| system.db().faces().any(|f| f.families.iter().any(|(n, _)| n == *w)))
            .map(|s| s.to_string())
            .unwrap_or_default();
        Fonts { system, swash: SwashCache::new(), family, scale: 1.0 }
    }

    fn attrs(&self, font: Font) -> Attrs<'_> {
        let family = if matches!(font, Font::Icon | Font::IconSmall | Font::IconLarge) {
            Family::Name("lucide")
        } else if self.family.is_empty() {
            Family::SansSerif
        } else {
            Family::Name(&self.family)
        };
        Attrs::new().family(family).weight(font.weight())
    }

    fn buffer(&mut self, s: &str, font: Font, width: Option<f32>, wrap: bool, align: Align) -> Buffer {
        let px = font.px() * self.scale;
        let mut b = Buffer::new(&mut self.system, Metrics::new(px, (px * 1.3).round()));
        b.set_wrap(if wrap { Wrap::WordOrGlyph } else { Wrap::None });
        if !wrap {
            b.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
        }
        b.set_size(width, None);
        let align = match align {
            Align::Left => None,
            Align::Center => Some(glyphon::cosmic_text::Align::Center),
            Align::Right => Some(glyphon::cosmic_text::Align::Right),
        };
        let attrs = self.attrs(font);
        b.set_text(s, &attrs, Shaping::Advanced, align);
        b.shape_until_scroll(&mut self.system, false);
        b
    }

    // Width of one line.
    pub fn measure(&mut self, s: &str, font: Font) -> f32 {
        let b = self.buffer(s, font, None, false, Align::Left);
        b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max).ceil()
    }

    // Size of `s` wrapped at `max_w`.
    pub fn wrapped(&mut self, s: &str, font: Font, max_w: f32) -> (f32, f32) {
        let b = self.buffer(s, font, Some(max_w), true, Align::Left);
        let (mut w, mut h) = (0.0f32, 0.0f32);
        for r in b.layout_runs() {
            w = w.max(r.line_w);
            h = h.max(r.line_top + r.line_height);
        }
        (w.ceil(), h.ceil())
    }
}

struct Pipelines {
    format: wgpu::TextureFormat,
    shapes: wgpu::RenderPipeline,
    shapes_bgl: wgpu::BindGroupLayout,
    video: wgpu::RenderPipeline,
    video_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    dummy: wgpu::TextureView,
}

// The GPU's adapter, then the software one (WARP on Windows: a VM or a PC
// without a working driver still gets a window).
fn adapter_attempts() -> [bool; 2] {
    [false, true]
}

// The GPU and what every window shares.
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    cache: Cache,
    pipes: Option<Pipelines>,
    pub fonts: Fonts,
}

// What egui drew this frame.
pub struct EguiFrame {
    pub jobs: Vec<egui::ClippedPrimitive>,
    pub textures: egui::TexturesDelta,
    pub pixels_per_point: f32,
}

impl Gpu {
    pub fn new(instance: wgpu::Instance, window: Arc<Window>, rt: &tokio::runtime::Runtime) -> Result<(Gpu, Surface), String> {
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let adapter = adapter_attempts().into_iter().find_map(|fallback| {
            let opts = wgpu::RequestAdapterOptions { compatible_surface: Some(&surface), force_fallback_adapter: fallback, ..Default::default() };
            rt.block_on(instance.request_adapter(&opts)).ok()
        });
        let Some(adapter) = adapter else {
            super::platform::error_box("iosway couldn't start its window: no graphics adapter, not even the software one (WARP). Update the graphics driver.");
            std::process::exit(1);
        };
        let (device, queue) = rt.block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| e.to_string())?;
        let cache = Cache::new(&device);
        let mut gpu = Gpu { instance, adapter, device, queue, cache, pipes: None, fonts: Fonts::new() };
        let surface = gpu.wrap_surface(surface, window);
        Ok((gpu, surface))
    }

    pub fn surface(&mut self, window: Arc<Window>) -> Result<Surface, String> {
        let s = self.instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        Ok(self.wrap_surface(s, window))
    }

    fn wrap_surface(&mut self, surface: wgpu::Surface<'static>, window: Arc<Window>) -> Surface {
        let caps = surface.get_capabilities(&self.adapter);
        // Non-sRGB, so the theme's colours go out as they are (see the top of this file).
        let format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | (caps.usages & snapshot_usage()),
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&self.device, &config);
        if self.pipes.as_ref().map(|p| p.format) != Some(format) {
            self.pipes = Some(self.pipelines(format));
        }
        let viewport = Viewport::new(&self.device, &self.cache);
        let mut atlas = TextAtlas::with_color_mode(&self.device, &self.queue, &self.cache, format, ColorMode::Web);
        let text = [
            TextRenderer::new(&mut atlas, &self.device, wgpu::MultisampleState::default(), None),
            TextRenderer::new(&mut atlas, &self.device, wgpu::MultisampleState::default(), None),
        ];
        let globals = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let video_globals = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let p = self.pipes.as_ref().unwrap();
        let shapes_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &p.shapes_bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        // One egui renderer per window: each window's egui has its own font texture.
        let egui = egui_wgpu::Renderer::new(&self.device, format, egui_wgpu::RendererOptions { dithering: false, ..Default::default() });
        Surface { window, surface, config, viewport, atlas, text, globals, shapes_bg, video_globals, picture: None, egui }
    }

    fn pipelines(&self, format: wgpu::TextureFormat) -> Pipelines {
        let d = &self.device;
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let target = [Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })];
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let strip = wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() };

        let shapes_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[uniform(0)] });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shapes"), source: wgpu::ShaderSource::Wgsl(include_str!("shapes.wgsl").into()) });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&shapes_bgl)], immediate_size: 0 });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Uint32];
        let shapes = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shapes"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<Shape>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes: &attrs })],
            },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &target }),
            primitive: strip,
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let video_bgl = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                uniform(0),
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                texture(2),
                texture(3),
                texture(4),
            ],
        });
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("video"), source: wgpu::ShaderSource::Wgsl(include_str!("video.wgsl").into()) });
        let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&video_bgl)], immediate_size: 0 });
        let video = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("video"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &target }),
            primitive: strip,
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = d.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let dummy = d
            .create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                Default::default(),
                &[0],
            )
            .create_view(&Default::default());
        Pipelines { format, shapes, shapes_bgl, video, video_bgl, sampler, dummy }
    }

    pub fn resize(&self, s: &mut Surface, w: u32, h: u32) {
        s.config.width = w.max(1);
        s.config.height = h.max(1);
        s.surface.configure(&self.device, &s.config);
    }

    // Copies a decoded picture into the window's textures.
    pub fn upload(&self, s: &mut Surface, f: &Frame) {
        let (w, h) = (f.width, f.height);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        use wgpu::TextureFormat as F;
        let (kind, planes): (u32, Vec<(&Plane, F, u32, u32)>) = match &f.data {
            FrameData::Bgra(p) => (0, vec![(p, F::Bgra8Unorm, w, h)]),
            FrameData::Nv12 { y, uv } => (1, vec![(y, F::R8Unorm, w, h), (uv, F::Rg8Unorm, cw, ch)]),
            FrameData::I420 { y, u, v } => (2, vec![(y, F::R8Unorm, w, h), (u, F::R8Unorm, cw, ch), (v, F::R8Unorm, cw, ch)]),
        };
        let same = s.picture.as_ref().is_some_and(|p| p.kind == kind && p.size == (w, h));
        if !same {
            let textures: Vec<wgpu::Texture> = planes
                .iter()
                .map(|(_, format, pw, ph)| {
                    self.device.create_texture(&wgpu::TextureDescriptor {
                        label: None,
                        size: wgpu::Extent3d { width: *pw, height: *ph, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: *format,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    })
                })
                .collect();
            let p = self.pipes.as_ref().unwrap();
            let views: Vec<wgpu::TextureView> = textures.iter().map(|t| t.create_view(&Default::default())).collect();
            let view = |i: usize| views.get(i).unwrap_or(&p.dummy);
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &p.video_bgl,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: s.video_globals.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&p.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(view(0)) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(view(1)) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(view(2)) },
                ],
            });
            s.picture = Some(Picture { kind, size: (w, h), textures, bind });
        }
        let pic = s.picture.as_ref().unwrap();
        for ((plane, format, pw, ph), tex) in planes.iter().zip(&pic.textures) {
            let bpp = format.block_copy_size(None).unwrap_or(1);
            let rows = (plane.data.len() / plane.stride.max(1)).min(*ph as usize) as u32;
            if plane.stride < (*pw * bpp) as usize || rows == 0 {
                continue;
            }
            self.queue.write_texture(
                tex.as_image_copy(),
                &plane.data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(plane.stride as u32), rows_per_image: None },
                wgpu::Extent3d { width: *pw, height: rows, depth_or_array_layers: 1 },
            );
        }
    }

    pub fn forget_picture(&self, s: &mut Surface) {
        s.picture = None;
    }

    pub fn render(&mut self, s: &mut Surface, scene: &Scene, mut ui: EguiFrame) {
        // egui's texture changes apply even if this frame isn't drawn; the next one needs them.
        for (id, deltas) in &ui.textures.set {
            for d in deltas {
                s.egui.update_texture(&self.device, &self.queue, *id, d);
            }
        }
        for id in &ui.textures.free {
            s.egui.free_texture(id);
        }
        ui.textures.clear();
        let frame = match s.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                if let Ok(new) = self.instance.create_surface(s.window.clone()) {
                    s.surface = new;
                }
                s.surface.configure(&self.device, &s.config);
                s.window.request_redraw();
                return;
            }
            _ => return,
        };
        let (w, h) = (s.config.width, s.config.height);
        self.queue.write_buffer(&s.globals, 0, bytes(&[w as f32, h as f32, 0.0, 0.0]));
        s.viewport.update(&self.queue, Resolution { width: w, height: h });

        // Shape and prepare each layer's text.
        for (i, layer) in scene.layers.iter().enumerate() {
            let buffers: Vec<(Buffer, &TextItem)> = layer
                .texts
                .iter()
                .map(|t| (self.fonts.buffer(&t.text, t.font, Some(t.rect.width()), t.wrap, t.align), t))
                .collect();
            let areas = buffers.iter().map(|(b, t)| {
                let height: f32 = b.layout_runs().map(|r| r.line_top + r.line_height).fold(0.0, f32::max);
                let top = if t.wrap { t.rect.top } else { (t.rect.top + (t.rect.height() - height) / 2.0).round() };
                let c = t.color;
                let u = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                TextArea {
                    buffer: b,
                    left: t.rect.left,
                    top,
                    scale: 1.0,
                    bounds: TextBounds { left: t.rect.left.floor() as i32, top: t.rect.top.floor() as i32, right: t.rect.right.ceil() as i32, bottom: t.rect.bottom.ceil() as i32 },
                    default_color: Color::rgba(u(c[0]), u(c[1]), u(c[2]), u(c[3])),
                    custom_glyphs: &[],
                }
            });
            let _ = s.text[i].prepare(&self.device, &self.queue, &mut self.fonts.system, &mut s.atlas, &s.viewport, areas, &mut self.fonts.swash);
        }
        let shape_bufs: Vec<Option<wgpu::Buffer>> = scene
            .layers
            .iter()
            .map(|l| {
                (!l.shapes.is_empty()).then(|| {
                    self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytes(&l.shapes), usage: wgpu::BufferUsages::VERTEX })
                })
            })
            .collect();
        if let (Some((r, radius)), Some(pic)) = (scene.screen, &s.picture) {
            let g: [f32; 12] = [w as f32, h as f32, pic.size.0 as f32, pic.size.1 as f32, r.left, r.top, r.right, r.bottom, radius, f32::from_bits(pic.kind), 0.0, 0.0];
            self.queue.write_buffer(&s.video_globals, 0, bytes(&g));
        }

        let view = frame.texture.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let [r, g, b] = scene.bg.f();
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: r as f64, g: g as f64, b: b as f64, a: 1.0 }), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let p = self.pipes.as_ref().unwrap();
            if let (Some(_), Some(pic)) = (scene.screen, &s.picture) {
                pass.set_pipeline(&p.video);
                pass.set_bind_group(0, &pic.bind, &[]);
                pass.draw(0..4, 0..1);
            }
            for (i, layer) in scene.layers.iter().enumerate() {
                if let Some(buf) = &shape_bufs[i] {
                    pass.set_pipeline(&p.shapes);
                    pass.set_bind_group(0, &s.shapes_bg, &[]);
                    pass.set_vertex_buffer(0, buf.slice(..));
                    pass.draw(0..4, 0..layer.shapes.len() as u32);
                }
                let _ = s.text[i].render(&s.atlas, &s.viewport, &mut pass);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [w, h], pixels_per_point: ui.pixels_per_point };
        let extra = s.egui.update_buffers(&self.device, &self.queue, &mut enc, &ui.jobs, &screen);
        if !ui.jobs.is_empty() {
            let mut pass = enc
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            s.egui.render(&mut pass, &ui.jobs, &screen);
        }
        let snap = snapshot_path().filter(|_| s.config.usage.contains(wgpu::TextureUsages::COPY_SRC)).map(|p| {
            let row = (w * 4).div_ceil(256) * 256;
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            enc.copy_texture_to_buffer(
                frame.texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            (p, buf, row)
        });
        self.queue.submit(extra.into_iter().chain(Some(enc.finish())));
        if let Some((path, buf, row)) = snap {
            self.write_snapshot(&path, &buf, row, w, h, s.config.format);
        }
        s.window.pre_present_notify();
        self.queue.present(frame);
        s.atlas.trim();
    }
}

// IOSWAY_VIEW_SNAPSHOT=file.bmp, debug builds only (release never reads it
// or asks for a copyable surface).
fn snapshot_path() -> Option<std::ffi::OsString> {
    #[cfg(debug_assertions)]
    return std::env::var_os("IOSWAY_VIEW_SNAPSHOT");
    #[cfg(not(debug_assertions))]
    None
}

fn snapshot_usage() -> wgpu::TextureUsages {
    if cfg!(debug_assertions) { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() }
}

impl Gpu {
    // IOSWAY_VIEW_SNAPSHOT=file.bmp: every frame drawn is also written there,
    // for checking the window's look without screen access.
    fn write_snapshot(&self, path: &std::ffi::OsStr, buf: &wgpu::Buffer, row: u32, w: u32, h: u32, format: wgpu::TextureFormat) {
        buf.map_async(wgpu::MapMode::Read, .., |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let Ok(data) = buf.get_mapped_range(..) else { return };
        let rgba = matches!(format, wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb);
        let mut out = Vec::with_capacity(54 + (w * h * 4) as usize);
        let size = 54 + w * h * 4;
        out.extend_from_slice(b"BM");
        for v in [size, 0, 54, 40] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(-(h as i32)).to_le_bytes());
        out.extend_from_slice(&[1, 0, 32, 0]);
        out.extend_from_slice(&[0; 24]);
        for y in 0..h {
            for px in data[(y * row) as usize..][..(w * 4) as usize].chunks(4) {
                out.extend_from_slice(&if rgba { [px[2], px[1], px[0], 255] } else { [px[0], px[1], px[2], 255] });
            }
        }
        drop(data);
        buf.unmap();
        let _ = std::fs::write(path, out);
    }
}

struct Picture {
    kind: u32,
    size: (u32, u32),
    textures: Vec<wgpu::Texture>,
    bind: wgpu::BindGroup,
}

// A window's surface and its per-window GPU state.
pub struct Surface {
    pub window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    viewport: Viewport,
    atlas: TextAtlas,
    text: [TextRenderer; 2],
    globals: wgpu::Buffer,
    shapes_bg: wgpu::BindGroup,
    video_globals: wgpu::Buffer,
    picture: Option<Picture>,
    egui: egui_wgpu::Renderer,
}

// The bytes of plain #[repr(C)] values (f32s, u32s, Shape), for GPU buffers.
fn bytes<T: Copy>(v: &[T]) -> &[u8] {
    // SAFETY: only used with padding-free #[repr(C)] types made of 4-byte fields.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

#[cfg(test)]
mod adapter_tests {
    // The normal adapter first, then the software one (WARP on Windows).
    #[test]
    fn adapter_order() {
        assert_eq!(super::adapter_attempts(), [false, true]);
    }
}

#[cfg(test)]
mod snapshot_tests {
    // The frame dump is a debug-build tool only.
    #[test]
    fn snapshot_hook_is_debug_only() {
        std::env::set_var("IOSWAY_VIEW_SNAPSHOT", "/dev/null");
        assert_eq!(super::snapshot_path().is_some(), cfg!(debug_assertions));
        assert_eq!(super::snapshot_usage().is_empty(), !cfg!(debug_assertions));
    }
}
