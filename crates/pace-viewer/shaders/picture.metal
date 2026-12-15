// A VideoToolbox picture drawn from its surface's two planes, on every
// Apple device: the Mac viewer's presenter (shim/present_mtl.m, which is
// handed this source) and the iPhone and iPad app (SharpPicture.swift,
// which reads it from the app's bundle). Both compile it when they start.
//
// The planes are luma and the interleaved chroma beside it, half size
// (4:2:0) or full size (4:4:4). Two ways to draw them:
//
// - `pace_linear`: each plane sampled with the GPU's bilinear filtering,
//   as the Mac viewer always drew. Exact at one stream pixel on one screen
//   pixel, which is the only place the Mac draws with it by default.
// - `pace_sharp`: the picture at another size, through the filter every
//   viewer uses (docs/architecture.md, "The Picture at Another Size";
//   scale.wgsl is the same filter for Vulkan): Catmull-Rom, widened by the
//   scale when the picture is made smaller, and each result held between
//   the stream pixels nearest it, so text gets no halo. Luma alone goes
//   through it for 4:2:0, its chroma bilinear; all three for 4:4:4.
//
// Both convert with the rows the caller works out for the stream's matrix
// and range, so the two ways show the same colors.

#include <metal_stdlib>
using namespace metal;

struct Uniforms {
    // Rows of the matrix taking (Y, U, V, 1), each from 0 to 1, to R, G
    // and B.
    float4 r;
    float4 g;
    float4 b;
    // The share of the surface the picture covers, each way: a surface
    // may be padded past it.
    float2 extent;
    // The picture's size in stream pixels.
    float2 size;
    // Where the picture's top-left corner is, in the render target's
    // pixels; it may be off the target, above or to the left.
    float2 origin;
    // Render target pixels per stream pixel, each way.
    float2 scale;
    // 1 when the second plane is full size (4:4:4).
    uint full;
    uint pad;
};

struct Corner {
    float4 position [[position]];
    float2 at;
};

// The viewport, corner to corner, as a strip of two triangles.
vertex Corner pace_vertex(uint n [[vertex_id]]) {
    float2 at = float2(n & 1, n >> 1);
    Corner out;
    out.position = float4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.at = at;
    return out;
}

static float4 rgb(float3 yuv, constant Uniforms &u) {
    float4 v = float4(yuv, 1.0);
    return float4(saturate(float3(dot(v, u.r), dot(v, u.g), dot(v, u.b))), 1.0);
}

fragment float4 pace_linear(Corner in [[stage_in]],
                            texture2d<float> luma [[texture(0)]],
                            texture2d<float> chroma [[texture(1)]],
                            sampler s [[sampler(0)]],
                            constant Uniforms &u [[buffer(0)]]) {
    float2 at = in.at * u.extent;
    return rgb(float3(luma.sample(s, at).r, chroma.sample(s, at).rg), u);
}

// Catmull-Rom: B = 0, C = 1/2.
static float weight(float x) {
    float a = abs(x);
    if (a < 1.0) return (1.5 * a - 2.5) * a * a + 1.0;
    if (a < 2.0) return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    return 0.0;
}

