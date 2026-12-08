//! GPU initialization, parallel map DDS preloading, direct BC3 texture uploads,
//! pipeline construction, and swapchain helpers (resize, owner LUT update,
//! screenshot readback).

use crate::mapview::MapView;
use crate::render::{
    MarkerInstance, MarkerUniforms, TerrainUniforms, MARKER_WGSL, RIVER_WGSL, TERRAIN_WGSL,
    UI_WGSL, WATER_WGSL,
};
use crate::terrain::{TerrainChunk, TerrainData, TerrainMesh};
use crate::ui_gpu::GpuTextureCache;
use std::path::Path;
use std::sync::Arc;

const LUT_W: u32 = 8192;

/// The 12 shipped map DDS assets sampled by the terrain, water, and river
/// shaders, preloaded off disk in parallel before GPU initialization.
pub struct PreloadedMapDds {
    pub atlas0: Vec<u8>,
    pub atlas_normal0: Vec<u8>,
    pub terrain_colormap: cw_ui::Rgba,
    pub colormap_water: Vec<u8>,
    pub waterspec: Vec<u8>,
    pub citylights: Vec<u8>,
    pub river_diffuse: Vec<u8>,
    pub river_masks: Vec<u8>,
    pub river_normal: Vec<u8>,
    pub lean1: cw_ui::Rgba,
    pub lean2: cw_ui::Rgba,
    pub reflection: Vec<cw_ui::Rgba>,
}

/// Read and (where uncompressed) decode the 12 used map DDS files in parallel
/// using `std::thread::scope`.
pub fn preload_map_dds(game_dir: &Path) -> Result<PreloadedMapDds, String> {
    let read_raw = |rel: &str| -> Result<Vec<u8>, String> {
        let p = game_dir.join(rel);
        std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))
    };
    let read_rgba = |rel: &str| -> Result<cw_ui::Rgba, String> {
        let bytes = read_raw(rel)?;
        cw_ui::dds::dds_rgba(&bytes).map_err(|e| format!("{rel}: {e}"))
    };
    let read_cube = |rel: &str| -> Result<Vec<cw_ui::Rgba>, String> {
        let bytes = read_raw(rel)?;
        cw_ui::dds::dds_cube_rgba(&bytes).map_err(|e| format!("{rel}: {e}"))
    };

    let (
        atlas0,
        atlas_normal0,
        terrain_colormap,
        colormap_water,
        waterspec,
        citylights,
        river_diffuse,
        river_masks,
        river_normal,
        lean1,
        lean2,
        reflection,
    ) = std::thread::scope(|s| {
        let h_atlas0 = s.spawn(|| read_raw("map/terrain/atlas0.dds"));
        let h_atlas_nrm = s.spawn(|| read_raw("map/terrain/atlas_normal0.dds"));
        let h_tcmap = s.spawn(|| read_rgba("map/terrain/colormap_rgb_cityemissivemask_a.dds"));
        let h_cwater = s.spawn(|| read_raw("map/terrain/colormap_water_0.dds"));
        let h_wspec = s.spawn(|| read_raw("map/terrain/fow_rgb_waterspec_a.dds"));
        let h_city = s.spawn(|| read_raw("map/terrain/citylights_rgb_snowmask_a_0.dds"));
        let h_river = s.spawn(|| read_raw("map/terrain/RiverSurface_diffuse_0.dds"));
        let h_rmask = s.spawn(|| read_raw("map/terrain/RiverSurface_masks.dds"));
        let h_rnrm = s.spawn(|| read_raw("map/terrain/RiverSurface_normal_0.dds"));
        let h_lean1 = s.spawn(|| read_rgba("map/terrain/lean1.dds"));
        let h_lean2 = s.spawn(|| read_rgba("map/terrain/lean2.dds"));
        let reflection = read_cube("map/terrain/reflection.dds");
        (
            h_atlas0.join().expect("atlas0 loader panicked"),
            h_atlas_nrm.join().expect("atlas_normal0 loader panicked"),
            h_tcmap.join().expect("terrain_colormap loader panicked"),
            h_cwater.join().expect("colormap_water loader panicked"),
            h_wspec.join().expect("waterspec loader panicked"),
            h_city.join().expect("citylights loader panicked"),
            h_river.join().expect("river_diffuse loader panicked"),
            h_rmask.join().expect("river_masks loader panicked"),
            h_rnrm.join().expect("river_normal loader panicked"),
            h_lean1.join().expect("lean1 loader panicked"),
            h_lean2.join().expect("lean2 loader panicked"),
            reflection,
        )
    });

    Ok(PreloadedMapDds {
        atlas0: atlas0?,
        atlas_normal0: atlas_normal0?,
        terrain_colormap: terrain_colormap?,
        colormap_water: colormap_water?,
        waterspec: waterspec?,
        citylights: citylights?,
        river_diffuse: river_diffuse?,
        river_masks: river_masks?,
        river_normal: river_normal?,
        lean1: lean1?,
        lean2: lean2?,
        reflection: reflection?,
    })
}

