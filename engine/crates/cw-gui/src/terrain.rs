//! The 3D terrain layer — the engine's own map model, fed by the
//! shipped `map/` rasters + `gfx/FX/pdxmap.shader` (the game's own
//! shader source!) and the terrain table in `common/terrain/00_terrain.txt`.
//!
//! * height = `heightmap.bmp` value × **0.1** (pdxmap.shader VS
//!   `vHeight *= 0.01f` × the mesh builder sub_101907dc0's int16 ×10
//!   heights; CMap::GetProvince's world height ×0.1 — three pins)
//! * `WATER_HEIGHT = 9.5`, water depth fog 5.3..13,
//!   `WATER_COLOR_LIGHTNESS = 0.5` (constants.fxh)
//! * **tile table**: `common/terrain/00_terrain.txt` is the authoritative
//!   `terrain = { name = { type = .. color = { N } texture = M } }`
//!   mapping from a `terrain.bmp` **palette index** N to an atlas tile M.
//!   (This replaces the earlier hand-made `tile_of()` guess model; the
//!   table is shipped data, i.e. ground truth.)
//! * **the ID map is 4-channel**: each texel stores the tile indices of
//!   the 2×2 pixel block around it (the shader's `calculate_map_tex_index`
//!   decodes 4 ids and bilinearly blends them in *atlas* space), with
//!   the engine's "+100 on the third channel when all four agree"
//!   fast-path encoding.
//! * normals: the shipped `world_normal.bmp` (`.rbg − 0.5`) plus the
//!   per-tile detail normal `atlas_normal0.dds` (`RotateVectorByVector`).

use cw_map::{Bmp, Bmp8};
use std::path::Path;

#[allow(dead_code)]
/// `MAP_NUM_TILES` — the atlas is a 4×4 grid of tiles.
pub const MAP_NUM_TILES: u32 = 4;
#[allow(dead_code)]
/// `TEXELS_PER_TILE` — 512² per tile ⇒ 2048² atlas.
pub const TEXELS_PER_TILE: u32 = 512;
/// `TERRAIN_TILE_FREQ` — the world-space tiling frequency.
pub const TERRAIN_TILE_FREQ: f32 = 128.0;
#[allow(dead_code)]
/// `ATLAS_TEXEL_POW2_EXPONENT` (log2 of the full atlas width).
pub const ATLAS_TEXEL_POW2_EXPONENT: f32 = 11.0;

pub const WATER_HEIGHT: f32 = 9.5;
#[allow(dead_code)]
pub const WATER_FOG_MIN: f32 = 5.3;
#[allow(dead_code)]
pub const WATER_FOG_MAX: f32 = 13.0;
pub const WATER_COLOR_LIGHTNESS: f32 = 0.5;
pub const COLORMAP_OVERLAY_STRENGTH: f32 = 0.75;
#[allow(dead_code)]
pub const COLORMAP_MUD_OVERLAY_STRENGTH: f32 = 0.5;

/// The engine's "no tile" marker in the terrain table (`terrain_14`
/// lakes ships `texture = 255`): such pixels carry no atlas tile and
/// are covered by the water pass instead.
pub const NO_TILE: u8 = 255;

/// Parsed `common/terrain/00_terrain.txt` — the graphical terrain table
/// (palette index → atlas tile), plus the category per index (so the
/// water class is known without re-reading definition.csv).
#[derive(Debug, Clone)]
pub struct TerrainTable {
    /// palette index → atlas tile index (0..15).
    pub tile: [u8; 256],
    /// palette index → `is_water` (from its category block).
    pub water: [bool; 256],
    /// palette index → category name (diagnostics).
    pub category: [Option<String>; 256],
    /// how many `terrain = { .. }` entries resolved.
    pub entries: usize,
}

impl Default for TerrainTable {
    fn default() -> Self {
        TerrainTable {
            tile: [NO_TILE; 256],
            water: [false; 256],
            category: std::array::from_fn(|_| None),
            entries: 0,
        }
    }
}

