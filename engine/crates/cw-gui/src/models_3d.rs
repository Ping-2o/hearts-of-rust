//! Hardware-instanced 3D `.mesh` unit & ship model renderer.
//!
//! Replaces the retired per-instance uniform loop in `models.rs`:
//! 1. Draws directly inside the **single main swapchain render pass** (no
//!    post-blit offscreen target).
//! 2. Uploads all land and naval transforms into per-batch GPU instance buffers
//!    (`VertexStepMode::Instance`) and issues ONE `draw_indexed` call per batch
//!    (`0..index_count`, `0..instance_count`) — zero uniform-buffer clobbering
//!    and zero per-frame GPU buffer allocations once capacity settles.

use cw_ui::pdxasset::{MeshAsset, SubMesh};
use std::path::Path;
use wgpu::util::DeviceExt;

/// Candidate shipped HOI4 `.mesh` paths for the land unit batch (tried in order).
pub const LAND_MESH_CANDIDATES: &[&str] = &[
    "gfx/models/units/western_european_infantry.mesh",
    "gfx/models/units/GER_infantry.mesh",
    "gfx/models/units/tanks/GER_tank_medium.mesh",
    "gfx/models/units/tanks/ENG_tank_medium.mesh",
];

/// Candidate shipped HOI4 `.mesh` paths for the naval unit batch (tried in order).
pub const NAVAL_MESH_CANDIDATES: &[&str] = &[
    "gfx/models/units/ships/generic_battleship.mesh",
    "gfx/models/units/ships/generic_destroyer.mesh",
    "gfx/models/units/ships/generic_heavy_cruiser.mesh",
];

/// Per-vertex attribute layout (slot 0, `VertexStepMode::Vertex`, 32 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ModelVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// Per-instance transform + tint payload (slot 1, `VertexStepMode::Instance`, 80 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ModelInstance {
    pub world_col0: [f32; 4],
    pub world_col1: [f32; 4],
    pub world_col2: [f32; 4],
    pub world_col3: [f32; 4],
    pub tint: [f32; 4],
}

/// Camera & lighting uniform shared across all instanced model draws (80 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ModelCameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub sun_dir: [f32; 4],
}

/// Build a column-major TRS [`ModelInstance`] matching the engine's Y-up
/// world convention (`world * vec4(v_pos, 1.0)`).
pub fn instance_matrix(
    pos: [f32; 3],
    yaw_rad: f32,
    scale: f32,
    tint: [f32; 4],
) -> ModelInstance {
    let (s, c) = yaw_rad.sin_cos();
    ModelInstance {
        world_col0: [c * scale, 0.0, s * scale, 0.0],
        world_col1: [0.0, scale, 0.0, 0.0],
        world_col2: [-s * scale, 0.0, c * scale, 0.0],
        world_col3: [pos[0], pos[1], pos[2], 1.0],
        tint,
    }
}

/// Hardware-instanced 3D unit/ship WGSL shader.
///
/// * `@group(0) @binding(0)`: [`ModelCameraUniform`] (`view_proj`, `sun_dir`).
/// * `@group(1) @binding(0..=1)`: diffuse albedo texture + filtering sampler.
/// * Vertex slot 0 (`@location(0..=2)`): position, normal, uv0.
/// * Instance slot 1 (`@location(3..=7)`): 4 matrix columns + RGBA tint.
pub const MODEL_INSTANCED_WGSL: &str = r#"
struct ModelCamera {
    view_proj: mat4x4<f32>,
    sun_dir: vec4<f32>,
};

@group(0) @binding(0) var<uniform> cam: ModelCamera;
@group(1) @binding(0) var diffuse_tex: texture_2d<f32>;
@group(1) @binding(1) var diffuse_smp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_col0: vec4<f32>,
    @location(4) world_col1: vec4<f32>,
    @location(5) world_col2: vec4<f32>,
    @location(6) world_col3: vec4<f32>,
    @location(7) tint: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) tint: vec4<f32>,
};