/// Owned wgpu device, surface, map/UI pipelines, static buffers, and live LUT
/// handles used by the frame renderer.
pub struct Gpu {
    pub surface: wgpu::Surface<'static>,
    pub device: Arc<wgpu::Device>,
    pub queue: Arc<wgpu::Queue>,
    pub surface_config: wgpu::SurfaceConfiguration,
    pub terrain_pipeline: wgpu::RenderPipeline,
    pub terrain_bind: wgpu::BindGroup,
    pub terrain_buf: wgpu::Buffer,
    pub terrain_vbuf: wgpu::Buffer,
    pub terrain_ibuf: wgpu::Buffer,
    pub terrain_chunks: Vec<TerrainChunk>,
    pub water_pipeline: wgpu::RenderPipeline,
    pub water_bind: wgpu::BindGroup,
    pub water_buf: wgpu::Buffer,
    pub water_vbuf: wgpu::Buffer,
    pub water_ibuf: wgpu::Buffer,
    pub water_indices: u32,
    pub river_pipeline: wgpu::RenderPipeline,
    pub river_bind: wgpu::BindGroup,
    pub river_buf: wgpu::Buffer,
    pub river_vbuf: wgpu::Buffer,
    pub river_ibuf: wgpu::Buffer,
    pub river_indices: u32,
    pub marker_pipeline: wgpu::RenderPipeline,
    pub marker_bind: wgpu::BindGroup,
    pub marker_buf: wgpu::Buffer,
    pub marker_vbuf: wgpu::Buffer,
    pub marker_count: u32,
    pub ui_pipeline: wgpu::RenderPipeline,
    #[allow(dead_code)]
    pub owner_lut_tex: wgpu::Texture,
    #[allow(dead_code)]
    pub owner_lut_h: u32,
    /// Political fill colormap texture, re-uploaded in patches when provinces
    /// are captured so the map shows the new owner's color immediately.
    pub cmap_tex: wgpu::Texture,
}