impl TerrainTable {
    pub fn load(game_dir: &Path) -> TerrainTable {
        let mut t = TerrainTable::default();
        let path = game_dir.join("common/terrain/00_terrain.txt");
        let Ok(data) = std::fs::read(&path) else {
            eprintln!("terrain table missing: {}", path.display());
            return t;
        };
        let Ok(parsed) = cw_parser::text::parse(&data, 0) else {
            return t;
        };
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        // 1) categories = { <name> = { is_water = yes .. } }
        let mut water_cat: std::collections::HashMap<String, bool> = Default::default();
        for m in doc.members(doc.root()) {
            let Some(key) = m.key.as_deref() else { continue };
            if key != "categories" {
                continue;
            }
            for c in doc.members(m.idx) {
                let Some(name) = c.key.clone() else { continue };
                let mut is_water = false;
                for cm in doc.members(c.idx) {
                    if cm.key.as_deref() == Some("is_water") {
                        is_water = doc
                            .plain(cm.idx)
                            .trim()
                            .eq_ignore_ascii_case("yes");
                    }
                }
                water_cat.insert(name, is_water);
            }
        }
        // 2) terrain = { <entry> = { type = .. color = { N } texture = M } }
        for m in doc.members(doc.root()) {
            if m.key.as_deref() != Some("terrain") {
                continue;
            }
            for e in doc.members(m.idx) {
                let (mut color, mut texture, mut typ) = (None, None, String::new());
                for em in doc.members(e.idx) {
                    match em.key.as_deref() {
                        Some("type") => typ = doc.plain(em.idx).trim().to_string(),
                        Some("color") => {
                            color = doc
                                .elements(em.idx)
                                .next()
                                .and_then(|x| doc.plain(x.idx).trim().parse::<u16>().ok())
                        }
                        Some("texture") => {
                            texture = doc
                                .plain(em.idx)
                                .trim()
                                .parse::<u16>()
                                .ok()
                        }
                        _ => {}
                    }
                }
                let (Some(c), Some(tx)) = (color, texture) else { continue };
                let (c, tx) = (c as usize, tx as u8);
                if c >= 256 {
                    continue;
                }
                t.tile[c] = tx;
                t.water[c] = water_cat.get(&typ).copied().unwrap_or(false);
                t.category[c] = Some(typ.clone());
                t.entries += 1;
            }
        }
        t
    }