@vertex
fn vs(in: VsIn) -> VsOut {
    let world = mat4x4<f32>(
        in.world_col0,
        in.world_col1,
        in.world_col2,
        in.world_col3,
    );
    let world_pos = world * vec4<f32>(in.pos, 1.0);
    let world3 = mat3x3<f32>(
        in.world_col0.xyz,
        in.world_col1.xyz,
        in.world_col2.xyz,
    );
    let raw_n = world3 * in.normal;
    let n_len = length(raw_n);
    let world_normal = select(vec3<f32>(0.0, 1.0, 0.0), raw_n / n_len, n_len > 1e-5);

    var out: VsOut;
    out.clip_pos = cam.view_proj * world_pos;
    out.world_normal = world_normal;
    out.uv = in.uv;
    out.tint = in.tint;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let diffuse = textureSample(diffuse_tex, diffuse_smp, in.uv);
    let n = normalize(in.world_normal);
    let sun_len = length(cam.sun_dir.xyz);
    let l = select(vec3<f32>(0.35, 0.85, 0.35), cam.sun_dir.xyz / sun_len, sun_len > 1e-5);

    let ndl = max(dot(n, l), 0.0);
    let hemi_t = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    let ambient = mix(vec3<f32>(0.24, 0.26, 0.30), vec3<f32>(0.44, 0.46, 0.50), hemi_t);
    let direct = vec3<f32>(0.90, 0.87, 0.80) * ndl;
    let rim = pow(1.0 - clamp(abs(n.y), 0.0, 1.0), 2.0) * 0.10;

    let lit = (ambient + direct + vec3<f32>(rim)) * diffuse.rgb * in.tint.rgb;
    return vec4<f32>(lit, diffuse.a * in.tint.a);
}
"#;

const INITIAL_INSTANCE_CAPACITY: usize = 64;

/// One GPU mesh + diffuse texture + grow-only hardware instance buffer.
#[allow(dead_code)]
pub struct InstancedModelBatch {
    pub mesh_name: String,
    pub from_game_asset: bool,
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    vertex_count: u32,
    index_count: u32,
    texture_bind: wgpu::BindGroup,
    instance_buf: wgpu::Buffer,
    instance_capacity: usize,
    instance_count: u32,
}

#[allow(dead_code)]
impl InstancedModelBatch {
    /// Number of vertices in the uploaded mesh.
    pub fn vertex_count(&self) -> u32 {
        self.vertex_count
    }

    /// Number of triangle indices in the uploaded mesh.
    pub fn index_count(&self) -> u32 {
        self.index_count
    }

    /// Active instance count queued for the next draw call.
    pub fn instance_count(&self) -> u32 {
        self.instance_count
    }

    /// Current GPU instance buffer capacity (in instances).
    pub fn instance_capacity(&self) -> usize {
        self.instance_capacity
    }

    /// Upload per-instance transforms into the batch's GPU instance buffer,
    /// reallocating only when `instances.len() > self.instance_capacity`.
    pub fn update_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[ModelInstance],
    ) {
        self.instance_count = instances.len() as u32;
        if instances.is_empty() {
            return;
        }
        if instances.len() > self.instance_capacity {
            let new_cap = instances.len().next_power_of_two().max(INITIAL_INSTANCE_CAPACITY);
            let byte_size = (new_cap * std::mem::size_of::<ModelInstance>()) as u64;
            self.instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("models_3d instance buf"),
                size: byte_size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_cap;
        }
        queue.write_buffer(&self.instance_buf, 0, bytemuck::cast_slice(instances));
    }

    fn draw_into<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        if self.instance_count == 0 || self.index_count == 0 {
            return;
        }
        pass.set_bind_group(1, &self.texture_bind, &[]);
        pass.set_vertex_buffer(0, self.vbuf.slice(..));
        pass.set_vertex_buffer(1, self.instance_buf.slice(..));
        pass.set_index_buffer(self.ibuf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..self.instance_count);
    }
}

