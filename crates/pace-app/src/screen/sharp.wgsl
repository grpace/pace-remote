// The sharp scaler for the app's tabs where egui draws with wgpu (Windows
// and macOS): the picture over its rectangle through the same filter as
// crates/pace-viewer/shaders/scale.wgsl (docs/architecture.md, "The
// Picture at Another Size"), with the rounded corners and the tint egui
// would have drawn it with.

struct Params {
    // The picture's size in stream pixels.
    size: vec2<f32>,
    unused: vec2<f32>,
    // The corners' radii, in framebuffer pixels: top left, top right,
    // bottom left, bottom right.
    corners: vec4<f32>,
    // Where it is drawn, in framebuffer pixels: left, top, width, height.
    rect: vec4<f32>,
    // Premultiplied, from 0 to 1.
    tint: vec4<f32>,
}

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let c = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    return vec4<f32>(c, 0.0, 1.0);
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

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let p = at.xy - params.rect.xy;
    let k = params.rect.zw / params.size;
    let s = clamp(k, vec2<f32>(0.25), vec2<f32>(1.0));
    let c = p / k - 0.5;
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
            let v = textureLoad(picture, vec2<i32>(clamp(i, 0, edge.x), y), 0).rgb;
            sum += w * v;
            total += w;
            if abs(dx) < 1.0 && abs(dy) < 1.0 {
                lo = min(lo, v);
                hi = max(hi, v);
            }
        }
    }
    let rgb = clamp(sum / total, lo, hi);
    // How much of this pixel the rounded rectangle covers.
    let mid = params.rect.zw * 0.5;
    let side = select(params.corners.zw, params.corners.xy, p.y < mid.y);
    let radius = select(side.y, side.x, p.x < mid.x);
    let q = abs(p - mid) - (mid - radius);
    let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    let cover = clamp(0.5 - d, 0.0, 1.0);
    return vec4<f32>(rgb * params.tint.rgb, params.tint.a) * cover;
}