    #[allow(dead_code)]
    #[inline]
    pub fn tile_of(&self, palette: u8) -> u8 {
        self.tile[palette as usize]
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_water(&self, palette: u8) -> bool {
        self.water[palette as usize]
    }
}

pub struct TerrainData {
    pub width: u32,
    pub height: u32,
    /// heightmap value per texel (top-down rows to match pid_buf).
    pub height_val: Vec<u8>,
    /// 255 = water, 0 = land (R8Unorm-ready; per the terrain table's
    /// category `is_water`). Freed after GPU upload via `free_upload_rasters`.
    pub water: Vec<u8>,
    /// the 4-channel ID map the shader reads (RGBA8, engine encoding).
    /// Freed after GPU upload via `free_upload_rasters`.
    pub id_map: Vec<u8>,
    /// the shipped world normal (2816×1024), RGBA rows.
    /// Freed after GPU upload via `free_upload_rasters`.
    pub normal: Vec<u8>,
    pub normal_w: u32,
    pub normal_h: u32,
    /// per-province centroid in texel coords (top-down).
    pub centroids: Vec<(f32, f32)>,
    /// the terrain table (for diagnostics/reporting).
    #[allow(dead_code)]
    pub table: TerrainTable,
}

impl TerrainData {
    pub fn load(
        game_dir: &Path,
        pid_buf: &[u32],
        width: u32,
        height: u32,
    ) -> Result<TerrainData, String> {
        let map_dir = game_dir.join("map");
        let hm_path = map_dir.join("heightmap.bmp");
        let tm_path = map_dir.join("terrain.bmp");
        let wn_path = map_dir.join("world_normal.bmp");

        // Load the three map BMPs and the terrain table in parallel.
        let (hm, tm, wn, table) = std::thread::scope(|s| {
            let h_hm = s.spawn(|| Bmp8::load(&hm_path));
            let h_tm = s.spawn(|| Bmp8::load(&tm_path));
            let h_wn = s.spawn(|| Bmp::load(&wn_path));
            let table = TerrainTable::load(game_dir);
            (
                h_hm.join().expect("heightmap loader panicked"),
                h_tm.join().expect("terrain loader panicked"),
                h_wn.join().expect("world_normal loader panicked"),
                table,
            )
        });
        let hm = hm?;
        let tm = tm?;
        let wn = wn?;
        let width = if width == 0 { hm.width } else { width };
        let height = if height == 0 { hm.height } else { height };
        if hm.width != width || hm.height != height {
            return Err(format!(
                "heightmap {}×{} != map {}×{}",
                hm.width, hm.height, width, height
            ));
        }
        if tm.width != width || tm.height != height {
            return Err(format!(
                "terrain {}×{} != map {}×{}",
                tm.width, tm.height, width, height
            ));
        }

        let w = width as usize;
        let h = height as usize;
        let n = w * h;
        let workers = std::thread::available_parallelism()
            .map(|c| c.get())
            .unwrap_or(4)
            .clamp(1, 16);

        // Reuse hm.idx zero-copy when BMP row stride == width (5632 is a
        // multiple of 4, so no padding bytes exist).
        let height_val = if hm.idx.len() == n {
            hm.idx
        } else {
            let mut hv = vec![0u8; n];
            let hm_stride = (w + 3) & !3;
            for y in 0..h {
                hv[y * w..(y + 1) * w]
                    .copy_from_slice(&hm.idx[y * hm_stride..y * hm_stride + w]);
            }
            hv
        };

        // Build local tile_id (never retained on TerrainData) and R8Unorm-ready
        // water mask (0 / 255) in parallel across row bands.
        let mut tile_id = vec![NO_TILE; n];
        let mut water = vec![0u8; n];
        let water_u8: [u8; 256] =
            std::array::from_fn(|i| if table.water[i] { 255u8 } else { 0u8 });
        let tm_stride = (w + 3) & !3;
        if h > 0 && w > 0 {
            let band_rows = (h + workers - 1) / workers;
            let tile_lut = &table.tile;
            let tm_idx = &tm.idx;
            std::thread::scope(|s| {
                let mut tile_rest = tile_id.as_mut_slice();
                let mut water_rest = water.as_mut_slice();
                let mut y0 = 0usize;
                while y0 < h {
                    let rows = band_rows.min(h - y0);
                    let len = rows * w;
                    let (t_band, t_next) = tile_rest.split_at_mut(len);
                    let (w_band, w_next) = water_rest.split_at_mut(len);
                    tile_rest = t_next;
                    water_rest = w_next;
                    let start_y = y0;
                    s.spawn(move || {
                        for ry in 0..rows {
                            let src = &tm_idx[(start_y + ry) * tm_stride
                                ..(start_y + ry) * tm_stride + w];
                            let dst_t = &mut t_band[ry * w..(ry + 1) * w];
                            let dst_w = &mut w_band[ry * w..(ry + 1) * w];
                            for x in 0..w {
                                let p = src[x] as usize;
                                dst_t[x] = tile_lut[p];
                                dst_w[x] = water_u8[p];
                            }
                        }
                    });
                    y0 += rows;
                }
            });
        }
        drop(tm);

        // the 4-channel ID map — **instruction-verified** (sub_101916cf0,
        // pdxmaptexturegeneration.cpp:137; the tile-LUT write at
        // 0x101916ef7, the four corner stores at 0x101917193..0x1019171c1,
        // the `add r8b,0x64` all-same flag at 0x1019171e0):
        //   memory bytes  b0 = tile(x,y)   b1 = tile(x+1,y)
        //                 b2 = tile(x,y+1) b3 = tile(x+1,y+1)
        //   the upload is GL_BGRA (0x80E1) + GL_SRGB8_ALPHA8, so the
        //   GPU channels are .x=b2, .y=b1, .z=b0, .w=b3:
        //     R = tile(x,   y+1) = LU'     G = tile(x+1, y  ) = RU
        //     B = tile(x,   y  ) = the kingpin — carries +100 when all
        //         four corners agree (vAllSame = saturate(IDs.z-98))
        //     A = tile(x+1, y+1) = RD
        //
        // Parallelized across row bands with interior (x < w-1 && y < h-1)
        // split from the 1px right/bottom border to eliminate 46M `.min()` clamps.
        let mut id_map = vec![0u8; n * 4];
        if h > 0 && w > 0 {
            let band_rows = (h + workers - 1) / workers;
            let tile_ref = tile_id.as_slice();
            std::thread::scope(|s| {
                let mut id_rest = id_map.as_mut_slice();
                let mut y0 = 0usize;
                while y0 < h {
                    let rows = band_rows.min(h - y0);
                    let (id_band, id_next) = id_rest.split_at_mut(rows * w * 4);
                    id_rest = id_next;
                    let start_y = y0;
                    s.spawn(move || {
                        for ry in 0..rows {
                            let y = start_y + ry;
                            let row0 = &tile_ref[y * w..(y + 1) * w];
                            let row1 = if y + 1 < h {
                                &tile_ref[(y + 1) * w..(y + 2) * w]
                            } else {
                                row0
                            };
                            let dst = &mut id_band[ry * w * 4..(ry + 1) * w * 4];
                            // Interior columns: 0..w-1 (no x+1 clamp needed)
                            for x in 0..w - 1 {
                                let mut lu = row0[x];
                                let mut ru = row0[x + 1];
                                let mut ld = row1[x];
                                let mut rd = row1[x + 1];
                                // Replace NO_TILE (255, water/lakes) at coastal 2x2 corners with
                                // a valid land neighbor so bilinear atlas blending never decodes
                                // out-of-atlas tile index 255 along coastlines.
                                if lu == NO_TILE || ru == NO_TILE || ld == NO_TILE || rd == NO_TILE {
                                    let fallback = [lu, ru, ld, rd]
                                        .into_iter()
                                        .find(|&t| t < 16)
                                        .unwrap_or(0);
                                    if lu == NO_TILE { lu = fallback; }
                                    if ru == NO_TILE { ru = fallback; }
                                    if ld == NO_TILE { ld = fallback; }
                                    if rd == NO_TILE { rd = fallback; }
                                }
                                let same = lu == ru && lu == ld && lu == rd;
                                let o = x * 4;
                                dst[o] = ld;
                                dst[o + 1] = ru;
                                dst[o + 2] = if same { lu.saturating_add(100) } else { lu };
                                dst[o + 3] = rd;
                            }
                            // Rightmost column: x = w - 1 (ru == lu, rd == ld)
                            let x = w - 1;
                            let mut lu = row0[x];
                            let mut ld = row1[x];
                            if lu == NO_TILE || ld == NO_TILE {
                                let fallback = [lu, ld].into_iter().find(|&t| t < 16).unwrap_or(0);
                                if lu == NO_TILE { lu = fallback; }
                                if ld == NO_TILE { ld = fallback; }
                            }
                            let same = lu == ld;
                            let o = x * 4;
                            dst[o] = ld;
                            dst[o + 1] = lu;
                            dst[o + 2] = if same { lu.saturating_add(100) } else { lu };
                            dst[o + 3] = ld;
                        }
                    });
                    y0 += rows;
                }
            });
        }
        drop(tile_id);

        // the shipped world normal, same row convention (parallel RGBA expansion)
        let normal_w = wn.width;
        let normal_h = wn.height;
        let nw = normal_w as usize;
        let nh = normal_h as usize;
        let mut normal = vec![0u8; nw * nh * 4];
        if nh > 0 && nw > 0 {
            let band_rows = (nh + workers - 1) / workers;
            let wn_ref = &wn;
            std::thread::scope(|s| {
                let mut nrm_rest = normal.as_mut_slice();
                let mut y0 = 0usize;
                while y0 < nh {
                    let rows = band_rows.min(nh - y0);
                    let (band, next) = nrm_rest.split_at_mut(rows * nw * 4);
                    nrm_rest = next;
                    let start_y = y0;
                    s.spawn(move || {
                        for ry in 0..rows {
                            let y = (start_y + ry) as u32;
                            let dst = &mut band[ry * nw * 4..(ry + 1) * nw * 4];
                            for x in 0..nw {
                                let (r, g, b) = wn_ref.px(x as u32, y);
                                let o = x * 4;
                                dst[o] = r;
                                dst[o + 1] = g;
                                dst[o + 2] = b;
                                dst[o + 3] = 255;
                            }
                        }
                    });
                    y0 += rows;
                }
            });
        }
        drop(wn);

        // province centroids from the pid raster (parallel row-band reduction)
        let max_pid = pid_buf.iter().copied().max().unwrap_or(0) as usize;
        let mut sum = vec![(0u64, 0u64, 0u64); max_pid + 1];
        if h > 0 && w > 0 && pid_buf.len() >= n {
            let band_rows = (h + workers - 1) / workers;
            let locals: Vec<Vec<(u64, u64, u64)>> = std::thread::scope(|s| {
                let mut handles = Vec::new();
                let mut y0 = 0usize;
                while y0 < h {
                    let rows = band_rows.min(h - y0);
                    let start_y = y0;
                    handles.push(s.spawn(move || {
                        let mut local = vec![(0u64, 0u64, 0u64); max_pid + 1];
                        for y in start_y..start_y + rows {
                            let row = &pid_buf[y * w..(y + 1) * w];
                            let y64 = y as u64;
                            for (x, &pid) in row.iter().enumerate() {
                                if pid != 0 {
                                    let acc = &mut local[pid as usize];
                                    acc.0 += x as u64;
                                    acc.1 += y64;
                                    acc.2 += 1;
                                }
                            }
                        }
                        local
                    }));
                    y0 += rows;
                }
                handles
                    .into_iter()
                    .map(|h| h.join().expect("centroid thread panicked"))
                    .collect()
            });
            for local in locals {
                for (dst, src) in sum.iter_mut().zip(local.into_iter()) {
                    dst.0 += src.0;
                    dst.1 += src.1;
                    dst.2 += src.2;
                }
            }
        }
        let centroids: Vec<(f32, f32)> = sum
            .iter()
            .map(|s| {
                if s.2 > 0 {
                    ((s.0 as f64 / s.2 as f64) as f32, (s.1 as f64 / s.2 as f64) as f32)
                } else {
                    (0.0, 0.0)
                }
            })
            .collect();
        eprintln!(
            "terrain table: {} entries ({} water categories)",
            table.entries,
            table.water.iter().filter(|w| **w).count()
        );
        Ok(TerrainData {
            width,
            height,
            height_val,
            water,
            id_map,
            normal,
            normal_w,
            normal_h,
            centroids,
            table,
        })
    }

