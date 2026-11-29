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
// TerrainDiffuse — 4x4 atlas of 512px tiles (2048^2, DXT5)
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_s: sampler;
// TerrainIDMap — 4-channel tile-id raster
@group(0) @binding(3) var idmap: texture_2d<f32>;
// HeightNormal — world_normal.bmp (.rbg - 0.5)
@group(0) @binding(4) var height_normal: texture_2d<f32>;
// Political colormap (view.pixels — per-province country color RGB)
@group(0) @binding(5) var colormap: texture_2d<f32>;
// TerrainNormal — per-tile detail normal atlas (atlas_normal0.dds)
@group(0) @binding(6) var terrain_normal: texture_2d<f32>;
// CityLightsAndSnowNoise (citylights_rgb_snowmask_a_0.dds)
@group(0) @binding(7) var city_lights: texture_2d<f32>;
// Province/owner/state LUTs + pid raster
@group(0) @binding(8) var pid: texture_2d<u32>;
@group(0) @binding(9) var owner_lut: texture_2d<u32>;
@group(0) @binding(10) var state_lut: texture_2d<u32>;
@group(0) @binding(11) var state_col: texture_2d<f32>;
// Sea/land selector (1 = sea)
@group(0) @binding(12) var water_mask: texture_2d<f32>;
// colormap_water_0.dds — shipped deep-water tint for submerged seabed
@group(0) @binding(13) var wm: texture_2d<f32>;
// TerrainColorTint — colormap_rgb_cityemissivemask_a.dds (RGB = geo tint, A = city lights mask)
@group(0) @binding(14) var terrain_cmap: texture_2d<f32>;
// heightmap.bmp — elevation / coastal bathymetry
@group(0) @binding(15) var height_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) prepos: vec3<f32>,
};

@vertex
fn vs(@location(0) position: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.uv = (position.xz + vec2<f32>(0.5)) / u.map_mode_sel.xy;
    out.prepos = position;
    out.pos = u.view_proj * vec4<f32>(position, 1.0);
    return out;
}

fn sat3(v: vec3<f32>) -> vec3<f32> { return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)); }
fn sat(x: f32) -> f32 { return clamp(x, 0.0, 1.0); }
fn fmod_loop(a: f32) -> f32 { return a - floor(a); }
fn to_gamma(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(0.45454545)); }
fn to_linear(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2)); }

// Uncharted2Tonemap (restorescene.shader:155-204) + exposure (MiddleGrey 0.5 / AvgLum ~0.19)
fn uc2_curve(x: vec3<f32>) -> vec3<f32> {
    let a = 0.22;
    let b = 0.30;
    let c = 0.10;
    let d = 0.20;
    let e = 0.01;
    let f = 0.30;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}

fn tonemap_srgb(linear_col: vec3<f32>) -> vec3<f32> {
    let exposure = 2.6;
    let curr = uc2_curve(max(linear_col, vec3<f32>(0.0)) * exposure);
    let white_scale = vec3<f32>(1.0) / uc2_curve(vec3<f32>(11.2));
    return to_gamma(sat3(curr * white_scale));
}

// RGBtoHSV / HSVtoRGB (standardfuncsgfx.fxh:112-157)
fn rgb_to_hsv(rgb: vec3<f32>) -> vec3<f32> {
    let cmax = max(rgb.r, max(rgb.g, rgb.b));
    let cmin = min(rgb.r, min(rgb.g, rgb.b));
    let diff = cmax - cmin;
    var h = 0.0;
    var s = 0.0;
    if (diff > 1e-5) {
        s = diff / max(cmax, 1e-5);
        if (cmax == rgb.r) {
            h = ((rgb.g - rgb.b) / diff + 6.0) / 6.0;
        } else if (cmax == rgb.g) {
            h = ((rgb.b - rgb.r) / diff + 2.0) / 6.0;
        } else {
            h = ((rgb.r - rgb.g) / diff + 4.0) / 6.0;
        }
        h = fract(h);
    }
    return vec3<f32>(h, s, cmax);
}

fn hsv_to_rgb_gamma(hsv: vec3<f32>) -> vec3<f32> {
    let h = hsv.x;
    let r = abs(h * 6.0 - 3.0) - 1.0;
    let g = 2.0 - abs(h * 6.0 - 2.0);
    let b = 2.0 - abs(h * 6.0 - 4.0);
    let hue = sat3(vec3<f32>(r, g, b));
    return ((hue - vec3<f32>(1.0)) * hsv.y + vec3<f32>(1.0)) * hsv.z;
}

