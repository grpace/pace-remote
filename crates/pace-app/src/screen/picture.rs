//! A tab's picture on the GPU. Each picture's planes go up as the decoder
//! left them, Y and then the color, and a shader of the app's own turns
//! them into RGB as it draws them: one to one, through the sharp scaler
//! at another size than the stream's (smaller to fit, zoomed in, or a
//! stream the host reduced, at full size; docs/architecture.md, "The
//! Picture at Another Size"), or with the GPU's bilinear filtering where
//! that filter would cost too much (`PACE_SCALER=linear`, or a GPU that
//! draws on the CPU). The rounded corners and the tint are the shader's
//! too, as egui would have drawn them.
//!
//! That leaves the processor one copy of the planes a picture, a third of
//! the bytes RGBA would take at 4:2:0, and no conversion. Where the GPU
//! cannot take a picture this way (OpenGL older than 3.1, or a shader that
//! would not build), each picture is converted to RGBA on the window's
//! thread and egui draws it ([`failed`]).
//!
//! OpenGL on Linux (egui's glow), with the scaler of
//! `pace_viewer::scale::glsl_with`; wgpu elsewhere (`picture.wgsl`).

use eframe::egui::{self, Color32, CornerRadius, Rect};
use pace_viewer::decode::{self, ColorInfo, Layout};
use std::sync::atomic::{AtomicU8, Ordering};

/// A decoded picture's planes, off the decoder, as the GPU takes them:
/// each plane's rows one after another, with no padding between them.
pub struct Planes {
    pub size: [usize; 2],
    pub layout: Layout,
    pub color: ColorInfo,
    data: [Vec<u8>; 3],
    /// Counts the session's pictures, so each goes up once.
    pub serial: u64,
}

/// Plane `i` of a picture of `size` pixels laid out as `layout`: its size
/// in texels and the bytes of one texel. `None` for a plane the layout
/// does not have.
fn plane(layout: Layout, size: [usize; 2], i: usize) -> Option<([usize; 2], usize)> {
    let [w, h] = size;
    let half = [w.div_ceil(2), h.div_ceil(2)];
    Some(match (layout, i) {
        (Layout::Vuyx, 0) => ([w, h], 4),
        (Layout::Vuyx, _) => return None,
        (_, 0) => ([w, h], 1),
        (Layout::I420, 1 | 2) => (half, 1),
        (Layout::Nv12, 1) => (half, 2),
        (Layout::Yuv444, 1 | 2) => ([w, h], 1),
        (Layout::Nv24, 1) => ([w, h], 2),
        _ => return None,
    })
}

/// The layout as the shaders number it.
fn layout_number(layout: Layout) -> u32 {
    match layout {
        Layout::I420 => 0,
        Layout::Nv12 => 1,
        Layout::Yuv444 => 2,
        Layout::Nv24 => 3,
        Layout::Vuyx => 4,
    }
}

impl Planes {
    pub fn new() -> Self {
        Self {
            size: [0, 0],
            layout: Layout::I420,
            color: ColorInfo::default(),
            data: Default::default(),
            serial: 0,
        }
    }

    /// Copies `picture`'s planes in, without the decoder's row padding.
    pub fn fill(&mut self, picture: &decode::Picture<'_>, serial: u64) {
        self.size = [picture.width, picture.height];
        self.layout = picture.layout;
        self.color = picture.color;
        self.serial = serial;
        for (i, data) in self.data.iter_mut().enumerate() {
            match plane(self.layout, self.size, i) {
                Some(([w, h], bytes)) => pace_viewer::pipeline::copy_plane(
                    data,
                    picture.planes[i],
                    picture.strides[i],
                    w * bytes,
                    h,
                ),
                None => data.clear(),
            }
        }
    }

    /// Plane `i` and its size in texels and the bytes of one texel.
    fn plane(&self, i: usize) -> Option<(&[u8], [usize; 2], usize)> {
        let (size, bytes) = plane(self.layout, self.size, i)?;
        Some((&self.data[i], size, bytes))
    }

    /// The picture as RGBA, for where the GPU cannot take its planes.
    pub fn to_rgba(&self, out: &mut [u8]) {
        let strides = std::array::from_fn(|i| self.plane(i).map_or(0, |(_, [w, _], b)| w * b));
        let picture = decode::Picture {
            width: self.size[0],
            height: self.size[1],
            layout: self.layout,
            planes: [&self.data[0], &self.data[1], &self.data[2]],
            strides,
            color: self.color,
            decode_us: 0,
            download_us: 0,
            gpu: None,
        };
        pace_viewer::convert::to_rgba(&picture, out);
    }
}

