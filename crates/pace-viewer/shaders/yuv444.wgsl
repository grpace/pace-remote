// A 4:4:4 picture's planes to RGBA, on the GPU: the Linux viewer's Vulkan
// presenter (shim/present_vk.c) runs it over each picture it shows, into a
// picture SDL's renderer draws like any other. SDL has no 4:4:4 texture.
//
// Compiled to SPIR-V in shim/yuv444_spv.h by scripts/shaders.sh; run that
// after changing this file.

struct Params {
    // Rows of the matrix taking (Y, U, V, 1), each from 0 to 1, to R, G
    // and B: the range and the colors are in it (convert::matrix).
    r: vec4<f32>,
    g: vec4<f32>,
    b: vec4<f32>,
    // 1 when U and V share one two-channel plane (Vulkan's two-plane
    // 4:4:4), bound as `cb`; 0 for three planes.
    paired: u32,
}

var<immediate> params: Params;

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var cb: texture_2d<f32>;
@group(0) @binding(2) var cr: texture_2d<f32>;
@group(0) @binding(3) var picture: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(picture);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let at = vec2<i32>(id.xy);
    let chroma = textureLoad(cb, at, 0);
    var v = chroma.g;
    if params.paired == 0u {
        v = textureLoad(cr, at, 0).r;
    }
    let yuv = vec4<f32>(textureLoad(luma, at, 0).r, chroma.r, v, 1.0);
    let rgb = vec3<f32>(dot(params.r, yuv), dot(params.g, yuv), dot(params.b, yuv));
    textureStore(picture, at, vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
