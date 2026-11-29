//! The 3D unit-model pipeline — **a port of the game's own
//! `gfx/FX/pdxmesh.shader`, Effect `PdxMeshAdvanced`** (defines:
//! EMISSIVE + PDX_IMPROVED_BLINN_PHONG + RIM_LIGHT), rendering
//! the `.mesh` assets through the pdxasset layer (cw-ui).
//!
//! Ported verbatim from the shipped .fx text + constants.fxh +
//! standardfuncsgfx.fxh:
//! * VS: `Out.vNormal = normalize(WorldMatrix3x3 * vNormal)`,
//!   `vBitangent = cross(N, T) * vTangent.w`,
//!   `vPos_Height /= WorldMatrix[3][3]`
//! * PS: `vEmissive = vNormalMap.b` (EMISSIVE under IMPROVED
//!   blinn-phong reads it from the NORMAL map's blue channel);
//!   `UnpackRRxGNormal` (x = g·2−1, y = −(a·2−1), z = sqrt);
//!   glossiness = props.a; `SpecRemapped = props.g²·0.4`;
//!   `MetalnessRemapped = 1−(1−props.b)²`;
//!   `MetalnessToDiffuse/Spec`; `ImprovedBlinnPhong` (the
//!   ((gloss+2)/8)·pow(NdotH, gloss)·FresnelSchlick law);
//!   `AmbientLight` with the NGraphics AMBIENT_LIGHT_* defines
//!   (00_graphics.lua:1044, the engine's own values — with the
//!   `NIGHT_AMBIENT_BOOST=3.0` night term);
//!   `DayNight`/`NightifyColor` (NIGHT_OPACITY 0.85,
//!   NIGHT_DARKNESS 0.5, the cube-blend 0.8 desaturation);
//!   `ApplyDistanceFog`; emissive lerp to diffuse at night.
//!
//! The runtime uniforms (virtual sun pos, hour) are the engine's
//! DayNight manager outputs — the follow-up decompile; defaults
//! model a mid-day sun.

use crate::camera::Mat4;
use cw_ui::pdxasset::MeshAsset;
use std::path::Path;
use wgpu::util::DeviceExt;

// ---- the game's own constants (constants.fxh + defines) ----
pub const NIGHT_AMBIENT_BOOST: f32 = 3.0;
pub const NIGHT_OPACITY: f32 = 0.85;
pub const NIGHT_DARKNESS: f32 = 0.5;
pub const GMT_OFFSET: f32 = 2793.0;
pub const SOUTH_POLE_OFFSET: f32 = 0.17;
pub const NORTH_POLE_OFFSET: f32 = 0.93;
pub const FEATHER_MIN: f32 = -0.01;
pub const FEATHER_MAX: f32 = 0.01;

/// NGraphics.AMBIENT_LIGHT_* (00_graphics.lua:1044) — day ambient
/// per axis (engine order: PosX, NegX, PosY, NegY, PosZ, NegZ).
pub const DAY_AMBIENT: [[f32; 3]; 6] = [
    [0.2, 0.2, 0.2],   // right
    [0.4, 0.1, 0.6],   // left
    [0.0, 0.0, 0.0],   // top ("kills everything")
    [0.35, 0.2, 0.0],  // from under
    [0.6, 0.2, 0.924], // front
    [0.55, 0.1, 0.9],  // back
];
/// constants.fxh DayAmbientMap* (the map-terrain ambience — the
/// NIGHT side of the unit ambience blend).
pub const NIGHT_AMBIENT: [[f32; 3]; 6] = [
    [0.2, 0.2, 0.2],
    [0.0, 0.0, 0.0],
    [0.01, 0.01, 0.01],
    [0.0, 0.0, 0.1],
    [0.06, 0.1, 0.15],
    [0.14, 0.14, 0.2],
];
/// SunDiffuseIntensity-style default (sun color × intensity in w)
/// — the engine sets it from the DayNight manager; mid-day model.
pub const SUN_INTENSITY: [f32; 4] = [1.0, 0.98, 0.92, 1.35];
pub const MOON_INTENSITY: [f32; 4] = [0.35, 0.4, 0.55, 0.25];
pub const HDR_RANGE: f32 = 1.0;