/// How a picture is drawn over its rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    /// One stream pixel on one screen pixel.
    Exact,
    /// The GPU's bilinear filtering.
    Linear,
    /// The sharp scaler.
    Sharp,
}

impl Filter {
    /// How a picture of `size` stream pixels drawn over `rect` at `ppp`
    /// pixels a point is filtered: not at all when it lands one to one,
    /// bilinear when `prefer_bilinear` (Games preset) unless
    /// `PACE_SCALER=sharp` forced it, else through the sharp scaler unless
    /// `PACE_SCALER=linear` turns it off.
    pub fn of(size: [usize; 2], rect: Rect, ppp: f32, prefer_bilinear: bool) -> Self {
        use pace_viewer::scale::{Scaler, resampled};
        use std::sync::OnceLock;
        static CHOICE: OnceLock<(Scaler, bool)> = OnceLock::new();
        let &(choice, forced_sharp) = CHOICE.get_or_init(|| {
            (
                Scaler::from_env(),
                std::env::var("PACE_SCALER")
                    .ok()
                    .is_some_and(|v| v.eq_ignore_ascii_case("sharp")),
            )
        });
        if !resampled(
            (size[0], size[1]),
            (rect.width() * ppp, rect.height() * ppp),
        ) {
            Self::Exact
        } else if choice == Scaler::Sharp && (forced_sharp || !prefer_bilinear) {
            Self::Sharp
        } else {
            Self::Linear
        }
    }

    fn number(self) -> u32 {
        match self {
            Self::Exact => 0,
            Self::Linear => 1,
            Self::Sharp => 2,
        }
    }
}

/// What is drawn: the newest picture, where, and how.
pub struct Draw {
    pub planes: std::sync::Arc<Planes>,
    pub rect: Rect,
    /// The corners' radii, in points.
    pub corners: CornerRadius,
    pub tint: Color32,
    pub filter: Filter,
}

impl Draw {
    /// Premultiplied, from 0 to 1.
    fn tint(&self) -> [f32; 4] {
        self.tint.to_array().map(|c| c as f32 / 255.0)
    }

    /// The corners' radii in pixels: top left, top right, bottom left,
    /// bottom right.
    fn corners(&self, ppp: f32) -> [f32; 4] {
        let c = self.corners;
        [c.nw, c.ne, c.sw, c.se].map(|r| f32::from(r) * ppp)
    }

    /// The whole rectangle in pixels from the window's top left: left,
    /// top, width, height. Whole pixels, as `place` put it.
    fn pixels(&self, ppp: f32) -> [f32; 4] {
        let r = self.rect;
        let (left, top) = ((r.min.x * ppp).round(), (r.min.y * ppp).round());
        [
            left,
            top,
            (r.max.x * ppp).round() - left,
            (r.max.y * ppp).round() - top,
        ]
    }
}

/// Whether the GPU takes pictures this way: not yet known, yes, or no.
static WORKS: AtomicU8 = AtomicU8::new(UNKNOWN);
const UNKNOWN: u8 = 0;
const YES: u8 = 1;
const NO: u8 = 2;

/// The GPU could not take a picture's planes (`Screen` then converts each
/// to RGBA for egui).
pub fn failed() -> bool {
    WORKS.load(Ordering::Relaxed) == NO
}

fn found(works: bool, why: &str) {
    let now = if works { YES } else { NO };
    if WORKS.swap(now, Ordering::Relaxed) != now {
        if works {
            tracing::info!("tabs draw their pictures on the GPU: {why}");
        } else {
            tracing::warn!(
                "tabs convert their pictures on the processor, as the GPU can't take their planes: {why}"
            );
        }
    }
}

/// A screen's picture as the GPU holds it: made as it is first drawn, let
/// go with the screen.
#[derive(Default, Clone)]
pub struct Gpu(std::sync::Arc<std::sync::Mutex<Held>>);

#[cfg(target_os = "linux")]
pub use gl::{Held, paint, sweep};

#[cfg(target_os = "linux")]
mod gl {
    use super::*;
    use eframe::egui_glow;
    use eframe::glow::{self, HasContext};
    use pace_network::lock::Locked;
    use std::sync::{Arc, Mutex, Weak};

    /// The program, for the context it was made on; `None` inside when it
    /// could not be made, and egui draws from then on.
    static PROGRAM: Mutex<Option<(Weak<glow::Context>, Option<Program>)>> = Mutex::new(None);

    /// Textures of screens that closed, deleted at the next drawing on
    /// their context (`sweep`).
    static DOOMED: Mutex<Vec<(Weak<glow::Context>, glow::Texture)>> = Mutex::new(Vec::new());