    /// Release the CPU-side GPU upload rasters (`id_map`, `normal`, `water` —
    /// ~69 MB total) once they have been uploaded to wgpu textures.
    /// Retains `height_val`, `width`, `height`, `normal_w`, `normal_h`,
    /// `centroids`, and `table`.
    pub fn free_upload_rasters(&mut self) {
        self.id_map = Vec::new();
        self.normal = Vec::new();
        self.water = Vec::new();
    }

    /// The engine height at a texel (value × 0.1).
    #[inline]
    pub fn height_at(&self, x: u32, y: u32) -> f32 {
        if x >= self.width || y >= self.height {
            return 0.0;
        }
        self.height_val[(y * self.width + x) as usize] as f32 * 0.1
    }

    /// Bilinear height (the engine interpolates the heightfield for
    /// the camera floor and unit placement).
    #[allow(dead_code)]
    pub fn height_bilinear(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (
            x.clamp(0.0, self.width as f32 - 1.001),
            y.clamp(0.0, self.height as f32 - 1.001),
        );
        let (x0, y0) = (x as u32, y as u32);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let h = |xx: u32, yy: u32| self.height_at(xx, yy);
        let a = h(x0, y0) + (h(x0 + 1, y0) - h(x0, y0)) * fx;
        let b = h(x0, y0 + 1) + (h(x0 + 1, y0 + 1) - h(x0, y0 + 1)) * fx;
        a + (b - a) * fy
    }
}

/// Number of indices in one full 64×64 terrain chunk (`64 * 64 * 6 = 24,576`).
pub const FULL_INDEX_COUNT: u32 = TerrainMesh::QUADS_PER_SIDE * TerrainMesh::QUADS_PER_SIDE * 6;
/// Index offset inside [`TerrainMesh::chunk_indices`] where the 2-triangle
/// flat-chunk quad starts (`24,576`).
pub const FLAT_INDEX_OFFSET: u32 = FULL_INDEX_COUNT;
/// Number of indices in the 2-triangle flat-chunk quad (`6`).
pub const FLAT_INDEX_COUNT: u32 = 6;

/// Per-chunk draw metadata for frustum culling and flat-chunk 2-triangle fast path.
#[derive(Clone, Copy, Debug)]
pub struct TerrainChunk {
    /// `base_vertex` offset passed to `wgpu::RenderPass::draw_indexed`.
    pub base_vertex: i32,
    /// World-space AABB minimum corner `[x, y, z]`.
    pub min: [f32; 3],
    /// World-space AABB maximum corner `[x, y, z]`.
    pub max: [f32; 3],
    /// True when every vertex in the chunk has identical `y` (`min[1] == max[1]`),
    /// so drawing `FLAT_INDEX_OFFSET..FLAT_INDEX_OFFSET + FLAT_INDEX_COUNT` (2 triangles)
    /// is geometrically and shading-wise identical to the full 8,192-triangle grid.
    pub flat: bool,
}

/// The engine's terrain mesh, **structure-faithful**: a grid of
/// chunks, each 64×64 cells (`QuadsPerSide`) built from a shared
/// 65×65-vertex template (sub_101907650), so the vertex count and
/// triangle layout match the shipping renderer.
///
/// Uses a single shared 49.16 KB `u16` index buffer (`chunk_indices`)
/// indexed with per-chunk `base_vertex`, and drops the redundant `uv_in`
/// attribute (reconstructed in `TERRAIN_WGSL` from `position.xz`).
pub struct TerrainMesh {
    /// Interleaved world positions `[x, y, z]` (3 `f32`s = 12 bytes/vert).
    pub verts: Vec<f32>,
    /// Shared `u16` index template:
    /// * `0..FULL_INDEX_COUNT` (24,576): 64×64 grid (8,192 triangles)
    /// * `FLAT_INDEX_OFFSET..FLAT_INDEX_OFFSET + FLAT_INDEX_COUNT` (6): 2-triangle flat quad
    pub chunk_indices: Vec<u16>,
    /// Per-chunk metadata (base_vertex + AABB + flat flag).
    pub chunks: Vec<TerrainChunk>,
    /// chunk size in cells.
    #[allow(dead_code)]
    pub chunk: u32,
}

#[allow(dead_code)]
impl TerrainMesh {
    pub const QUADS_PER_SIDE: u32 = 64;
    pub const VERTS_PER_SIDE: u32 = Self::QUADS_PER_SIDE + 1;
    pub const VERTS_PER_CHUNK: u32 = Self::VERTS_PER_SIDE * Self::VERTS_PER_SIDE;
    pub const FULL_INDEX_COUNT: u32 = FULL_INDEX_COUNT;
    pub const FLAT_INDEX_OFFSET: u32 = FLAT_INDEX_OFFSET;
    pub const FLAT_INDEX_COUNT: u32 = FLAT_INDEX_COUNT;

