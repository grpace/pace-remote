// The picture at another size than the stream's, on the GPU: the Linux
// viewer's Vulkan presenter (shim/present_vk.c) runs it when the picture
// is shown larger or smaller than one stream pixel to one screen pixel,
// into a picture of exactly the size shown, which SDL's renderer then
// draws one to one. At one to one it is never run.
//
// The filter is the one every viewer uses (docs/architecture.md, "The
// Picture at Another Size"): Catmull-Rom, widened by the scale when the
// picture is made smaller so every stream pixel counts, and each result
// held between the stream pixels nearest it, so edges stay sharp and text
// gets no halo.
//
// Compiled to SPIR-V in shim/scale_spv.h by scripts/shaders.sh; run that
// after changing this file.

struct Params {
    // Rows of the matrix taking (Y, U, V, 1), each from 0 to 1, to R, G
    // and B (convert::matrix), for a 4:2:0 picture.
    r: vec4<f32>,
    g: vec4<f32>,
    b: vec4<f32>,
    // The picture's size in stream pixels, within `source` (a 4:2:0
    // picture of odd size is held in an image a pixel larger).
    size: vec2<f32>,
    // 1 for a 4:2:0 picture: `source` its luma, `chroma` its two-channel
    // half-size chroma. 0 for an RGBA one, in `source`.
    yuv: u32,
    pad: u32,
}

var<immediate> params: Params;

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var shown: texture_storage_2d<rgba8unorm, write>;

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

// Bilinear, by hand: a compute shader here has no sampler.
fn bilinear(t: texture_2d<f32>, at: vec2<f32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(t)) - 1;
    let base = floor(at);
    let f = at - base;
    let p = vec2<i32>(base);
    let a = textureLoad(t, clamp(p, vec2<i32>(0), last), 0);
    let b = textureLoad(t, clamp(p + vec2<i32>(1, 0), vec2<i32>(0), last), 0);
    let c = textureLoad(t, clamp(p + vec2<i32>(0, 1), vec2<i32>(0), last), 0);
    let d = textureLoad(t, clamp(p + vec2<i32>(1, 1), vec2<i32>(0), last), 0);
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let out = textureDimensions(shown);
    if id.x >= out.x || id.y >= out.y {
        return;
    }
    // Screen pixels per stream pixel, and the kernel's stretch: 1 when
    // larger, the scale when smaller (no less than a quarter: 16 taps a
    // side at most).
    let k = vec2<f32>(out) / params.size;
    let s = clamp(k, vec2<f32>(0.25), vec2<f32>(1.0));
    // This pixel's center in the stream, where stream pixel i's center is i.
    let c = (vec2<f32>(id.xy) + 0.5) / k - 0.5;
    let reach = 2.0 / s;
    let first = vec2<i32>(floor(c - reach)) + 1;
    let last = vec2<i32>(ceil(c + reach)) - 1;
    let edge = vec2<i32>(params.size) - 1;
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
            let v = textureLoad(source, vec2<i32>(clamp(i, 0, edge.x), y), 0).rgb;
            sum += w * v;
            total += w;
            // The stream pixels under the kernel's positive part: at a
            // larger size, the two each way nearest.
            if abs(dx) < 1.0 && abs(dy) < 1.0 {
                lo = min(lo, v);
                hi = max(hi, v);
            }
        }
    }
    var rgb = clamp(sum / total, lo, hi);
    if params.yuv == 1u {
        // Luma as above; chroma, at half the size and soft already,
        // bilinear at this pixel's center.
        let uv = bilinear(chroma, (c + 0.5) * 0.5 - 0.5);
        let yuv = vec4<f32>(rgb.r, uv.r, uv.g, 1.0);
        rgb = vec3<f32>(dot(params.r, yuv), dot(params.g, yuv), dot(params.b, yuv));
    }
    textureStore(shown, vec2<i32>(id.xy), vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