    struct Program {
        program: glow::Program,
        vao: glow::VertexArray,
        /// OpenGL draws on the processor here: no sharp scaler, whose
        /// sixteen reads a pixel would cost too much.
        slow: bool,
        planes: [Option<glow::UniformLocation>; 3],
        planes_as: Option<glow::UniformLocation>,
        drawn_as: Option<glow::UniformLocation>,
        size: Option<glow::UniformLocation>,
        to_rgb: [Option<glow::UniformLocation>; 3],
        rect: Option<glow::UniformLocation>,
        tint: Option<glow::UniformLocation>,
        corners: Option<glow::UniformLocation>,
    }

    /// What the scaler reads a pixel with (`PICTURE_AT`): the planes'
    /// samples, made RGB.
    const HEAD: &str = "uniform sampler2D plane0;\n\
uniform sampler2D plane1;\n\
uniform sampler2D plane2;\n\
// How the samples are kept: 0 I420, 1 NV12, 2 three whole planes, 3 NV24,\n\
// 4 VUYX in one plane.\n\
uniform int planes_as;\n\
// Rows taking (Y, U, V, 1) to R, G and B (pace_viewer::convert::matrix).\n\
uniform vec4 to_r;\n\
uniform vec4 to_g;\n\
uniform vec4 to_b;\n\
vec3 rgb_of(vec3 yuv) {\n\
    vec4 s = vec4(yuv, 1.0);\n\
    return clamp(vec3(dot(to_r, s), dot(to_g, s), dot(to_b, s)), 0.0, 1.0);\n\
}\n\
vec3 yuv_at(ivec2 at) {\n\
    if (planes_as == 4) return texelFetch(plane0, at, 0).bgr;\n\
    ivec2 c = planes_as <= 1 ? at / 2 : at;\n\
    float y = texelFetch(plane0, at, 0).r;\n\
    if (planes_as == 1 || planes_as == 3) return vec3(y, texelFetch(plane1, c, 0).rg);\n\
    return vec3(y, texelFetch(plane1, c, 0).r, texelFetch(plane2, c, 0).r);\n\
}\n\
#define PICTURE_AT(x, y) rgb_of(yuv_at(ivec2(int(x), int(y))))\n";

