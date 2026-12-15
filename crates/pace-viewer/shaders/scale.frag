// The sharp scaler in GLSL, for OpenGL: SDL's OpenGL renderers in the
// viewer (shim/scale_gl.c) and the app's tabs on Linux (egui's glow). The
// same filter as shaders/scale.wgsl; docs/architecture.md, "The Picture at
// Another Size", says what it does and why.
//
// No #version line and no main: the caller puts a version first, with TEX
// (texture2D or texture) to match, so one source serves GLSL 1.10, GLSL
// ES 1.00 and their successors, and a main after (pace_viewer::scale::glsl).
// Loops have constant bounds and break, as GLSL ES 1.00 wants.

// The picture's size in stream pixels, and one texel of its texture (the
// texture may be larger than the picture).
uniform vec2 size;
uniform vec2 texel;

// The color of the stream pixel at column x and row y (whole numbers, as
// floats, inside the picture). A caller that keeps the picture otherwise
// defines PICTURE_AT before this file: the app's tabs, whose pictures
// are YUV planes (crates/pace-app/src/screen/picture.rs).
#ifndef PICTURE_AT
uniform sampler2D picture;
#define PICTURE_AT(x, y) TEX(picture, (vec2(x, y) + 0.5) * texel).rgb
#endif

// Catmull-Rom: B = 0, C = 1/2.
float weight(float x) {
    float a = abs(x);
    if (a < 1.0) return (1.5 * a - 2.5) * a * a + 1.0;
    if (a < 2.0) return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    return 0.0;
}

// The picture's color at `p`, a pixel's center within the picture as it is
// shown, `shown` pixels, from its top left.
vec3 sharp(vec2 p, vec2 shown) {
    vec2 k = shown / size;
    vec2 s = clamp(k, 0.25, 1.0);
    vec2 c = p / k - 0.5;
    vec2 reach = 2.0 / s;
    vec2 first = floor(c - reach) + 1.0;
    vec2 count = ceil(c + reach) - first;
    vec3 sum = vec3(0.0);
    float total = 0.0;
    vec3 lo = vec3(1.0);
    vec3 hi = vec3(0.0);
    for (int j = 0; j < 16; j++) {
        if (float(j) >= count.y) break;
        float ty = first.y + float(j);
        float dy = (ty - c.y) * s.y;
        float wy = weight(dy);
        float y = clamp(ty, 0.0, size.y - 1.0);
        for (int i = 0; i < 16; i++) {
            if (float(i) >= count.x) break;
            float tx = first.x + float(i);
            float dx = (tx - c.x) * s.x;
            float w = weight(dx) * wy;
            vec3 here = PICTURE_AT(clamp(tx, 0.0, size.x - 1.0), y);
            sum += w * here;
            total += w;
            if (abs(dx) < 1.0 && abs(dy) < 1.0) {
                lo = min(lo, here);
                hi = max(hi, here);
            }
        }
    }
    return clamp(sum / total, lo, hi);
}
