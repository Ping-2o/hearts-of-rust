//! The wgpu renderer: **a port of the game's own map shaders** —
#![allow(dead_code)]
//! `gfx/FX/pdxmap.shader` (terrain, `Effect terrain` = PDX_IMPROVED_BLINN_PHONG),
//! `PixelShaderUnderwater` (the ocean pass), plus the overlay/UI
//! pipelines for screens and text.
//!
//! Everything numeric below is quoted from shipped files:
//! * `constants.fxh` — the whole constant block (ambient maps, snow/mud,
//!   city lights, gradient borders, FOG_*, WATER_HEIGHT..)
//! * `standardfuncsgfx.fxh` — `calculate_map_tex_index`, `sample_terrain`,
//!   `GetOverlay`, `CalcGlobeNormal`, `DayNightFactor`, `NightifyColor`,
//!   `DayNightWithBlend`, `AmbientLight`, `CalculateSunDirection`,
//!   `CalculateSunLight`, `ImprovedBlinnPhong`, `ComposeLightSnow`,
//!   `CalculateDistanceFogFactor`, `ApplySnow`, `GetMudColor`
//! * `common/defines/00_graphics.lua` — GMT_OFFSET, DAY_NIGHT_FEATHER,
//!   SOUTH/NORTH_POLE_OFFSET, SUN/MOON heights+lats, AMBIENT_LIGHT_*,
//!   SUN/MOON_DIFFUSE_COLOR + intensities, LIGHT_HDR_RANGE

/// Uniforms for the hardware-instanced unit-marker billboard pass (80 bytes).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MarkerUniforms {
    pub view_proj: [[f32; 4]; 4],
    /// `[right.x, right.z, half_width, height]` (`[r.x, r.z, s, s * 1.4]`).
    pub right_and_size: [f32; 4],
}

/// Per-instance vertex attribute payload for [`MARKER_WGSL`] (28 bytes).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MarkerInstance {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

/// Uniforms for the terrain pass (std140-ish: mat4 + vec4s).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TerrainUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub cam_pos: [f32; 4],
    /// `DayNight_Hour_SunDir`: (hour fraction, globe sun dir xyz)
    pub hour_sun: [f32; 4],
    /// (sun.x, moon.x, sun2.x, moon2.x) — the four virtual bodies.
    pub sun_pos: [f32; 4],
    /// (map_w, map_h, mode, selected_pid)
    pub map_mode_sel: [f32; 4],
    /// (sel_owner_idx, sel_state, water_color_lightness, overlay_strength)
    pub mode_params: [f32; 4],
    /// (map_pow2_x, map_pow2_y, terrain_tile_freq, hdr_range)
    pub map_params: [f32; 4],
    /// SunDiffuseIntensity (rgb + intensity), MoonDiffuseIntensity.
    pub sun_diffuse: [f32; 4],
    pub moon_diffuse: [f32; 4],
    /// (time seconds, water_time_scale, unused, unused)
    pub time: [f32; 4],
}

pub const MODE_POLITICAL: f32 = 0.0;
pub const MODE_STATES: f32 = 1.0;
pub const MODE_NATURAL: f32 = 2.0;

// ---- constants.fxh, verbatim ----
pub const NIGHT_AMBIENT_BOOST: f32 = 3.0;
/// DayAmbientMapPosX..NegZ (constants.fxh:17-22), order
/// [posX, negX, posY, negY, posZ, negZ].
pub const DAY_AMBIENT: [[f32; 3]; 6] = [
    [0.1, 0.1, 0.05],
    [0.15, 0.15, 0.15],
    [0.03, 0.03, 0.06],
    [0.0, 0.0, 0.0],
    [0.0502, 0.05023, 0.1023],
    [0.03, 0.033, 0.033],
];
/// NightAmbientMapPosX..NegZ (constants.fxh:24-29).
pub const NIGHT_AMBIENT: [[f32; 3]; 6] = [
    [0.2, 0.2, 0.2],
    [0.0, 0.0, 0.0],
    [0.01, 0.01, 0.01],
    [0.0, 0.0, 0.1],
    [0.06, 0.1, 0.15],
    [0.14, 0.14, 0.2],
];
pub const SPECULAR_WIDTH: f32 = 15.0;
pub const MAP_SPECULAR_WIDTH: f32 = 15.0;
pub const CITY_LIGHTS_TILING: f32 = 0.09103;
pub const CITY_LIGHTS_INTENSITY: f32 = 5.5;
pub const CITY_LIGHTS_BLOOM_FACTOR: f32 = 0.3;
pub const TERRAIN_WATER_CLIP_HEIGHT: f32 = 3.0;
pub const MUD_TILING: f32 = 0.09;
pub const MUD_NORMAL_CUTOFF: f32 = 10.982;
pub const MUD_STRENGHTEN: f32 = 1.0;
pub const SNOW_OPACITY_MIN: f32 = 0.95;
pub const SNOW_OPACITY_MAX: f32 = 0.2;
pub const SNOW_CAM_MIN: f32 = 50.0;
pub const SNOW_CAM_MAX: f32 = 300.0;
pub const MUD_CAM_MIN: f32 = 50.0;
pub const MUD_CAM_MAX: f32 = 300.0;
pub const ICE_CAM_MIN: f32 = 100.0;
pub const ICE_CAM_MAX: f32 = 350.0;
pub const SNOW_START_HEIGHT: f32 = 3.0;
pub const SNOW_RIDGE_START_HEIGHT: f32 = 11.0;
pub const SNOW_NORMAL_START: f32 = 0.7;
pub const SNOW_COLOR: [f32; 3] = [0.46, 0.48, 0.69];
pub const SNOW_CLIFFS: f32 = 5.0;
pub const SNOW_SPEC_GLOSS_MULT: f32 = 0.2;
pub const SNOW_TILING: f32 = 0.05;
pub const SNOW_NOISE_TILING: f32 = 0.06;
pub const SNOW_FROST_MIN_EFFECT: f32 = 0.4;
pub const WATER_RIPPLE_EFFECT: f32 = 0.0025;
pub const COLORMAP_OVERLAY_STRENGTH: f32 = 0.75;
pub const COLORMAP_MUD_OVERLAY_STRENGTH: f32 = 0.5;
pub const BORDER_LIGHT_REMOVAL_FACTOR: f32 = 0.8;
pub const BORDER_NIGHT_DESATURATION_MAX: f32 = 0.2;
pub const WATER_TIME_SCALE: f32 = 1.0 / 50.0;