// GetOverlay (standardfuncsgfx.fxh:159) — Photoshop Overlay in gamma space, returns linear
fn get_overlay(base_lin: vec3<f32>, over_lin: vec3<f32>, amount: f32) -> vec3<f32> {
    let b = to_gamma(base_lin);
    let o = to_gamma(over_lin);
    let lo = 2.0 * o * b;
    let hi = 1.0 - 2.0 * (1.0 - o) * (1.0 - b);
    let r = select(hi, lo, o < vec3<f32>(0.5));
    return mix(base_lin, to_linear(sat3(r)), amount);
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

// calculate_map_tex_index (standardfuncsgfx.fxh:1069)
struct Idx4 { iu: vec4<f32>, iv: vec4<f32>, all_same: f32 };
fn calculate_map_tex_index(ids_in: vec4<f32>) -> Idx4 {
    var ids = ids_in * 255.0;
    let all_same = sat(ids.z - 98.0);
    ids.z = ids.z - all_same * 100.0;
    let iv = trunc((ids + vec4<f32>(0.5)) / 4.0);
    let iu = trunc(ids - iv * 4.0 + vec4<f32>(0.5));
    return Idx4(iu, iv, all_same);
}

fn mipmap_level(uv: vec2<f32>) -> f32 {
    let dx = dpdx(uv * 512.0);
    let dy = dpdy(uv * 512.0);
    let d = max(dot(dx, dx), dot(dy, dy));
    return 0.5 * log2(max(d, 1e-8));
}

fn sample_terrain_uv(ix: f32, iy: f32, vrep: vec2<f32>, mip_texels: f32) -> vec2<f32> {
    let tpt = mip_texels / 4.0;
    let v = vrep * ((tpt - 1.0) / tpt);
    return (vec2<f32>(ix, iy) + v) / 4.0 + 0.5 / mip_texels;
}

// CalcGlobeNormal (standardfuncsgfx.fxh:347) — top-down Z flipped to south=0, north=1
fn calc_globe_normal(world_xz: vec2<f32>) -> vec3<f32> {
    let x = fmod_loop((world_xz.x - 2793.0) / u.map_mode_sel.x + u.hour_sun.x);
    var y = 1.0 - world_xz.y / u.map_mode_sel.y;
    y = 0.17 + (0.93 - 0.17) * y;
    y = -cos(y * 3.1415);
    let xz_len = 1.0 - abs(y);
    return normalize(vec3<f32>(sin(x * 6.2831) * xz_len, y, cos(x * 6.2831) * xz_len));
}

fn day_night_factor_range(g: vec3<f32>, lo: f32, hi: f32) -> f32 {
    return sat((dot(g, u.hour_sun.yzw) - lo) / (hi - lo));
}
fn day_night_factor(g: vec3<f32>) -> f32 {
    return day_night_factor_range(g, -0.025, 0.025);
}

// NightifyColor (standardfuncsgfx.fxh:370)
fn nightify_color(day: vec3<f32>, blend: f32) -> vec3<f32> {
    let desat = mix(0.0, 0.72, blend * blend * blend);
    let grey = dot(day, vec3<f32>(0.28, 0.52, 0.20));
    let night = max(vec3<f32>(0.0), mix(vec3<f32>(grey), grey * vec3<f32>(0.32, 0.62, 1.25), vec3<f32>(0.42)));
    return mix(day, night, vec3<f32>(desat)) * 0.24;
}

fn day_night_with_blend(day: vec3<f32>, nf: f32, blend: f32) -> vec3<f32> {
    return mix(day, nightify_color(day, blend), vec3<f32>(nf * 0.85));
}

// CalculateSunDirection (standardfuncsgfx.fxh:598) — southern tropic Z = map_h - 848
fn calc_sun_direction(world: vec3<f32>, g: vec3<f32>) -> vec3<f32> {
    let sel = day_night_factor_range(g, 0.0, 0.0001);
    let sun_z = u.map_mode_sel.y - 848.0;
    let sun2_z = u.map_mode_sel.y - 100.0;
    let sun = vec3<f32>(u.sun_pos.x, 600.0, sun_z);
    let moon = vec3<f32>(u.sun_pos.y, 600.0, sun_z);
    let sun2 = vec3<f32>(u.sun_pos.z, 600.0, sun2_z);
    let moon2 = vec3<f32>(u.sun_pos.w, 600.0, sun2_z);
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

// AmbientLight (standardfuncsgfx.fxh:456) with constants.fxh directional ambient maps
fn amb_pair(day_p: vec3<f32>, day_n: vec3<f32>, night_p: vec3<f32>, night_n: vec3<f32>, neg: bool, night: f32) -> vec3<f32> {
    let d = select(day_p, day_n, neg);
    let nn = select(night_p, night_n, neg);
    return mix(d, sat3(nn * 3.0), vec3<f32>(night));
}
fn ambient_light(n_in: vec3<f32>, night: f32) -> vec3<f32> {
    let n = normalize(n_in - smoothstep(-0.6, 0.5, dot(n_in, vec3<f32>(0.0, -1.0, 0.0))) * vec3<f32>(0.0, 0.9, 0.0));
    let sq = n * n;
    return sq.x * amb_pair(
            vec3<f32>(0.12, 0.12, 0.09), vec3<f32>(0.16, 0.16, 0.16),
            vec3<f32>(0.18, 0.20, 0.24), vec3<f32>(0.04, 0.05, 0.08), n.x < 0.0, night)
         + sq.y * amb_pair(
            vec3<f32>(0.12, 0.14, 0.17), vec3<f32>(0.0, 0.0, 0.0),
            vec3<f32>(0.04, 0.06, 0.10), vec3<f32>(0.0, 0.0, 0.05), n.y < 0.0, night)
         + sq.z * amb_pair(
            vec3<f32>(0.08, 0.09, 0.13), vec3<f32>(0.06, 0.06, 0.07),
            vec3<f32>(0.06, 0.10, 0.16), vec3<f32>(0.12, 0.13, 0.18), n.z < 0.0, night);
}

fn distance_fog(world: vec3<f32>) -> f32 {
    let diff = u.cam_pos.xyz - world;
    let vfog = 1.0 - abs(normalize(diff).y);
    let sqd = dot(diff, diff);
    let b = 200.0 * 200.0;
    let e = 2200.0 * 2200.0;
    return sat(min((sqd - b) / (e - b), 0.28)) * vfog * vfog;
}

fn sun_light(world: vec3<f32>, g: vec3<f32>, nf: f32, nrm: vec3<f32>, to_cam: vec3<f32>,
              spec_color: vec3<f32>, gloss_nl: f32, snow_alpha: f32, diffuse: vec3<f32>) -> vec3<f32> {
    let day_f = 1.0 - nf;
    let night_f = day_night_factor_range(g, -0.025, 0.025);
    let shadow_term = sat(day_f + night_f);
    let sun_intensity = u.sun_diffuse.rgb * u.sun_diffuse.a * shadow_term * day_f
                      + u.moon_diffuse.rgb * (u.moon_diffuse.a * 0.25) * shadow_term * night_f;
    let light_dir = -calc_sun_direction(world, g);
    let h = normalize(to_cam + light_dir);
    let ndl = sat(dot(nrm, light_dir));
    let ndh = sat(dot(nrm, h));
    let norm = (gloss_nl + 2.0) / 8.0;
    let fres = spec_color + (vec3<f32>(1.0) - spec_color) * pow(1.0 - sat(dot(light_dir, h)), 5.0);
    let spec = norm * pow(ndh, gloss_nl) * fres;
    let diff_light = sun_intensity * (0.28 + 0.72 * ndl);
    let spec_light = spec * sun_intensity * ndl * 0.35;
    let amb = ambient_light(nrm, nf);
    let snow_amb = vec3<f32>(0.2, 0.5, 0.85) * 0.04 * smoothstep(0.0, 0.1, snow_alpha);
    return ((snow_amb + amb + diff_light) * diffuse) + spec_light;
}

fn lut_xy(i: u32) -> vec2<i32> { return vec2<i32>(i32(i % 8192u), i32(i / 8192u)); }

fn wrap_ti(p: vec2<i32>, dims_i: vec2<i32>) -> vec2<i32> {
    let wx = ((p.x % dims_i.x) + dims_i.x) % dims_i.x;
    let wy = clamp(p.y, 0, dims_i.y - 1);
    return vec2<i32>(wx, wy);
}

fn load_pid_wrap(p: vec2<i32>, dims_i: vec2<i32>) -> u32 {
    return textureLoad(pid, wrap_ti(p, dims_i), 0).r;
}

fn load_owner(p_id: u32) -> u32 {
    if (p_id == 0u) { return 0u; }
    return textureLoad(owner_lut, lut_xy(p_id), 0).r;
}

fn load_state(p_id: u32) -> u32 {
    if (p_id == 0u) { return 0u; }
    return textureLoad(state_lut, lut_xy(p_id), 0).r;
}

fn is_land_at(p: vec2<i32>, dims_i: vec2<i32>) -> bool {
    return textureLoad(water_mask, wrap_ti(p, dims_i), 0).r <= 0.5;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(idmap));
    let dims_i = vec2<i32>(dims);
    let tc = in.uv * dims;
    let ti = vec2<i32>(floor(tc));
    let f_sub = fract(tc);

    // Uniform-control-flow screen-space derivatives (REQUIRED before any non-uniform branch).
    var tile_repeat = in.uv * u.map_params.z;
    tile_repeat.x = tile_repeat.x * (u.map_mode_sel.x / u.map_mode_sel.y);
    let lod = clamp(mipmap_level(tile_repeat) - 0.5, 0.0, 6.0);
    let px_per_screen = max(max(length(dpdx(tc)), length(dpdy(tc))), 0.05);

    if (ti.x < 0 || ti.y < 0 || ti.x >= dims_i.x || ti.y >= dims_i.y) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    let map_uv = vec2<f32>(in.uv.x, clamp(in.uv.y, 0.0005, 0.9995));
    let g = calc_globe_normal(in.prepos.xz);
    let nf = day_night_factor(g);

    // ==================================================================
    // PixelShaderUnderwater (pdxmap.shader:407) — submerged coastal seabed
    // ==================================================================
    let is_sea = textureSampleLevel(water_mask, atlas_s, map_uv, 0.0).r > 0.5;
    if (is_sea) {
        let hn_w = textureSampleLevel(height_normal, atlas_s, map_uv, 0.0).rbg - vec3<f32>(0.5);
        let n_w = normalize(vec3<f32>(hn_w.x, hn_w.y, -hn_w.z));
        let dw = map_uv * vec2<f32>(u.map_mode_sel.x / 32.0, u.map_mode_sel.y / 32.0);
        let diff_w = to_linear(textureSampleLevel(atlas, atlas_s, dw, 0.0).rgb);
        let tint_w = to_linear(textureSampleLevel(wm, atlas_s, map_uv, 0.0).rgb) * 0.5;
        let wa = sat((in.prepos.y - 5.3) / (13.0 - 5.3));
        let sun_w = sun_light(in.prepos, g, nf, n_w, normalize(u.cam_pos.xyz - in.prepos),
            u.sun_diffuse.rgb * 0.08, 1.0 + 15.0 * 4.0, 0.0, diff_w);
        var out_w = mix(tint_w, sun_w, vec3<f32>(wa * 0.65));
        out_w = mix(out_w, to_linear(vec3<f32>(0.12, 0.28, 0.6)), vec3<f32>(distance_fog(in.prepos) * 0.5));
        out_w = day_night_with_blend(out_w, nf, 0.25);
        return vec4<f32>(tonemap_srgb(out_w), 1.0);
    }

    // ==================================================================
    // PixelShaderTerrain (pdxmap.shader:227) — dry land
    // ==================================================================
    let pid_here = textureLoad(pid, ti, 0).r;
    let own_here = load_owner(pid_here);
    let st_here = load_state(pid_here);

    // ---- calculate_map_tex_index + 4-corner bilinear atlas blend
    let offs = vec2<f32>(-0.5, -0.5) / dims;
    let ids = textureSampleLevel(idmap, atlas_s, map_uv + offs, 0.0);
    let idx = calculate_map_tex_index(ids);
    let mip_texels = pow(2.0, 11.0 - lod);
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
        diffuse = mix(mix(ru, lu, vec4<f32>(vfrac.x)), mix(rd, diffuse, vec4<f32>(vfrac.x)), vec4<f32>(vfrac.y));
        tnraw = mix(mix(tn_ru, tn_lu, vec4<f32>(vfrac.x)), mix(tn_rd, tnraw, vec4<f32>(vfrac.x)), vec4<f32>(vfrac.y));
    }
    let v_gloss = diffuse.a;

    // ---- Surface normal: world_normal.bmp (mountain relief) × atlas_normal0 detail
    let hn_raw = textureSampleLevel(height_normal, atlas_s, map_uv, 0.0).rbg - vec3<f32>(0.5);
    var normal = normalize(vec3<f32>(hn_raw.x * 1.45, hn_raw.y, -hn_raw.z * 1.45));
    let detail_raw = tnraw.rbg - vec3<f32>(0.5);
    let detail = normalize(vec3<f32>(detail_raw.x * 0.7, detail_raw.y, detail_raw.z * 0.7));
    normal = normalize(rotate_vector_by_vector(normal, detail));
    let v_spec = tnraw.a * tnraw.a * 0.35;

    // ---- Real geographic terrain base (atlas0 overlaid with colormap_rgb_cityemissivemask_a.dds)
    let tc_sample = textureSampleLevel(terrain_cmap, atlas_s, map_uv, 0.0);
    let city_mask = tc_sample.a;
    let atlas_lin = to_linear(diffuse.rgb);
    let geo_tint_lin = to_linear(tc_sample.rgb);
    let terrain_lin = get_overlay(atlas_lin, geo_tint_lin, 0.75);

    // ---- Crisp anti-aliased Country, Coast, State & Province Border Detection
    // 8-connected neighbor distances in continuous texel space -> converted to screen pixels!
    var d_country = 99.0;
    var d_coast = 99.0;
    var d_state = 99.0;
    var d_prov = 99.0;

    let step_c = clamp(i32(round(px_per_screen * 0.9)), 1, 2);
    var offs8 = array<vec2<i32>, 8>(
        vec2<i32>( 1,  0), vec2<i32>(-1,  0), vec2<i32>( 0,  1), vec2<i32>( 0, -1),
        vec2<i32>( 1,  1), vec2<i32>(-1,  1), vec2<i32>( 1, -1), vec2<i32>(-1, -1)
    );
    var edge_d = array<f32, 8>(
        1.0 - f_sub.x, f_sub.x, 1.0 - f_sub.y, f_sub.y,
        length(vec2<f32>(1.0 - f_sub.x, 1.0 - f_sub.y)),
        length(vec2<f32>(f_sub.x, 1.0 - f_sub.y)),
        length(vec2<f32>(1.0 - f_sub.x, f_sub.y)),
        length(vec2<f32>(f_sub.x, f_sub.y))
    );

    for (var k = 0; k < 8; k = k + 1) {
        let np = ti + offs8[k];
        let ed = edge_d[k];
        let npid = load_pid_wrap(np, dims_i);
        if (npid != pid_here) {
            d_prov = min(d_prov, ed);
            let n_land = is_land_at(np, dims_i);
            if (!n_land) {
                d_coast = min(d_coast, ed);
            } else {
                let nown = load_owner(npid);
                if (nown != own_here) {
                    d_country = min(d_country, ed);
                } else {
                    let nst = load_state(npid);
                    if (nst != st_here) {
                        d_state = min(d_state, ed);
                    }
                }
            }
        }
    }
    // Second ring at step_c + 1 when zoomed out so country borders never break into dots
    if (step_c > 1 && d_country > 1.0) {
        for (var k = 0; k < 4; k = k + 1) {
            let np = ti + offs8[k] * step_c;
            let npid = load_pid_wrap(np, dims_i);
            if (npid != pid_here && is_land_at(np, dims_i) && load_owner(npid) != own_here) {
                d_country = min(d_country, edge_d[k] + f32(step_c - 1));
            }
        }
    }

    // Inner country gradient border band (HOI4's iconic colored rim along national borders & coasts)
    var band_hits = 0.0;
    let r1 = clamp(i32(round(2.5 + px_per_screen * 1.5)), 2, 5);
    let r2 = clamp(i32(round(5.5 + px_per_screen * 3.0)), 4, 10);
    for (var k = 0; k < 4; k = k + 1) {
        let p1 = ti + offs8[k] * r1;
        let id1 = load_pid_wrap(p1, dims_i);
        if (!is_land_at(p1, dims_i) || load_owner(id1) != own_here) {
            band_hits = band_hits + 0.35;
        }
        let p2 = ti + offs8[k + 4] * r2;
        let id2 = load_pid_wrap(p2, dims_i);
        if (!is_land_at(p2, dims_i) || load_owner(id2) != own_here) {
            band_hits = band_hits + 0.18;
        }
    }
    let inner_band = sat(band_hits);

    // Convert texel edge distances to screen-space pixels & compute smooth AA masks
    let cam_y = u.cam_pos.y;
    let country_w = mix(1.55, 1.25, sat((cam_y - 120.0) / 900.0));
    let country_mask = 1.0 - smoothstep(max(country_w - 0.6, 0.0), country_w + 0.65, d_country / px_per_screen);
    let coast_mask = 1.0 - smoothstep(0.35, 1.35, d_coast / px_per_screen);

    // State border fade: STATE_BORDER_FADE_NEAR=400, FAR=680 (00_graphics.lua:767-768)
    let state_fade = 1.0 - smoothstep(400.0, 680.0, cam_y);
    let state_mask = (1.0 - smoothstep(0.2, 1.05, d_state / px_per_screen)) * state_fade;

    // Province border fade: PROVINCE_BORDER_FADE_NEAR=200, FAR=380 (00_graphics.lua:765-766)
    let prov_fade = 1.0 - smoothstep(200.0, 380.0, cam_y);
    let prov_mask = (1.0 - smoothstep(0.1, 0.85, d_prov / px_per_screen)) * prov_fade;

    // ---- Zoom-dependent Political vs Terrain Blend (constants.fxh GB_CAM_MIN=100, MAX=350)
    let cam_dist = sat((cam_y - 100.0) / (420.0 - 100.0));
    var col = terrain_lin;
    var country_col_lin = terrain_lin;

    if (u.map_mode_sel.z == 2.0) {
        // Natural Terrain mode: pure vivid geographic terrain + crisp subtle relief
        col = terrain_lin * 1.12;
    } else if (u.map_mode_sel.z == 1.0) {
        // States mode
        let sc_srgb = textureLoad(state_col, lut_xy(st_here), 0).rgb;
        var hsv = rgb_to_hsv(sc_srgb);
        hsv.y = sat(hsv.y * 0.78);
        hsv.z = sat(hsv.z * 0.85);
        let sc_lin = to_linear(hsv_to_rgb_gamma(hsv));
        country_col_lin = sc_lin;
        let terrain_luma = dot(terrain_lin, vec3<f32>(0.2126, 0.7152, 0.0722));
        let detail_mod = clamp(0.62 + terrain_luma * 2.1, 0.42, 1.25);
        col = mix(terrain_lin, sc_lin * detail_mod, 0.65);
    } else {
        // Political mode: HOI4 Gradient Border + Zoom-dependent fill
        let pol_srgb = textureLoad(colormap, ti, 0).rgb;
        // Apply 00_graphics.lua COUNTRY_COLOR_SATURATION/BRIGHTNESS_MODIFIER
        var hsv = rgb_to_hsv(pol_srgb);
        hsv.y = sat(hsv.y * 0.78);
        hsv.z = sat(hsv.z * 0.90);
        let pol_lin = to_linear(hsv_to_rgb_gamma(hsv));
        country_col_lin = pol_lin;

        // Preserve mountain/forest/plain luminance texture under the political tint!
        let terrain_luma = dot(terrain_lin, vec3<f32>(0.2126, 0.7152, 0.0722));
        let relief_mod = clamp(0.60 + terrain_luma * 2.30, 0.38, 1.32);
        let pol_shaded = pol_lin * relief_mod;

        // Near (y~100): interior 0.22 political + rich 0.78 inner border band (HOI4 gradient border!)
        // Far  (y>420): interior 0.70 political + rich 0.88 inner border band
        let base_fill = mix(0.22, 0.70, cam_dist);
        let band_fill = mix(0.78, 0.88, cam_dist);
        let fill = max(base_fill, inner_band * band_fill);
        col = mix(terrain_lin, pol_shaded, fill);
    }

    // Selection highlight (selected province + selected country)
    if (u.map_mode_sel.w > 0.0) {
        if (pid_here == u32(u.map_mode_sel.w)) {
            col = mix(col, to_linear(vec3<f32>(1.0, 0.90, 0.42)), 0.38);
        }
        let sel_own = u32(u.mode_params.x);
        if (sel_own != 0u && own_here == sel_own) {
            col = mix(col, col * 1.24 + vec3<f32>(0.025), 0.55);
        }
    }

    // Apply border tinting in linear space (hierarchy: country > coast > state > province)
    let is_natural = u.map_mode_sel.z == 2.0;
    let border_dark_country = mix(vec3<f32>(0.015, 0.015, 0.018), country_col_lin * 0.14, 0.5);
    let border_dark_coast = mix(vec3<f32>(0.02, 0.03, 0.045), col * 0.32, 0.45);
    let border_dark_state = col * 0.48;
    let border_dark_prov = col * 0.74;

    var pre_lit = col;
    if (!is_natural) {
        pre_lit = mix(pre_lit, border_dark_prov, prov_mask * 0.55);
        pre_lit = mix(pre_lit, border_dark_state, state_mask * 0.72);
        pre_lit = mix(pre_lit, border_dark_coast, coast_mask * 0.72);
        pre_lit = mix(pre_lit, border_dark_country, country_mask * 0.92);
    } else {
        pre_lit = mix(pre_lit, border_dark_coast, coast_mask * 0.45);
        pre_lit = mix(pre_lit, border_dark_country, country_mask * 0.45);
    }

    let strong_border = max(country_mask, max(coast_mask * 0.7, state_mask * 0.4));
    let shaded = sun_light(in.prepos, g, nf, normal, normalize(u.cam_pos.xyz - in.prepos),
        vec3<f32>(v_spec), 1.0 + v_gloss * 8.0, 1.0 - v_spec, pre_lit);

    // BORDER_LIGHT_REMOVAL_FACTOR = 0.8 (constants.fxh:206) keeps outlines crisp at all sun angles
    var v_out = mix(shaded, pre_lit * 0.82, 0.65 * strong_border);

    // Distance fog + day/night terminator
    v_out = mix(v_out, to_linear(vec3<f32>(0.12, 0.28, 0.6)), vec3<f32>(distance_fog(in.prepos)));
    v_out = day_night_with_blend(v_out, nf, mix(0.2, 1.0, 1.0 - strong_border));

    // ---- Authentic City Lights at Night (ONLY where colormap_rgb_cityemissivemask_a.dds .a > 0!)
    if (city_mask > 0.01 && nf > 0.01) {
        let cl_raw = textureSampleLevel(city_lights, atlas_s, in.prepos.xz * 0.09103, 0.0).rgb;
        let cl_lin = to_linear(cl_raw);
        let warm_glow = cl_lin * vec3<f32>(1.35, 0.98, 0.52) + vec3<f32>(0.22, 0.14, 0.04) * city_mask;
        v_out = v_out + warm_glow * 5.2 * city_mask * nf;
    }

    return vec4<f32>(tonemap_srgb(v_out), 1.0);
}
"#;