/// Hardware-instanced renderer for 3D land and naval `.mesh` models.
pub struct InstancedModelRenderer {
    pipeline: wgpu::RenderPipeline,
    camera_buf: wgpu::Buffer,
    camera_bind: wgpu::BindGroup,
    pub land: InstancedModelBatch,
    pub naval: InstancedModelBatch,
}

impl InstancedModelRenderer {
    /// Load shipped HOI4 infantry/armor & naval `.mesh` assets and diffuse
    /// textures from `game_dir`, falling back cleanly to procedural 3D meshes
    /// if `game_dir` or any `.mesh` asset is absent.
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        game_dir: &Path,
    ) -> Result<Self, String> {
        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("models_3d camera bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("models_3d texture bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("models_3d pipeline layout"),
            bind_group_layouts: &[&camera_bgl, &texture_bgl],
            push_constant_ranges: &[],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("models_3d instanced shader"),
            source: wgpu::ShaderSource::Wgsl(MODEL_INSTANCED_WGSL.into()),
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("models_3d instanced pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[
                    wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<ModelVertex>() as u64,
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
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x2,
                                offset: 24,
                                shader_location: 2,
                            },
                        ],
                    },
                    wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<ModelInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &[
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 0,
                                shader_location: 3,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 16,
                                shader_location: 4,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 32,
                                shader_location: 5,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 48,
                                shader_location: 6,
                            },
                            wgpu::VertexAttribute {
                                format: wgpu::VertexFormat::Float32x4,
                                offset: 64,
                                shader_location: 7,
                            },
                        ],
                    },
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("models_3d sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let initial_cam = ModelCameraUniform {
            view_proj: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            sun_dir: [0.35, 0.85, 0.35, 0.0],
        };
        let camera_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("models_3d camera uniform"),
            contents: bytemuck::bytes_of(&initial_cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("models_3d camera bind"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buf.as_entire_binding(),
            }],
        });

        let land = load_batch_from_candidates(
            device,
            queue,
            &texture_bgl,
            &sampler,
            game_dir,
            LAND_MESH_CANDIDATES,
            "fallback_land_box",
            [1.0, 1.6, 1.0],
        );
        let naval = load_batch_from_candidates(
            device,
            queue,
            &texture_bgl,
            &sampler,
            game_dir,
            NAVAL_MESH_CANDIDATES,
            "fallback_naval_hull",
            [0.8, 0.7, 2.4],
        );

        Ok(Self {
            pipeline,
            camera_buf,
            camera_bind,
            land,
            naval,
        })
    }

    /// Update both land and naval GPU instance buffers without per-frame
    /// reallocation when instance counts fit within existing capacities.
    pub fn update_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        land: &[ModelInstance],
        naval: &[ModelInstance],
    ) {
        self.land.update_instances(device, queue, land);
        self.naval.update_instances(device, queue, naval);
    }

    /// Draw all land and naval unit instances directly inside the main
    /// swapchain render pass using ONE `draw_indexed` call per non-empty batch.
    pub fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        queue: &wgpu::Queue,
        vp_col_major: [[f32; 4]; 4],
        sun_dir: [f32; 3],
    ) {
        if self.land.instance_count == 0 && self.naval.instance_count == 0 {
            return;
        }
        let cam = ModelCameraUniform {
            view_proj: vp_col_major,
            sun_dir: [sun_dir[0], sun_dir[1], sun_dir[2], 0.0],
        };
        queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&cam));

        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.camera_bind, &[]);
        self.land.draw_into(pass);
        self.naval.draw_into(pass);
    }
}

/// Extracted CPU geometry + primary diffuse texture filename from a parsed
/// [`MeshAsset`].
struct ExtractedMesh {
    vertices: Vec<ModelVertex>,
    indices: Vec<u32>,
    diffuse_file: String,
}

