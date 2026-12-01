//! The wgpu half: renders the walkable surface (and, when loaded, the collision geometry — WMO
//! walls, floors and ceilings, doodads) into an offscreen colour+depth texture, then hands egui a
//! `TextureId` for that colour target to draw as an image. Depth testing lives here (egui's own
//! render pass has no depth attachment); the 2D overlays are painted on top by `app.rs`.
//!
//! Only the meshes are drawn on the GPU — border/seam lines, the path and gizmos are cheap egui
//! primitives. Flat shading is derived in the fragment shader from screen-space derivatives, so a
//! vertex buffer is just `[pos.xyz, rgb]`. Two view filters apply to both layers: backface culling
//! (a pipeline per cull mode) and the height clip (the fragment shader discards everything above
//! the clip Z), the GPU half of [`crate::scene::ViewFilter`].

use eframe::egui_wgpu::RenderState;
use eframe::wgpu::{self, util::DeviceExt as _};
use glam::Mat4;

use crate::scene::{NAV_FRONT_CCW, SOLID_FRONT_CCW, ViewFilter};

/// The offscreen colour target format. Not sRGB: colours are already gamma-ish and egui draws a
/// native texture verbatim.
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The uniform block: `view_proj` (64 bytes) then `clip` (`x` = hide-above Z).
const UNIFORM_SIZE: u64 = 80;
/// The clip Z with the height clip off.
const NO_CLIP: f32 = 1.0e30;

/// One drawn layer's vertices, split into `(buffer, vertex_count)` chunks each under the device's
/// max buffer size so a continent-sized window (whose vertices exceed the single-buffer limit) still
/// draws — one `draw` per chunk. Split on whole-triangle boundaries so no triangle straddles two
/// buffers.
#[derive(Default)]
struct Layer {
    chunks: Vec<(wgpu::Buffer, u32)>,
}

impl Layer {
    fn upload(&mut self, rs: &RenderState, max_buffer: u64, data: &[f32]) {
        const FLOATS_PER_TRI: usize = 18; // 3 vertices × 6 floats
        self.chunks.clear();
        if data.is_empty() {
            return;
        }
        let max_bytes = usize::try_from(max_buffer).unwrap_or(usize::MAX);
        let tris_per_chunk = (max_bytes / (FLOATS_PER_TRI * 4)).max(1);
        let floats_per_chunk = tris_per_chunk * FLOATS_PER_TRI;
        for chunk in data.chunks(floats_per_chunk) {
            let count = u32::try_from(chunk.len() / 6).unwrap_or(0);
            let buffer = rs
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("nav-viewer vertices"),
                    contents: bytemuck::cast_slice(chunk),
                    usage: wgpu::BufferUsages::VERTEX,
                });
            self.chunks.push((buffer, count));
        }
    }
}

/// What one frame draws.
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawParams {
    pub filter: ViewFilter,
    /// Draw the collision geometry layer.
    pub solids: bool,
}

/// GPU resources for the mesh viewport.
pub struct MeshRenderer {
    /// `[walkable, collision][no cull, cull back]`.
    pipelines: [[wgpu::RenderPipeline; 2]; 2],
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    nav: Layer,
    solids: Layer,
    /// The device's `max_buffer_size` limit, captured once (default 256 MiB).
    max_buffer: u64,
    size: (u32, u32),
    color_view: Option<wgpu::TextureView>,
    depth_view: Option<wgpu::TextureView>,
    /// The egui handle for the offscreen colour texture (stable across frames; refreshed on resize).
    pub texture_id: Option<egui::TextureId>,
}

impl MeshRenderer {
    /// Builds the pipelines and uniform binding. No target textures yet — they are sized on first
    /// [`ensure_target`](Self::ensure_target).
    #[must_use]
    pub fn new(rs: &RenderState) -> Self {
        let device = &rs.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nav-viewer mesh shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nav-viewer uniform layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nav-viewer uniforms"),
            size: UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nav-viewer uniform bind group"),
            layout: &bind_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nav-viewer pipeline layout"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });
        // The collision layer is pushed back in depth so the walkable surface lying on a floor
        // wins the depth test instead of z-fighting it.
        let solid_bias = wgpu::DepthBiasState {
            constant: 8,
            slope_scale: 2.0,
            clamp: 0.0,
        };
        let pipeline = |front_ccw: bool, cull: bool, bias: wgpu::DepthBiasState| {
            mesh_pipeline(device, &layout, &shader, front_ccw, cull, bias)
        };
        let none = wgpu::DepthBiasState::default();
        let pipelines = [
            [
                pipeline(NAV_FRONT_CCW, false, none),
                pipeline(NAV_FRONT_CCW, true, none),
            ],
            [
                pipeline(SOLID_FRONT_CCW, false, solid_bias),
                pipeline(SOLID_FRONT_CCW, true, solid_bias),
            ],
        ];
        MeshRenderer {
            pipelines,
            uniform,
            bind_group,
            nav: Layer::default(),
            solids: Layer::default(),
            max_buffer: rs.device.limits().max_buffer_size,
            size: (0, 0),
            color_view: None,
            depth_view: None,
            texture_id: None,
        }
    }