/// The ocean surface — `pdxwater.shader`'s `PixelShader`, folded onto a
/// flat plane at WATER_HEIGHT (9.5), with SpecularMap wave attenuation,
/// fixed LEAN Beckmann specular (`sigma`), bathymetry shallow-to-deep tint,
/// coastal foam edge, Fresnel cubemap reflection, and Uncharted2 tonemap.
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
@group(0) @binding(2) var wm: texture_2d<f32>;
@group(0) @binding(3) var lean1: texture_2d<f32>;
@group(0) @binding(4) var lean2: texture_2d<f32>;
@group(0) @binding(5) var s: sampler;
@group(0) @binding(6) var reflection_cube: texture_cube<f32>;
@group(0) @binding(7) var sea_mask: texture_2d<f32>;
@group(0) @binding(8) var waterspec: texture_2d<f32>;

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
fn to_gamma(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(0.45454545)); }
fn to_linear(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2)); }

fn uc2_curve(x: vec3<f32>) -> vec3<f32> {
    let a = 0.22;
    let b = 0.30;
    let c = 0.10;
    let d = 0.20;
    let e = 0.01;
    let f = 0.30;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}

fn tonemap_srgb(linear_col: vec3<f32>) -> vec3<f32> {
    let exposure = 2.6;
    let curr = uc2_curve(max(linear_col, vec3<f32>(0.0)) * exposure);
    let white_scale = vec3<f32>(1.0) / uc2_curve(vec3<f32>(11.2));
    return to_gamma(sat3(curr * white_scale));
}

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
    var y = 1.0 - world_xz.y / u.map_size.y;
    y = 0.17 + (0.93 - 0.17) * y;
    y = -cos(y * 3.1415);
    let xz_len = 1.0 - abs(y);
    return normalize(vec3<f32>(sin(x * 6.2831) * xz_len, y, cos(x * 6.2831) * xz_len));
}
fn dnf(g: vec3<f32>) -> f32 { return sat((dot(g, u.hour_sun.yzw) + 0.025) / 0.05); }

