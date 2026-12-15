//! A tab's picture drawn through the sharp scaler when it is shown at
//! another size than the stream's (smaller to fit, zoomed in, or a stream
//! the host reduced, at full size): the same filter as the viewer's
//! (docs/architecture.md, "The Picture at Another Size"), on the GPU, with
//! the rounded corners and tint egui would have drawn it with. egui's own
//! drawing filters only bilinearly. At one to one, or with
//! `PACE_SCALER=linear`, egui draws it as before.
//!
//! OpenGL on Linux (egui's glow, `pace_viewer::scale::glsl`), wgpu
//! elsewhere (`sharp.wgsl`).

use eframe::egui::{self, Color32, Rect, TextureId};

/// What is drawn: the picture's texture and size in stream pixels, where,
/// and how.
pub struct Picture {
    pub texture: TextureId,
    pub size: [usize; 2],
    pub rect: Rect,
    /// The corners' radii, in points.
    pub corners: egui::CornerRadius,
    pub tint: Color32,
    /// The tab's, so each tab's drawing keeps its own numbers.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub id: u64,
}

impl Picture {
    fn tint(&self) -> [f32; 4] {
        self.tint.to_array().map(|c| c as f32 / 255.0)
    }

    /// The corners' radii in pixels: top left, top right, bottom left,
    /// bottom right.
    fn corners(&self, ppp: f32) -> [f32; 4] {
        let c = self.corners;
        [c.nw, c.ne, c.sw, c.se].map(|r| f32::from(r) * ppp)
    }
}

/// Whether `picture`, drawn over `rect` at `ppp` pixels a point, is
/// resampled: then it goes through the scaler, unless it is turned off.
pub fn wanted(size: [usize; 2], rect: Rect, ppp: f32) -> bool {
    use std::sync::OnceLock;
    static CHOICE: OnceLock<pace_viewer::scale::Scaler> = OnceLock::new();
    *CHOICE.get_or_init(pace_viewer::scale::Scaler::from_env) == pace_viewer::scale::Scaler::Sharp
        && pace_viewer::scale::resampled(
            (size[0], size[1]),
            (rect.width() * ppp, rect.height() * ppp),
        )
}

#[cfg(target_os = "linux")]
pub use gl::paint;

#[cfg(target_os = "linux")]
mod gl {
    use super::*;
    use eframe::egui_glow;
    use eframe::glow::{self, HasContext};
    use pace_network::lock::Locked;
    use std::sync::Mutex;

    /// The program, made on the first picture that needs it; `None` inside
    /// when it could not be, and egui draws from then on.
    static PROGRAM: Mutex<Option<Option<Program>>> = Mutex::new(None);

    struct Program {
        program: glow::Program,
        /// The core profile's: a strip from `gl_VertexID`, in a vertex
        /// array of its own. Otherwise corners at attribute 0, from `vbo`.
        modern: bool,
        vao: Option<glow::VertexArray>,
        vbo: Option<glow::Buffer>,
        picture: Option<glow::UniformLocation>,
        size: Option<glow::UniformLocation>,
        texel: Option<glow::UniformLocation>,
        rect: Option<glow::UniformLocation>,
        tint: Option<glow::UniformLocation>,
        corners: Option<glow::UniformLocation>,
    }