    /// Covers the rounded rectangle and tints, premultiplied: one to one,
    /// bilinear or through the sharp scaler (luma-only Catmull-Rom + single
    /// bilinear chroma lookup for 4:2:0; YUV-space Catmull-Rom + single
    /// matrix conversion for 4:4:4).
    const MAIN: &str = "uniform vec4 rect;\n\
uniform vec4 tint;\n\
uniform vec4 corners;\n\
// 0 one to one, 1 bilinear, 2 the sharp scaler.\n\
uniform int drawn_as;\n\
vec3 bilinear(vec2 uv) {\n\
    vec4 y = TEX(plane0, uv);\n\
    if (planes_as == 4) return rgb_of(y.bgr);\n\
    vec4 u = TEX(plane1, uv);\n\
    if (planes_as == 1 || planes_as == 3) return rgb_of(vec3(y.r, u.rg));\n\
    return rgb_of(vec3(y.r, u.r, TEX(plane2, uv).r));\n\
}\n\
vec3 sharp_yuv(vec2 p, vec2 shown) {\n\
    vec2 k = shown / size;\n\
    vec2 s = clamp(k, 0.25, 1.0);\n\
    vec2 c = p / k - 0.5;\n\
    vec2 reach = 2.0 / s;\n\
    vec2 first = floor(c - reach) + 1.0;\n\
    vec2 count = ceil(c + reach) - first;\n\
    ivec2 edge = ivec2(size) - 1;\n\
    if (planes_as <= 1) {\n\
        float sum = 0.0;\n\
        float total = 0.0;\n\
        float lo = 1.0;\n\
        float hi = 0.0;\n\
        for (int j = 0; j < 16; j++) {\n\
            if (float(j) >= count.y) break;\n\
            float ty = first.y + float(j);\n\
            float dy = (ty - c.y) * s.y;\n\
            float wy = weight(dy);\n\
            int y = clamp(int(ty), 0, edge.y);\n\
            for (int i = 0; i < 16; i++) {\n\
                if (float(i) >= count.x) break;\n\
                float tx = first.x + float(i);\n\
                float dx = (tx - c.x) * s.x;\n\
                float w = weight(dx) * wy;\n\
                float v = texelFetch(plane0, ivec2(clamp(int(tx), 0, edge.x), y), 0).r;\n\
                sum += w * v;\n\
                total += w;\n\
                if (abs(dx) < 1.0 && abs(dy) < 1.0) {\n\
                    lo = min(lo, v);\n\
                    hi = max(hi, v);\n\
                }\n\
            }\n\
        }\n\
        float luma = clamp(sum / total, lo, hi);\n\
        vec2 uv = p / shown;\n\
        if (planes_as == 1) return rgb_of(vec3(luma, TEX(plane1, uv).rg));\n\
        return rgb_of(vec3(luma, TEX(plane1, uv).r, TEX(plane2, uv).r));\n\
    }\n\
    vec3 sum = vec3(0.0);\n\
    float total = 0.0;\n\
    vec3 lo = vec3(1.0);\n\
    vec3 hi = vec3(0.0);\n\
    for (int j = 0; j < 16; j++) {\n\
        if (float(j) >= count.y) break;\n\
        float ty = first.y + float(j);\n\
        float dy = (ty - c.y) * s.y;\n\
        float wy = weight(dy);\n\
        int y = clamp(int(ty), 0, edge.y);\n\
        for (int i = 0; i < 16; i++) {\n\
            if (float(i) >= count.x) break;\n\
            float tx = first.x + float(i);\n\
            float dx = (tx - c.x) * s.x;\n\
            float w = weight(dx) * wy;\n\
            vec3 here = yuv_at(ivec2(clamp(int(tx), 0, edge.x), y));\n\
            sum += w * here;\n\
            total += w;\n\
            if (abs(dx) < 1.0 && abs(dy) < 1.0) {\n\
                lo = min(lo, here);\n\
                hi = max(hi, here);\n\
            }\n\
        }\n\
    }\n\
    return rgb_of(clamp(sum / total, lo, hi));\n\
}\n\
void main() {\n\
    vec2 p = vec2(gl_FragCoord.x - rect.x, rect.y - gl_FragCoord.y);\n\
    vec3 rgb;\n\
    if (drawn_as == 2) {\n\
        rgb = sharp_yuv(p, rect.zw);\n\
    } else if (drawn_as == 1) {\n\
        rgb = bilinear(p / rect.zw);\n\
    } else {\n\
        vec2 at = clamp(floor(p * size / rect.zw), vec2(0.0), size - 1.0);\n\
        rgb = PICTURE_AT(at.x, at.y);\n\
    }\n\
    float cover = 1.0;\n\
    if (dot(corners, vec4(1.0)) > 0.0) {\n\
        vec2 mid = rect.zw * 0.5;\n\
        vec2 side = p.y < mid.y ? corners.xy : corners.zw;\n\
        float radius = p.x < mid.x ? side.x : side.y;\n\
        vec2 q = abs(p - mid) - (mid - radius);\n\
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;\n\
        cover = clamp(0.5 - d, 0.0, 1.0);\n\
    }\n\
    OUT = vec4(rgb * tint.rgb, tint.a) * cover;\n\
}\n";