fn extract_mesh_geometry(asset: &MeshAsset) -> Option<ExtractedMesh> {
    let renderable: Vec<&SubMesh> = asset
        .submeshes
        .iter()
        .filter(|sm| {
            !sm.shader.eq_ignore_ascii_case("Collision")
                && sm.positions.len() >= 9
                && !sm.indices.is_empty()
        })
        .collect();
    let primary = renderable.first()?;
    let primary_diffuse = primary.diffuse.clone();

    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for sm in renderable {
        // Merge submeshes that share the primary diffuse texture (or have none)
        // so one texture bind + one `draw_indexed` covers the whole model cleanly.
        if !primary_diffuse.is_empty()
            && !sm.diffuse.is_empty()
            && !sm.diffuse.eq_ignore_ascii_case(&primary_diffuse)
        {
            continue;
        }
        let base_vertex = vertices.len() as u32;
        let vcount = sm.positions.len() / 3;
        let has_normals = sm.normals.len() == vcount * 3;
        let has_uv0 = sm.uv0.len() == vcount * 2;
        for v in 0..vcount {
            let p = &sm.positions[v * 3..v * 3 + 3];
            let n = if has_normals {
                [sm.normals[v * 3], sm.normals[v * 3 + 1], sm.normals[v * 3 + 2]]
            } else {
                [0.0, 1.0, 0.0]
            };
            let uv = if has_uv0 {
                [sm.uv0[v * 2], sm.uv0[v * 2 + 1]]
            } else {
                [0.0, 0.0]
            };
            vertices.push(ModelVertex {
                pos: [p[0], p[1], p[2]],
                normal: n,
                uv,
            });
        }
        for &idx in &sm.indices {
            if (idx as usize) < vcount {
                indices.push(base_vertex + idx);
            }
        }
    }

    if vertices.is_empty() || indices.is_empty() {
        return None;
    }
    Some(ExtractedMesh {
        vertices,
        indices,
        diffuse_file: primary_diffuse,
    })
}

fn normalize_mesh_unit(vertices: &mut [ModelVertex]) {
    if vertices.is_empty() {
        return;
    }
    let mut min_p = [f32::INFINITY; 3];
    let mut max_p = [f32::NEG_INFINITY; 3];
    for v in vertices.iter() {
        for i in 0..3 {
            min_p[i] = min_p[i].min(v.pos[i]);
            max_p[i] = max_p[i].max(v.pos[i]);
        }
    }
    let cx = 0.5 * (min_p[0] + max_p[0]);
    let cz = 0.5 * (min_p[2] + max_p[2]);
    let extent = (max_p[0] - min_p[0])
        .max(max_p[1] - min_p[1])
        .max(max_p[2] - min_p[2])
        .max(1e-4);
    let inv = 1.0 / extent;
    for v in vertices.iter_mut() {
        v.pos[0] = (v.pos[0] - cx) * inv;
        v.pos[1] = (v.pos[1] - min_p[1]) * inv;
        v.pos[2] = (v.pos[2] - cz) * inv;
    }
}