/// FOG (constants.fxh:152-155).
pub const FOG_COLOR: [f32; 3] = [0.12, 0.28, 0.6];
pub const FOG_BEGIN: f32 = 1.0;
pub const FOG_END: f32 = 150.0;
pub const FOG_MAX: f32 = 0.35;

/// 00_graphics.lua — GMT_OFFSET 2793, FEATHER 0.024, pole offsets.
pub const GMT_OFFSET: f32 = 2793.0;
pub const DAY_NIGHT_FEATHER: f32 = 0.024;
pub const SOUTH_POLE_OFFSET: f32 = 0.17;
pub const NORTH_POLE_OFFSET: f32 = 0.93;
pub const FEATHER_MIN: f32 = -DAY_NIGHT_FEATHER / 2.0;
pub const FEATHER_MAX: f32 = DAY_NIGHT_FEATHER / 2.0;
pub const NIGHT_OPACITY: f32 = 0.85;
pub const NIGHT_DARKNESS: f32 = 0.5;
/// The virtual light bodies (00_graphics.lua:1035-1041).
pub const SUN_HEIGHT: f32 = 600.0;
pub const SUN_HEIGHT_WATER: f32 = 5000.0;
pub const SUN_LATITUDE: f32 = 848.0;
pub const SECOND_SUN_LATITUDE: f32 = 100.0;
pub const MOON_HEIGHT: f32 = 600.0;
pub const MOON_HEIGHT_WATER: f32 = 550.0;
/// SUN/MOON_DIFFUSE_COLOR = HSV(h, s, v) (00_graphics.lua:1051/1054)
/// × SUN/MOON_INTENSITY; HSVtoRGB with s=0 → v in all channels, and
/// with s=0.5 → the shader's HSVtoRGBPost formula.
pub const SUN_DIFFUSE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const MOON_DIFFUSE: [f32; 4] = [0.75, 0.75, 1.0, 2.5];
/// LIGHT_HDR_RANGE (00_graphics.lua:763).
pub const HDR_RANGE: f32 = 1.0;

pub const TERRAIN_WGSL: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    hour_sun: vec4<f32>,
    sun_pos: vec4<f32>,
    map_mode_sel: vec4<f32>,
    mode_params: vec4<f32>,
    map_params: vec4<f32>,
    sun_diffuse: vec4<f32>,
    moon_diffuse: vec4<f32>,
    time: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
// TerrainDiffuse — the 4x4 atlas of 512px tiles (2048^2, DXT5)
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_s: sampler;
// TerrainIDMap — the 4-channel tile-id raster
@group(0) @binding(3) var idmap: texture_2d<f32>;
// HeightNormal — world_normal.bmp (.rbg - 0.5)
@group(0) @binding(4) var height_normal: texture_2d<f32>;
// TerrainColorTint — the political colormap (+ city-light emissive mask in .a)
@group(0) @binding(5) var colormap: texture_2d<f32>;
// TerrainNormal — the per-tile detail normal atlas (atlas_normal0.dds)
@group(0) @binding(6) var terrain_normal: texture_2d<f32>;
// CityLightsAndSnowNoise (night city lights + the snow noise channel)
@group(0) @binding(7) var city_lights: texture_2d<f32>;
// the province/owner/state LUTs + pid raster (map-mode colouring)
@group(0) @binding(8) var pid: texture_2d<u32>;
@group(0) @binding(9) var owner_lut: texture_2d<u32>;
@group(0) @binding(10) var state_lut: texture_2d<u32>;
@group(0) @binding(11) var state_col: texture_2d<f32>;
// the sea/land selector (terrain table's is_water, 1 = sea)
@group(0) @binding(12) var water_mask: texture_2d<f32>;
// colormap_water_%d — the shipped deep-water tint for submerged terrain
@group(0) @binding(13) var wm: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) prepos: vec3<f32>,
};

@vertex
fn vs(@location(0) position: vec3<f32>) -> VsOut {
    var out: VsOut;
    // pdxmap.shader VS: uv = (pos.xz + 0.5) / MAP_SIZE
    out.uv = (position.xz + vec2<f32>(0.5)) / u.map_mode_sel.xy;
    out.prepos = position;
    out.pos = u.view_proj * vec4<f32>(position, 1.0);
    return out;
}

fn sat3(v: vec3<f32>) -> vec3<f32> { return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)); }
fn sat(x: f32) -> f32 { return clamp(x, 0.0, 1.0); }
fn fmod_loop(a: f32) -> f32 { return a - floor(a); }
fn to_gamma(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(0.45)); }
fn to_linear(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2)); }

// GetOverlay (standardfuncsgfx.fxh:159) — photoshop overlay in GAMMA space
fn get_overlay(base: vec3<f32>, over: vec3<f32>, amount: f32) -> vec3<f32> {
    let b = to_gamma(base);
    let o = to_gamma(over);
    let lo = 2.0 * o * b;
    let hi = 1.0 - 2.0 * (1.0 - o) * (1.0 - b);
    let r = select(hi, lo, o < vec3<f32>(0.5));
    return mix(base, to_linear(r), amount);
}