    /// Makes the program on `gl`, egui's context.
    ///
    /// # Safety
    /// `gl` is current on this thread.
    unsafe fn make(gl: &glow::Context) -> Result<Program, String> {
        let version = egui_glow::ShaderVersion::get(gl);
        let es = matches!(
            version,
            egui_glow::ShaderVersion::Es100 | egui_glow::ShaderVersion::Es300
        );
        // One- and two-channel textures and `texelFetch` are OpenGL 3's
        // and OpenGL ES 3's.
        if !version.is_new_shader_interface() {
            return Err(format!("its OpenGL is older than 3.1 ({version:?})"));
        }
        // SAFETY: as below.
        let gpu = unsafe { gl.get_parameter_string(glow::RENDERER) };
        let slow = pace_viewer::scale::too_slow_on(&gpu);
        let (vertex, fragment) = pace_viewer::scale::glsl_with(es, true, HEAD, MAIN);
        // SAFETY: the caller's context is current; every object made here
        // is the program's, or deleted here.
        unsafe {
            let program = gl.create_program()?;
            let mut shaders = Vec::new();
            for (kind, source) in [
                (glow::VERTEX_SHADER, vertex),
                (glow::FRAGMENT_SHADER, fragment),
            ] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, &source);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) {
                    let log = gl.get_shader_info_log(shader);
                    gl.delete_shader(shader);
                    gl.delete_program(program);
                    return Err(format!("the picture's shader would not compile: {log}"));
                }
                gl.attach_shader(program, shader);
                shaders.push(shader);
            }
            gl.link_program(program);
            for shader in shaders {
                gl.detach_shader(program, shader);
                gl.delete_shader(shader);
            }
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(format!("the picture's shaders would not link: {log}"));
            }
            let at = |name| gl.get_uniform_location(program, name);
            Ok(Program {
                program,
                vao: gl.create_vertex_array()?,
                slow,
                planes: [at("plane0"), at("plane1"), at("plane2")],
                planes_as: at("planes_as"),
                drawn_as: at("drawn_as"),
                size: at("size"),
                to_rgb: [at("to_r"), at("to_g"), at("to_b")],
                rect: at("rect"),
                tint: at("tint"),
                corners: at("corners"),
            })
        }
    }

    /// Two sets of plane textures taking turns so an upload never stalls on
    /// the GPU still reading the last picture.
    const SLOTS: usize = 2;

    /// A screen's textures, one a plane per slot, and which picture they hold.
    #[derive(Default)]
    pub struct Held {
        gl: Weak<glow::Context>,
        slots: [Vec<glow::Texture>; SLOTS],
        shown: usize,
        next: usize,
        made: Option<(Layout, [usize; 2])>,
        serial: u64,
    }

    impl Drop for Held {
        fn drop(&mut self) {
            let mut doomed = DOOMED.locked();
            for slot in &mut self.slots {
                for texture in slot.drain(..) {
                    doomed.push((self.gl.clone(), texture));
                }
            }
        }
    }

    /// The internal format and the format of a plane with `bytes` a texel.
    fn formats(bytes: usize) -> (u32, u32) {
        match bytes {
            1 => (glow::R8, glow::RED),
            2 => (glow::RG8, glow::RG),
            _ => (glow::RGBA8, glow::RGBA),
        }
    }

    /// Puts `planes` into `held`'s next texture slot, made anew for another
    /// size or layout.
    ///
    /// # Safety
    /// `gl` is current on this thread, and is `held`'s context.
    unsafe fn upload(gl: &Arc<glow::Context>, held: &mut Held, planes: &Planes) {
        // SAFETY: the caller's context is current; the textures made here
        // are `held`'s, deleted when it is dropped (`sweep`).
        unsafe {
            if held.made != Some((planes.layout, planes.size)) {
                for slot in &mut held.slots {
                    for texture in slot.drain(..) {
                        gl.delete_texture(texture);
                    }
                    for i in 0..3 {
                        let Some((_, [w, h], bytes)) = planes.plane(i) else {
                            break;
                        };
                        let Ok(texture) = gl.create_texture() else {
                            break;
                        };
                        let (internal, format) = formats(bytes);
                        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                        for (what, how) in [
                            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                        ] {
                            gl.tex_parameter_i32(glow::TEXTURE_2D, what, how as i32);
                        }
                        gl.tex_image_2d(
                            glow::TEXTURE_2D,
                            0,
                            internal as i32,
                            w as i32,
                            h as i32,
                            0,
                            format,
                            glow::UNSIGNED_BYTE,
                            glow::PixelUnpackData::Slice(None),
                        );
                        slot.push(texture);
                    }
                }
                held.shown = 0;
                held.next = 0;
                held.made = Some((planes.layout, planes.size));
                held.gl = Arc::downgrade(gl);
            }
            let slot = held.next;
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            for (i, texture) in held.slots[slot].iter().enumerate() {
                let Some((data, [w, h], bytes)) = planes.plane(i) else {
                    break;
                };
                gl.bind_texture(glow::TEXTURE_2D, Some(*texture));
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    w as i32,
                    h as i32,
                    formats(bytes).1,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(data)),
                );
            }
            held.shown = slot;
            held.next = (slot + 1) % SLOTS;
            held.serial = planes.serial;
        }
    }

    /// Deletes the textures of screens that closed, on `gl`; those of a
    /// context that is gone went with it.
    ///
    /// # Safety
    /// `gl` is current on this thread.
    unsafe fn delete_doomed(gl: &Arc<glow::Context>) {
        let doomed = std::mem::take(&mut *DOOMED.locked());
        for (theirs, texture) in doomed {
            if theirs.upgrade().is_some_and(|c| Arc::ptr_eq(&c, gl)) {
                // SAFETY: the caller's context is current, and the texture
                // is one of its own that nothing draws any more.
                unsafe { gl.delete_texture(texture) };
            }
        }
    }

    /// Lets go of the textures of screens that closed, when there are any:
    /// a drawing of nothing, on the window's context. Called every frame.
    pub fn sweep(ctx: &egui::Context) {
        if DOOMED.locked().is_empty() {
            return;
        }
        let callback = egui_glow::CallbackFn::new(|_info, painter| {
            // SAFETY: egui calls this on its context's thread, with the
            // context current.
            unsafe { delete_doomed(painter.gl()) };
        });
        ctx.layer_painter(egui::LayerId::background())
            .add(egui::PaintCallback {
                rect: Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0)),
                callback: Arc::new(callback),
            });
    }

    /// Adds `draw` to `painter`. Returns false, and adds nothing, when the
    /// GPU can't take pictures this way: the caller draws it with egui.
    pub fn paint(painter: &egui::Painter, ppp: f32, gpu: &Gpu, draw: Draw) -> bool {
        if failed() {
            return false;
        }
        let tint = draw.tint();
        let corners = draw.corners(ppp);
        let held = gpu.0.clone();
        let ctx = painter.ctx().clone();
        let rect = draw.rect;
        let callback = egui_glow::CallbackFn::new(move |info, egui_painter| {
            let gl = egui_painter.gl();
            let mut made = PROGRAM.locked();
            // A context of its own each time the window is made again.
            if made
                .as_ref()
                .is_none_or(|(theirs, _)| !theirs.upgrade().is_some_and(|c| Arc::ptr_eq(&c, gl)))
            {
                // SAFETY: egui calls this on its context's thread, with
                // the context current.
                let program = match unsafe { make(gl) } {
                    Ok(program) => {
                        found(
                            true,
                            &format!(
                                "planes, through a shader{}",
                                if program.slow {
                                    "; bilinear at another size, as OpenGL draws on the processor here"
                                } else {
                                    ""
                                }
                            ),
                        );
                        Some(program)
                    }
                    Err(e) => {
                        found(false, &e);
                        // The picture that was not drawn, by egui now.
                        ctx.request_repaint();
                        None
                    }
                };
                *made = Some((Arc::downgrade(gl), program));
            }
            let Some((_, Some(program))) = made.as_ref() else {
                return;
            };
            let mut held = held.locked();
            // SAFETY: as above. egui set the viewport to the picture's
            // rectangle and the scissor to its clip, and puts back its own
            // state after this; the vertex array bound here is unbound,
            // and the active texture unit put back to the first.
            unsafe {
                delete_doomed(gl);
                let ours = held.gl.upgrade().is_some_and(|c| Arc::ptr_eq(&c, gl));
                if !ours {
                    // Made on a context that is gone: they went with it.
                    for slot in &mut held.slots {
                        slot.clear();
                    }
                    held.made = None;
                }
                if !ours || held.serial != draw.planes.serial {
                    upload(gl, &mut held, &draw.planes);
                }
                let textures = &held.slots[held.shown];
                if textures.is_empty() {
                    return;
                }
                let filter = match draw.filter {
                    Filter::Sharp if program.slow => Filter::Linear,
                    f => f,
                };
                // Where the whole picture is, in pixels from the bottom
                // left: egui's viewport is only the part on the window.
                let [left, top, width, height] = draw.pixels(info.pixels_per_point);
                let from_bottom_of_top = info.screen_size_px[1] as f32 - top;
                let size = draw.planes.size;
                let rows = pace_viewer::convert::matrix(draw.planes.color);
                gl.use_program(Some(program.program));
                for (i, location) in program.planes.iter().enumerate() {
                    // A plane the layout lacks reads the first: never used.
                    let texture = textures.get(i).unwrap_or(&textures[0]);
                    gl.active_texture(glow::TEXTURE0 + i as u32);
                    gl.bind_texture(glow::TEXTURE_2D, Some(*texture));
                    gl.uniform_1_i32(location.as_ref(), i as i32);
                }
                gl.active_texture(glow::TEXTURE0);
                gl.uniform_1_i32(
                    program.planes_as.as_ref(),
                    layout_number(draw.planes.layout) as i32,
                );
                gl.uniform_1_i32(program.drawn_as.as_ref(), filter.number() as i32);
                gl.uniform_2_f32(program.size.as_ref(), size[0] as f32, size[1] as f32);
                for (location, row) in program.to_rgb.iter().zip(rows.as_chunks::<4>().0) {
                    gl.uniform_4_f32_slice(location.as_ref(), row);
                }
                gl.uniform_4_f32(
                    program.rect.as_ref(),
                    left,
                    from_bottom_of_top,
                    width,
                    height,
                );
                gl.uniform_4_f32_slice(program.tint.as_ref(), &tint);
                gl.uniform_4_f32_slice(program.corners.as_ref(), &corners);
                gl.enable(glow::BLEND);
                gl.blend_equation(glow::FUNC_ADD);
                gl.blend_func_separate(
                    glow::ONE,
                    glow::ONE_MINUS_SRC_ALPHA,
                    glow::ONE_MINUS_DST_ALPHA,
                    glow::ONE,
                );
                gl.bind_vertex_array(Some(program.vao));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                gl.bind_vertex_array(None);
            }
        });
        painter.add(egui::PaintCallback {
            rect,
            callback: Arc::new(callback),
        });
        true
    }
}