    /// Covers the rounded rectangle and tints, premultiplied.
    const MAIN: &str = "uniform vec4 rect;\n\
uniform vec4 tint;\n\
uniform vec4 corners;\n\
void main() {\n\
    vec2 p = vec2(gl_FragCoord.x - rect.x, rect.y - gl_FragCoord.y);\n\
    vec3 rgb = sharp(p, rect.zw);\n\
    vec2 mid = rect.zw * 0.5;\n\
    vec2 side = p.y < mid.y ? corners.xy : corners.zw;\n\
    float radius = p.x < mid.x ? side.x : side.y;\n\
    vec2 q = abs(p - mid) - (mid - radius);\n\
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;\n\
    float cover = clamp(0.5 - d, 0.0, 1.0);\n\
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
        let modern = version.is_new_shader_interface();
        // SAFETY: as below.
        let gpu = unsafe { gl.get_parameter_string(glow::RENDERER) };
        if pace_viewer::scale::too_slow_on(&gpu) {
            return Err(format!("OpenGL draws on the CPU here ({gpu})"));
        }
        let (vertex, fragment) = pace_viewer::scale::glsl(es, modern, MAIN);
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
                    return Err(format!("the scaler's shader would not compile: {log}"));
                }
                gl.attach_shader(program, shader);
                shaders.push(shader);
            }
            gl.bind_attrib_location(program, 0, "at");
            gl.link_program(program);
            for shader in shaders {
                gl.detach_shader(program, shader);
                gl.delete_shader(shader);
            }
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(format!("the scaler's shaders would not link: {log}"));
            }
            let (vao, vbo) = if modern {
                (Some(gl.create_vertex_array()?), None)
            } else {
                let vbo = gl.create_buffer()?;
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                let corners: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
                let bytes: Vec<u8> = corners.iter().flat_map(|c| c.to_ne_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
                (None, Some(vbo))
            };
            let at = |name| gl.get_uniform_location(program, name);
            Ok(Program {
                program,
                modern,
                vao,
                vbo,
                picture: at("picture"),
                size: at("size"),
                texel: at("texel"),
                rect: at("rect"),
                tint: at("tint"),
                corners: at("corners"),
            })
        }
    }

    /// Adds `picture` to `painter` through the scaler. Returns false, and
    /// adds nothing, where it cannot be: egui draws it.
    pub fn paint(painter: &egui::Painter, ppp: f32, picture: Picture) -> bool {
        if matches!(*PROGRAM.locked(), Some(None)) {
            return false;
        }
        let tint = picture.tint();
        let corners = picture.corners(ppp);
        let size = picture.size;
        let texture = picture.texture;
        let callback = egui_glow::CallbackFn::new(move |info, egui_painter| {
            let gl = egui_painter.gl();
            let mut made = PROGRAM.locked();
            // SAFETY: egui calls this on its context's thread, with the
            // context current.
            let program = made.get_or_insert_with(|| match unsafe { make(gl) } {
                Ok(program) => {
                    tracing::info!(
                        "a tab's picture at another size is drawn with the sharp scaler"
                    );
                    Some(program)
                }
                Err(e) => {
                    tracing::warn!(
                        "a tab's picture at another size is drawn with bilinear filtering: {e}"
                    );
                    None
                }
            });
            let (Some(program), Some(source)) = (program.as_ref(), egui_painter.texture(texture))
            else {
                return;
            };
            let at = info.viewport_in_pixels();
            // SAFETY: as above. egui set the viewport to the picture's
            // rectangle and the scissor to its clip, and puts back its own
            // state after this; the vertex array and buffer bound here
            // are unbound.
            unsafe {
                gl.use_program(Some(program.program));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(source));
                gl.uniform_1_i32(program.picture.as_ref(), 0);
                gl.uniform_2_f32(program.size.as_ref(), size[0] as f32, size[1] as f32);
                gl.uniform_2_f32(
                    program.texel.as_ref(),
                    1.0 / size[0].max(1) as f32,
                    1.0 / size[1].max(1) as f32,
                );
                gl.uniform_4_f32(
                    program.rect.as_ref(),
                    at.left_px as f32,
                    (at.from_bottom_px + at.height_px) as f32,
                    at.width_px as f32,
                    at.height_px as f32,
                );
                gl.uniform_4_f32(program.tint.as_ref(), tint[0], tint[1], tint[2], tint[3]);
                gl.uniform_4_f32(
                    program.corners.as_ref(),
                    corners[0],
                    corners[1],
                    corners[2],
                    corners[3],
                );
                gl.enable(glow::BLEND);
                gl.blend_equation(glow::FUNC_ADD);
                gl.blend_func_separate(
                    glow::ONE,
                    glow::ONE_MINUS_SRC_ALPHA,
                    glow::ONE_MINUS_DST_ALPHA,
                    glow::ONE,
                );
                if program.modern {
                    gl.bind_vertex_array(program.vao);
                    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                    gl.bind_vertex_array(None);
                } else {
                    gl.bind_buffer(glow::ARRAY_BUFFER, program.vbo);
                    gl.enable_vertex_attrib_array(0);
                    gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
                    gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                    gl.disable_vertex_attrib_array(0);
                    gl.bind_buffer(glow::ARRAY_BUFFER, None);
                }
            }
        });
        painter.add(egui::PaintCallback {
            rect: picture.rect,
            callback: std::sync::Arc::new(callback),
        });
        true
    }
}