// RotateVectorByVector (standardfuncsgfx.fxh:59)
fn rotate_vector_by_vector(v1: vec3<f32>, v2: vec3<f32>) -> vec3<f32> {
    let zaxis = v1;
    var xaxis = cross(zaxis, vec3<f32>(0.0, 0.0, 1.0));
    xaxis = normalize(xaxis);
    var yaxis = cross(xaxis, zaxis);
    yaxis = normalize(yaxis);
    return xaxis * v2.x + zaxis * v2.y + yaxis * v2.z;
}

// calculate_map_tex_index (standardfuncsgfx.fxh:1069) — the GAME's decode:
//   IDs *= 255; vAllSame = saturate(IDs.z - 98); IDs.z -= vAllSame*100
//   IndexV = trunc((IDs + 0.5) / 4); IndexU = trunc(IDs - IndexV*4 + 0.5)
struct Idx4 { iu: vec4<f32>, iv: vec4<f32>, all_same: f32 };
fn calculate_map_tex_index(ids_in: vec4<f32>) -> Idx4 {
    var ids = ids_in * 255.0;
    let all_same = sat(ids.z - 98.0);
    ids.z = ids.z - all_same * 100.0;
    let iv = trunc((ids + vec4<f32>(0.5)) / 4.0);
    let iu = trunc(ids - iv * 4.0 + vec4<f32>(0.5));
    return Idx4(iu, iv, all_same);
}

// mipmapLevel (standardfuncsgfx.fxh:1113) — the engine's own LOD law:
//   0.5 * log2( max(dot(dx,dx), dot(dy,dy)) )  with dx = ddx(uv*TEXELS_PER_TILE)
fn mipmap_level(uv: vec2<f32>) -> f32 {
    let dx = dpdx(uv * 512.0);
    let dy = dpdy(uv * 512.0);
    let d = max(dot(dx, dx), dot(dy, dy));
    return 0.5 * log2(max(d, 1e-8));
}

// sample_terrain (standardfuncsgfx.fxh:1130) — returns the atlas uv.
fn sample_terrain_uv(ix: f32, iy: f32, vrep: vec2<f32>, mip_texels: f32) -> vec2<f32> {
    let tpt = mip_texels / 4.0;
    let v = vrep * ((tpt - 1.0) / tpt);
    return (vec2<f32>(ix, iy) + v) / 4.0 + 0.5 / mip_texels;
}

// CalcGlobeNormal (standardfuncsgfx.fxh:347)
fn calc_globe_normal(world_xz: vec2<f32>) -> vec3<f32> {
    let x = fmod_loop((world_xz.x - 2793.0) / u.map_mode_sel.x + u.hour_sun.x);
    var y = world_xz.y / u.map_mode_sel.y;
    y = 0.17 + (0.93 - 0.17) * y;
    y = -cos(y * 3.1415);
    let xz_len = 1.0 - abs(y);
    return normalize(vec3<f32>(sin(x * 6.2831) * xz_len, y, cos(x * 6.2831) * xz_len));
}

// DayNightFactor(g) = DayNightFactor(g, FEATHER_MIN, FEATHER_MAX)
fn day_night_factor_range(g: vec3<f32>, lo: f32, hi: f32) -> f32 {
    return sat((dot(g, u.hour_sun.yzw) - lo) / (hi - lo));
}
fn day_night_factor(g: vec3<f32>) -> f32 {
    return day_night_factor_range(g, -0.012, 0.012);
}

// NightifyColor (standardfuncsgfx.fxh:370)
fn nightify_color(day: vec3<f32>, blend: f32) -> vec3<f32> {
    let desat = mix(0.0, 0.8, blend * blend * blend);
    let grey = dot(day, vec3<f32>(0.4, 0.3, 0.05));
    let night = sat3(mix(vec3<f32>(grey), grey * vec3<f32>(0.2, 0.7, 1.2), vec3<f32>(0.25)));
    return mix(day, night, vec3<f32>(desat)) * 0.5;
}

// DayNightWithBlend (standardfuncsgfx.fxh:381) — accepts precomputed nf = day_night_factor(g)
fn day_night_with_blend(day: vec3<f32>, nf: f32, blend: f32) -> vec3<f32> {
    return mix(day, nightify_color(day, blend), vec3<f32>(nf * 0.85));
}

// CalculateSunDirection (standardfuncsgfx.fxh:598) — the four virtual
// bodies with the map-width wrap + the smoothstep(0.5,1) seam blend.
fn calc_sun_direction(world: vec3<f32>, g: vec3<f32>) -> vec3<f32> {
    let sel = day_night_factor_range(g, 0.0, 0.0001);
    let sun = vec3<f32>(u.sun_pos.x, 600.0, 848.0);
    let moon = vec3<f32>(u.sun_pos.y, 600.0, 848.0);
    let sun2 = vec3<f32>(u.sun_pos.z, 600.0, 100.0);
    let moon2 = vec3<f32>(u.sun_pos.w, 600.0, 100.0);
    var src = mix(sun, moon, vec3<f32>(sel));
    var src2 = mix(sun2, moon2, vec3<f32>(sel));
    let half_w = u.map_mode_sel.x * 0.5;
    if (world.x - src.x > half_w) { src.x = src.x + u.map_mode_sel.x; }
    else if (world.x - src.x < -half_w) { src.x = src.x - u.map_mode_sel.x; }
    if (world.x - src2.x > half_w) { src2.x = src2.x + u.map_mode_sel.x; }
    else if (world.x - src2.x < -half_w) { src2.x = src2.x - u.map_mode_sel.x; }
    let lf = smoothstep(0.5, 1.0, abs(world.x - src.x) / half_w);
    src = mix(src, src2, vec3<f32>(lf));
    return normalize(world - src);
}