fn mk_tex_2d(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    fmt: wgpu::TextureFormat,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Box-filter downsample of an RGBA8 image for CPU fallback mip generation.
fn downsample_box(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        for x in 0..dw {
            let (x0, x1) = (x * 2, (x * 2 + 1).min(sw - 1));
            let (y0, y1) = (y * 2, (y * 2 + 1).min(sh - 1));
            let mut acc = [0u32; 4];
            for sy in [y0, y1] {
                for sx in [x0, x1] {
                    let o = ((sy * sw + sx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += src[o + c] as u32;
                    }
                }
            }
            let o = ((y * dw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = (acc[c] / 4) as u8;
            }
        }
    }
    out
}

/// Upload a DDS file directly as `Bc3RgbaUnorm` when BC compression is enabled
/// and the DDS carries valid DXT5 block dimensions, falling back to CPU RGBA8
/// decode otherwise.
fn upload_bc3_or_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    bytes: &[u8],
    use_bc: bool,
    all_mips: bool,
) -> wgpu::Texture {
    if use_bc {
        if let Ok(bc) = cw_ui::dds::dds_bc3_mips(bytes) {
            if bc.width >= 4
                && bc.height >= 4
                && bc.width % 4 == 0
                && bc.height % 4 == 0
                && !bc.mips.is_empty()
            {
                let mips: Vec<(u32, u32, &[u8])> = if all_mips {
                    bc.mips
                        .iter()
                        .copied()
                        .take_while(|&(mw, mh, _)| {
                            mw >= 4 && mh >= 4 && mw % 4 == 0 && mh % 4 == 0
                        })
                        .collect()
                } else {
                    vec![bc.mips[0]]
                };
                let mip_count = mips.len().max(1) as u32;
                let tex = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: bc.width,
                        height: bc.height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: mip_count,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Bc3RgbaUnorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                for (level, (mw, mh, data)) in mips.into_iter().enumerate() {
                    queue.write_texture(
                        wgpu::ImageCopyTexture {
                            texture: &tex,
                            mip_level: level as u32,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        data,
                        wgpu::ImageDataLayout {
                            offset: 0,
                            bytes_per_row: Some((mw.max(4) / 4) * 16),
                            rows_per_image: Some(mh.max(4) / 4),
                        },
                        wgpu::Extent3d {
                            width: mw,
                            height: mh,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                return tex;
            }
        }
    }

    // Fallback: decode to RGBA8 (generating CPU mips only when requested).
    let (w, h, data) = match cw_ui::dds::dds_rgba(bytes) {
        Ok(img) => (img.width, img.height, img.data),
        Err(e) => {
            eprintln!("texture decode failed ({label}): {e}");
            (1, 1, vec![255u8, 0, 255, 255])
        }
    };
    let levels = if all_mips {
        (w.max(h) as f32).log2().floor() as u32 + 1
    } else {
        1
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut cw = w;
    let mut ch = h;
    let mut cur = data;
    for level in 0..levels {
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &tex,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &cur,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(cw * 4),
                rows_per_image: Some(ch),
            },
            wgpu::Extent3d {
                width: cw,
                height: ch,
                depth_or_array_layers: 1,
            },
        );
        if level + 1 >= levels || (cw <= 1 && ch <= 1) {
            break;
        }
        let (nw, nh) = ((cw / 2).max(1), (ch / 2).max(1));
        cur = downsample_box(&cur, cw, ch, nw, nh);
        cw = nw;
        ch = nh;
    }
    tex
}

/// Upload a decoded RGBA8 image as a single-mip `Rgba8Unorm` texture (no CPU mips).
fn upload_rgba_single_mip(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    img: &cw_ui::Rgba,
) -> wgpu::Texture {
    let tex = mk_tex_2d(device, img.width, img.height, wgpu::TextureFormat::Rgba8Unorm, label);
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
        wgpu::Extent3d {
            width: img.width,
            height: img.height,
            depth_or_array_layers: 1,
        },
    );
    tex
}

/// Upload a 6-face decoded RGBA8 reflection cubemap and return its cube view.
fn upload_reflection_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    faces: &[cw_ui::Rgba],
) -> (wgpu::Texture, wgpu::TextureView) {
    let (fw, fh) = faces
        .first()
        .map(|f| (f.width.max(1), f.height.max(1)))
        .unwrap_or((1, 1));
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("reflection cube"),
        size: wgpu::Extent3d {
            width: fw,
            height: fh,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (layer, face) in faces.iter().take(6).enumerate() {
        queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &face.data,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(face.width * 4),
                rows_per_image: Some(face.height),
            },
            wgpu::Extent3d {
                width: face.width,
                height: face.height,
                depth_or_array_layers: 1,
            },
        );
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        label: Some("reflection cube view"),
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    });
    (tex, view)
}