/// One instance: a world placement (translation + yaw + scale).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ModelUniforms {
    pub world: [[f32; 4]; 4],
}

/// The shared frame uniforms (written once per frame).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SharedUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub cam_pos: [f32; 4],
    /// (map_w, map_h, hour01, fog_density)
    pub map_params: [f32; 4],
    /// DayNight_Hour_SunDir: (hour-as-day-angle, sun dir xyz)
    pub hour_sun: [f32; 4],
    pub sun_intensity: [f32; 4],
    pub moon_intensity: [f32; 4],
    pub ambient_pos_x: [f32; 4],
    pub ambient_neg_x: [f32; 4],
    pub ambient_pos_y: [f32; 4],
    pub ambient_neg_y: [f32; 4],
    pub ambient_pos_z: [f32; 4],
    pub ambient_neg_z: [f32; 4],
    pub night_ambient_0: [f32; 4],
    pub night_ambient_1: [f32; 4],
    pub night_ambient_2: [f32; 4],
    pub night_ambient_3: [f32; 4],
    pub night_ambient_4: [f32; 4],
    pub night_ambient_5: [f32; 4],
}

/// Per-GPU-mesh state: buffers + the material textures.
pub struct GpuSubMesh {
    pub vbuf: wgpu::Buffer,
    pub ibuf: wgpu::Buffer,
    pub index_count: u32,
    pub bind: wgpu::BindGroup,
    pub uniform_buf: wgpu::Buffer,
    pub world_bind: wgpu::BindGroup,
}

/// A placed instance referencing a submesh of a model.
pub struct ModelInstance {
    pub model: usize,
    pub submesh: usize,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
}

pub struct Models {
    pub instances: Vec<ModelInstance>,
    pub submeshes: Vec<Vec<GpuSubMesh>>, // model → submeshes
    pub pipeline: wgpu::RenderPipeline,
    pub shared_buf: wgpu::Buffer,
    pub shared_bind: wgpu::BindGroup,
    pub sampler: wgpu::Sampler,
    pub texture_bgl: wgpu::BindGroupLayout,
    pub shared_bgl: wgpu::BindGroupLayout,
}

pub const MODEL_WGSL: &str = r"
struct Shared {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    map_params: vec4<f32>,   // (map_w, map_h, hour01, fog)
    hour_sun: vec4<f32>,     // (hour-angle, sun dir xyz)
    sun_intensity: vec4<f32>,
    moon_intensity: vec4<f32>,
    ambient_pos_x: vec4<f32>,
    ambient_neg_x: vec4<f32>,
    ambient_pos_y: vec4<f32>,
    ambient_neg_y: vec4<f32>,
    ambient_pos_z: vec4<f32>,
    ambient_neg_z: vec4<f32>,
    night_ambient_0: vec4<f32>,
    night_ambient_1: vec4<f32>,
    night_ambient_2: vec4<f32>,
    night_ambient_3: vec4<f32>,
    night_ambient_4: vec4<f32>,
    night_ambient_5: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Shared;
@group(1) @binding(0) var<uniform> w: mat4x4<f32>;  // WorldMatrix
@group(2) @binding(0) var diffuse_map: texture_2d<f32>;
@group(2) @binding(1) var specular_map: texture_2d<f32>;
@group(2) @binding(2) var normal_map: texture_2d<f32>;
@group(2) @binding(3) var smp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) tangent: vec3<f32>,
    @location(2) bitangent: vec3<f32>,
    @location(3) uv0: vec2<f32>,
    @location(4) world: vec3<f32>,
};

// VertexPdxMeshStandard (pdxmesh.shader, verbatim)
@vertex
fn vs(@location(0) v_pos: vec3<f32>, @location(1) v_normal: vec3<f32>,
      @location(2) v_tangent: vec4<f32>, @location(3) v_uv0: vec2<f32>) -> VsOut {
    var out: VsOut;
    let w3 = mat3x3<f32>(w[0].xyz, w[1].xyz, w[2].xyz);
    out.normal = normalize(w3 * v_normal);
    out.tangent = normalize(w3 * v_tangent.xyz);
    out.bitangent = normalize(cross(out.normal, out.tangent) * v_tangent.w);
    var wp = w * vec4<f32>(v_pos, 1.0);
    out.world = wp.xyz / w[3].w;
    out.pos = u.view_proj * wp;
    out.uv0 = v_uv0;
    return out;
}