// The filter below where every pixel the kernel reaches, and the one past it
// each way, is inside the picture: the same sum, the pixels read 2 by 2
// in gathers, a quarter of the reads. A tap past the kernel's reach has
// no weight and is not under its positive part.
template <bool Full>
static float3 gathered(texture2d<float> luma, texture2d<float> chroma, sampler smp, float2 c,
                       float2 s, int2 first, int2 last) {
    float2 extent = float2(luma.get_width(), luma.get_height());
    float3 sum = 0.0;
    float total = 0.0;
    float3 lo = 1.0;
    float3 hi = 0.0;
    for (int j = first.y; j <= last.y; j += 2) {
        float2 dy = (float2(j, j + 1) - c.y) * s.y;
        float2 wy = float2(weight(dy.x), weight(dy.y));
        bool2 ny = abs(dy) < 1.0;
        for (int i = first.x; i <= last.x; i += 2) {
            float2 dx = (float2(i, i + 1) - c.x) * s.x;
            float2 wx = float2(weight(dx.x), weight(dx.y));
            bool2 nx = abs(dx) < 1.0;
            // In a gather's order: (0, 1), (1, 1), (1, 0), (0, 0).
            float4 w = float4(wx.x * wy.y, wx.y * wy.y, wx.y * wy.x, wx.x * wy.x);
            bool4 n = bool4(nx.x && ny.y, nx.y && ny.y, nx.y && ny.x, nx.x && ny.x);
            float2 at = float2(i + 1, j + 1) / extent;
            float4 y = luma.gather(smp, at);
            sum.x += dot(w, y);
            lo.x = min(lo.x, min3(select(1.0, y.x, n.x), select(1.0, y.y, n.y),
                                  min(select(1.0, y.z, n.z), select(1.0, y.w, n.w))));
            hi.x = max(hi.x, max3(select(0.0, y.x, n.x), select(0.0, y.y, n.y),
                                  max(select(0.0, y.z, n.z), select(0.0, y.w, n.w))));
            if (Full) {
                float4 cb = chroma.gather(smp, at, int2(0), component::x);
                float4 cr = chroma.gather(smp, at, int2(0), component::y);
                sum.yz += float2(dot(w, cb), dot(w, cr));
                float4 cbl = select(float4(1.0), cb, n), crl = select(float4(1.0), cr, n);
                float4 cbh = select(float4(0.0), cb, n), crh = select(float4(0.0), cr, n);
                lo.yz = min(lo.yz, float2(min(min(cbl.x, cbl.y), min(cbl.z, cbl.w)),
                                          min(min(crl.x, crl.y), min(crl.z, crl.w))));
                hi.yz = max(hi.yz, float2(max(max(cbh.x, cbh.y), max(cbh.z, cbh.w)),
                                          max(max(crh.x, crh.y), max(crh.z, crh.w))));
            }
            total += w.x + w.y + w.z + w.w;
        }
    }
    return clamp(sum / total, lo, hi);
}

// The filter over the stream pixels around `c` (stream pixel i's center
// is i): luma alone, or, with `Full`, chroma's two channels as well.
template <bool Full>
static float3 filtered(texture2d<float> luma, texture2d<float> chroma, sampler smp, float2 c,
                       constant Uniforms &u) {
    // The kernel's stretch: 1 when larger, the scale when smaller (no
    // less than a quarter: 16 taps a side at most).
    float2 s = clamp(u.scale, float2(0.25), float2(1.0));
    float2 reach = 2.0 / s;
    int2 first = int2(floor(c - reach)) + 1;
    int2 last = int2(ceil(c + reach)) - 1;
    int2 edge = int2(u.size) - 1;
    if (all(first >= 0) && all(last + 1 <= edge)) {
        return gathered<Full>(luma, chroma, smp, c, s, first, last);
    }
    float3 sum = 0.0;
    float total = 0.0;
    float3 lo = 1.0;
    float3 hi = 0.0;
    for (int j = first.y; j <= last.y; j++) {
        float dy = (float(j) - c.y) * s.y;
        float wy = weight(dy);
        uint y = uint(clamp(j, 0, edge.y));
        for (int i = first.x; i <= last.x; i++) {
            float dx = (float(i) - c.x) * s.x;
            float w = weight(dx) * wy;
            uint2 at = uint2(uint(clamp(i, 0, edge.x)), y);
            float3 v = Full ? float3(luma.read(at).r, chroma.read(at).rg)
                            : float3(luma.read(at).r, 0.0, 0.0);
            sum += w * v;
            total += w;
            // The stream pixels under the kernel's positive part: at a
            // larger size, the two each way nearest.
            if (abs(dx) < 1.0 && abs(dy) < 1.0) {
                lo = min(lo, v);
                hi = max(hi, v);
            }
        }
    }
    return clamp(sum / total, lo, hi);
}