    /// Replaces the walkable surface with `data` (interleaved `[pos.xyz, rgb]`, 6 floats/vertex).
    pub fn upload_vertices(&mut self, rs: &RenderState, data: &[f32]) {
        self.nav.upload(rs, self.max_buffer, data);
    }

    /// Replaces the collision geometry layer with `data` (same layout as the walkable surface).
    pub fn upload_solids(&mut self, rs: &RenderState, data: &[f32]) {
        self.solids.upload(rs, self.max_buffer, data);
    }

    /// Ensures the colour+depth targets are sized to `(w, h)` (in physical pixels) and the egui
    /// texture id points at the current colour target.
    pub fn ensure_target(&mut self, rs: &RenderState, w: u32, h: u32) {
        let (w, h) = (w.max(1), h.max(1));
        if self.size == (w, h) && self.color_view.is_some() {
            return;
        }
        self.size = (w, h);
        let device = &rs.device;
        let extent = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nav-viewer color target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("nav-viewer depth target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth_view = Some(depth.create_view(&wgpu::TextureViewDescriptor::default()));

        let mut renderer = rs.renderer.write();
        match self.texture_id {
            Some(id) => renderer.update_egui_texture_from_wgpu_texture(
                device,
                &color_view,
                wgpu::FilterMode::Linear,
                id,
            ),
            None => {
                self.texture_id = Some(renderer.register_native_texture(
                    device,
                    &color_view,
                    wgpu::FilterMode::Linear,
                ));
            }
        }
        self.color_view = Some(color_view);
    }

    /// Renders the meshes with `view_proj` into the offscreen colour target.
    pub fn render(&self, rs: &RenderState, view_proj: Mat4, params: DrawParams) {
        let (Some(color_view), Some(depth_view)) = (&self.color_view, &self.depth_view) else {
            return;
        };
        let mut uniforms = view_proj.to_cols_array().to_vec();
        uniforms.extend([params.filter.clip_z.unwrap_or(NO_CLIP), 0.0, 0.0, 0.0]);
        rs.queue
            .write_buffer(&self.uniform, 0, bytemuck::cast_slice(&uniforms));
        let mut encoder = rs
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("nav-viewer encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("nav-viewer mesh pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.06,
                            g: 0.07,
                            b: 0.09,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let cull = usize::from(params.filter.cull_back);
            let layers = [(0, &self.nav), (1, &self.solids)];
            for (index, layer) in layers {
                if index == 1 && !params.solids {
                    continue;
                }
                let Some(pipeline) = self.pipelines.get(index).and_then(|p| p.get(cull)) else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                for (buffer, count) in &layer.chunks {
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    pass.draw(0..*count, 0..1);
                }
            }
        }
        rs.queue.submit(std::iter::once(encoder.finish()));
    }
}

/// One mesh pipeline: `[pos.xyz, rgb]` triangles, depth-tested, culling back faces when `cull`
/// (the front being the counter-clockwise side when `front_ccw`), with depth `bias`.
fn mesh_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    front_ccw: bool,
    cull: bool,
    bias: wgpu::DepthBiasState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("nav-viewer mesh pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 24,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 12,
                        shader_location: 1,
                    },
                ],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: if front_ccw {
                wgpu::FrontFace::Ccw
            } else {
                wgpu::FrontFace::Cw
            },
            cull_mode: cull.then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias,
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

const SHADER: &str = r"
struct U { vp: mat4x4<f32>, clip: vec4<f32> };
@group(0) @binding(0) var<uniform> u: U;

struct VO {
    @builtin(position) pos: vec4<f32>,
    @location(0) col: vec3<f32>,
    @location(1) wpos: vec3<f32>,
};

@vertex
fn vs(@location(0) p: vec3<f32>, @location(1) c: vec3<f32>) -> VO {
    var o: VO;
    o.pos = u.vp * vec4<f32>(p, 1.0);
    o.col = c;
    o.wpos = p;
    return o;
}

@fragment
fn fs(i: VO) -> @location(0) vec4<f32> {
    // Derivatives first, in uniform control flow; then the height clip: nothing above it is drawn.
    let n = normalize(cross(dpdx(i.wpos), dpdy(i.wpos)));
    if (i.wpos.z > u.clip.x) {
        discard;
    }
    let ld = normalize(vec3<f32>(0.4, 0.3, 0.85));
    let diff = clamp(abs(dot(n, ld)), 0.0, 1.0);
    let shade = 0.45 + 0.55 * diff;
    return vec4<f32>(i.col * shade, 1.0);
}
";

#[cfg(test)]
mod tests {
    use eframe::wgpu::naga;

    /// The shader the pipelines are built from parses and validates (the height clip's `discard`
    /// sits after the derivatives, in uniform control flow), without a GPU.
    #[test]
    fn the_mesh_shader_with_the_height_clip_validates() {
        let module = naga::front::wgsl::parse_str(super::SHADER).expect("the shader parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("the shader validates");
    }
}
