// Anti-aliased 2D shapes from signed distances, in physical pixels: rounded
// rectangles (filled, outlined, soft for shadows, optionally with a rounded
// hole cut out) and line segments with round caps (icons).

struct Globals {
    size: vec2<f32>,
    pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

struct Inst {
    @location(0) rect: vec4<f32>,   // x0 y0 x1 y1; for a segment, its two ends
    @location(1) hole: vec4<f32>,   // a rounded rect cut out of the shape (empty: none)
    @location(2) color: vec4<f32>,  // straight alpha
    @location(3) params: vec4<f32>, // radius (half thickness for a segment), hole radius, stroke width, softness
    @location(4) kind: u32,         // 0 rounded rect, 1 segment
};

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) rect: vec4<f32>,
    @location(1) @interpolate(flat) hole: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) params: vec4<f32>,
    @location(4) @interpolate(flat) kind: u32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, inst: Inst) -> Out {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let lo = min(inst.rect.xy, inst.rect.zw);
    let hi = max(inst.rect.xy, inst.rect.zw);
    var pad = inst.params.w + 2.0;
    if inst.kind == 1u {
        pad = pad + inst.params.x;
    }
    let p = mix(lo - pad, hi + pad, corner);
    var out: Out;
    out.pos = vec4<f32>(p / g.size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.rect = inst.rect;
    out.hole = inst.hole;
    out.color = inst.color;
    out.params = inst.params;
    out.kind = inst.kind;
    return out;
}

fn sd_rrect(p: vec2<f32>, rect: vec4<f32>, r: f32) -> f32 {
    let c = (rect.xy + rect.zw) * 0.5;
    let h = (rect.zw - rect.xy) * 0.5;
    let rr = min(r, min(h.x, h.y));
    let q = abs(p - c) - h + rr;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h) - r;
}

fn cover(d: f32, soft: f32) -> f32 {
    if soft > 0.0 {
        return 1.0 - smoothstep(-soft, soft, d);
    }
    return clamp(0.5 - d, 0.0, 1.0);
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    var d: f32;
    if in.kind == 1u {
        d = sd_segment(p, in.rect.xy, in.rect.zw, in.params.x);
    } else {
        d = sd_rrect(p, in.rect, in.params.x);
    }
    if in.params.z > 0.0 {
        d = abs(d + in.params.z * 0.5) - in.params.z * 0.5;
    }
    var a = cover(d, in.params.w);
    if in.hole.z > in.hole.x {
        a = a * (1.0 - clamp(0.5 - sd_rrect(p, in.hole, in.params.y), 0.0, 1.0));
    }
    a = a * in.color.a;
    return vec4<f32>(in.color.rgb * a, a);
}