fn saturate3(v: vec3<f32>) -> vec3<f32> { return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)); }

// UnpackRRxGNormal (standardfuncsgfx.fxh:311, verbatim)
fn unpack_rrxg_normal(sample: vec4<f32>) -> vec3<f32> {
    var x = sample.g * 2.0 - 1.0;
    var y = -(sample.a * 2.0 - 1.0);
    let z = sqrt(clamp(1.0 - x * x - y * y, 0.0, 1.0));
    return vec3<f32>(x, y, z);
}

fn fmod_loop(a: f32) -> f32 { return a - floor(a); }

// CalcGlobeNormal (standardfuncsgfx.fxh:347, verbatim)
fn calc_globe_normal(world_xz: vec2<f32>) -> vec3<f32> {
    let x = fmod_loop((world_xz.x - 2793.0) / u.map_params.x + u.hour_sun.x);
    var y = world_xz.y / u.map_params.y;
    y = 0.17 + (0.93 - 0.17) * y;
    y = -cos(y * 3.1415);
    let xz_len = 1.0 - abs(y);
    return normalize(vec3<f32>(sin(x * 6.2831) * xz_len, y, cos(x * 6.2831) * xz_len));
}

// DayNightFactor (vGlobeNormal · sun dir, feathered)
fn day_night_factor(n: vec3<f32>) -> f32 {
    let d = dot(n, u.hour_sun.yzw);
    return clamp((d - -0.01) / (0.01 - -0.01), 0.0, 1.0);
}

// NightifyColor (standardfuncsgfx.fxh, verbatim)
fn nightify_color(day: vec3<f32>) -> vec3<f32> {
    let desat = mix(0.0, 0.8, 1.0 * 1.0 * 1.0);
    let grey = dot(day, vec3<f32>(0.4, 0.3, 0.05));
    let night = saturate3(mix(vec3<f32>(grey), grey * vec3<f32>(0.2, 0.7, 1.2), vec3<f32>(0.25)));
    return mix(day, night, vec3<f32>(desat)) * 0.5;
}

// DayNight = lerp(day, NightifyColor, factor × NIGHT_OPACITY)
fn day_night(day: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    return mix(day, nightify_color(day), vec3<f32>(day_night_factor(n) * 0.85));
}

// FresnelSchlick (standardfuncsgfx.fxh, verbatim)
fn fresnel_schlick(spec: vec3<f32>, e: f32, h: f32) -> vec3<f32> {
    return spec + (vec3<f32>(1.0) - spec) * pow(1.0 - clamp(e, 0.0, 1.0), 5.0);
}

// ImprovedBlinnPhong (standardfuncsgfx.fxh, verbatim)
fn improved_blinn_phong(light_color: vec3<f32>, to_light: vec3<f32>,
                        nrm: vec3<f32>, to_cam: vec3<f32>, gloss: f32, spec_color: vec3<f32>,
                        diffuse_out: ptr<function, vec3<f32>>, specular_out: ptr<function, vec3<f32>>) {
    let h = normalize(to_cam + to_light);
    let ndl = clamp(dot(nrm, to_light), 0.0, 1.0);
    let ndh = clamp(dot(nrm, h), 0.0, 1.0);
    let norm = (gloss + 2.0) / 8.0;
    let spec3 = norm * pow(ndh, gloss) * fresnel_schlick(spec_color, dot(to_light, h), 0.0);
    *diffuse_out = light_color * ndl;
    *specular_out = spec3 * light_color * ndl;
}