    /// Build the chunked mesh. `step` = map texels per mesh cell: the
    /// engine decimates per LOD (its finest chunks are 1 texel/cell);
    /// a single global step keeps the vertex count compact while
    /// staying visually exact. Chunk vertices and AABBs are generated
    /// in parallel across CPU cores via `std::thread::scope`.
    pub fn build(t: &TerrainData, step: u32) -> TerrainMesh {
        let step = step.max(1);
        let cell = TerrainMesh::QUADS_PER_SIDE;
        let stride = cell + 1;
        let verts_per_chunk = (stride * stride) as usize;
        let floats_per_chunk = verts_per_chunk * 3;
        let w = (t.width + step - 1) / step;
        let h = (t.height + step - 1) / step;
        let cx = (w + cell - 1) / cell;
        let cy = (h + cell - 1) / cell;
        let num_chunks = (cx * cy) as usize;

        let mut verts = vec![0.0f32; num_chunks * floats_per_chunk];
        let mut chunks = vec![
            TerrainChunk {
                base_vertex: 0,
                min: [0.0; 3],
                max: [0.0; 3],
                flat: false,
            };
            num_chunks
        ];

        if num_chunks > 0 && t.width > 0 && t.height > 0 {
            let workers = std::thread::available_parallelism()
                .map(|c| c.get())
                .unwrap_or(4)
                .clamp(1, 16)
                .min(num_chunks);
            let band_chunks = (num_chunks + workers - 1) / workers;
            std::thread::scope(|s| {
                let mut v_rest = verts.as_mut_slice();
                let mut c_rest = chunks.as_mut_slice();
                let mut c0 = 0usize;
                while c0 < num_chunks {
                    let count = band_chunks.min(num_chunks - c0);
                    let (v_band, v_next) = v_rest.split_at_mut(count * floats_per_chunk);
                    let (c_band, c_next) = c_rest.split_at_mut(count);
                    v_rest = v_next;
                    c_rest = c_next;
                    let start_c = c0;
                    s.spawn(move || {
                        let max_tx = t.width - 1;
                        let max_ty = t.height - 1;
                        let max_gx = w - 1;
                        let max_gy = h - 1;
                        for k in 0..count {
                            let ci = start_c + k;
                            let cxi = (ci as u32) % cx;
                            let cyi = (ci as u32) / cx;
                            let gx0 = cxi * cell;
                            let gy0 = cyi * cell;
                            let dst = &mut v_band[k * floats_per_chunk..(k + 1) * floats_per_chunk];

                            let mut min_x = f32::INFINITY;
                            let mut min_y = f32::INFINITY;
                            let mut min_z = f32::INFINITY;
                            let mut max_x = f32::NEG_INFINITY;
                            let mut max_y = f32::NEG_INFINITY;
                            let mut max_z = f32::NEG_INFINITY;

                            let mut vo = 0usize;
                            for j in 0..=cell {
                                let gy = (gy0 + j).min(max_gy);
                                let ty = (gy * step).min(max_ty);
                                let zf = ty as f32;
                                if zf < min_z {
                                    min_z = zf;
                                }
                                if zf > max_z {
                                    max_z = zf;
                                }
                                let row_off = (ty * t.width) as usize;
                                for i in 0..=cell {
                                    let gx = (gx0 + i).min(max_gx);
                                    let tx = (gx * step).min(max_tx);
                                    let xf = tx as f32;
                                    let yf = t.height_val[row_off + tx as usize] as f32 * 0.1;
                                    if xf < min_x {
                                        min_x = xf;
                                    }
                                    if xf > max_x {
                                        max_x = xf;
                                    }
                                    if yf < min_y {
                                        min_y = yf;
                                    }
                                    if yf > max_y {
                                        max_y = yf;
                                    }
                                    dst[vo] = xf;
                                    dst[vo + 1] = yf;
                                    dst[vo + 2] = zf;
                                    vo += 3;
                                }
                            }
                            c_band[k] = TerrainChunk {
                                base_vertex: (ci * verts_per_chunk) as i32,
                                min: [min_x, min_y, min_z],
                                max: [max_x, max_y, max_z],
                                flat: min_y == max_y,
                            };
                        }
                    });
                    c0 += count;
                }
            });
        }

        // Single shared u16 index buffer: 24,576 full-grid indices + 6 flat-quad indices = 49.16 KB.
        let mut chunk_indices =
            Vec::with_capacity((FULL_INDEX_COUNT + FLAT_INDEX_COUNT) as usize);
        for j in 0..cell {
            for i in 0..cell {
                let v0 = (j * stride + i) as u16;
                let v1 = v0 + 1;
                let v2 = v0 + stride as u16;
                let v3 = v2 + 1;
                chunk_indices.extend_from_slice(&[v0, v2, v1, v1, v2, v3]);
            }
        }
        debug_assert_eq!(chunk_indices.len() as u32, FLAT_INDEX_OFFSET);
        // Flat quad spanning the 4 chunk corners with identical winding (tl, bl, tr, tr, bl, br).
        let tl = 0u16;
        let tr = cell as u16;
        let bl = (cell * stride) as u16;
        let br = (cell * stride + cell) as u16;
        chunk_indices.extend_from_slice(&[tl, bl, tr, tr, bl, br]);

        TerrainMesh {
            verts,
            chunk_indices,
            chunks,
            chunk: cell,
        }
    }
}

/// 6-plane Gribb-Hartmann view frustum for wgpu/Metal NDC (`x, y in [-1, 1]`, `z in [0, 1]`).
///
/// Each plane `[a, b, c, d]` represents the inward-facing half-space
/// `a*x + b*y + c*z + d >= 0`.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    planes: [[f32; 4]; 6],
}