// AmbientLight (standardfuncsgfx.fxh:456) with the constants.fxh maps
fn amb_pair(day_p: vec3<f32>, day_n: vec3<f32>, night_p: vec3<f32>, night_n: vec3<f32>, neg: bool, night: f32) -> vec3<f32> {
    let d = select(day_p, day_n, neg);
    let nn = select(night_p, night_n, neg);
    return mix(d, sat3(nn * 3.0), vec3<f32>(night));
}
fn ambient_light(n_in: vec3<f32>, night: f32) -> vec3<f32> {
    let n = normalize(n_in - smoothstep(-0.6, 0.5, dot(n_in, vec3<f32>(0.0, -1.0, 0.0))) * vec3<f32>(0.0, 0.9, 0.0));
    let sq = n * n;
    return sq.x * amb_pair(
            vec3<f32>(0.1, 0.1, 0.05), vec3<f32>(0.15, 0.15, 0.15),
            vec3<f32>(0.2, 0.2, 0.2), vec3<f32>(0.0, 0.0, 0.0), n.x < 0.0, night)
         + sq.y * amb_pair(
            vec3<f32>(0.03, 0.03, 0.06), vec3<f32>(0.0, 0.0, 0.0),
            vec3<f32>(0.01, 0.01, 0.01), vec3<f32>(0.0, 0.0, 0.1), n.y < 0.0, night)
         + sq.z * amb_pair(
            vec3<f32>(0.0502, 0.05023, 0.1023), vec3<f32>(0.03, 0.033, 0.033),
            vec3<f32>(0.06, 0.1, 0.15), vec3<f32>(0.14, 0.14, 0.2), n.z < 0.0, night);
}

// CalculateDistanceFogFactor (standardfuncsgfx.fxh:203)
fn distance_fog(world: vec3<f32>) -> f32 {
    let diff = u.cam_pos.xyz - world;
    let vfog = 1.0 - abs(normalize(diff).y);
    let sqd = dot(diff, diff);
    let b = 1.0 * 1.0;
    let e = 150.0 * 150.0;
    return sat(min((sqd - b) / (e - b), 0.35)) * vfog;
}

// CalculateSunLight + ComposeLightSnow (standardfuncsgfx.fxh:642/696)
fn sun_light(world: vec3<f32>, g: vec3<f32>, nf: f32, nrm: vec3<f32>, to_cam: vec3<f32>,
              spec_color: vec3<f32>, gloss_nl: f32, snow_alpha: f32, diffuse: vec3<f32>) -> vec3<f32> {
    let day_f = 1.0 - nf;
    let night_f = day_night_factor_range(g, -0.01, 0.01);
    let shadow_term = sat(day_f + night_f);
    let sun_intensity = u.sun_diffuse.rgb * u.sun_diffuse.a * shadow_term * day_f
                      + u.moon_diffuse.rgb * u.moon_diffuse.a * shadow_term * night_f;
    let light_dir = -calc_sun_direction(world, g);
    // ImprovedBlinnPhong
    let h = normalize(to_cam + light_dir);
    let ndl = sat(dot(nrm, light_dir));
    let ndh = sat(dot(nrm, h));
    let norm = (gloss_nl + 2.0) / 8.0;
    let fres = spec_color + (vec3<f32>(1.0) - spec_color) * pow(1.0 - sat(dot(light_dir, h)), 5.0);
    let spec = norm * pow(ndh, gloss_nl) * fres;
    let diff_light = sun_intensity * ndl;
    let spec_light = spec * sun_intensity * ndl;
    // ComposeLightSnow
    let amb = ambient_light(nrm, nf);
    let snow_amb = vec3<f32>(0.2, 0.7, 1.0) * 0.07 * smoothstep(0.0, 0.1, snow_alpha);
    return ((snow_amb + amb + diff_light) * diffuse) + spec_light;
}