fn nightify_water(day: vec3<f32>) -> vec3<f32> {
    let grey = dot(day, vec3<f32>(0.28, 0.52, 0.20));
    let night = max(vec3<f32>(0.0), mix(vec3<f32>(grey), grey * vec3<f32>(0.25, 0.58, 1.35), vec3<f32>(0.5)));
    return mix(day, night, vec3<f32>(0.55)) * 0.24;
}

fn amb_pair_w(day_p: vec3<f32>, day_n: vec3<f32>, night_p: vec3<f32>, night_n: vec3<f32>, neg: bool, night: f32) -> vec3<f32> {
    let d = select(day_p, day_n, neg);
    let nn = select(night_p, night_n, neg);
    return mix(d, sat3(nn * 3.0), vec3<f32>(night));
}
fn ambient_light(n_in: vec3<f32>, night: f32) -> vec3<f32> {
    let n = normalize(n_in - smoothstep(-0.6, 0.5, dot(n_in, vec3<f32>(0.0, -1.0, 0.0))) * vec3<f32>(0.0, 0.9, 0.0));
    let sq = n * n;
    return sq.x * amb_pair_w(
            vec3<f32>(0.10, 0.11, 0.09), vec3<f32>(0.14, 0.15, 0.16),
            vec3<f32>(0.18, 0.20, 0.24), vec3<f32>(0.04, 0.05, 0.08), n.x < 0.0, night)
         + sq.y * amb_pair_w(
            vec3<f32>(0.10, 0.13, 0.18), vec3<f32>(0.0, 0.0, 0.0),
            vec3<f32>(0.03, 0.05, 0.09), vec3<f32>(0.0, 0.0, 0.05), n.y < 0.0, night)
         + sq.z * amb_pair_w(
            vec3<f32>(0.07, 0.09, 0.14), vec3<f32>(0.05, 0.06, 0.08),
            vec3<f32>(0.06, 0.10, 0.16), vec3<f32>(0.12, 0.13, 0.18), n.z < 0.0, night);
}