impl Frustum {
    /// Extract the 6 frustum clip planes from a **column-major** `view_proj`
    /// matrix (the exact `[[f32; 4]; 4]` returned by `camera::Mat4::col_major()`
    /// and uploaded to `TerrainUniforms::view_proj`, where `vp[col][row]` is
    /// element `(row, col)` and WGSL computes `clip = vp * vec4(pos, 1.0)`).
    ///
    /// Clip-space inequalities for wgpu/Metal (`z in [0, w]`):
    /// * Left:   `w + x >= 0`
    /// * Right:  `w - x >= 0`
    /// * Bottom: `w + y >= 0`
    /// * Top:    `w - y >= 0`
    /// * Near:   `z     >= 0`
    /// * Far:    `w - z >= 0`
    pub fn from_view_proj(vp: [[f32; 4]; 4]) -> Self {
        let r0 = [vp[0][0], vp[1][0], vp[2][0], vp[3][0]];
        let r1 = [vp[0][1], vp[1][1], vp[2][1], vp[3][1]];
        let r2 = [vp[0][2], vp[1][2], vp[2][2], vp[3][2]];
        let r3 = [vp[0][3], vp[1][3], vp[2][3], vp[3][3]];

        let norm = |p: [f32; 4]| -> [f32; 4] {
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            if len > 0.0 {
                [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
            } else {
                p
            }
        };
        let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];

        Frustum {
            planes: [
                norm(add(r3, r0)), // Left:   w + x >= 0
                norm(sub(r3, r0)), // Right:  w - x >= 0
                norm(add(r3, r1)), // Bottom: w + y >= 0
                norm(sub(r3, r1)), // Top:    w - y >= 0
                norm(r2),          // Near:   z     >= 0 (wgpu NDC Z in [0, 1])
                norm(sub(r3, r2)), // Far:    w - z >= 0
            ],
        }
    }