fn lut_xy(i: u32) -> vec2<i32> { return vec2<i32>(i32(i % 8192u), i32(i / 8192u)); }

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(idmap));
    let ti = vec2<i32>(in.uv * dims);
    if (ti.x < 0 || ti.y < 0 || ti.x >= i32(dims.x) || ti.y >= i32(dims.y)) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    // Compute globe normal and day/night factor ONCE per fragment.
    let g = calc_globe_normal(in.prepos.xz);
    let nf = day_night_factor(g);

    // ==================================================================
    // PixelShaderUnderwater (pdxmap.shader:407) — the submerged terrain.
    // Early-out BEFORE fetching the 46 MB R32Uint `pid` raster so ocean
    // pixels skip province/owner/state texture loads entirely.
    // ==================================================================
    let is_sea = textureSampleLevel(water_mask, atlas_s, in.uv, 0.0).r > 0.5;
    if (is_sea) {
        let hn_uv_w = vec2<f32>((in.prepos.x + 0.5) / u.map_mode_sel.x, (in.prepos.z + 0.5) / u.map_mode_sel.y);
        let n_w = normalize(textureSampleLevel(height_normal, atlas_s, hn_uv_w, 0.0).rbg - vec3<f32>(0.5));
        let dw = in.uv * vec2<f32>(u.map_mode_sel.x / 32.0, u.map_mode_sel.y / 32.0);
        let diff_w = textureSampleLevel(atlas, atlas_s, dw, 0.0).rgb;
        let tint_w = textureSampleLevel(wm, atlas_s, in.uv, 0.0).rgb * 0.5;
        let wa = sat((in.prepos.y - 5.3) / (13.0 - 5.3));
        let sun_w = sun_light(in.prepos, g, nf, n_w, normalize(u.cam_pos.xyz - in.prepos),
            u.sun_diffuse.rgb * 0.1, 1.0 + 15.0 * 8.0, 0.0, diff_w);
        var out_w = mix(tint_w, sun_w, vec3<f32>(wa));
        out_w = mix(tint_w * 2.0, out_w, vec3<f32>(wa * 0.55));
        out_w = mix(out_w, vec3<f32>(0.12, 0.28, 0.6), vec3<f32>(distance_fog(in.prepos) * 0.6));
        out_w = day_night_with_blend(out_w, nf, 0.2);
        return vec4<f32>(out_w, 1.0);
    }

    // ==================================================================
    // PixelShaderTerrain — the dry land
    // ==================================================================
    let pid_here = textureLoad(pid, ti, 0).r;

    // ---- calculate_map_tex_index at uv + (-0.5/MAP_SIZE)
    let offs = vec2<f32>(-0.5, -0.5) / dims;
    let ids = textureSampleLevel(idmap, atlas_s, in.uv + offs, 0.0);
    let idx = calculate_map_tex_index(ids);

    // ---- vTileRepeat = uv2 * TERRAIN_TILE_FREQ, x scaled by aspect
    var tile_repeat = in.uv * u.map_params.z;
    tile_repeat.x = tile_repeat.x * (u.map_mode_sel.x / u.map_mode_sel.y);
    let lod = clamp(mipmap_level(tile_repeat) - 0.5, 0.0, 6.0);
    let mip_texels = pow(2.0, 11.0 - lod);

    // ---- diffuse (the engine's 4-corner bilinear blend in ATLAS space)
    let vrep = fract(tile_repeat);
    var diffuse = textureSampleLevel(atlas, atlas_s, sample_terrain_uv(idx.iu.w, idx.iv.w, vrep, mip_texels), lod);
    var tnraw = textureSampleLevel(terrain_normal, atlas_s, sample_terrain_uv(idx.iu.w, idx.iv.w, vrep, mip_texels), lod);
    if (idx.all_same < 1.0) {
        let rd = textureSampleLevel(atlas, atlas_s, sample_terrain_uv(idx.iu.x, idx.iv.x, vrep, mip_texels), lod);
        let lu = textureSampleLevel(atlas, atlas_s, sample_terrain_uv(idx.iu.y, idx.iv.y, vrep, mip_texels), lod);
        let ru = textureSampleLevel(atlas, atlas_s, sample_terrain_uv(idx.iu.z, idx.iv.z, vrep, mip_texels), lod);
        let tn_rd = textureSampleLevel(terrain_normal, atlas_s, sample_terrain_uv(idx.iu.x, idx.iv.x, vrep, mip_texels), lod);
        let tn_lu = textureSampleLevel(terrain_normal, atlas_s, sample_terrain_uv(idx.iu.y, idx.iv.y, vrep, mip_texels), lod);
        let tn_ru = textureSampleLevel(terrain_normal, atlas_s, sample_terrain_uv(idx.iu.z, idx.iv.z, vrep, mip_texels), lod);
        let vfrac = fract(vec2<f32>(in.uv.x * u.map_mode_sel.x - 0.5, in.uv.y * u.map_mode_sel.y - 0.5));
        // pdxmap.shader: lerp(lerp(RU,LU,fx), lerp(RD,cur,fx), fy)
        diffuse = mix(mix(ru, lu, vec4<f32>(vfrac.x)), mix(rd, diffuse, vec4<f32>(vfrac.x)), vec4<f32>(vfrac.y));
        tnraw = mix(mix(tn_ru, tn_lu, vec4<f32>(vfrac.x)), mix(tn_rd, tnraw, vec4<f32>(vfrac.x)), vec4<f32>(vfrac.y));
    }
    let v_gloss = diffuse.a;

    // ---- the surface normal: HeightNormal × per-tile detail
    let hn_uv = vec2<f32>((in.prepos.x + 0.5) / u.map_mode_sel.x, (in.prepos.z + 0.5) / u.map_mode_sel.y);
    let hn = textureSampleLevel(height_normal, atlas_s, hn_uv, 0.0).rbg - vec3<f32>(0.5);
    var normal = normalize(hn);
    let detail = normalize(tnraw.rbg - vec3<f32>(0.5));
    normal = normalize(rotate_vector_by_vector(normal, detail));
    let v_spec = tnraw.a;

    // ---- the colour source per map mode
    var col = diffuse.rgb;
    var city_mask = 0.0;
    var tint = vec3<f32>(1.0);
    if (u.map_mode_sel.z == 2.0) {
        // natural terrain
    } else if (u.map_mode_sel.z == 1.0) {
        let sid = textureLoad(state_lut, lut_xy(pid_here), 0).r;
        col = get_overlay(diffuse.rgb, textureLoad(state_col, lut_xy(sid), 0).rgb, 0.75);
    } else {
        let cmds = vec2<f32>(textureDimensions(colormap));
        let cuv = in.uv * vec2<f32>(u.map_mode_sel.x / cmds.x, u.map_mode_sel.y / cmds.y);
        let c = textureSampleLevel(colormap, atlas_s, cuv, 0.0);
        tint = c.rgb;
        city_mask = c.a;
        col = get_overlay(diffuse.rgb, tint, 0.75);
    }
    let diffuse_rgb = col;

    // ---- borders + selection highlight from the pid raster
    var border = 0.0;
    let nx = textureLoad(pid, ti + vec2<i32>(1, 0), 0).r;
    let ny = textureLoad(pid, ti + vec2<i32>(0, 1), 0).r;
    if (nx != pid_here || ny != pid_here) { border = 1.0; }
    if (u.map_mode_sel.w > 0.0) {
        if (pid_here == u32(u.map_mode_sel.w)) {
            col = mix(col, vec3<f32>(1.0, 0.93, 0.45), 0.35);
        }
        let sel_own = u32(u.mode_params.x);
        if (sel_own != 0u) {
            let own = textureLoad(owner_lut, lut_xy(pid_here), 0).r;
            if (own == sel_own) {
                col = mix(col, col * 1.18 + vec3<f32>(0.06), 0.5);
            }
        }
    }
    let shaded = sun_light(in.prepos, g, nf, normal, normalize(u.cam_pos.xyz - in.prepos),
        vec3<f32>(v_spec), 1.0 + v_gloss * 8.0, 1.0 - v_spec, col);

    // border pixels keep 80% of the unlit diffuse (BORDER_LIGHT_REMOVAL_FACTOR)
    var v_out = mix(shaded, diffuse_rgb * (1.0 - border * 0.22), 0.8 * border);

    // ---- city lights at night (CITY_LIGHTS_* + the emissive mask)
    if (u.map_mode_sel.z == 0.0 || u.map_mode_sel.z == 2.0) {
        let cl = textureSampleLevel(city_lights, atlas_s, in.prepos.xz * 0.09103, 0.0).rgb;
        v_out = v_out + cl * 5.5 * city_mask * nf;
    }

    // ---- fog, then the day/night blend
    v_out = mix(v_out, vec3<f32>(0.12, 0.28, 0.6), vec3<f32>(distance_fog(in.prepos)));
    v_out = day_night_with_blend(v_out, nf, mix(0.2, 1.0, 1.0 - border));

    // the alpha channel is the city-light bloom mask the post-process uses
    return vec4<f32>(v_out, sat(city_mask * nf * 0.3));
}
"#;