fn load_first_candidate_mesh(
    game_dir: &Path,
    candidates: &[&str],
) -> Option<(String, ExtractedMesh)> {
    for &rel in candidates {
        let full = game_dir.join(rel);
        let Ok(bytes) = std::fs::read(&full) else {
            continue;
        };
        let Ok(asset) = MeshAsset::parse(&bytes) else {
            continue;
        };
        if let Some(geom) = extract_mesh_geometry(&asset) {
            return Some((rel.to_string(), geom));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn load_batch_from_candidates(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    game_dir: &Path,
    candidates: &[&str],
    fallback_name: &str,
    fallback_size: [f32; 3],
) -> InstancedModelBatch {
    let (mesh_name, from_game_asset, vertices, indices, tex_view) =
        if let Some((rel, mut geom)) = load_first_candidate_mesh(game_dir, candidates) {
            normalize_mesh_unit(&mut geom.vertices);
            let mesh_dir = Path::new(&rel).parent().unwrap_or(Path::new("gfx/models"));
            let view = upload_diffuse_texture(device, queue, game_dir, mesh_dir, &geom.diffuse_file)
                .unwrap_or_else(|| make_flat_texture(device, queue, [220, 220, 220, 255]));
            (rel, true, geom.vertices, geom.indices, view)
        } else {
            let (verts, idxs) = build_fallback_box(fallback_size);
            let view = make_flat_texture(device, queue, [235, 235, 235, 255]);
            (fallback_name.to_string(), false, verts, idxs, view)
        };

    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("models_3d vbuf"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("models_3d ibuf"),
        contents: bytemuck::cast_slice(&indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let instance_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("models_3d instance buf"),
        size: (INITIAL_INSTANCE_CAPACITY * std::mem::size_of::<ModelInstance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let texture_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("models_3d texture bind"),
        layout: texture_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&tex_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });

    InstancedModelBatch {
        mesh_name,
        from_game_asset,
        vbuf,
        ibuf,
        vertex_count: vertices.len() as u32,
        index_count: indices.len() as u32,
        texture_bind,
        instance_buf,
        instance_capacity: INITIAL_INSTANCE_CAPACITY,
        instance_count: 0,
    }
}

fn upload_diffuse_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    game_dir: &Path,
    mesh_dir: &Path,
    file: &str,
) -> Option<wgpu::TextureView> {
    if file.is_empty() {
        return None;
    }
    let rel = mesh_dir.join(file);
    let img = cw_ui::load_texture(game_dir, &rel.to_string_lossy()).ok()?;
    if img.width == 0 || img.height == 0 {
        return None;
    }
    let size = wgpu::Extent3d {
        width: img.width,
        height: img.height,
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("models_3d diffuse"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &img.data,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(img.width * 4),
            rows_per_image: Some(img.height),
        },
        size,
    );
    Some(tex.create_view(&wgpu::TextureViewDescriptor::default()))
}

fn make_flat_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rgba: [u8; 4],
) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("models_3d fallback flat tex"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &rgba,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        size,
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Build an outward-facing CCW shaded box seated at `y = 0..size[1]` for
/// fallback rendering when `game_dir` is unavailable.
pub fn build_fallback_box(size: [f32; 3]) -> (Vec<ModelVertex>, Vec<u32>) {
    let hx = size[0] * 0.5;
    let hy = size[1];
    let hz = size[2] * 0.5;
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        // +Z front
        ([0.0, 0.0, 1.0], [[-hx, 0.0, hz], [hx, 0.0, hz], [hx, hy, hz], [-hx, hy, hz]]),
        // -Z back
        ([0.0, 0.0, -1.0], [[hx, 0.0, -hz], [-hx, 0.0, -hz], [-hx, hy, -hz], [hx, hy, -hz]]),
        // +X right
        ([1.0, 0.0, 0.0], [[hx, 0.0, hz], [hx, 0.0, -hz], [hx, hy, -hz], [hx, hy, hz]]),
        // -X left
        ([-1.0, 0.0, 0.0], [[-hx, 0.0, -hz], [-hx, 0.0, hz], [-hx, hy, hz], [-hx, hy, -hz]]),
        // +Y top
        ([0.0, 1.0, 0.0], [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]]),
        // -Y bottom
        ([0.0, -1.0, 0.0], [[-hx, 0.0, -hz], [hx, 0.0, -hz], [hx, 0.0, hz], [-hx, 0.0, hz]]),
    ];
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let mut verts = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (normal, corners) in faces {
        let base = verts.len() as u32;
        for (pos, uv) in corners.into_iter().zip(uvs) {
            verts.push(ModelVertex { pos, normal, uv });
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (verts, indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn mul_col_major(inst: &ModelInstance, p: [f32; 4]) -> [f32; 4] {
        let cols = [inst.world_col0, inst.world_col1, inst.world_col2, inst.world_col3];
        let mut out = [0.0f32; 4];
        for row in 0..4 {
            out[row] = cols[0][row] * p[0]
                + cols[1][row] * p[1]
                + cols[2][row] * p[2]
                + cols[3][row] * p[3];
        }
        out
    }

    #[test]
    fn gpu_struct_sizes_match_wgsl_layouts() {
        assert_eq!(std::mem::size_of::<ModelVertex>(), 32);
        assert_eq!(std::mem::size_of::<ModelInstance>(), 80);
        assert_eq!(std::mem::size_of::<ModelCameraUniform>(), 80);
    }

    #[test]
    fn instance_matrix_column_major_trs_math() {
        let tint = [0.8, 0.2, 0.1, 1.0];
        let inst = instance_matrix([10.0, 20.0, 30.0], 0.0, 2.0, tint);
        assert_eq!(inst.tint, tint);
        let p = mul_col_major(&inst, [1.0, 2.0, 3.0, 1.0]);
        assert!((p[0] - 12.0).abs() < 1e-5);
        assert!((p[1] - 24.0).abs() < 1e-5);
        assert!((p[2] - 36.0).abs() < 1e-5);
        assert!((p[3] - 1.0).abs() < 1e-5);

        // 90 deg yaw: +X -> +Z, +Z -> -X, orientation-preserving (det = +scale^3).
        let rot = instance_matrix([5.0, 0.0, -3.0], std::f32::consts::FRAC_PI_2, 3.0, tint);
        let px = mul_col_major(&rot, [1.0, 0.0, 0.0, 1.0]);
        assert!((px[0] - 5.0).abs() < 1e-5);
        assert!((px[1] - 0.0).abs() < 1e-5);
        assert!((px[2] - 0.0).abs() < 1e-5);

        let pz = mul_col_major(&rot, [0.0, 0.0, 1.0, 1.0]);
        assert!((pz[0] - 2.0).abs() < 1e-5);
        assert!((pz[2] - -3.0).abs() < 1e-5);

        let det = rot.world_col0[0] * rot.world_col1[1] * rot.world_col2[2]
            - rot.world_col0[2] * rot.world_col1[1] * rot.world_col2[0];
        assert!((det - 27.0).abs() < 1e-4);
    }

    #[test]
    fn fallback_box_has_valid_ccw_outward_geometry() {
        let (verts, idxs) = build_fallback_box([2.0, 3.0, 4.0]);
        assert_eq!(verts.len(), 24);
        assert_eq!(idxs.len(), 36);
        for tri in idxs.chunks_exact(3) {
            let a = verts[tri[0] as usize];
            let b = verts[tri[1] as usize];
            let c = verts[tri[2] as usize];
            let ab = [b.pos[0] - a.pos[0], b.pos[1] - a.pos[1], b.pos[2] - a.pos[2]];
            let ac = [c.pos[0] - a.pos[0], c.pos[1] - a.pos[1], c.pos[2] - a.pos[2]];
            let cross = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            let dot = cross[0] * a.normal[0] + cross[1] * a.normal[1] + cross[2] * a.normal[2];
            assert!(dot > 0.0, "triangle winding disagrees with normal");
        }
    }

    #[test]
    fn wgsl_declares_expected_bindings_and_instance_locations() {
        for needle in [
            "@group(0) @binding(0) var<uniform> cam: ModelCamera;",
            "@group(1) @binding(0) var diffuse_tex: texture_2d<f32>;",
            "@group(1) @binding(1) var diffuse_smp: sampler;",
            "@location(3) world_col0: vec4<f32>",
            "@location(6) world_col3: vec4<f32>",
            "@location(7) tint: vec4<f32>",
            "fn vs(",
            "fn fs(",
        ] {
            assert!(
                MODEL_INSTANCED_WGSL.contains(needle),
                "MODEL_INSTANCED_WGSL missing expected declaration: {needle}"
            );
        }
    }

    #[test]
    fn real_hoi4_meshes_parse_and_extract() {
        let game_dir = std::env::var("HOI4_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from("/Volumes/ADATA ELITE SE880/Applications/hoi4.app/Contents/Game")
            });
        if !game_dir.is_dir() {
            return;
        }
        let (land_rel, land_geom) =
            load_first_candidate_mesh(&game_dir, LAND_MESH_CANDIDATES)
                .expect("expected a real HOI4 land .mesh to load");
        assert!(land_geom.vertices.len() > 50, "{land_rel} too few verts");
        assert!(land_geom.indices.len() > 50, "{land_rel} too few indices");
        assert!(!land_geom.diffuse_file.is_empty(), "{land_rel} missing diffuse");

        let (naval_rel, naval_geom) =
            load_first_candidate_mesh(&game_dir, NAVAL_MESH_CANDIDATES)
                .expect("expected a real HOI4 naval .mesh to load");
        assert!(naval_geom.vertices.len() > 50, "{naval_rel} too few verts");
        assert!(naval_geom.indices.len() > 50, "{naval_rel} too few indices");
        assert!(!naval_geom.diffuse_file.is_empty(), "{naval_rel} missing diffuse");
    }

    #[test]
    fn headless_wgpu_pipeline_validates_shader_and_instanced_draw() {
        let instance = wgpu::Instance::default();
        let Some(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            return;
        };
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
        else {
            return;
        };

        // 1. Missing game_dir -> fallback procedural batches still compile & validate WGSL.
        let mut fallback = InstancedModelRenderer::load(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            Path::new("/nonexistent/cw_gui_models_dir_404"),
        )
        .expect("fallback renderer load");
        assert!(!fallback.land.from_game_asset);
        assert!(!fallback.naval.from_game_asset);
        assert_eq!(fallback.land.index_count(), 36);
        assert_eq!(fallback.naval.index_count(), 36);

        // Grow instance capacity past initial 64, then shrink without reallocating.
        let many_land: Vec<ModelInstance> = (0..100)
            .map(|i| instance_matrix([i as f32, 0.0, 0.0], 0.1 * i as f32, 1.0, [1.0; 4]))
            .collect();
        let few_naval = vec![instance_matrix([0.0, 0.0, 5.0], 1.0, 1.5, [0.5, 0.7, 1.0, 1.0])];
        fallback.update_instances(&device, &queue, &many_land, &few_naval);
        assert_eq!(fallback.land.instance_count(), 100);
        assert!(fallback.land.instance_capacity() >= 100);
        let grown_cap = fallback.land.instance_capacity();
        fallback.update_instances(&device, &queue, &many_land[..10], &few_naval);
        assert_eq!(fallback.land.instance_count(), 10);
        assert_eq!(fallback.land.instance_capacity(), grown_cap);

        // Record a real single-pass draw into a swapchain-format offscreen target.
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("models_3d test target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("models_3d test pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            let id = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
            fallback.draw(&mut pass, &queue, id, [0.35, 0.85, 0.35]);
        }
        queue.submit(Some(enc.finish()));
        device.poll(wgpu::Maintain::Wait);

        // 2. Real HOI4 game_dir -> loads shipped .mesh + DDS diffuse textures.
        let game_dir = std::env::var("HOI4_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from("/Volumes/ADATA ELITE SE880/Applications/hoi4.app/Contents/Game")
            });
        if game_dir.is_dir() {
            let real = InstancedModelRenderer::load(
                &device,
                &queue,
                wgpu::TextureFormat::Bgra8UnormSrgb,
                &game_dir,
            )
            .expect("real HOI4 renderer load");
            assert!(real.land.from_game_asset);
            assert!(real.naval.from_game_asset);
            assert!(real.land.index_count() > 100);
            assert!(real.naval.index_count() > 100);
        }
    }
}