/// Create a GPU buffer (minimum size `min_bytes`) and upload `bytes` if non-empty.
fn upload_buffer_bytes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
    min_bytes: u64,
) -> wgpu::Buffer {
    let size = (bytes.len() as u64).max(min_bytes);
    let aligned = (size + 3) & !3;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: aligned,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    if !bytes.is_empty() {
        if bytes.len() % 4 == 0 {
            queue.write_buffer(&buf, 0, bytes);
        } else {
            let mut padded = vec![0u8; aligned as usize];
            padded[..bytes.len()].copy_from_slice(bytes);
            queue.write_buffer(&buf, 0, &padded);
        }
    }
    buf
}

/// Initialize wgpu, upload all map/terrain/water/river/marker assets, release
/// temporary CPU upload buffers on `terr` and `view`, and construct the UI
/// texture cache.
pub fn init_gpu(
    window: &'static winit::window::Window,
    view: &mut MapView,
    terr: &mut TerrainData,
    markers: &[MarkerInstance],
    preloaded: PreloadedMapDds,
    terrain_mesh: TerrainMesh,
    river_mesh: (Vec<f32>, Vec<u32>),
) -> Result<(Gpu, GpuTextureCache), String> {
    let size = window.inner_size();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::default());
    let surface = instance
        .create_surface(window)
        .map_err(|e| format!("create_surface: {e}"))?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        compatible_surface: Some(&surface),
        ..Default::default()
    }))
    .ok_or_else(|| "no compatible GPU adapter found".to_string())?;

    let use_bc = adapter
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let required_features = if use_bc {
        wgpu::Features::TEXTURE_COMPRESSION_BC
    } else {
        wgpu::Features::empty()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("cw-gui device"),
            required_features,
            ..Default::default()
        },
        None,
    ))
    .map_err(|e| format!("request_device: {e}"))?;
    let device = Arc::new(device);
    let queue = Arc::new(queue);

    let caps = surface.get_capabilities(&adapter);
    // The engine renders in gamma space (the shaders handle ToGamma/ToLinear
    // directly), so prefer a non-sRGB swapchain format.
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| !f.is_srgb())
        .unwrap_or(caps.formats[0]);
    let surface_config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &surface_config);

    // --- Map DDS textures (direct BC3 upload with RGBA fallback) ---
    let atlas_tex = upload_bc3_or_rgba(&device, &queue, "atlas0", &preloaded.atlas0, use_bc, true);
    let atlas_nrm_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "atlas_normal0",
        &preloaded.atlas_normal0,
        use_bc,
        true,
    );
    let terrain_cmap_tex = upload_rgba_single_mip(
        &device,
        &queue,
        "terrain_colormap",
        &preloaded.terrain_colormap,
    );
    let cwater_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "colormap_water",
        &preloaded.colormap_water,
        use_bc,
        false,
    );
    let waterspec_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "waterspec",
        &preloaded.waterspec,
        use_bc,
        false,
    );
    let city_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "citylights",
        &preloaded.citylights,
        use_bc,
        false,
    );
    let river_col_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "river_diffuse",
        &preloaded.river_diffuse,
        use_bc,
        false,
    );
    let river_masks_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "river_masks",
        &preloaded.river_masks,
        use_bc,
        false,
    );
    let river_nrm_tex = upload_bc3_or_rgba(
        &device,
        &queue,
        "river_normal",
        &preloaded.river_normal,
        use_bc,
        false,
    );
    let lean1_tex = upload_rgba_single_mip(&device, &queue, "lean1", &preloaded.lean1);
    let lean2_tex = upload_rgba_single_mip(&device, &queue, "lean2", &preloaded.lean2);
    let (_cube_tex, cube_view) = upload_reflection_cube(&device, &queue, &preloaded.reflection);
    drop(preloaded);

    // --- Terrain & map rasters ---
    let (mw, mh) = (view.width, view.height);

    let idmap_tex = mk_tex_2d(&device, mw, mh, wgpu::TextureFormat::Rgba8Unorm, "idmap");
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &idmap_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &terr.id_map,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(mw * 4),
            rows_per_image: Some(mh),
        },
        wgpu::Extent3d {
            width: mw,
            height: mh,
            depth_or_array_layers: 1,
        },
    );

    let nrm_tex = mk_tex_2d(
        &device,
        terr.normal_w,
        terr.normal_h,
        wgpu::TextureFormat::Rgba8Unorm,
        "world_normal",
    );
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &nrm_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &terr.normal,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(terr.normal_w * 4),
            rows_per_image: Some(terr.normal_h),
        },
        wgpu::Extent3d {
            width: terr.normal_w,
            height: terr.normal_h,
            depth_or_array_layers: 1,
        },
    );

    let height_tex = mk_tex_2d(&device, mw, mh, wgpu::TextureFormat::R8Unorm, "heightmap");
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &height_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &terr.height_val,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(mw),
            rows_per_image: Some(mh),
        },
        wgpu::Extent3d {
            width: mw,
            height: mh,
            depth_or_array_layers: 1,
        },
    );

    // terr.water is already 0u8/255u8 (R8Unorm-ready): upload directly with zero temp copy.
    let water_tex = mk_tex_2d(&device, mw, mh, wgpu::TextureFormat::R8Unorm, "water mask");
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &water_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &terr.water,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(mw),
            rows_per_image: Some(mh),
        },
        wgpu::Extent3d {
            width: mw,
            height: mh,
            depth_or_array_layers: 1,
        },
    );
    terr.free_upload_rasters();

    let cmap_tex = mk_tex_2d(&device, mw, mh, wgpu::TextureFormat::Rgba8Unorm, "colormap");
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &cmap_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &view.pixels,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(mw * 4),
            rows_per_image: Some(mh),
        },
        wgpu::Extent3d {
            width: mw,
            height: mh,
            depth_or_array_layers: 1,
        },
    );
    view.free_upload_pixels();

    // --- Province ID raster + packed 8192-wide LUT textures ---
    let pid_tex = mk_tex_2d(&device, mw, mh, wgpu::TextureFormat::R32Uint, "pid");
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &pid_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&view.pid_buf),
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(mw * 4),
            rows_per_image: Some(mh),
        },
        wgpu::Extent3d {
            width: mw,
            height: mh,
            depth_or_array_layers: 1,
        },
    );

    let lut_rows = |len: usize| ((len as u32 + LUT_W - 1) / LUT_W).max(1);

    let owner_lut_h = lut_rows(view.owner_idx_lut.len());
    let owner_lut_tex = mk_tex_2d(
        &device,
        LUT_W,
        owner_lut_h,
        wgpu::TextureFormat::R32Uint,
        "owner lut",
    );
    let mut owner_data = view.owner_idx_lut.clone();
    owner_data.resize((LUT_W * owner_lut_h) as usize, 0);
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &owner_lut_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&owner_data),
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(LUT_W * 4),
            rows_per_image: Some(owner_lut_h),
        },
        wgpu::Extent3d {
            width: LUT_W,
            height: owner_lut_h,
            depth_or_array_layers: 1,
        },
    );

    let state_h = lut_rows(view.state_id_lut.len());
    let state_tex = mk_tex_2d(
        &device,
        LUT_W,
        state_h,
        wgpu::TextureFormat::R32Uint,
        "state lut",
    );
    let mut state_data = view.state_id_lut.clone();
    state_data.resize((LUT_W * state_h) as usize, 0);
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &state_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&state_data),
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(LUT_W * 4),
            rows_per_image: Some(state_h),
        },
        wgpu::Extent3d {
            width: LUT_W,
            height: state_h,
            depth_or_array_layers: 1,
        },
    );

    let scol_h = lut_rows(view.state_colors.len());
    let scol_tex = mk_tex_2d(
        &device,
        LUT_W,
        scol_h,
        wgpu::TextureFormat::Rgba8Unorm,
        "state colors",
    );
    let mut sc_data = view.state_colors.clone();
    sc_data.resize((LUT_W * scol_h) as usize, [0u8; 4]);
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture: &scol_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&sc_data),
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(LUT_W * 4),
            rows_per_image: Some(scol_h),
        },
        wgpu::Extent3d {
            width: LUT_W,
            height: scol_h,
            depth_or_array_layers: 1,
        },
    );

    // --- Samplers ---
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        ..Default::default()
    });
    let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        ..Default::default()
    });

    // --- Bind group layout entry helpers ---
    let tex_f = |b: u32| wgpu::BindGroupLayoutEntry {
        binding: b,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let tex_u = |b: u32| wgpu::BindGroupLayoutEntry {
        binding: b,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Uint,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let smp = |b: u32| wgpu::BindGroupLayoutEntry {
        binding: b,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    };
    let ubuf = |b: u32| wgpu::BindGroupLayoutEntry {
        binding: b,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let view_of = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());

    // --- Terrain pipeline (TERRAIN_WGSL: 16 bindings, 0..=15) ---
    let terrain_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terrain uniforms"),
        size: std::mem::size_of::<TerrainUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let terrain_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("terrain layout"),
        entries: &[
            ubuf(0),
            tex_f(1),
            smp(2),
            tex_f(3),
            tex_f(4),
            tex_f(5),
            tex_f(6),
            tex_f(7),
            tex_u(8),
            tex_u(9),
            tex_u(10),
            tex_f(11),
            tex_f(12),
            tex_f(13),
            tex_f(14),
            tex_f(15),
        ],
    });
    let terrain_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("terrain bind"),
        layout: &terrain_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: terrain_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view_of(&atlas_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&atlas_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&view_of(&idmap_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&view_of(&nrm_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&view_of(&cmap_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&view_of(&atlas_nrm_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&view_of(&city_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&view_of(&pid_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&view_of(&owner_lut_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::TextureView(&view_of(&state_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&view_of(&scol_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(&view_of(&water_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 13,
                resource: wgpu::BindingResource::TextureView(&view_of(&cwater_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 14,
                resource: wgpu::BindingResource::TextureView(&view_of(&terrain_cmap_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 15,
                resource: wgpu::BindingResource::TextureView(&view_of(&height_tex)),
            },
        ],
    });
    let terrain_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("terrain shader"),
        source: wgpu::ShaderSource::Wgsl(TERRAIN_WGSL.into()),
    });
    let terrain_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("terrain pl"),
        bind_group_layouts: &[&terrain_layout],
        push_constant_ranges: &[],
    });
    let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("terrain pipeline"),
        layout: Some(&terrain_pl),
        vertex: wgpu::VertexState {
            module: &terrain_shader,
            entry_point: "vs",
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &terrain_shader,
            entry_point: "fs",
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    // --- Water pipeline (WATER_WGSL: 9 bindings, 0..=8) ---
    let water_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("water layout"),
        entries: &[
            ubuf(0),
            tex_f(1),
            tex_f(2),
            tex_f(3),
            tex_f(4),
            smp(5),
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::Cube,
                    multisampled: false,
                },
                count: None,
            },
            tex_f(7),
            tex_f(8),
        ],
    });
    let water_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water uniforms"),
        size: 256,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let water_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("water bind"),
        layout: &water_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: water_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view_of(&height_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&view_of(&cwater_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&view_of(&lean1_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&view_of(&lean2_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(&atlas_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&cube_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&view_of(&water_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&view_of(&waterspec_tex)),
            },
        ],
    });
    let water_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("water shader"),
        source: wgpu::ShaderSource::Wgsl(WATER_WGSL.into()),
    });
    let water_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("water pl"),
        bind_group_layouts: &[&water_layout],
        push_constant_ranges: &[],
    });
    let water_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("water pipeline"),
        layout: Some(&water_pl),
        vertex: wgpu::VertexState {
            module: &water_shader,
            entry_point: "vs",
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 8,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &water_shader,
            entry_point: "fs",
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                }),
                write_mask: wgpu::ColorWrites::COLOR,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    // --- River pipeline (RIVER_WGSL: 8 bindings, 0..=7) ---
    let river_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("river layout"),
        entries: &[
            ubuf(0),
            tex_f(1),
            smp(2),
            tex_f(3),
            tex_f(4),
            tex_f(5),
            tex_f(6),
            tex_f(7),
        ],
    });
    let river_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("river uniforms"),
        size: 160,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let river_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("river bind"),
        layout: &river_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: river_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view_of(&river_col_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&atlas_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&view_of(&cwater_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&view_of(&river_masks_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&view_of(&river_nrm_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&view_of(&lean1_tex)),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&view_of(&lean2_tex)),
            },
        ],
    });
    let river_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("river shader"),
        source: wgpu::ShaderSource::Wgsl(RIVER_WGSL.into()),
    });
    let river_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("river pl"),
        bind_group_layouts: &[&river_layout],
        push_constant_ranges: &[],
    });
    let river_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("river pipeline"),
        layout: Some(&river_pl),
        vertex: wgpu::VertexState {
            module: &river_shader,
            entry_point: "vs",
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 32,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &river_shader,
            entry_point: "fs",
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                }),
                write_mask: wgpu::ColorWrites::COLOR,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    // --- Hardware-instanced unit marker pipeline (MARKER_WGSL) ---
    let marker_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("marker layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let marker_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("marker uniforms"),
        size: std::mem::size_of::<MarkerUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let marker_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("marker bind"),
        layout: &marker_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: marker_buf.as_entire_binding(),
        }],
    });
    let marker_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("marker shader"),
        source: wgpu::ShaderSource::Wgsl(MARKER_WGSL.into()),
    });
    let marker_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("marker pl"),
        bind_group_layouts: &[&marker_layout],
        push_constant_ranges: &[],
    });
    let marker_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("marker pipeline"),
        layout: Some(&marker_pl),
        vertex: wgpu::VertexState {
            module: &marker_shader,
            entry_point: "vs",
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<MarkerInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &marker_shader,
            entry_point: "fs",
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    // --- UI textured-quad pipeline (UI_WGSL) ---
    let ui_bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ui bind layout"),
        entries: &[tex_f(0), smp(1)],
    });
    let ui_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ui layout"),
        bind_group_layouts: &[&ui_bind_layout],
        push_constant_ranges: &[],
    });
    let ui_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ui shader"),
        source: wgpu::ShaderSource::Wgsl(UI_WGSL.into()),
    });
    let ui_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ui pipeline"),
        layout: Some(&ui_layout),
        vertex: wgpu::VertexState {
            module: &ui_shader,
            entry_point: "vs",
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 36,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32],
            }],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &ui_shader,
            entry_point: "fs",
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::SrcAlpha,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent::OVER,
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    });

    // --- Static geometry buffers (zero-copy via bytemuck) ---
    let terrain_vbuf = upload_buffer_bytes(
        &device,
        &queue,
        "terrain verts",
        wgpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(&terrain_mesh.verts),
        12,
    );
    let terrain_ibuf = upload_buffer_bytes(
        &device,
        &queue,
        "terrain idx",
        wgpu::BufferUsages::INDEX,
        bytemuck::cast_slice(&terrain_mesh.chunk_indices),
        4,
    );
    let terrain_chunks = terrain_mesh.chunks;

    let (wf, hf) = (mw as f32, mh as f32);
    let water_verts: [f32; 8] = [0.0, 0.0, wf, 0.0, 0.0, hf, wf, hf];
    let water_idx: [u32; 6] = [0, 2, 1, 1, 2, 3];
    let water_vbuf = upload_buffer_bytes(
        &device,
        &queue,
        "water verts",
        wgpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(&water_verts),
        32,
    );
    let water_ibuf = upload_buffer_bytes(
        &device,
        &queue,
        "water idx",
        wgpu::BufferUsages::INDEX,
        bytemuck::cast_slice(&water_idx),
        24,
    );
    let water_indices = water_idx.len() as u32;

    let (river_verts, river_idx) = river_mesh;
    let river_indices = if river_verts.is_empty() {
        0
    } else {
        river_idx.len() as u32
    };
    let river_vbuf = upload_buffer_bytes(
        &device,
        &queue,
        "river verts",
        wgpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(&river_verts),
        32,
    );
    let river_ibuf = upload_buffer_bytes(
        &device,
        &queue,
        "river idx",
        wgpu::BufferUsages::INDEX,
        bytemuck::cast_slice(&river_idx),
        4,
    );

    let marker_vbuf = upload_buffer_bytes(
        &device,
        &queue,
        "marker instances",
        wgpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(markers),
        std::mem::size_of::<MarkerInstance>() as u64,
    );
    let marker_count = markers.len() as u32;

    let tex_cache = GpuTextureCache::new(
        Arc::clone(&device),
        Arc::clone(&queue),
        ui_bind_layout,
        sampler,
    );

    let gpu = Gpu {
        surface,
        device,
        queue,
        surface_config,
        terrain_pipeline,
        terrain_bind,
        terrain_buf,
        terrain_vbuf,
        terrain_ibuf,
        terrain_chunks,
        water_pipeline,
        water_bind,
        water_buf,
        water_vbuf,
        water_ibuf,
        water_indices,
        river_pipeline,
        river_bind,
        river_buf,
        river_vbuf,
        river_ibuf,
        river_indices,
        marker_pipeline,
        marker_bind,
        marker_buf,
        marker_vbuf,
        marker_count,
        ui_pipeline,
        owner_lut_tex,
        owner_lut_h,
        cmap_tex,
    };

    Ok((gpu, tex_cache))
}