#[cfg(not(target_os = "linux"))]
pub use wgpu_way::{install, paint};

#[cfg(not(target_os = "linux"))]
mod wgpu_way {
    use super::*;
    use eframe::egui_wgpu::{self, wgpu};
    use std::collections::HashMap;
    use std::sync::OnceLock;

    /// egui's wgpu device and renderer, for the pictures' textures.
    static RENDER: OnceLock<egui_wgpu::RenderState> = OnceLock::new();

    /// Keeps egui's wgpu state, at the app's start, unless wgpu draws on
    /// the CPU (Windows' WARP, a software Vulkan or Metal): there tabs keep
    /// egui's bilinear filtering, the cheapest, as the viewer does, unless
    /// `PACE_SCALER=sharp` (`pace_viewer::scale::forced`).
    pub fn install(cc: &eframe::CreationContext<'_>) {
        let Some(render) = cc.wgpu_render_state.clone() else {
            return;
        };
        let adapter = render.adapter.get_info();
        if (adapter.device_type == wgpu::DeviceType::Cpu && !pace_viewer::scale::forced())
            || pace_viewer::scale::too_slow_on(&adapter.name)
        {
            tracing::info!(
                "tabs at another size keep bilinear filtering: wgpu draws on the CPU here ({})",
                adapter.name
            );
            return;
        }
        let _ = RENDER.set(render);
    }

    /// The pipeline, made at the first picture, and each tab's bindings
    /// for this frame.
    struct Resources {
        pipeline: wgpu::RenderPipeline,
        layout: wgpu::BindGroupLayout,
        groups: HashMap<u64, wgpu::BindGroup>,
    }

    struct Callback {
        source: wgpu::TextureView,
        format: wgpu::TextureFormat,
        id: u64,
        /// `sharp.wgsl`'s `Params`, as bytes.
        params: [u8; 64],
    }

    fn resources(device: &wgpu::Device, format: wgpu::TextureFormat) -> Resources {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sharp scaler"),
            source: wgpu::ShaderSource::Wgsl(include_str!("sharp.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sharp scaler"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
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
            label: Some("sharp scaler"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sharp scaler"),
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
        Resources {
            pipeline,
            layout,
            groups: HashMap::new(),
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
            let made = callback_resources
                .entry::<Resources>()
                .or_insert_with(|| resources(device, self.format));
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sharp scaler"),
                size: self.params.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, &self.params);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sharp scaler"),
                layout: &made.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: buffer.as_entire_binding(),
                    },
                ],
            });
            made.groups.insert(self.id, group);
            Vec::new()
        }

        fn paint(
            &self,
            _info: egui::PaintCallbackInfo,
            pass: &mut wgpu::RenderPass<'static>,
            callback_resources: &egui_wgpu::CallbackResources,
        ) {
            let Some(made) = callback_resources.get::<Resources>() else {
                return;
            };
            let Some(group) = made.groups.get(&self.id) else {
                return;
            };
            pass.set_pipeline(&made.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    /// Adds `picture` to `painter` through the scaler. Returns false, and
    /// adds nothing, where it cannot be: egui draws it.
    pub fn paint(painter: &egui::Painter, ppp: f32, picture: Picture) -> bool {
        let Some(render) = RENDER.get() else {
            return false;
        };
        // The texture egui holds the picture in; a new size is made at the
        // next frame's painting, and is drawn by egui until then.
        let source = {
            let renderer = render.renderer.read();
            let Some(texture) = renderer
                .texture(&picture.texture)
                .and_then(|t| t.texture.as_ref())
            else {
                return false;
            };
            if texture.width() as usize != picture.size[0]
                || texture.height() as usize != picture.size[1]
            {
                return false;
            }
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        };
        let rect = picture.rect;
        let mut params = [0u8; 64];
        let numbers = [picture.size[0] as f32, picture.size[1] as f32, 0.0, 0.0]
            .into_iter()
            .chain(picture.corners(ppp))
            .chain([
                rect.min.x * ppp,
                rect.min.y * ppp,
                rect.width() * ppp,
                rect.height() * ppp,
            ])
            .chain(picture.tint());
        for (slot, n) in params.as_chunks_mut::<4>().0.iter_mut().zip(numbers) {
            *slot = n.to_ne_bytes();
        }
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Callback {
                source,
                format: render.target_format,
                id: picture.id,
                params,
            },
        ));
        true
    }
}
