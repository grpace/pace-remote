// A tab's picture where egui draws with wgpu (Windows and macOS): the
// decoder's planes made RGB over the picture's rectangle, one to one,
// bilinear, or through the same filter as
// crates/pace-viewer/shaders/scale.wgsl (docs/architecture.md, "The
// Picture at Another Size"), with the rounded corners and the tint egui
// would have drawn it with. OpenGL's is in picture.rs.

struct Params {
    // The picture's size in stream pixels.
    size: vec2<f32>,
    // How the samples are kept: 0 I420, 1 NV12, 2 three whole planes,
    // 3 NV24, 4 VUYX in one plane.
    planes_as: u32,
    // 0 one to one, 1 bilinear, 2 the sharp scaler.
    drawn_as: u32,
    // The corners' radii, in framebuffer pixels: top left, top right,
    // bottom left, bottom right.
    corners: vec4<f32>,
    // Where it is drawn, in framebuffer pixels: left, top, width, height.
    rect: vec4<f32>,
    // Premultiplied, from 0 to 1.
    tint: vec4<f32>,
    // Rows taking (Y, U, V, 1) to R, G and B (pace_viewer::convert::matrix).
    to_r: vec4<f32>,
    to_g: vec4<f32>,
    to_b: vec4<f32>,
}

@group(0) @binding(0) var plane0: texture_2d<f32>;
@group(0) @binding(1) var plane1: texture_2d<f32>;
@group(0) @binding(2) var plane2: texture_2d<f32>;
@group(0) @binding(3) var bilinear: sampler;
@group(0) @binding(4) var<uniform> params: Params;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let c = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    return vec4<f32>(c, 0.0, 1.0);
}

fn rgb_of(yuv: vec3<f32>) -> vec3<f32> {
    let s = vec4<f32>(yuv, 1.0);
    let rgb = vec3<f32>(dot(params.to_r, s), dot(params.to_g, s), dot(params.to_b, s));
    return clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}

// The stream pixel's YUV at `at`.
fn yuv_at(at: vec2<i32>) -> vec3<f32> {
    if params.planes_as == 4u {
        return textureLoad(plane0, at, 0).bgr;
    }
    var c = at;
    if params.planes_as <= 1u {
        c = at / 2;
    }
    let y = textureLoad(plane0, at, 0).r;
    if params.planes_as == 1u || params.planes_as == 3u {
        return vec3<f32>(y, textureLoad(plane1, c, 0).rg);
    }
    return vec3<f32>(y, textureLoad(plane1, c, 0).r, textureLoad(plane2, c, 0).r);
}

// The stream pixel at `at`, made RGB.
fn pixel(at: vec2<i32>) -> vec3<f32> {
    return rgb_of(yuv_at(at));
}

// The picture at `uv` (0 to 1 across it), filtered bilinearly.
fn smoothed(uv: vec2<f32>) -> vec3<f32> {
    let y = textureSampleLevel(plane0, bilinear, uv, 0.0);
    if params.planes_as == 4u {
        return rgb_of(y.bgr);
    }
    let u = textureSampleLevel(plane1, bilinear, uv, 0.0);
    if params.planes_as == 1u || params.planes_as == 3u {
        return rgb_of(vec3<f32>(y.r, u.rg));
    }
    let v = textureSampleLevel(plane2, bilinear, uv, 0.0);
    return rgb_of(vec3<f32>(y.r, u.r, v.r));
}

// Catmull-Rom: B = 0, C = 1/2.
fn weight(x: f32) -> f32 {
    let a = abs(x);
    if a < 1.0 {
        return (1.5 * a - 2.5) * a * a + 1.0;
    }
    if a < 2.0 {
        return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    }
    return 0.0;
}

// The sharp scaler at `p`, a pixel's center from the rectangle's top left.
// For 4:2:0, filters luma alone and samples half-resolution chroma once
// bilinearly (matching scale.wgsl and picture.metal), running YUV->RGB once
// per output pixel instead of per tap. For 4:4:4, filters YUV linearly and
// converts to RGB once at the end.
fn sharp(p: vec2<f32>) -> vec3<f32> {
    let k = params.rect.zw / params.size;
    let s = clamp(k, vec2<f32>(0.25), vec2<f32>(1.0));
    let c = p / k - 0.5;
    let reach = 2.0 / s;
    let first = vec2<i32>(floor(c - reach)) + 1;
    let last = vec2<i32>(ceil(c + reach)) - 1;
    let edge = vec2<i32>(params.size) - 1;
    if params.planes_as <= 1u {
        var sum = 0.0;
        var total = 0.0;
        var lo = 1.0;
        var hi = 0.0;
        for (var j = first.y; j <= last.y; j++) {
            let dy = (f32(j) - c.y) * s.y;
            let wy = weight(dy);
            let y = clamp(j, 0, edge.y);
            for (var i = first.x; i <= last.x; i++) {
                let dx = (f32(i) - c.x) * s.x;
                let w = weight(dx) * wy;
                let v = textureLoad(plane0, vec2<i32>(clamp(i, 0, edge.x), y), 0).r;
                sum += w * v;
                total += w;
                if abs(dx) < 1.0 && abs(dy) < 1.0 {
                    lo = min(lo, v);
                    hi = max(hi, v);
                }
            }
        }
        let luma = clamp(sum / total, lo, hi);
        let uv = p / params.rect.zw;
        if params.planes_as == 1u {
            let chroma = textureSampleLevel(plane1, bilinear, uv, 0.0).rg;
            return rgb_of(vec3<f32>(luma, chroma));
        }
        let u = textureSampleLevel(plane1, bilinear, uv, 0.0).r;
        let v = textureSampleLevel(plane2, bilinear, uv, 0.0).r;
        return rgb_of(vec3<f32>(luma, u, v));
    }
    var sum = vec3<f32>(0.0);
    var total = 0.0;
    var lo = vec3<f32>(1.0);
    var hi = vec3<f32>(0.0);
    for (var j = first.y; j <= last.y; j++) {
        let dy = (f32(j) - c.y) * s.y;
        let wy = weight(dy);
        let y = clamp(j, 0, edge.y);
        for (var i = first.x; i <= last.x; i++) {
            let dx = (f32(i) - c.x) * s.x;
            let w = weight(dx) * wy;
            let v = yuv_at(vec2<i32>(clamp(i, 0, edge.x), y));
            sum += w * v;
            total += w;
            if abs(dx) < 1.0 && abs(dy) < 1.0 {
                lo = min(lo, v);
                hi = max(hi, v);
            }
        }
    }
    return rgb_of(clamp(sum / total, lo, hi));
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let p = at.xy - params.rect.xy;
    var rgb: vec3<f32>;
    if params.drawn_as == 2u {
        rgb = sharp(p);
    } else if params.drawn_as == 1u {
        rgb = smoothed(p / params.rect.zw);
    } else {
        let edge = vec2<i32>(params.size) - 1;
        rgb = pixel(clamp(vec2<i32>(floor(p * params.size / params.rect.zw)), vec2<i32>(0), edge));
    }
    var cover = 1.0;
    if dot(params.corners, vec4<f32>(1.0)) > 0.0 {
        // How much of this pixel the rounded rectangle covers.
        let mid = params.rect.zw * 0.5;
        let side = select(params.corners.zw, params.corners.xy, p.y < mid.y);
        let radius = select(side.y, side.x, p.x < mid.x);
        let q = abs(p - mid) - (mid - radius);
        let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
        cover = clamp(0.5 - d, 0.0, 1.0);
    }
    return vec4<f32>(rgb * params.tint.rgb, params.tint.a) * cover;
}