impl Gpu {
    /// Reconfigure the swapchain surface for a new physical window size.
    pub fn resize(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        self.surface_config.width = size.width.max(1);
        self.surface_config.height = size.height.max(1);
        self.surface.configure(&self.device, &self.surface_config);
    }

    /// Re-upload the packed 8192-wide province owner index LUT texture after
    /// ownership changes.
    #[allow(dead_code)]
    pub fn upload_owner_lut(&self, view: &MapView) {
        let total = (LUT_W * self.owner_lut_h) as usize;
        let mut owner_data = vec![0u32; total];
        let copy_len = view.owner_idx_lut.len().min(total);
        owner_data[..copy_len].copy_from_slice(&view.owner_idx_lut[..copy_len]);
        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &self.owner_lut_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&owner_data),
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(LUT_W * 4),
                rows_per_image: Some(self.owner_lut_h),
            },
            wgpu::Extent3d {
                width: LUT_W,
                height: self.owner_lut_h,
                depth_or_array_layers: 1,
            },
        );

        // Repaint captured provinces in the political fill (cheap: one small
        // rectangle per province that changed controller this frame).
        for patch in &view.pending_cmap_patches {
            self.queue.write_texture(
                wgpu::ImageCopyTexture {
                    texture: &self.cmap_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: patch.x,
                        y: patch.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &patch.data,
                wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(patch.w * 4),
                    rows_per_image: Some(patch.h),
                },
                wgpu::Extent3d {
                    width: patch.w,
                    height: patch.h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Copy `tex` back to CPU memory and write a 24-bit BMP to `path`,
    /// handling both BGRA (`Bgra8Unorm` / `Bgra8UnormSrgb`) and RGBA formats.
    pub fn save_screenshot(&self, tex: &wgpu::Texture, path: &str) -> Result<(), String> {
        let w = tex.width();
        let h = tex.height();
        let row_bytes = w as usize * 4;
        let stride = (row_bytes + 255) & !255;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shot"),
            size: (stride * h as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &buf,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(stride as u32),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(enc.finish()));

        let slice = buf.slice(..);
        let (send, recv) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = send.send(r);
        });
        self.device.poll(wgpu::Maintain::Wait);
        recv.recv()
            .map_err(|e| format!("screenshot map channel: {e}"))?
            .map_err(|e| format!("screenshot map: {e}"))?;

        let pixels = {
            let data = slice.get_mapped_range();
            let mut pixels = Vec::with_capacity(row_bytes * h as usize);
            for row in 0..h as usize {
                pixels.extend_from_slice(&data[row * stride..row * stride + row_bytes]);
            }
            pixels
        };
        buf.unmap();

        let bgra = matches!(
            tex.format(),
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        crate::shot::write_bmp(Path::new(path), w, h, &pixels, bgra)
    }
}