// AmbientLight (the unit-ambient blend, engine order)
fn ambient_light(nrm_in: vec3<f32>, day_factor: f32) -> vec3<f32> {
    var n = nrm_in;
    // the engine's under-object bias (NegFogMultiplier default 1)
    n = normalize(n - smoothstep(-0.6, 0.5, -n.y) * vec3<f32>(0.0, 0.9, 0.0));
    let sq = n * n;
    var day: array<vec3<f32>, 6>;
    day[0] = u.ambient_pos_x.rgb; day[1] = u.ambient_neg_x.rgb;
    day[2] = u.ambient_pos_y.rgb; day[3] = u.ambient_neg_y.rgb;
    day[4] = u.ambient_pos_z.rgb; day[5] = u.ambient_neg_z.rgb;
    var night: array<vec3<f32>, 6>;
    night[0] = u.night_ambient_0.rgb; night[1] = u.night_ambient_1.rgb;
    night[2] = u.night_ambient_2.rgb; night[3] = u.night_ambient_3.rgb;
    night[4] = u.night_ambient_4.rgb; night[5] = u.night_ambient_5.rgb;
    var col = vec3<f32>(0.0);
    // x axis
    let ix = select(0u, 1u, n.x < 0.0);
    col += sq.x * mix(day[ix], saturate3(night[ix] * 3.0), day_factor);
    let iy = select(2u, 3u, n.y < 0.0);
    col += sq.y * mix(day[iy], saturate3(night[iy] * 3.0), day_factor);
    let iz = select(4u, 5u, n.z < 0.0);
    col += sq.z * mix(day[iz], saturate3(night[iz] * 3.0), day_factor);
    return col;
}

// ApplyDistanceFog (a simple height/distance haze toward the fog
// color — the engine's CalculateDistanceFogFactor)
fn apply_distance_fog(col: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let d = distance(u.cam_pos.xyz, world);
    let f = clamp((d - 1800.0) / 2400.0, 0.0, 1.0) * u.map_params.w;
    return mix(col, vec3<f32>(0.5, 0.55, 0.62), f);
}

// PixelPdxMeshStandard with PdxMeshAdvanced's defines
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let uv0 = in.uv0;
    let diffuse = textureSample(diffuse_map, smp, uv0);
    let props = textureSample(specular_map, smp, uv0);
    let nmap = textureSample(normal_map, smp, uv0);
    // EMISSIVE under PDX_IMPROVED_BLINN_PHONG: blue channel of the
    // NORMAL map (pdxmesh.shader, verbatim)
    let emissive = nmap.b;
    let normal_sample = unpack_rrxg_normal(nmap);

    // Improved blinn-phong metalness remap (verbatim)
    let spec_remapped = props.g * props.g * 0.4;
    let metal = 1.0 - (1.0 - props.b) * (1.0 - props.b);
    let diffuse_col = mix(diffuse.rgb, vec3<f32>(0.0), metal);
    let spec_col = mix(vec3<f32>(spec_remapped), diffuse.rgb, metal);
    let gloss = props.a;

    // TBN normal
    let in_normal = normalize(in.normal);
    let tbn_n = normalize(normal_sample.x * normalize(in.tangent)
        + normal_sample.y * normalize(in.bitangent)
        + normal_sample.z * in_normal);

    // sun light (the mid-day model; the virtual-sun manager is
    // the follow-up — day/night factored per globe normal)
    let globe = calc_globe_normal(in.world.xz);
    let day_f = 1.0 - day_night_factor(globe);
    let sun = u.sun_intensity.rgb * u.sun_intensity.a * day_f;
    var diff_l = vec3<f32>(0.0);
    var spec_l = vec3<f32>(0.0);
    let to_light = normalize(vec3<f32>(0.35, 0.75, 0.35));
    improved_blinn_phong(sun, to_light, tbn_n,
        normalize(u.cam_pos.xyz - in.world), gloss, spec_col,
        &diff_l, &spec_l);

    // ComposeLightMesh (verbatim): ambient + sun, HdrRange
    let ambient = ambient_light(tbn_n, day_night_factor(globe));
    var col = ((ambient + diff_l) * diffuse_col) * 1.0 + spec_l;

    // EMISSIVE: lerp to raw diffuse at night (the engine's
    // emissive window lights)
    let dnf = day_night_factor(globe);
    let em = emissive * dnf;
    col = mix(col, diffuse.rgb, vec3<f32>(em));

    col = apply_distance_fog(col, in.world);
    col = day_night(col, globe);
    return vec4<f32>(col, diffuse.a);
}
";