fn calc_sun_dir_water(world: vec3<f32>, sel: f32) -> vec3<f32> {
    let sun_z = u.map_size.y - 848.0;
    let sun2_z = u.map_size.y - 100.0;
    let sun = vec3<f32>(u.sun_pos.x, 5000.0, sun_z);
    let moon = vec3<f32>(u.sun_pos.y, 550.0, sun_z);
    let sun2 = vec3<f32>(u.sun_pos.z, 5000.0, sun2_z);
    let moon2 = vec3<f32>(u.sun_pos.w, 550.0, sun2_z);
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
    let map_uv = vec2<f32>(in.uv.x, clamp(in.uv.y, 0.0005, 0.9995));
    if (textureSampleLevel(sea_mask, s, map_uv, 0.0).r < 0.5) { discard; }

    // MultiSampleTexX(HeightTexture) — pdxwater.shader:257-282
    var h = 0.0;
    let px = 1.0 / vec2<f32>(textureDimensions(height_tex));
    for (var i = -1; i <= 1; i = i + 1) {
        for (var j = -1; j <= 1; j = j + 1) {
            h = h + textureSampleLevel(height_tex, s, map_uv + vec2<f32>(f32(i), f32(j)) * px * 0.5, 0.0).r;
        }
    }
    let world_h = (h / 9.0) * (255.0 * 0.1);
    let water_shore = sat((world_h / 9.57 - 0.954) * 25.0);
    let shallow = sat(1.0 - (9.5 - world_h) / 3.8);

    // SampleWater — 4-octave animated LEAN wave advection (standardfuncsgfx.fxh:1230)
    let t = u.time.x * (1.0 / 50.0);
    let a1 = sample_lean(map_uv * (1000.0 * vec2<f32>(0.9, 1.0)) + vec2<f32>(t, t * 0.1));
    let a2 = sample_lean(map_uv * (700.0 * vec2<f32>(0.95, 1.05)) + vec2<f32>(t * 0.1, t * 2.0));
    let b1 = blend_lean(0.5, a1, a2);
    let c1 = sample_lean(map_uv * (534.0 * vec2<f32>(1.05, 0.95)) + vec2<f32>(-t * 0.2, -t * 2.0));
    let c2 = sample_lean(map_uv * (300.0 * vec2<f32>(1.0)) + vec2<f32>(-t, -t * 0.1));
    let b2 = blend_lean(0.5, c1, c2);
    let m = blend_lean(0.5, b1, b2);

    // SpecularMap wave flattening (pdxwater.shader:289-296)
    let v_spec_map = textureSampleLevel(waterspec, s, map_uv, 0.0).a;
    let flatten = mix(0.35, 1.0, v_spec_map);
    var normal = normalize(vec3<f32>(m[0] * flatten * 0.6, 1.0 + (1.0 - flatten), m[1] * flatten * 0.6));
    let bvec = vec2<f32>(m[0], m[1]) * flatten;
    let mvec = vec3<f32>(m[2], m[3], m[4]) * (flatten * flatten);

    let g = calc_globe_normal(in.world.xz);
    let night_f = dnf(g);
    let day_f = 1.0 - night_f;

    // LEAN Beckmann specular (pdxwater.shader:303-310 — fixed sigma components!)
    let sun_dir = calc_sun_dir_water(in.world, night_f);
    let to_cam = normalize(u.cam_pos.xyz - in.world);
    let hh = normalize(to_cam.xzy + -sun_dir.xzy);
    let hwave = hh.xy / max(abs(hh.z), 0.05) - bvec;
    let sigma = mvec - vec3<f32>(bvec.x * bvec.x, bvec.y * bvec.y, bvec.x * bvec.y);
    let det = sigma.x * sigma.y - sigma.z * sigma.z;
    let e = hwave.x * hwave.x * sigma.y + hwave.y * hwave.y * sigma.x - 2.0 * hwave.x * hwave.y * sigma.z;
    let lean_spec = select(0.0, exp(-0.5 * e / max(det, 1e-4)) / sqrt(max(det, 1e-4)), det > 1e-4);

    // Sun specular glint + directional light
    let shadow_term = sat(day_f + night_f);
    let sun_i = u.sun_diffuse.rgb * u.sun_diffuse.a * shadow_term * day_f
              + u.moon_diffuse.rgb * (u.moon_diffuse.a * 0.28) * shadow_term * night_f;
    let to_light = -sun_dir;
    let hv = normalize(to_cam + to_light);
    let ndl = sat(dot(normal, to_light));
    let ndh = sat(dot(normal, hv));
    let spec_pow = 48.0 + sat(lean_spec) * 96.0;
    let fres_spec = vec3<f32>(0.025) + vec3<f32>(0.975) * pow(1.0 - sat(dot(to_light, hv)), 5.0);
    let spec_glint = pow(ndh, spec_pow) * fres_spec * sun_i * ndl * (0.65 + 0.35 * v_spec_map);

    // Deep-to-shallow ocean bathymetry + reflection cubemap (linear space)
    let wcm_lin = to_linear(textureSampleLevel(wm, s, map_uv, 0.0).rgb);
    let shallow_tint = to_linear(vec3<f32>(0.18, 0.44, 0.56));
    let body = mix(wcm_lin * 1.15, mix(wcm_lin * 1.35, shallow_tint, 0.48), shallow * shallow);

    let eye_dir = -to_cam;
    let refl_lin = to_linear(textureSampleLevel(reflection_cube, s, reflect(eye_dir, normal), 0.0).rgb);
    let ndotv = sat(dot(to_cam, normal));
    let fresnel = sat(0.08 + 0.42 * pow(1.0 - ndotv, 4.0));
    var diffuse_col = mix(body, refl_lin * vec3<f32>(0.55, 0.72, 0.92), vec3<f32>(fresnel * 0.45));

    // Subtle coastal shoreline foam right next to land
    let foam_band = smoothstep(0.08, 0.55, water_shore) * (1.0 - smoothstep(0.75, 1.0, water_shore));
    let foam_wave = 0.65 + 0.35 * sin(in.world.x * 0.55 + in.world.z * 0.45 + u.time.x * 1.6);
    diffuse_col = mix(diffuse_col, to_linear(vec3<f32>(0.62, 0.76, 0.84)), foam_band * foam_wave * 0.32);

    // ComposeLight
    let amb = ambient_light(normal, night_f);
    var v_out = ((amb + sun_i * (0.28 + 0.72 * ndl)) * diffuse_col) + spec_glint;

    // Distance fog + day/night terminator
    let diff = u.cam_pos.xyz - in.world;
    let vfog = 1.0 - abs(to_cam.y);
    let sqd = dot(diff, diff);
    let fog = sat(min((sqd - 200.0 * 200.0) / (2200.0 * 2200.0 - 200.0 * 200.0), 0.28)) * vfog * vfog;
    v_out = mix(v_out, to_linear(vec3<f32>(0.12, 0.28, 0.6)), vec3<f32>(fog));
    v_out = mix(v_out, nightify_water(v_out), vec3<f32>(night_f * 0.85));

    return vec4<f32>(tonemap_srgb(v_out), 1.0 - water_shore);
}
"#;