// One channel (0 or 1: the plane's first or second) of the 4 by 4 stream
// pixels from `t` (top left, inside the picture), as four 2 by 2 gathers.
static void rows(texture2d<float> plane, sampler s, float2 t, float2 extent, int channel,
                 thread float4 r[4]) {
    for (int b = 0; b < 4; b++) {
        float2 block = t + float2(b & 1, b >> 1) * 2.0;
        // The corner the four pixels share.
        float2 at = (block + 1.0) / extent;
        float4 g = channel == 1 ? plane.gather(s, at, int2(0), component::y)
                                : plane.gather(s, at, int2(0), component::x);
        // A gather's order: (0, 1), (1, 1), (1, 0), (0, 0).
        int col = (b & 1) * 2, row = (b >> 1) * 2;
        r[row][col] = g.w;
        r[row][col + 1] = g.z;
        r[row + 1][col] = g.x;
        r[row + 1][col + 1] = g.y;
    }
}

// The filter for a larger picture, where it reaches exactly the 4 by 4
// stream pixels around `c`, all inside the picture: the same sum as
// `filtered`, each axis's weights worked out once and the pixels read in
// four gathers instead of sixteen reads. Catmull-Rom's weights add up
// to one, so the sum needs no dividing.
static float larger(texture2d<float> plane, sampler s, float2 t, float2 f, float4 wx, float4 wy,
                    int channel) {
    float4 r[4];
    rows(plane, s, t, float2(plane.get_width(), plane.get_height()), channel, r);
    float sum = dot(wy, float4(dot(wx, r[0]), dot(wx, r[1]), dot(wx, r[2]), dot(wx, r[3])));
    // The 2 by 2 nearest; on an axis where this pixel's center is on a
    // stream pixel's, that one alone (the other is a whole pixel away).
    float a = r[1][1];
    float b = f.x > 0.0 ? r[1][2] : a;
    float c = f.y > 0.0 ? r[2][1] : a;
    float d = f.x > 0.0 && f.y > 0.0 ? r[2][2] : a;
    return clamp(sum, min(min(a, b), min(c, d)), max(max(a, b), max(c, d)));
}

fragment float4 pace_sharp(Corner in [[stage_in]],
                           texture2d<float> luma [[texture(0)]],
                           texture2d<float> chroma [[texture(1)]],
                           sampler s [[sampler(0)]],
                           constant Uniforms &u [[buffer(0)]]) {
    // This pixel's center in the stream.
    float2 c = (in.position.xy - u.origin) / u.scale - 0.5;
    float2 t = floor(c) - 1.0;
    float y;
    if (all(u.scale >= 1.0) && all(t >= 0.0) && all(t + 3.0 <= u.size - 1.0)) {
        float2 f = c - floor(c);
        float4 wx = float4(weight(1.0 + f.x), weight(f.x), weight(1.0 - f.x), weight(2.0 - f.x));
        float4 wy = float4(weight(1.0 + f.y), weight(f.y), weight(1.0 - f.y), weight(2.0 - f.y));
        y = larger(luma, s, t, f, wx, wy, 0);
        if (u.full != 0) {
            return rgb(float3(y, larger(chroma, s, t, f, wx, wy, 0),
                              larger(chroma, s, t, f, wx, wy, 1)), u);
        }
    } else if (u.full != 0) {
        return rgb(filtered<true>(luma, chroma, s, c, u), u);
    } else {
        y = filtered<false>(luma, chroma, s, c, u).x;
    }
    // Chroma, at half the size and soft already, bilinear at this
    // pixel's center: the same place in the surface for both planes.
    float2 at = (c + 0.5) / float2(luma.get_width(), luma.get_height());
    return rgb(float3(y, chroma.sample(s, at).rg), u);
}