/// The ocean surface — `pdxwater.shader`'s `PixelShader`, folded onto a
/// flat plane at WATER_HEIGHT, with the engine's shore alpha
/// (`waterShore = saturate((height/(95.7/255) - 0.954) * 25)`) driving
/// the terrain-through-water blend.
pub const WATER_WGSL: &str = r#"
struct U {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    hour_sun: vec4<f32>,
    sun_pos: vec4<f32>,
    map_size: vec4<f32>,
    time: vec4<f32>,
    sun_diffuse: vec4<f32>,
    moon_diffuse: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var height_tex: texture_2d<f32>;
// colormap_water_%d — the shipped deep-water map
@group(0) @binding(2) var wm: texture_2d<f32>;
@group(0) @binding(3) var lean1: texture_2d<f32>;
@group(0) @binding(4) var lean2: texture_2d<f32>;
@group(0) @binding(5) var s: sampler;
// ReflectionCubeMap — map/terrain/reflection.dds (6 faces)
@group(0) @binding(6) var reflection_cube: texture_cube<f32>;
// the sea mask (terrain table is_water) — the ocean plane's early discard
@group(0) @binding(7) var sea_mask: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs(@location(0) p: vec2<f32>) -> VsOut {
    var out: VsOut;
    let world = vec3<f32>(p.x, 9.5, p.y);
    out.pos = u.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.uv = vec2<f32>((p.x + 0.5) / u.map_size.x, (p.y + 0.5) / u.map_size.y);
    return out;
}

fn sat(x: f32) -> f32 { return clamp(x, 0.0, 1.0); }
fn sat3(v: vec3<f32>) -> vec3<f32> { return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)); }
fn fmod_loop(a: f32) -> f32 { return a - floor(a); }

// SampleLEAN (standardfuncsgfx.fxh:1183)
fn sample_lean(uv: vec2<f32>) -> array<f32, 5> {
    let l1 = textureSampleLevel(lean1, s, uv, 0.0);
    let l2 = textureSampleLevel(lean2, s, uv, 0.0);
    let vscale = 1.7;
    let b = (2.0 * l2.xy - vec2<f32>(1.0)) * vscale;
    let m = vec3<f32>(l2.zw, (2.0 * l1.w - 1.0) * 0.5) * vscale * vscale;
    return array<f32, 5>(b.x, b.y, m.x, m.y, m.z);
}

fn blend_lean(t: f32, a: array<f32, 5>, b: array<f32, 5>) -> array<f32, 5> {
    let u2 = t;
    let v = 1.0 - t;
    let t2 = v * v;
    let uu2 = u2 * u2;
    return array<f32, 5>(
        a[0] * v + b[0] * u2,
        a[1] * v + b[1] * u2,
        a[2] * t2 + b[2] * uu2 + 2.0 * v * u2 * a[0] * b[0],
        a[3] * t2 + b[3] * uu2 + 2.0 * v * u2 * a[1] * b[1],
        a[4] * t2 + b[4] * uu2 + v * u2 * a[0] * b[1] + v * u2 * a[1] * b[0]);
}

fn calc_globe_normal(world_xz: vec2<f32>) -> vec3<f32> {
    let x = fmod_loop((world_xz.x - 2793.0) / u.map_size.x + u.hour_sun.x);
    var y = world_xz.y / u.map_size.y;
    y = 0.17 + (0.93 - 0.17) * y;
    y = -cos(y * 3.1415);
    let xz_len = 1.0 - abs(y);
    return normalize(vec3<f32>(sin(x * 6.2831) * xz_len, y, cos(x * 6.2831) * xz_len));
}
fn dnf(g: vec3<f32>) -> f32 { return sat((dot(g, u.hour_sun.yzw) + 0.012) / 0.024); }

// AmbientLight (standardfuncsgfx.fxh:456) — constants.fxh maps, verbatim
fn amb_pair_w(day_p: vec3<f32>, day_n: vec3<f32>, night_p: vec3<f32>, night_n: vec3<f32>, neg: bool, night: f32) -> vec3<f32> {
    let d = select(day_p, day_n, neg);
    let nn = select(night_p, night_n, neg);
    return mix(d, sat3(nn * 3.0), vec3<f32>(night));
}
fn ambient_light(n_in: vec3<f32>, night: f32) -> vec3<f32> {
    let n = normalize(n_in - smoothstep(-0.6, 0.5, dot(n_in, vec3<f32>(0.0, -1.0, 0.0))) * vec3<f32>(0.0, 0.9, 0.0));
    let sq = n * n;
    return sq.x * amb_pair_w(
            vec3<f32>(0.1, 0.1, 0.05), vec3<f32>(0.15, 0.15, 0.15),
            vec3<f32>(0.2, 0.2, 0.2), vec3<f32>(0.0, 0.0, 0.0), n.x < 0.0, night)
         + sq.y * amb_pair_w(
            vec3<f32>(0.03, 0.03, 0.06), vec3<f32>(0.0, 0.0, 0.0),
            vec3<f32>(0.01, 0.01, 0.01), vec3<f32>(0.0, 0.0, 0.1), n.y < 0.0, night)
         + sq.z * amb_pair_w(
            vec3<f32>(0.0502, 0.05023, 0.1023), vec3<f32>(0.03, 0.033, 0.033),
            vec3<f32>(0.06, 0.1, 0.15), vec3<f32>(0.14, 0.14, 0.2), n.z < 0.0, night);
}