/// River ribbons — `river.shader`, using `RiverSurface_diffuse_0.dds`,
/// `colormap_water_0.dds`, `RiverSurface_masks.dds`, `RiverSurface_normal_0.dds`,
/// and `lean1`/`lean2` animated flow with riverbank alpha feathering, lighting,
/// day/night terminator, and Uncharted2 tonemap.
pub const RIVER_WGSL: &str = r#"
struct U {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    hour_sun: vec4<f32>,
    map_size: vec4<f32>,
    time: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var river_diffuse: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;
@group(0) @binding(3) var water_color: texture_2d<f32>;
@group(0) @binding(4) var river_masks: texture_2d<f32>;
@group(0) @binding(5) var river_normal: texture_2d<f32>;
@group(0) @binding(6) var lean1: texture_2d<f32>;
@group(0) @binding(7) var lean2: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world_uv: vec2<f32>,
};

@vertex
fn vs(@location(0) p: vec4<f32>, @location(1) uv_tan: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.pos = u.view_proj * vec4<f32>(p.xyz, 1.0);
    out.world = p.xyz;
    // river.shader:213-214: along-river U, cross-river V in [0, 1]
    out.uv = vec2<f32>(uv_tan.x * 0.15, uv_tan.y);
    out.world_uv = (p.xz + vec2<f32>(0.5)) / u.map_size.xy;
    return out;
}

