// The simulator's picture: converts NV12 / I420 (BT.709, video range) or BGRA
// to RGB, scales it into the screen rectangle with a box filter (so a large
// picture shown small doesn't shimmer), and rounds its corners.

struct Globals {
    size: vec2<f32>,     // render target, pixels
    tex: vec2<f32>,      // picture size, pixels
    rect: vec4<f32>,     // where it goes
    radius: f32,
    kind: u32,           // 0 BGRA, 1 NV12, 2 I420
    pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var t0: texture_2d<f32>;
@group(0) @binding(3) var t1: texture_2d<f32>;
@group(0) @binding(4) var t2: texture_2d<f32>;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> Out {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = mix(g.rect.xy, g.rect.zw, corner);
    var out: Out;
    out.pos = vec4<f32>(p / g.size * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = corner;
    return out;
}

fn rgb_at(uv: vec2<f32>) -> vec3<f32> {
    if g.kind == 0u {
        return textureSampleLevel(t0, samp, uv, 0.0).rgb;
    }
    let y = textureSampleLevel(t0, samp, uv, 0.0).r;
    var cb: f32;
    var cr: f32;
    if g.kind == 1u {
        let c = textureSampleLevel(t1, samp, uv, 0.0).rg;
        cb = c.x;
        cr = c.y;
    } else {
        cb = textureSampleLevel(t1, samp, uv, 0.0).r;
        cr = textureSampleLevel(t2, samp, uv, 0.0).r;
    }
    let yy = (y - 16.0 / 255.0) * (255.0 / 219.0);
    let u = (cb - 128.0 / 255.0) * (255.0 / 224.0);
    let v = (cr - 128.0 / 255.0) * (255.0 / 224.0);
    return clamp(vec3<f32>(yy + 1.5748 * v, yy - 0.1873 * u - 0.4681 * v, yy + 1.8556 * u), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn sd_rrect(p: vec2<f32>, rect: vec4<f32>, r: f32) -> f32 {
    let c = (rect.xy + rect.zw) * 0.5;
    let h = (rect.zw - rect.xy) * 0.5;
    let rr = min(r, min(h.x, h.y));
    let q = abs(p - c) - h + rr;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    // Picture pixels per screen pixel: average that many taps across the pixel.
    let dest = g.rect.zw - g.rect.xy;
    let ratio = g.tex / max(dest, vec2<f32>(1.0));
    let n = clamp(vec2<i32>(ceil(ratio)), vec2<i32>(1), vec2<i32>(4));
    let step = 1.0 / dest / vec2<f32>(n);
    let start = in.uv - 0.5 / dest + step * 0.5;
    var sum = vec3<f32>(0.0);
    for (var j = 0; j < n.y; j = j + 1) {
        for (var i = 0; i < n.x; i = i + 1) {
            sum = sum + rgb_at(start + step * vec2<f32>(f32(i), f32(j)));
        }
    }
    let rgb = sum / f32(n.x * n.y);
    let a = clamp(0.5 - sd_rrect(in.pos.xy, g.rect, g.radius), 0.0, 1.0);
    return vec4<f32>(rgb * a, a);
}