/// Build the shared uniforms for a frame. `hour_sun` =
/// `DayNight_Hour_SunDir` — the engine's own day/night uniform
/// (daynight.rs: the CWeatherManager angle law + CPdxMap's
/// per-frame smoothing).
pub fn shared_uniforms(
    view_proj: &Mat4,
    cam_pos: [f32; 3],
    map_w: f32,
    map_h: f32,
    hour_sun: [f32; 4],
) -> SharedUniforms {
    let pad3 = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
    SharedUniforms {
        view_proj: view_proj.col_major(),
        cam_pos: [cam_pos[0], cam_pos[1], cam_pos[2], 0.0],
        map_params: [map_w, map_h, 0.5, 0.55],
        hour_sun,
        sun_intensity: SUN_INTENSITY,
        moon_intensity: MOON_INTENSITY,
        ambient_pos_x: pad3(DAY_AMBIENT[0]),
        ambient_neg_x: pad3(DAY_AMBIENT[1]),
        ambient_pos_y: pad3(DAY_AMBIENT[2]),
        ambient_neg_y: pad3(DAY_AMBIENT[3]),
        ambient_pos_z: pad3(DAY_AMBIENT[4]),
        ambient_neg_z: pad3(DAY_AMBIENT[5]),
        night_ambient_0: pad3(NIGHT_AMBIENT[0]),
        night_ambient_1: pad3(NIGHT_AMBIENT[1]),
        night_ambient_2: pad3(NIGHT_AMBIENT[2]),
        night_ambient_3: pad3(NIGHT_AMBIENT[3]),
        night_ambient_4: pad3(NIGHT_AMBIENT[4]),
        night_ambient_5: pad3(NIGHT_AMBIENT[5]),
    }
}