fn sat(x: f32) -> f32 { return clamp(x, 0.0, 1.0); }
fn sat3(v: vec3<f32>) -> vec3<f32> { return clamp(v, vec3<f32>(0.0), vec3<f32>(1.0)); }
fn fmod_loop(a: f32) -> f32 { return a - floor(a); }
fn to_gamma(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(0.45454545)); }
fn to_linear(c: vec3<f32>) -> vec3<f32> { return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2)); }

fn uc2_curve(x: vec3<f32>) -> vec3<f32> {
    let a = 0.22;
    let b = 0.30;
    let c = 0.10;
    let d = 0.20;
    let e = 0.01;
    let f = 0.30;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}

fn tonemap_srgb(linear_col: vec3<f32>) -> vec3<f32> {
    let exposure = 2.6;
    let curr = uc2_curve(max(linear_col, vec3<f32>(0.0)) * exposure);
    let white_scale = vec3<f32>(1.0) / uc2_curve(vec3<f32>(11.2));
    return to_gamma(sat3(curr * white_scale));
}

fn calc_globe_normal(world_xz: vec2<f32>) -> vec3<f32> {
    let x = fmod_loop((world_xz.x - 2793.0) / u.map_size.x + u.hour_sun.x);
    var y = 1.0 - world_xz.y / u.map_size.y;
    y = 0.17 + (0.93 - 0.17) * y;
    y = -cos(y * 3.1415);
    let xz_len = 1.0 - abs(y);
    return normalize(vec3<f32>(sin(x * 6.2831) * xz_len, y, cos(x * 6.2831) * xz_len));
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // Symmetric cross-section profile (river.shader:266-288)
    var nuv = in.uv;
    if (nuv.y < 0.5) { nuv.y = 1.0 - nuv.y; }
    let edge_v = sat(nuv.y * 4.0 - 3.0);
    let flow_u = in.uv.x - u.time.x * 0.06;
    let bank_uv = vec2<f32>(flow_u, 1.0 - edge_v);

    // Real shipped water color + animated river surface diffuse + riverbank mask
    let world_uv = vec2<f32>(in.world_uv.x, clamp(in.world_uv.y, 0.0005, 0.9995));
    let wc_lin = to_linear(textureSampleLevel(water_color, s, world_uv, 0.0).rgb) * 1.15;
    let diff_lin = to_linear(textureSampleLevel(river_diffuse, s, bank_uv, 0.0).rgb);
    let mask_sample = textureSampleLevel(river_masks, s, vec2<f32>(flow_u * 0.5, edge_v), 0.0);

    var bank_mix = mask_sample.b;
    var river_alpha = mask_sample.r;
    if (abs(in.uv.y - 0.5) <= 0.25) {
        bank_mix = 0.0;
        river_alpha = 1.0;
    }

    // Animated wave normal from lean2 + riverbank normal
    let l1 = textureSampleLevel(lean1, s, vec2<f32>(flow_u * 2.2, in.uv.y * 1.5), 0.0);
    let l2 = textureSampleLevel(lean2, s, vec2<f32>(flow_u * 3.1, in.uv.y * 2.0) + vec2<f32>(0.0, u.time.x * 0.02), 0.0);
    let w_nrm = normalize(vec3<f32>((l2.x * 2.0 - 1.0) * 0.5, 1.0, (l2.y * 2.0 - 1.0) * 0.5 + (l1.w - 0.5) * 0.2));
    let b_nrm = normalize(textureSampleLevel(river_normal, s, bank_uv, 0.0).rbg - vec3<f32>(0.5));
    let nrm = normalize(mix(w_nrm, b_nrm, bank_mix));

    // Blend river water body with riverbank diffuse + specular glint
    var col = mix(wc_lin * vec3<f32>(0.82, 1.02, 1.18), diff_lin, bank_mix * 0.65);

    let g = calc_globe_normal(in.world.xz);
    let nf = sat((dot(g, u.hour_sun.yzw) + 0.025) / 0.05);
    let day_f = 1.0 - nf;
    let to_cam = normalize(u.cam_pos.xyz - in.world);
    let light_dir = normalize(vec3<f32>(0.25, 0.85, 0.45));
    let ndl = sat(dot(nrm, light_dir));
    let hv = normalize(to_cam + light_dir);
    let spec = pow(sat(dot(nrm, hv)), 32.0) * (1.0 - bank_mix) * 0.12 * day_f;

    let lit = col * (0.28 + 0.72 * ndl * day_f + 0.14 * nf) + vec3<f32>(spec);
    let grey = dot(lit, vec3<f32>(0.28, 0.52, 0.20));
    let night_lit = mix(lit, vec3<f32>(grey) * vec3<f32>(0.28, 0.58, 1.30), vec3<f32>(0.55)) * 0.24;
    let final_lin = mix(lit, night_lit, vec3<f32>(nf * 0.85));

    // Crisp riverbank alpha feathering + subtle fade when zoomed far out
    let cam_fade = 1.0 - smoothstep(1100.0, 2200.0, u.cam_pos.y);
    let cross_feather = smoothstep(0.0, 0.22, 0.5 - abs(in.uv.y - 0.5));
    let alpha = sat(river_alpha * cross_feather * 0.88 * cam_fade);
    return vec4<f32>(tonemap_srgb(final_lin), alpha);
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