fn calc_sun_dir_water(world: vec3<f32>, sel: f32) -> vec3<f32> {
    let sun = vec3<f32>(u.sun_pos.x, 5000.0, 848.0);
    let moon = vec3<f32>(u.sun_pos.y, 550.0, 848.0);
    let sun2 = vec3<f32>(u.sun_pos.z, 5000.0, 100.0);
    let moon2 = vec3<f32>(u.sun_pos.w, 550.0, 100.0);
    var src = mix(sun, moon, vec3<f32>(sel));
    var src2 = mix(sun2, moon2, vec3<f32>(sel));
    let half_w = u.map_size.x * 0.5;
    if (world.x - src.x > half_w) { src.x = src.x + u.map_size.x; }
    else if (world.x - src.x < -half_w) { src.x = src.x - u.map_size.x; }
    if (world.x - src2.x > half_w) { src2.x = src2.x + u.map_size.x; }
    else if (world.x - src2.x < -half_w) { src2.x = src2.x - u.map_size.x; }
    let lf = smoothstep(0.5, 1.0, abs(world.x - src.x) / half_w);
    return normalize(world - mix(src, src2, vec3<f32>(lf)));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // Early discard on land pixels BEFORE the 9-tap height_tex shore loop.
    if (textureSampleLevel(sea_mask, s, in.uv, 0.0).r < 0.5) { discard; }

    // MultiSampleTexX(HeightTexture) — shore fade against WATER_HEIGHT (9.5).
    var h = 0.0;
    let px = 1.0 / vec2<f32>(textureDimensions(height_tex));
    for (var i = -1; i <= 1; i = i + 1) {
        for (var j = -1; j <= 1; j = j + 1) {
            h = h + textureSampleLevel(height_tex, s, in.uv + vec2<f32>(f32(i), f32(j)) * px * 0.5, 0.0).r;
        }
    }
    let world_h = (h / 9.0) * (255.0 * 0.1);
    let water_shore = sat((world_h / 9.57 - 0.954) * 25.0);

    // SampleWater
    let t = u.time.x * (1.0 / 50.0);
    let a1 = sample_lean(in.uv * (1000.0 * vec2<f32>(0.9, 1.0)) + vec2<f32>(t, t * 0.1));
    let a2 = sample_lean(in.uv * (700.0 * vec2<f32>(0.95, 1.05)) + vec2<f32>(t * 0.1, t * 2.0));
    let b1 = blend_lean(0.5, a1, a2);
    let c1 = sample_lean(in.uv * (534.0 * vec2<f32>(1.05, 0.95)) + vec2<f32>(-t * 0.2, -t * 2.0));
    let c2 = sample_lean(in.uv * (300.0 * vec2<f32>(1.0)) + vec2<f32>(-t, -t * 0.1));
    let b2 = blend_lean(0.5, c1, c2);
    let m = blend_lean(0.5, b1, b2);
    let normal = normalize(vec3<f32>(m[0], 1.0, m[1]));

    // Compute globe normal & day/night factor ONCE per ocean fragment.
    let g = calc_globe_normal(in.world.xz);
    let night_f = dnf(g);
    let day_f = 1.0 - night_f;

    // Bisbee specular (the Beckmann lobe the shader builds from B/M)
    let bvec = vec2<f32>(m[0], m[1]);
    let sun_dir = calc_sun_dir_water(in.world, night_f);
    let to_cam = normalize(u.cam_pos.xyz - in.world);
    let hh = normalize(to_cam.xzy + -sun_dir.xzy);
    let hwave = hh.xy / hh.z - bvec;
    let sigma = vec3<f32>(m[2], m[3], m[4]) - vec3<f32>(bvec.x * bvec.x, bvec.x * bvec.y, bvec.y * bvec.y).yzx;
    let det = sigma.x * sigma.y - sigma.z * sigma.z;
    let e = hwave.x * hwave.x * sigma.y + hwave.y * hwave.y * sigma.x - 2.0 * hwave.x * hwave.y * sigma.z;
    let spec = select(0.0, exp(-0.5 * e / det) / sqrt(det), det > 0.0);
    let gloss = spec / 9.0;

    // CalculateSunLight on water (gloss from the B/M wave statistics)
    let shadow_term = sat(day_f + night_f);
    let sun_i = u.sun_diffuse.rgb * u.sun_diffuse.a * shadow_term * day_f
              + u.moon_diffuse.rgb * u.moon_diffuse.a * shadow_term * night_f;
    let to_light = -sun_dir;
    let hv = normalize(to_cam + to_light);
    let ndl = sat(dot(normal, to_light));
    let ndh = sat(dot(normal, hv));
    let gloss_nl = 1.0 + gloss * 8.0;
    let fres_spec = vec3<f32>(0.010) + (vec3<f32>(1.0) - vec3<f32>(0.010)) * pow(1.0 - sat(dot(to_light, hv)), 5.0);
    let spec_c = (gloss_nl + 2.0) / 8.0 * pow(ndh, gloss_nl) * fres_spec;

    // Water body + sky cube reflection (NO_REFRACTIONS path)
    let eye_dir = -to_cam;
    let reflective = textureSampleLevel(reflection_cube, s, reflect(eye_dir, normal), 0.0).rgb;
    let f0 = sat(dot(to_cam, normal)) * 0.5;
    let fresnel = sat(0.5 + 0.5 * pow(1.0 - f0, 10.0));
    let wcm = textureSampleLevel(wm, s, in.uv, 0.0).rgb;
    let body = wcm * 1.25;
    let absorb = mix(vec3<f32>(1.0), normalize(body + vec3<f32>(0.001)), 0.85);
    let diffuse_col = mix(body, reflective * absorb, vec3<f32>(fresnel * 0.4));
    // CWGUI_WATER_DEBUG: isolate terms (1 = body, 2 = reflection, 3 = fresnel)
    if (u.time.z > 1.5 && u.time.z < 2.5) { return vec4<f32>(body, 1.0); }
    if (u.time.z > 2.5 && u.time.z < 3.5) { return vec4<f32>(reflective, 1.0); }
    if (u.time.z > 3.5 && u.time.z < 4.5) { return vec4<f32>(vec3<f32>(fresnel), 1.0); }
    if (u.time.z > 4.5 && u.time.z < 5.5) { return vec4<f32>(vec3<f32>(water_shore), 1.0); }
    if (u.time.z > 5.5 && u.time.z < 6.5) { return vec4<f32>(in.uv, 0.0, 1.0); }
    if (u.time.z > 6.5 && u.time.z < 7.5) { return vec4<f32>(wcm, 1.0); }

    // ComposeLight (standardfuncsgfx.fxh:679)
    let amb = ambient_light(normal, night_f);
    var v_out = ((amb + sun_i * ndl) * diffuse_col) + spec_c * sun_i * ndl;

    // fog + day/night
    let diff = u.cam_pos.xyz - in.world;
    let vfog = 1.0 - abs(to_cam.y);
    let sqd = dot(diff, diff);
    let fog = sat(min((sqd - 1.0) / (150.0 * 150.0 - 1.0), 0.35)) * vfog;
    v_out = mix(v_out, vec3<f32>(0.12, 0.28, 0.6), vec3<f32>(fog));
    let night_col = mix(v_out, v_out * 0.5, vec3<f32>(night_f * 0.85));
    return vec4<f32>(night_col, 1.0 - water_shore);
}
"#;