    /// Conservative AABB-vs-frustum visibility test (p-vertex test).
    /// Returns `false` only when the entire AABB lies strictly outside
    /// at least one frustum plane (zero false negatives).
    #[inline]
    pub fn intersects_aabb(&self, min: [f32; 3], max: [f32; 3]) -> bool {
        for &[a, b, c, d] in &self.planes {
            let px = if a >= 0.0 { max[0] } else { min[0] };
            let py = if b >= 0.0 { max[1] } else { min[1] };
            let pz = if c >= 0.0 { max[2] } else { min[2] };
            if a * px + b * py + c * pz + d < 0.0 {
                return false;
            }
        }
        true
    }
}

/// A unit-stack marker on the map (armies at their OOB province).
pub struct UnitMarker {
    pub pos: (f32, f32, f32), // world (x, y=height, z)
    pub color: [f32; 4],
    #[allow(dead_code)]
    pub count: u32,
}

/// Collect per-province division counts from the world's OOBs,
/// map to province centroids + owner colors.
pub fn unit_markers(
    world: &cw_world::World,
    terrain: &TerrainData,
    tag_colors: &dyn Fn(&str) -> [u8; 3],
) -> Vec<UnitMarker> {
    use std::collections::HashMap;
    let mut by_prov: HashMap<(i64, String), u32> = HashMap::new();
    for (tag, ctry) in &world.countries {
        for r in &ctry.oobs {
            if r.kind == cw_world::OobKind::Air || r.kind == cw_world::OobKind::Naval {
                continue; // land divisions only for the stack markers
            }
            if let Some(oob) = world.oobs.get(&r.name) {
                for div in &oob.divisions {
                    if let Some(pid) = div.location {
                        *by_prov.entry((pid, tag.clone())).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    by_prov
        .into_iter()
        .filter_map(|((pid, tag), count)| {
            let c = terrain.centroids.get(pid as usize).copied()?;
            if c == (0.0, 0.0) {
                return None;
            }
            let h = terrain.height_at(c.0 as u32, c.1 as u32);
            let [r, g, b] = tag_colors(&tag);
            Some(UnitMarker {
                pos: (c.0, h.max(WATER_HEIGHT) + 0.6, c.1),
                color: [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0],
                count,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;

    fn project_col_major(vp: [[f32; 4]; 4], p: [f32; 3]) -> [f32; 4] {
        let mut out = [0.0f32; 4];
        for row in 0..4 {
            out[row] = vp[0][row] * p[0]
                + vp[1][row] * p[1]
                + vp[2][row] * p[2]
                + vp[3][row];
        }
        out
    }

    #[test]
    fn frustum_target_inside_and_behind_outside() {
        let cam = Camera::new(5632.0, 2048.0);
        let vp = cam.view_proj(16.0 / 9.0).col_major();
        let frustum = Frustum::from_view_proj(vp);

        // Ground target must be strictly inside the frustum.
        let tgt = cam.ground_target();
        assert!(
            frustum.intersects_aabb(
                [tgt[0] - 1.0, tgt[1] - 1.0, tgt[2] - 1.0],
                [tgt[0] + 1.0, tgt[1] + 1.0, tgt[2] + 1.0],
            ),
            "camera ground_target {tgt:?} should be inside frustum"
        );

        // Box well behind the camera (+Z since yaw=0 looks along -Z) must be outside.
        let behind = [cam.pos[0], 0.0, cam.pos[2] + 500.0];
        assert!(
            !frustum.intersects_aabb(
                [behind[0] - 10.0, 0.0, behind[2] - 10.0],
                [behind[0] + 10.0, 20.0, behind[2] + 10.0],
            ),
            "point behind camera {behind:?} should be outside frustum"
        );

        // Far-left and far-right map edges abreast of the camera must be culled by left/right planes.
        assert!(!frustum.intersects_aabb([0.0, 0.0, 768.0], [128.0, 25.5, 896.0]));
        assert!(!frustum.intersects_aabb([5504.0, 0.0, 768.0], [5632.0, 25.5, 896.0]));
    }

    #[test]
    fn frustum_zero_false_negatives_on_chunk_grid() {
        let mut cam = Camera::new(5632.0, 2048.0);
        // Test multiple camera orientations (default, rotated, zoomed in).
        let configs = [
            (0.0f32, 0.85f32, 768.0f32),
            (0.7, 0.55, 220.0),
            (-1.2, 1.1, 1400.0),
        ];
        for (yaw, pitch, height) in configs {
            cam.yaw = yaw;
            cam.pitch = pitch;
            cam.pos[1] = height;
            let vp = cam.view_proj(16.0 / 9.0).col_major();
            let frustum = Frustum::from_view_proj(vp);

            let mut visible = 0usize;
            let mut culled = 0usize;
            // 44×16 chunk grid covering 5632×2048 (128×128 world units per chunk at step=2)
            for cy in 0..16 {
                for cx in 0..44 {
                    let min = [(cx * 128) as f32, 0.0, (cy * 128) as f32];
                    let max = [((cx + 1) * 128) as f32, 25.5, ((cy + 1) * 128) as f32];
                    let hit = frustum.intersects_aabb(min, max);
                    if hit {
                        visible += 1;
                    } else {
                        culled += 1;
                        // Verify no corner or center of a culled chunk falls inside wgpu clip volume.
                        for &x in &[min[0], (min[0] + max[0]) * 0.5, max[0]] {
                            for &y in &[min[1], max[1]] {
                                for &z in &[min[2], (min[2] + max[2]) * 0.5, max[2]] {
                                    let c = project_col_major(vp, [x, y, z]);
                                    let inside_clip = c[3] > 0.0
                                        && c[0] >= -c[3]
                                        && c[0] <= c[3]
                                        && c[1] >= -c[3]
                                        && c[1] <= c[3]
                                        && c[2] >= 0.0
                                        && c[2] <= c[3];
                                    assert!(
                                        !inside_clip,
                                        "false negative cull at ({x},{y},{z}) clip={c:?}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
            assert!(visible > 0, "must have visible chunks");
            assert!(culled > 0, "frustum culling must reject off-screen chunks");
        }
    }

    #[test]
    fn terrain_mesh_shared_indices_and_flat_chunks() {
        let w = 256u32;
        let h = 128u32;
        let mut height_val = vec![89u8; (w * h) as usize];
        // Put a hill in chunk (1, 0) (x in 128..256, y in 0..128)
        height_val[(10 * w + 150) as usize] = 180;
        let td = TerrainData {
            width: w,
            height: h,
            height_val,
            water: vec![255; (w * h) as usize],
            id_map: vec![0; (w * h * 4) as usize],
            normal: vec![0; 16],
            normal_w: 2,
            normal_h: 2,
            centroids: Vec::new(),
            table: TerrainTable::default(),
        };
        let mesh = TerrainMesh::build(&td, 2);
        // step=2 -> 128×64 grid -> 2×1 chunks
        assert_eq!(mesh.chunks.len(), 2);
        assert_eq!(mesh.verts.len(), 2 * 65 * 65 * 3);
        assert_eq!(mesh.chunk_indices.len() as u32, FLAT_INDEX_OFFSET + FLAT_INDEX_COUNT);
        assert_eq!(FLAT_INDEX_OFFSET, 24_576);
        assert_eq!(
            &mesh.chunk_indices[FLAT_INDEX_OFFSET as usize..],
            &[0u16, 64 * 65, 64, 64, 64 * 65, 64 * 65 + 64]
        );
        // Chunk 0 is flat sea (y == 8.9 everywhere); chunk 1 has the hill (max_y == 18.0).
        assert!(mesh.chunks[0].flat);
        assert_eq!(mesh.chunks[0].base_vertex, 0);
        assert!((mesh.chunks[0].min[1] - 8.9).abs() < 1e-5);
        assert_eq!(mesh.chunks[0].min[1], mesh.chunks[0].max[1]);

        assert!(!mesh.chunks[1].flat);
        assert_eq!(mesh.chunks[1].base_vertex, 65 * 65);
        assert!((mesh.chunks[1].max[1] - 18.0).abs() < 1e-5);
    }
}