#[cfg(not(target_os = "linux"))]
pub use wgpu_way::{Held, install, paint, sweep};

#[cfg(not(target_os = "linux"))]
mod wgpu_way {
    use super::*;
    use eframe::egui_wgpu::{self, wgpu};
    use pace_network::lock::Locked;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, OnceLock};

    /// egui's wgpu device and renderer.
    static RENDER: OnceLock<egui_wgpu::RenderState> = OnceLock::new();
    /// wgpu draws on the CPU here (Windows' WARP, a software Vulkan or
    /// Metal): a picture at another size is filtered bilinearly, the
    /// cheapest, as the viewer does, unless `PACE_SCALER=sharp`
    /// (`pace_viewer::scale::forced`).
    static SLOW: AtomicBool = AtomicBool::new(false);

    /// Keeps egui's wgpu state, at the app's start.
    pub fn install(cc: &eframe::CreationContext<'_>) {
        let Some(render) = cc.wgpu_render_state.clone() else {
            found(false, "eframe made no wgpu renderer");
            return;
        };
        let adapter = render.adapter.get_info();
        if (adapter.device_type == wgpu::DeviceType::Cpu && !pace_viewer::scale::forced())
            || pace_viewer::scale::too_slow_on(&adapter.name)
        {
            tracing::info!(
                "tabs at another size are filtered bilinearly: wgpu draws on the CPU here ({})",
                adapter.name
            );
            SLOW.store(true, Ordering::Relaxed);
        }
        let _ = RENDER.set(render);
    }

    /// Nothing to sweep: wgpu lets go of a closed screen's textures itself.
    pub fn sweep(_ctx: &egui::Context) {}

    /// The pipeline and what it binds, made at the first picture.
    struct Shared {
        pipeline: wgpu::RenderPipeline,
        layout: wgpu::BindGroupLayout,
        bilinear: wgpu::Sampler,
    }

    /// Two sets of textures taking turns so an upload does not stall on the
    /// GPU still reading the prior frame.
    const SLOTS: usize = 2;

    #[derive(Default)]
    struct Slot {
        textures: Vec<wgpu::Texture>,
        group: Option<wgpu::BindGroup>,
    }

    /// A screen's textures, one a plane per slot, which picture they hold,
    /// and what binds them for its drawing.
    #[derive(Default)]
    pub struct Held {
        slots: [Slot; SLOTS],
        shown: usize,
        next: usize,
        made: Option<(Layout, [usize; 2])>,
        serial: u64,
        params: Option<wgpu::Buffer>,
    }

    /// `picture.wgsl`'s `Params`, in bytes.
    const PARAMS: usize = 112;

    struct Callback {
        held: Arc<std::sync::Mutex<Held>>,
        planes: Arc<Planes>,
        format: wgpu::TextureFormat,
        params: [u8; PARAMS],
    }

    fn shared(device: &wgpu::Device, format: wgpu::TextureFormat) -> Shared {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tab picture"),
            source: wgpu::ShaderSource::Wgsl(include_str!("picture.wgsl").into()),
        });
        let plane = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tab picture"),
            entries: &[
                plane(0),
                plane(1),
                plane(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tab picture"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tab picture"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let bilinear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tab picture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Shared {
            pipeline,
            layout,
            bilinear,
        }
    }

    /// The texture format of a plane with `bytes` a texel.
    fn format(bytes: usize) -> wgpu::TextureFormat {
        match bytes {
            1 => wgpu::TextureFormat::R8Unorm,
            2 => wgpu::TextureFormat::Rg8Unorm,
            _ => wgpu::TextureFormat::Rgba8Unorm,
        }
    }

    impl Callback {
        /// Puts the planes into the screen's textures, made anew (with
        /// what binds them) for another size or layout.
        fn upload(
            &self,
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            shared: &Shared,
            held: &mut Held,
        ) {
            let planes = &self.planes;
            if held.made != Some((planes.layout, planes.size)) || held.slots[0].group.is_none() {
                let params = held.params.get_or_insert_with(|| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("tab picture"),
                        size: PARAMS as u64,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                });
                for slot in &mut held.slots {
                    slot.textures = (0..3)
                        .map_while(|i| planes.plane(i))
                        .map(|(_, [w, h], bytes)| {
                            device.create_texture(&wgpu::TextureDescriptor {
                                label: Some("tab picture"),
                                size: wgpu::Extent3d {
                                    width: w as u32,
                                    height: h as u32,
                                    depth_or_array_layers: 1,
                                },
                                mip_level_count: 1,
                                sample_count: 1,
                                dimension: wgpu::TextureDimension::D2,
                                format: format(bytes),
                                usage: wgpu::TextureUsages::TEXTURE_BINDING
                                    | wgpu::TextureUsages::COPY_DST,
                                view_formats: &[],
                            })
                        })
                        .collect();
                    let views: Vec<wgpu::TextureView> = slot
                        .textures
                        .iter()
                        .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()))
                        .collect();
                    // A plane the layout lacks reads the first: never used.
                    let view = |i: usize| views.get(i).unwrap_or(&views[0]);
                    slot.group = (!views.is_empty()).then(|| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("tab picture"),
                            layout: &shared.layout,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::TextureView(view(0)),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(view(1)),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: wgpu::BindingResource::TextureView(view(2)),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 3,
                                    resource: wgpu::BindingResource::Sampler(&shared.bilinear),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 4,
                                    resource: params.as_entire_binding(),
                                },
                            ],
                        })
                    });
                }
                held.shown = 0;
                held.next = 0;
                held.made = Some((planes.layout, planes.size));
            }
            let idx = held.next;
            for (i, texture) in held.slots[idx].textures.iter().enumerate() {
                let Some((data, [w, h], bytes)) = planes.plane(i) else {
                    break;
                };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    data,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some((w * bytes) as u32),
                        rows_per_image: Some(h as u32),
                    },
                    wgpu::Extent3d {
                        width: w as u32,
                        height: h as u32,
                        depth_or_array_layers: 1,
                    },
                );
            }
            held.shown = idx;
            held.next = (idx + 1) % SLOTS;
            held.serial = planes.serial;
        }
    }

    impl egui_wgpu::CallbackTrait for Callback {
        fn prepare(
            &self,
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            _screen: &egui_wgpu::ScreenDescriptor,
            _encoder: &mut wgpu::CommandEncoder,
            callback_resources: &mut egui_wgpu::CallbackResources,
        ) -> Vec<wgpu::CommandBuffer> {
            let shared = callback_resources
                .entry::<Shared>()
                .or_insert_with(|| shared(device, self.format));
            let mut held = self.held.locked();
            if held.serial != self.planes.serial || held.slots[held.shown].group.is_none() {
                self.upload(device, queue, shared, &mut held);
            }
            if let Some(params) = &held.params {
                queue.write_buffer(params, 0, &self.params);
            }
            Vec::new()
        }

        fn paint(
            &self,
            _info: egui::PaintCallbackInfo,
            pass: &mut wgpu::RenderPass<'static>,
            callback_resources: &egui_wgpu::CallbackResources,
        ) {
            let Some(shared) = callback_resources.get::<Shared>() else {
                return;
            };
            let held = self.held.locked();
            let Some(group) = &held.slots[held.shown].group else {
                return;
            };
            pass.set_pipeline(&shared.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    /// Adds `draw` to `painter`. Returns false, and adds nothing, when the
    /// GPU can't take pictures this way: the caller draws it with egui.
    pub fn paint(painter: &egui::Painter, ppp: f32, gpu: &Gpu, draw: Draw) -> bool {
        if failed() {
            return false;
        }
        let Some(render) = RENDER.get() else {
            found(false, "eframe made no wgpu renderer");
            return false;
        };
        found(true, "planes, through a shader");
        let filter = match draw.filter {
            Filter::Sharp if SLOW.load(Ordering::Relaxed) => Filter::Linear,
            f => f,
        };
        let rect = draw.rect;
        let rows = pace_viewer::convert::matrix(draw.planes.color);
        let size = draw.planes.size;
        let mut params = [0u8; PARAMS];
        let mut offset = 0usize;
        let mut push = |word: [u8; 4]| {
            params[offset..offset + 4].copy_from_slice(&word);
            offset += 4;
        };
        push((size[0] as f32).to_ne_bytes());
        push((size[1] as f32).to_ne_bytes());
        push(layout_number(draw.planes.layout).to_ne_bytes());
        push(filter.number().to_ne_bytes());
        for v in draw.corners(ppp) {
            push(v.to_ne_bytes());
        }
        for v in draw.pixels(ppp) {
            push(v.to_ne_bytes());
        }
        for v in draw.tint() {
            push(v.to_ne_bytes());
        }
        for v in rows {
            push(v.to_ne_bytes());
        }
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Callback {
                held: gpu.0.clone(),
                planes: draw.planes,
                format: render.target_format,
                params,
            },
        ));
        true
    }
}