/// River ribbons — `river.shader`, drawn from the mesh the generator
/// builds off `map/rivers.bmp`.
pub const RIVER_WGSL: &str = r#"
struct U {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    hour_sun: vec4<f32>,
    map_size: vec4<f32>,
    time: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var water_color: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fade: f32,
};

@vertex
fn vs(@location(0) p: vec4<f32>, @location(1) uv_tan: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.pos = u.view_proj * vec4<f32>(p.xyz, 1.0);
    out.world = p.xyz;
    out.uv = vec2<f32>(uv_tan.x * 0.15, uv_tan.y);
    out.fade = sat(1.0 - uv_tan.y);
    return out;
}

fn sat(x: f32) -> f32 { return clamp(x, 0.0, 1.0); }

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // waterColor = tex2D(WaterColor, vWorldUV) — the river's tint
    let uv = in.uv;
    var nuv = uv;
    if (uv.y < 0.5) { nuv.y = 1.0 - nuv.y; }
    nuv.y = sat(nuv.y * 4.0 - 3.0);
    let wc = textureSampleLevel(water_color, s, nuv, 0.0).rgb;
    // the ribbon's cross-section alpha: the engine's waterSideAlpha
    let side = sat(1.0 - nuv.y) * 0.8;
    let fade = in.fade * in.fade;
    let alpha = side * sat(fade + 0.25) * 0.85;
    return vec4<f32>(wc * 0.9, alpha);
}
"#;

/// Textured UI quads (S4 screens + glyph text): texture at
/// binding 0, sampler at 1.
pub const UI_WGSL: &str = r"
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) desat: f32,
};
@vertex
fn vs(@location(0) p: vec2<f32>, @location(1) uv_in: vec2<f32>,
      @location(2) tint_in: vec4<f32>, @location(3) desat_in: f32) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = uv_in;
    out.tint = tint_in;
    out.desat = desat_in;
    return out;
}
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(t, s, in.uv);
    // buttonstate.shader PixelShaderDisable: luma grayscale with
    // the engine's own weights (0.212671, 0.715160, 0.072169)
    var rgb = c.rgb;
    if (in.desat > 0.5) {
        let grey = dot(c.rgb, vec3<f32>(0.212671, 0.715160, 0.072169));
        rgb = vec3<f32>(grey, grey, grey);
    }
    // Alpha test on ALPHA only. The earlier `max(r,g,b)·a` test threw away
    // every DARK pixel — which is most of the UI (the topbar background is
    // near-black), leaving the map visible through the chrome. HOI4's
    // sprites carry their coverage in .a, so that is the only valid test.
    let a = c.a * in.tint.a;
    if (a < 0.004) { discard; }
    return vec4<f32>(in.tint.rgb * rgb, a);
}
";

/// Hardware-instanced world-space billboard quads (unit markers):
/// draw `0..6` vertices × `0..marker_count` instances from a static
/// per-instance buffer (`[pos: vec3<f32>, color: vec4<f32>]`, stride 28).
pub const MARKER_WGSL: &str = r"
struct MarkerUniforms {
    view_proj: mat4x4<f32>,
    right_and_size: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: MarkerUniforms;
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};
@vertex
fn vs(
    @builtin(vertex_index) vid: u32,
    @location(0) inst_pos: vec3<f32>,
    @location(1) inst_color: vec4<f32>,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, 0.0),
        vec2<f32>( 1.0, 0.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>( 1.0, 0.0),
        vec2<f32>( 1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[vid];
    let rx = u.right_and_size.x * u.right_and_size.z;
    let rz = u.right_and_size.y * u.right_and_size.z;
    let h = u.right_and_size.w;
    let world = vec3<f32>(
        inst_pos.x + corner.x * rx,
        inst_pos.y + corner.y * h,
        inst_pos.z + corner.x * rz,
    );
    var out: VsOut;
    out.pos = u.view_proj * vec4<f32>(world, 1.0);
    out.color = inst_color;
    return out;
}
@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return in.color;
}
";