/// The world matrix for an instance (yaw + scale + translate —
/// the engine composes from the entity transform).
///
/// CONVENTION: `Mat4` stores a COLUMN-VECTOR matrix row-major, so the
/// translation lives in **column 3** (elements `[i][3]`). The earlier
/// version wrote it into row 3 (the row-vector form), which made every
/// instance's clip-space `w` a function of its position — the fixture
/// for the giant screen-wide streaks the model pass drew.
pub fn world_matrix(inst: &ModelInstance) -> Mat4 {
    let (s, c) = (inst.yaw.sin(), inst.yaw.cos());
    let sc = inst.scale;
    Mat4([
        [c * sc, 0.0, -s * sc, inst.pos[0]],
        [0.0, sc, 0.0, inst.pos[1]],
        [s * sc, 0.0, c * sc, inst.pos[2]],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

impl Models {
    /// Load a set of models + create the pipeline. `specs`:
    /// (game-relative mesh path, list of instances).
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        game_dir: &Path,
        view_proj: &Mat4,
        cam_pos: [f32; 3],
        map_w: f32,
        map_h: f32,
        format: wgpu::TextureFormat,
        specs: &[(String, Vec<ModelInstance>)],
    ) -> Result<Models, String> {
        let shared_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("models shared bgl"),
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
        let world_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("models world bgl"),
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
            label: Some("models texture bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, multisampled: false, view_dimension: wgpu::TextureViewDimension::D2 },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, multisampled: false, view_dimension: wgpu::TextureViewDimension::D2 },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, multisampled: false, view_dimension: wgpu::TextureViewDimension::D2 },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let ppl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("models ppl"),
            bind_group_layouts: &[&shared_bgl, &world_bgl, &texture_bgl],
            push_constant_ranges: &[],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pdxmesh-advanced"),
            source: wgpu::ShaderSource::Wgsl(MODEL_WGSL.into()),
        });
        let format = format;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("models pipeline"),
            layout: Some(&ppl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 12 * 4,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        // pos xyz
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                        // normal xyz
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 12, shader_location: 1 },
                        // tangent xyzw
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 24, shader_location: 2 },
                        // uv0
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 40, shader_location: 3 },
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("models sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // the initial upload — overwritten every frame by main.rs's
        // day/night uniforms (the midday placeholder)
        let shared = shared_uniforms(view_proj, cam_pos, map_w, map_h, [0.5, 0.35, 0.75, 0.35]);
        let shared_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("models shared"),
            contents: bytemuck::bytes_of(&shared),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shared_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("models shared bind"),
            layout: &shared_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shared_buf.as_entire_binding(),
            }],
        });

        let mut models = Models {
            instances: Vec::new(),
            submeshes: Vec::new(),
            pipeline,
            shared_buf,
            shared_bind,
            sampler,
            texture_bgl,
            shared_bgl,
        };

        let white = std::rc::Rc::new(make_texture(device, queue, 1, 1, [255, 255, 255, 255]));
        let black = std::rc::Rc::new(make_texture(device, queue, 1, 1, [128, 128, 255, 255]));
        for (path, instances) in specs {
            let asset = MeshAsset::load(game_dir, path)?;
            let mesh_dir = std::path::Path::new(path)
                .parent()
                .unwrap_or(Path::new("gfx/models"));
            let mut gpu_submeshes = Vec::new();
            for sm in &asset.submeshes {
                if sm.shader == "Collision" || sm.positions.is_empty() {
                    continue; // the collision proxies never render
                }
                let verts = sm.positions.len() / 3;
                let mut vdata = Vec::with_capacity(verts * 12);
                for v in 0..verts {
                    let p = &sm.positions[v * 3..v * 3 + 3];
                    let n = if sm.normals.len() == verts * 3 {
                        &sm.normals[v * 3..v * 3 + 3]
                    } else {
                        &[0.0f32, 1.0, 0.0]
                    };
                    let t = if sm.tangents.len() == verts * 4 {
                        &sm.tangents[v * 4..v * 4 + 4]
                    } else {
                        &[1.0f32, 0.0, 0.0, 1.0]
                    };
                    let uv = if sm.uv0.len() == verts * 2 {
                        &sm.uv0[v * 2..v * 2 + 2]
                    } else {
                        &[0.0f32, 0.0]
                    };
                    vdata.extend_from_slice(&[p[0], p[1], p[2], n[0], n[1], n[2], t[0], t[1], t[2], t[3], uv[0], uv[1]]);
                }
                let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("model vbuf"),
                    contents: bytemuck::cast_slice(&vdata),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("model ibuf"),
                    contents: bytemuck::cast_slice(&sm.indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let diffuse = load_model_texture(device, queue, game_dir, mesh_dir, &sm.diffuse, &white);
                let specular = load_model_texture(device, queue, game_dir, mesh_dir, &sm.specular, &white);
                let normal = load_model_texture(device, queue, game_dir, mesh_dir, &sm.normal_map, &black);
                let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("model world"),
                    contents: bytemuck::bytes_of(&ModelUniforms {
                        world: Mat4::identity().col_major(),
                    }),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
                let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("model tex bind"),
                    layout: &models.texture_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&diffuse) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&specular) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&normal) },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&models.sampler) },
                    ],
                });
                let world_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("model world bind"),
                    layout: &world_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buf.as_entire_binding(),
                    }],
                });
                gpu_submeshes.push(GpuSubMesh {
                    vbuf,
                    ibuf,
                    index_count: sm.indices.len() as u32,
                    bind,
                    uniform_buf,
                    world_bind,
                });
            }
            let model_idx = models.submeshes.len();
            models.submeshes.push(gpu_submeshes);
            for inst in instances {
                models.instances.push(ModelInstance {
                    model: model_idx,
                    submesh: inst.submesh,
                    pos: inst.pos,
                    yaw: inst.yaw,
                    scale: inst.scale,
                });
            }
        }
        Ok(models)
    }
}

fn make_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    w: u32,
    h: u32,
    rgba: [u8; 4],
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("flat tex"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::ImageCopyTexture { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &rgba,
        wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Resolve a material texture the way the engine does: the file
/// name is relative to the mesh's directory (gfx/models/<dir>/).
fn load_model_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    game_dir: &Path,
    mesh_dir: &Path,
    file: &str,
    fallback: &std::rc::Rc<wgpu::TextureView>,
) -> std::rc::Rc<wgpu::TextureView> {
    if file.is_empty() {
        return fallback.clone();
    }
    match cw_ui::load_texture(game_dir, &mesh_dir.join(file).to_string_lossy()) {
        Ok(img) => {
            let size = wgpu::Extent3d {
                width: img.width,
                height: img.height,
                depth_or_array_layers: 1,
            };
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("model tex"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::ImageCopyTexture { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &img.data,
                wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(img.width * 4), rows_per_image: Some(img.height) },
                size,
            );
            std::rc::Rc::new(tex.create_view(&wgpu::TextureViewDescriptor::default()))
        }
        Err(_) => fallback.clone(),
    }
}
