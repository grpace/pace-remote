//! How a picture shown at another size than the stream's is resampled.
//!
//! At one stream pixel on one screen pixel (the default, rule 5 in
//! docs/architecture.md, "Scaling and Display Density") nothing is
//! resampled, whichever is chosen. When the window, the tab or a zoom
//! shows it larger or smaller, `Sharp` draws it through the viewer's own
//! filter (docs/architecture.md, "The Picture at Another Size"), and
//! `Linear` through the GPU's bilinear filtering, as every viewer did
//! before.

/// The filter for a picture at another size (`--scaler`, or
/// `PACE_SCALER` for the app).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Scaler {
    /// Catmull-Rom, widened by the scale when smaller, held between the
    /// nearest stream pixels so text gets no halo.
    #[default]
    Sharp,
    /// The GPU's bilinear filtering.
    Linear,
}

impl Scaler {
    /// `PACE_SCALER` (`sharp` or `linear`), else the default: how the app,
    /// which has no command line for it, is told.
    pub fn from_env() -> Self {
        match std::env::var("PACE_SCALER").as_deref() {
            Ok("linear") => Self::Linear,
            _ => Self::Sharp,
        }
    }
}

/// Whether `PACE_SCALER=sharp` asks for the sharp scaler even where the
/// GPU's work is done by the CPU (the viewer's `--scaler sharp` does the
/// same), which otherwise keeps bilinear filtering, the cheapest filter a
/// picture at another size can have there: the scaler's sixteen reads a
/// pixel cost a software rasterizer about 15 ms a frame at 1920x1080.
pub fn forced() -> bool {
    std::env::var("PACE_SCALER").as_deref() == Ok("sharp")
}

/// Whether the sharp scaler is left off for a GPU driver of this name (an
/// OpenGL `GL_RENDERER`, a wgpu adapter's): one that draws on the CPU
/// (Mesa's llvmpipe and softpipe, SwiftShader, Windows' own), unless
/// [`forced`].
pub fn too_slow_on(gl_renderer: &str) -> bool {
    let name = gl_renderer.to_ascii_lowercase();
    !forced()
        && [
            "llvmpipe",
            "softpipe",
            "swiftshader",
            "software rasterizer",
            "gdi generic",
        ]
        .iter()
        .any(|cpu| name.contains(cpu))
}

/// Whether a picture of `size` stream pixels drawn over `shown` screen
/// pixels is resampled at all: not when it lands one to one.
pub fn resampled(size: (usize, usize), shown: (f32, f32)) -> bool {
    (shown.0.round() as i64, shown.1.round() as i64) != (size.0 as i64, size.1 as i64)
}

/// The sharp scaler in GLSL (`shaders/scale.frag`): its uniforms and
/// `vec3 sharp(vec2 p, vec2 shown)`, with no `#version` line and no
/// `main`, which [`glsl`] adds.
pub const GLSL_FRAGMENT: &str = include_str!("../shaders/scale.frag");

/// The `main` that draws the picture opaque over `rect` (left, top, width
/// and height, in the framebuffer's pixels from its lower left), writing
/// `OUT`.
pub const GLSL_OPAQUE: &str = "uniform vec4 rect;\n\
void main() {\n\
    OUT = vec4(sharp(vec2(gl_FragCoord.x - rect.x, rect.y - gl_FragCoord.y), rect.zw), 1.0);\n\
}\n";

/// The scaler's two shaders for an OpenGL context, with `main` (which
/// writes `OUT`) for the fragment shader: GLSL 1.10 and ES 1.00, whose
/// vertex shader puts the corners it is given at generic attribute 0
/// (`at`), or, `modern`, GLSL 1.40 and ES 3.00 (core profiles), whose
/// vertex shader makes a strip over the viewport from `gl_VertexID` alone.
pub fn glsl(es: bool, modern: bool, main: &str) -> (String, String) {
    glsl_with(es, modern, "", main)
}

/// [`glsl`], with `head` put before the scaler: where a caller defines
/// `PICTURE_AT(x, y)`, the color of a stream pixel, when its picture is
/// not one RGB texture (the app's tabs draw YUV planes).
pub fn glsl_with(es: bool, modern: bool, head: &str, main: &str) -> (String, String) {
    let version = match (es, modern) {
        (false, false) => "#version 110\n",
        (true, false) => "#version 100\n",
        (false, true) => "#version 140\n",
        (true, true) => "#version 300 es\n",
    };
    let precision = if es {
        "#ifdef GL_FRAGMENT_PRECISION_HIGH\nprecision highp float;\n#else\nprecision mediump float;\n#endif\n"
    } else {
        ""
    };
    let (vertex, out) = if modern {
        (
            "void main() {\n\
                 vec2 c = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;\n\
                 gl_Position = vec4(c, 0.0, 1.0);\n\
             }\n",
            "out vec4 shown_color;\n#define TEX texture\n#define OUT shown_color\n",
        )
    } else {
        (
            "attribute vec2 at;\nvoid main() { gl_Position = vec4(at, 0.0, 1.0); }\n",
            "#define TEX texture2D\n#define OUT gl_FragColor\n",
        )
    };
    (
        format!("{version}{vertex}"),
        format!("{version}{precision}{out}{head}{GLSL_FRAGMENT}{main}"),
    )
}
