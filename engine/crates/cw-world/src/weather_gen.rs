//! S9 weather generation — the deterministic per-province/per-region
//! weather model, ported from the decompiled CWeatherManager.
//!
//! Evidence: `analysis/decomp/sim/S9_WEATHER_GENERATION.md` (session
//! 34, Binary Ninja; every constant cites it). All values are 1e5
//! fixed point (the engine's CFixedPoint scale, session 3).
//!
//! Model:
//! * **Init pre-warm** (`init_run_passes` = 14, common/weather.txt
//!   `performance`): each pass processes ALL provinces with the
//!   `<true>` core (sub_100af2a40) — seeding base = staged = the
//!   period midpoint — sampling the date (passes−1−p) days behind the
//!   campaign start (the staggered clock, evidence).
//! * **Steady hours** (sub_100ae2780 with passes = 1, idx = 0): a
//!   rotating batch of `provinces_per_update` provinces runs the
//!   `<false>` core (sub_100af0a60): a quantized seeded noise walk on
//!   the change accumulator (clamped ±max_temperature_change, reset
//!   at the period range bounds), then the batch leaf's neighbor
//!   smoothing, then the modifier recompute pass
//!   (CProvinceWeatherUpdateModifiersThreaded, sub_100af1640 →
//!   sub_100ae7c70 — the S6 static-modifier bridge).
//! * Snow accumulates from the region's snow/blizzard flags and
//!   melts by a temperature band — **half the melt feeds mud**.
//! * Mud (water) accumulates from rain_light/rain_heavy and dries by
//!   a temperature band; presence is a probability roll vs the
//!   period's mud weight × terrain chance × present/absent scales.
//! * **Regions** re-roll their phenomenon after a duration draw
//!   (min-of-two-dice, days × 24h), by a cumulative-weight dice over
//!   {no_phenomenon, rain_light, rain_heavy, snow, blizzard} with
//!   warmth and terrain-composition scaling; arctic water is a
//!   freeze/thaw hysteresis roll.

use crate::strategic::{StrategicRegion, WeatherPeriod};
use crate::weather::WeatherConfig;
use std::collections::BTreeMap;

/// The engine's fixed-point scale (1e5).
pub const SCALE: i64 = 100_000;

// ---------------------------------------------------------------------------
// The seeded hash (evidence §"The seeded hash"; all >> are LOGICAL,
// all multiplies wrap — instruction-confirmed in sub_100af0a60)
// ---------------------------------------------------------------------------

#[inline]
fn shr8(x: i32) -> i32 {
    ((x as u32) >> 8) as i32
}

/// The engine's seeded weather noise cascade over
/// `id + idx + seed` (int32 wrapping). Verbatim from the decompiles.
#[inline]
pub fn weather_cascade(id: i32, idx: i32, seed: i32) -> i32 {
    let h = id.wrapping_add(idx).wrapping_add(seed);
    let a = h.wrapping_mul(0x7eb8da44);
    let x = shr8(a) ^ a;
    let y = x.wrapping_add(0x10d8365e);
    let c = (y << 8 ^ y).wrapping_mul(0x6d22f31b);
    let d = h.wrapping_mul(0x205ad647);
    let u = shr8(d) ^ d;
    let v = u.wrapping_sub(0x4b0c3ceb);
    let f = (v << 8 ^ v).wrapping_mul(0x387a9f3a);
    let g = shr8(f).wrapping_mul(0xb5297a4d_u32 as i32).wrapping_add(shr8(c));
    let p = shr8(g).wrapping_add(0x68e31da4);
    let q = (p << 8 ^ p).wrapping_mul(0x1b56c4e9);
    shr8(q).wrapping_mul(0x92d68ca2_u32 as i32)
}

/// The raw dice value: `((j & 0x7ffffffe) ^ (j >>> 8))` — always
/// non-negative (logical shifts, instruction-verified).
#[inline]
fn dice_raw(id: i32, idx: i32, seed: i32) -> i64 {
    let j = weather_cascade(id, idx, seed);
    (((j & 0x7ffffffe) as i64) ^ ((j as u32 >> 8) as i64)) as i64
}

/// The dice roll ∈ [0, 100000): `raw % 1e5` (raw ≥ 0 — the engine's
/// remainder reconstruction, evidence).
#[inline]
pub fn weather_dice(id: i32, idx: i32, seed: i32) -> i64 {
    dice_raw(id, idx, seed) % SCALE
}

/// The temperature noise: quantized to whole units —
/// `(raw − raw%1e5) − 1e5` per 1e5 = `raw/1e5 − 1` units (the
/// engine subtracts the remainder before scaling, evidence).
#[inline]
fn noise_units(id: i32, idx: i32, seed: i32) -> i64 {
    dice_raw(id, idx, seed) / SCALE - 1
}

/// The scheduling dice: min of two rolls, the second with the id
/// tweaked by −0x4ad685b3 (sub_100aedb80 — the file's own comment:
/// "weighted towards lower numbers (by picking smallest of two
/// random numbers)").
#[inline]
fn duration_dice(id: i32, idx: i32, seed: i32) -> i64 {
    let d1 = weather_dice(id, idx, seed);
    let d2 = weather_dice(id.wrapping_sub(0x4ad685b3), idx, seed);
    d1.min(d2)
}

// ---------------------------------------------------------------------------
// Config (manager offsets ↔ weather.txt keys, evidence §"offsets")
// ---------------------------------------------------------------------------

fn fx(v: f64) -> i64 {
    (v * SCALE as f64).round() as i64
}

/// A phenomenon of the region dice / period weight map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phenomenon {
    NoPhenomenon,
    RainLight,
    RainHeavy,
    Snow,
    Blizzard,
    ArcticWater,
    Sandstorm,
    Mud,
}

impl Phenomenon {
    pub fn key(&self) -> &'static str {
        match self {
            Phenomenon::NoPhenomenon => "no_phenomenon",
            Phenomenon::RainLight => "rain_light",
            Phenomenon::RainHeavy => "rain_heavy",
            Phenomenon::Snow => "snow",
            Phenomenon::Blizzard => "blizzard",
            Phenomenon::ArcticWater => "arctic_water",
            Phenomenon::Sandstorm => "sandstorm",
            Phenomenon::Mud => "mud",
        }
    }
}

/// The generation configuration (1e5 fixed point), converted from
/// `common/weather.txt` + the campaign seed.
#[derive(Clone, Debug)]
pub struct WeatherGenConfig {
    pub seed: i32,
    // temperature
    pub temperature_variation: i64,
    pub max_temperature_change: i64,
    pub temp_neighbor_smoothing: i64,
    pub temp_change_neighbor_smoothing: i64,
    // mud
    pub water_gain_on_rain_light: i64,
    pub water_gain_on_rain_heavy: i64,
    pub water_gain_max: i64,
    pub water_gain_min: i64,
    pub water_dryout_temperature: (i64, i64),
    pub water_dryout_multiplier: (i64, i64),
    /// mud.min_temperature — the presence-roll gate ("When temperature
    /// goes below, the mud disappears (it gets frozen)").
    pub mud_min_temperature: i64,
    // snow
    pub snow_gain_on_snowing: i64,
    pub snow_gain_on_blizzard: i64,
    pub snow_gain_max: i64,
    pub snow_melt_temperature: (i64, i64),
    pub snow_melt_multiplier: (i64, i64),
    /// snowing.temperature {max_allowed, min_for_highest} — the warmth
    /// band (INVERTED order in the file, evidence).
    pub snowing_band: (i64, i64),
    // arctic water hysteresis: freeze {lo,hi}, thaw {lo,hi}
    pub arctic_freeze: (i64, i64),
    pub arctic_thaw: (i64, i64),
    // mud presence roll scales (chance_increase.mud {threshold, factor})
    pub mud_present_scale: i64,
    pub mud_absent_scale: i64,
    // region durations (days): phenomenon -> (min, max)
    pub durations: BTreeMap<String, (i64, i64)>,
    // scheduling (performance block)
    pub provinces_per_update: i64,
    pub regions_per_update: i64,
    pub init_run_passes: i64,
    /// terrain_modifiers per phenomenon: phenomenon -> terrain -> value.
    pub terrain_phen: BTreeMap<String, BTreeMap<String, i64>>,
}

impl WeatherGenConfig {
    pub fn from_weather_txt(cfg: &WeatherConfig, seed: i32) -> WeatherGenConfig {
        let s = &cfg.settings;
        let (_thr, factor) = s.chance_increase.get("mud").copied().unwrap_or((15.0, 0.10));
        let terrain_phen = cfg
            .terrain_modifiers
            .phenomena
            .iter()
            .map(|(phen, tms)| {
                (
                    phen.clone(),
                    tms.iter().map(|tm| (tm.terrain.clone(), fx(tm.value))).collect(),
                )
            })
            .collect();
        WeatherGenConfig {
            seed,
            temperature_variation: fx(s.temperature_variation),
            max_temperature_change: fx(s.max_temperature_change),
            temp_neighbor_smoothing: fx(s.temperature_neighbor_smoothing),
            temp_change_neighbor_smoothing: fx(s.temperature_change_neighbor_smoothing),
            water_gain_on_rain_light: fx(s.water_gain_on_rain_light),
            water_gain_on_rain_heavy: fx(s.water_gain_on_rain_heavy),
            water_gain_max: fx(s.water_gain_max),
            water_gain_min: fx(s.water_gain_min),
            water_dryout_temperature: (fx(s.water_dryout_temperature.0), fx(s.water_dryout_temperature.1)),
            water_dryout_multiplier: (fx(s.water_dryout_multiplier.0), fx(s.water_dryout_multiplier.1)),
            mud_min_temperature: fx(s.mud_min_temperature),
            snow_gain_on_snowing: fx(s.snow_gain_on_snowing),
            snow_gain_on_blizzard: fx(s.snow_gain_on_blizzard),
            snow_gain_max: fx(s.snow_gain_max),
            snow_melt_temperature: (fx(s.snow_melt_temperature.0), fx(s.snow_melt_temperature.1)),
            snow_melt_multiplier: (fx(s.snow_melt_multiplier.0), fx(s.snow_melt_multiplier.1)),
            snowing_band: (fx(s.snowing_temperature.0), fx(s.snowing_temperature.1)),
            arctic_freeze: (fx(s.arctic_water_temperature.0), fx(s.arctic_water_temperature.1)),
            arctic_thaw: (fx(s.arctic_water_end_temperature.0), fx(s.arctic_water_end_temperature.1)),
            mud_present_scale: SCALE + fx(factor),
            mud_absent_scale: SCALE - fx(factor),
            durations: s.durations.clone(),
            provinces_per_update: if s.provinces_per_update > 0 { s.provinces_per_update } else { 584 },
            regions_per_update: if s.regions_per_update > 0 { s.regions_per_update } else { 7 },
            init_run_passes: if s.init_run_passes > 0 { s.init_run_passes } else { 14 },
            terrain_phen,
        }
    }

    pub fn temp_adj(&self, terrain: &str) -> i64 {
        self.terrain_phen.get("temperature").and_then(|m| m.get(terrain)).copied().unwrap_or(0)
    }

    fn mud_adj(&self, terrain: &str) -> i64 {
        self.terrain_phen.get("mud").and_then(|m| m.get(terrain)).copied().unwrap_or(0)
    }
}

// ---------------------------------------------------------------------------
// Period windows (engine-exact "D.M" strings; annual hour keys)
// ---------------------------------------------------------------------------

/// Cumulative days before each 0-based month.
const MONTH_DAYS: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

/// The window [start, end] in hours-of-year, from the engine-exact
/// `between_dm`: start = the D.M day at 00:00, end = the D.M day at
/// **23:00** (end-of-day — the shipped `0.0 30.0` Jan→Feb tiling
/// pins it: a bare day-end would leave a 23-hour gap the engine's
/// own validator (sub_100ae3da0) would reject as "missing periods").
/// Wrapping periods (start > end) extend into the next year.
pub fn period_window(p: &WeatherPeriod, year_hours: i64) -> (i64, i64) {
    let leap = year_hours > 8760;
    let key = |dm: (u32, u32)| {
        let mut d = MONTH_DAYS[(dm.1 as usize).min(11)];
        if leap && dm.1 >= 2 {
            d += 1; // the leap day shifts March onward
        }
        (d + dm.0 as i64) * 24
    };
    let start = key(p.between_dm.0);
    let mut end = key(p.between_dm.1) + 23;
    if end < start {
        end += year_hours;
    }
    (start, end)
}

/// Day-of-year (0-based) of an epoch-hours timestamp, plus that
/// year's length in hours (cw-sim GameDate space: hours since
/// 0001-01-01 proleptic Gregorian).
fn hours_of_year(epoch_hour: i64) -> (i64, i64, i64) {
    let days = epoch_hour.div_euclid(24);
    let (y, doy, leap) = year_and_doy(days);
    (doy * 24 + epoch_hour.rem_euclid(24), if leap { 8784 } else { 8760 }, y)
}

/// days since 0001-01-01 → (year, 0-based day-of-year, leap).
/// Closed form (Hinnant's civil_from_days, anchored to 0001-01-01).
fn year_and_doy(days: i64) -> (i64, i64, bool) {
    let z = days + 719_468; // shift to the March-based era anchor
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400 + 1; // March-based year → civil
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let leap = is_leap(y);
    let mut doy0 = MONTH_DAYS[(m as usize - 1).min(11)] + d - 1;
    if m > 2 && leap {
        doy0 += 1;
    }
    (y, doy0, leap)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

// ---------------------------------------------------------------------------
// States (evidence §"Object layouts")
// ---------------------------------------------------------------------------

/// One province's weather state (SWeatherPerProvince).
#[derive(Clone, Debug, Default)]
pub struct ProvinceWx {
    pub id: i32,
    pub terrain: String,
    /// +0x100 — base temperature.
    pub temp: i64,
    /// +0x158 — the change accumulator (quantized noise walk).
    pub change: i64,
    /// +0x148 — staged temperature (base + change; the roll/decay
    /// working value).
    pub staged: i64,
    /// +0x38 — mud (water level).
    pub mud: i64,
    /// +0x40 — snow level.
    pub snow: i64,
    /// +0x118 — mud presence.
    pub mud_present: bool,
    /// +0x150 — inited by an init pass this tick (roll gate).
    pub inited: bool,
    pub prev_snow: i64,
    pub prev_mud_present: bool,
}

/// One region's weather state (SWeatherPerRegion).
#[derive(Clone, Debug, Default)]
pub struct RegionWx {
    pub id: i64,
    pub rain_light: bool,
    pub rain_heavy: bool,
    pub snow: bool,
    pub blizzard: bool,
    pub arctic_water: bool,
    pub sandstorm: bool,
    /// +0x120 — mean member-province temperature (1e5 fp).
    pub avg_temp: i64,
    /// +0x138 — next-update hour (epoch hours).
    pub next_hour: i64,
}

/// A period's weights, pre-resolved to 1e5 i64 (the engine's period
/// slots, evidence §layouts — no String lookups in hot paths).
#[derive(Clone, Debug, Default)]
struct WxPeriod {
    temp: (i64, i64),
    no_phenomenon: i64,
    rain_light: i64,
    rain_heavy: i64,
    snow: i64,
    blizzard: i64,
    arctic_water: i64,
    mud: i64,
    min_snow_level: i64,
}

fn resolve_period(p: &WeatherPeriod) -> WxPeriod {
    let w = |k: &str| fx(p.weights.get(k).copied().unwrap_or(0.0));
    WxPeriod {
        temp: (fx(p.temperature.0), fx(p.temperature.1)),
        no_phenomenon: w("no_phenomenon"),
        rain_light: w("rain_light"),
        rain_heavy: w("rain_heavy"),
        snow: w("snow"),
        blizzard: w("blizzard"),
        arctic_water: w("arctic_water"),
        mud: w("mud"),
        min_snow_level: w("min_snow_level"),
    }
}

/// The deterministic weather generator.
pub struct WeatherGen {
    pub cfg: WeatherGenConfig,
    pub provinces: Vec<ProvinceWx>,
    pub regions: BTreeMap<i64, RegionWx>,
    /// region id -> its original periods (public reads) + member
    /// province indices.
    region_periods: BTreeMap<i64, (Vec<WeatherPeriod>, Vec<usize>)>,
    /// region id -> the same periods pre-resolved (hot paths).
    wx_periods: BTreeMap<i64, Vec<WxPeriod>>,
    /// region ids in stable order (region batch iteration).
    region_ids: Vec<i64>,
    /// province index -> owning region id (-1 = region-less).
    province_region: Vec<i64>,
    /// province id -> index.
    id_to_idx: BTreeMap<i32, usize>,
    /// province index -> neighbor indices.
    neighbors: Vec<Vec<usize>>,
    /// rotating batch cursors (persist between hours — evidence).
    pub province_cursor: usize,
    pub region_cursor: usize,
}

impl WeatherGen {
    /// Build from the loaded strategic regions, per-province terrain
    /// ((id, terrain) pairs in definition.csv order) and adjacency
    /// (province id -> neighbor province ids).
    pub fn new(
        cfg: WeatherGenConfig,
        regions: &BTreeMap<i64, StrategicRegion>,
        province_terrain: &[(i32, String)],
        adjacency: &BTreeMap<i32, Vec<i32>>,
    ) -> WeatherGen {
        let id_to_idx: BTreeMap<i32, usize> =
            province_terrain.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        let provinces: Vec<ProvinceWx> = province_terrain
            .iter()
            .map(|(id, terrain)| ProvinceWx {
                id: *id,
                terrain: terrain.clone(),
                ..Default::default()
            })
            .collect();
        let neighbors = province_terrain
            .iter()
            .map(|(id, _)| {
                adjacency
                    .get(id)
                    .map(|ns| ns.iter().filter_map(|n| id_to_idx.get(n).copied()).collect())
                    .unwrap_or_default()
            })
            .collect();
        let mut region_periods = BTreeMap::new();
        let mut wx_periods = BTreeMap::new();
        let mut rws = BTreeMap::new();
        for (rid, r) in regions {
            let member_idx: Vec<usize> = r
                .provinces
                .iter()
                .filter_map(|p| id_to_idx.get(&(*p as i32)).copied())
                .collect();
            wx_periods.insert(*rid, r.weather.iter().map(resolve_period).collect());
            region_periods.insert(*rid, (r.weather.clone(), member_idx));
            rws.insert(*rid, RegionWx { id: *rid, ..Default::default() });
        }
        let region_ids: Vec<i64> = regions.keys().copied().collect();
        let province_region = vec![-1i64; provinces.len()];
        let mut gen = WeatherGen {
            cfg,
            provinces,
            regions: rws,
            region_periods,
            wx_periods,
            region_ids,
            province_region,
            id_to_idx,
            neighbors,
            province_cursor: 0,
            region_cursor: 0,
        };
        let assignments: Vec<(usize, i64)> = gen
            .region_periods
            .iter()
            .flat_map(|(rid, (_, members))| members.iter().map(move |m| (*m, *rid)))
            .collect();
        for (m, rid) in assignments {
            if m < gen.province_region.len() {
                gen.province_region[m] = rid;
            }
        }
        gen
    }

    // -- period lookup (sub_100ae3a90: first-match inclusive) --------

    /// The period INDEX covering an epoch hour in one region.
    fn find_pidx(&self, rid: i64, epoch_hour: i64) -> Option<usize> {
        let periods = &self.region_periods.get(&rid)?.0;
        if periods.is_empty() {
            return None;
        }
        let (hoy, year_hours, _y) = hours_of_year(epoch_hour);
        for (i, p) in periods.iter().enumerate() {
            let (s, e) = period_window(p, year_hours);
            if hoy >= s && hoy <= e {
                return Some(i);
            }
        }
        None
    }

    /// The owning region id of a province index (-1 = region-less,
    /// e.g. the definition.csv padding row).
    pub fn region_of_idx(&self, pi: usize) -> i64 {
        self.province_region[pi]
    }

    /// The owning region id of a province id (definition.csv id).
    pub fn region_of_province(&self, province_id: i32) -> Option<i64> {
        let i = *self.id_to_idx.get(&province_id)?;
        let r = self.province_region[i];
        if r < 0 {
            None
        } else {
            Some(r)
        }
    }

    /// Public: the original period for one region id at an epoch hour
    /// (first-match inclusive window — sub_100ae3a90).
    pub fn period_for_region(&self, rid: i64, epoch_hour: i64) -> Option<(&WeatherPeriod, i64)> {
        let (hoy, year_hours, _y) = hours_of_year(epoch_hour);
        for p in &self.region_periods.get(&rid)?.0 {
            let (s, e) = period_window(p, year_hours);
            if hoy >= s && hoy <= e {
                return Some((p, year_hours));
            }
        }
        None
    }

    // -- band helpers (evidence §cores) ------------------------------

    /// Clamp(temp, band) mapped to [0, 1e5] over [lo, hi].
    fn band_factor(temp: i64, lo: i64, hi: i64) -> i64 {
        if hi == lo {
            return 0;
        }
        let (a, b) = if lo < hi { (lo, hi) } else { (hi, lo) };
        (temp.clamp(a, b) - a) * SCALE / (b - a)
    }

    /// The dryout/melt decay multiplier:
    /// `SCALE − X − (Y−X)×factor/SCALE` (verbatim).
    fn decay_mult(x: i64, y: i64, factor: i64) -> i64 {
        SCALE - x - (y - x) * factor / SCALE
    }

    // -- the generation cores (split borrows — no clones) ------------

    /// Shared tail of both cores: snow + mud evolution + the presence
    /// roll (evidence §cores steps 9-11).
    fn evolve_snow_mud_roll(&mut self, pi: usize, idx: i32, pidx: usize) {
        let Self { cfg, provinces, regions, wx_periods, province_region, .. } = self;
        let rid = province_region[pi];
        if rid < 0 {
            return;
        }
        let per = &wx_periods.get(&rid).unwrap()[pidx];
        let (r_rain, r_rain_h, r_snow, r_bliz) = match regions.get(&rid) {
            Some(r) => (r.rain_light, r.rain_heavy, r.snow, r.blizzard),
            None => (false, false, false, false),
        };
        let id = provinces[pi].id;
        let terrain = provinces[pi].terrain.clone();
        let terrain_mud = cfg.mud_adj(&terrain);

        // ---- snow (evidence step 9)
        let snow_floor = 0.max(per.min_snow_level) * cfg.snow_gain_max / SCALE;
        {
            let p = &mut provinces[pi];
            if r_snow {
                p.snow += cfg.snow_gain_on_snowing;
            } else if !r_bliz {
                if p.snow > 0 {
                    let factor = Self::band_factor(
                        p.staged,
                        cfg.snow_melt_temperature.0,
                        cfg.snow_melt_temperature.1,
                    );
                    let mult = Self::decay_mult(
                        cfg.snow_melt_multiplier.0,
                        cfg.snow_melt_multiplier.1,
                        factor,
                    );
                    let old = p.snow;
                    p.snow = mult * p.snow / SCALE;
                    p.mud += (old - p.snow).max(0) / 2; // melt feeds mud
                }
            } else {
                p.snow += cfg.snow_gain_on_blizzard;
            }
            if p.snow < snow_floor {
                p.snow = snow_floor;
            } else if p.snow > cfg.snow_gain_max {
                p.snow = cfg.snow_gain_max;
            }
        }

        // ---- mud (land provinces; the engine gates by the region
        // is-land check sub_101166200)
        {
            let p = &mut provinces[pi];
            if r_rain {
                p.mud += cfg.water_gain_on_rain_light;
            } else if r_rain_h {
                p.mud += cfg.water_gain_on_rain_heavy;
            } else if p.mud > 0 {
                let factor = Self::band_factor(
                    p.staged,
                    cfg.water_dryout_temperature.0,
                    cfg.water_dryout_temperature.1,
                );
                let mult = Self::decay_mult(
                    cfg.water_dryout_multiplier.0,
                    cfg.water_dryout_multiplier.1,
                    factor,
                );
                p.mud = (mult * p.mud / SCALE).max(0);
            }
            if p.mud < 0 {
                p.mud = 0;
            } else if p.mud > cfg.water_gain_max {
                p.mud = cfg.water_gain_max;
            }
        }

        // ---- presence roll (sub_100aec0c0)
        {
            let p = &mut provinces[pi];
            if !p.inited || p.staged <= cfg.mud_min_temperature {
                p.mud_present = false;
            } else {
                let base = if p.mud_present || p.mud >= cfg.water_gain_min {
                    if cfg.water_gain_max >= 3 {
                        p.mud * SCALE / cfg.water_gain_max
                    } else {
                        0
                    }
                } else {
                    0
                };
                let mut prob = base * per.mud / SCALE;
                prob = prob
                    * if p.mud_present { cfg.mud_present_scale } else { cfg.mud_absent_scale }
                    / SCALE;
                prob = prob * (SCALE + terrain_mud) / SCALE;
                p.mud_present = prob > weather_dice(id, idx, cfg.seed);
            }
        }
    }

    /// The temperature section of the `<false>` running core
    /// (sub_100af0a60): prev-shift, quantized noise walk, clamps,
    /// staged.
    fn running_temperature(&mut self, pi: usize, idx: i32, pidx: usize) {
        let Self { cfg, provinces, wx_periods, province_region, .. } = self;
        let rid = province_region[pi];
        if rid < 0 {
            return;
        }
        let per = &wx_periods.get(&rid).unwrap()[pidx];
        let id = provinces[pi].id;
        let terrain = provinces[pi].terrain.clone();
        let adj = cfg.temp_adj(&terrain);
        let (lo, hi) = (per.temp.0 + adj, per.temp.1 + adj);
        {
            let p = &mut provinces[pi];
            p.prev_snow = p.snow;
            p.prev_mud_present = p.mud_present;
        }
        let units = noise_units(id, idx, cfg.seed);
        let p = &mut provinces[pi];
        p.change += units * cfg.temperature_variation * 2;
        if p.change < -cfg.max_temperature_change {
            p.change = -cfg.max_temperature_change;
        } else if p.change > cfg.max_temperature_change {
            p.change = cfg.max_temperature_change;
        }
        let new = p.temp + p.change;
        if new < lo {
            p.change = p.change.max(0);
        } else if new > hi {
            p.change = p.change.min(0);
        }
        // staged stores the pre-adjustment sum (verbatim)
        p.staged = p.temp + p.change;
    }

    /// The `<true>` init core (sub_100af2a40): midpoint reseed.
    fn init_temperature(&mut self, pi: usize, pidx: usize) {
        let Self { cfg, provinces, wx_periods, province_region, .. } = self;
        let rid = province_region[pi];
        if rid < 0 {
            return;
        }
        let per = &wx_periods.get(&rid).unwrap()[pidx];
        let terrain = provinces[pi].terrain.clone();
        let adj = cfg.temp_adj(&terrain);
        let (lo, hi) = (per.temp.0 + adj, per.temp.1 + adj);
        let p = &mut provinces[pi];
        p.prev_snow = p.snow;
        p.prev_mud_present = p.mud_present;
        if p.change < -cfg.max_temperature_change {
            p.change = -cfg.max_temperature_change;
        } else if p.change > cfg.max_temperature_change {
            p.change = cfg.max_temperature_change;
        }
        let mid = lo + (hi - lo) / 2;
        p.temp = mid;
        p.staged = mid;
        p.inited = true;
    }

    /// The batch leaf (sub_100af0880): neighbor smoothing of staged
    /// and change.
    fn smooth_province(&mut self, pi: usize) {
        let Self { cfg, provinces, neighbors, .. } = self;
        let nbs = &neighbors[pi];
        if nbs.is_empty() {
            return;
        }
        let mut sum_base = 0i64;
        let mut sum_change = 0i64;
        for &n in nbs {
            sum_base += provinces[n].temp;
            sum_change += provinces[n].change;
        }
        let avg_base = sum_base / nbs.len() as i64;
        let avg_change = sum_change / nbs.len() as i64;
        let p = &mut provinces[pi];
        p.staged += (avg_base - p.staged) * cfg.temp_neighbor_smoothing / SCALE;
        p.change += (avg_change - p.change) * cfg.temp_change_neighbor_smoothing / SCALE;
    }

    // -- the region update (sub_100aece30) ----------------------------

    /// Region terrain-composition factor for one phenomenon:
    /// `SCALE + Σ (count/total × value)` (sub_100aedaf0 verbatim).
    fn terrain_factor(&self, phen: &str, members: &[usize]) -> i64 {
        let table = match self.cfg.terrain_phen.get(phen) {
            Some(t) if !t.is_empty() => t,
            _ => return SCALE,
        };
        if members.is_empty() {
            return SCALE;
        }
        let mut counts: BTreeMap<&str, i64> = BTreeMap::new();
        let mut total = 0i64;
        for &m in members {
            if m >= self.provinces.len() {
                continue;
            }
            *counts.entry(self.provinces[m].terrain.as_str()).or_insert(0) += 1;
            total += 1;
        }
        if total == 0 {
            return SCALE;
        }
        let mut acc = SCALE;
        for (t, c) in counts {
            if let Some(v) = table.get(t) {
                acc += c * 10_000_000_000i64 / total * v / SCALE;
            }
        }
        acc
    }

    pub fn update_region(&mut self, rid: i64, idx: i32, clock: i64) {
        if clock < self.regions.get(&rid).map(|r| r.next_hour).unwrap_or(0) {
            return;
        }
        let sample = clock - idx as i64 * 24;
        let Some(pidx) = self.find_pidx(rid, sample) else { return };
        let members = self.region_periods.get(&rid).map(|(_, m)| m.clone()).unwrap_or_default();
        let region_id32 = rid as i32;

        // average member-province temperature (inited provinces only)
        let mut sum = 0i64;
        let mut cnt = 0i64;
        for &m in &members {
            if m < self.provinces.len() && self.provinces[m].inited {
                sum += self.provinces[m].temp;
                cnt += 1;
            }
        }
        let avg_temp = if cnt > 0 { sum / cnt } else { 0 };

        // region terrain composition scaling (evidence §sub_100aedaf0)
        let t_rain_l = self.terrain_factor("rain_light", &members);
        let t_rain_h = self.terrain_factor("rain_heavy", &members);
        let t_snow = self.terrain_factor("snow", &members);
        let t_bliz = self.terrain_factor("blizzard", &members);
        let Self { cfg, regions, wx_periods, .. } = self;
        let per = &wx_periods.get(&rid).unwrap()[pidx];
        let seed = cfg.seed;

        // weights: period slots, warmth + terrain scaling
        // warmth band: clamp(avg, min_for_highest..max_allowed) → [0,1e5]
        // (the file lists {max_allowed min_for_highest} INVERTED)
        let warmth = {
            let lo = cfg.snowing_band.1;
            let hi = cfg.snowing_band.0;
            if hi == lo {
                0
            } else {
                (avg_temp.clamp(lo.min(hi), lo.max(hi)) - lo.min(hi)) * SCALE / (hi - lo).abs()
            }
        };
        let mut rain_light = per.rain_light;
        let mut rain_heavy = per.rain_heavy;
        let mut snow_w = per.snow;
        let blizzard_w0 = per.blizzard;
        let arctic_w = per.arctic_water;
        // below the max-snowing temperature, precipitation is snow:
        // rain slots are zeroed; warmth fades snow/blizzard
        if avg_temp < cfg.snowing_band.0 {
            rain_light = 0;
            rain_heavy = 0;
        }
        snow_w = snow_w * (SCALE - warmth) / SCALE;
        let blizzard_w = blizzard_w0 * (SCALE - warmth) / SCALE;
        let rain_light = rain_light * t_rain_l / SCALE;
        let rain_heavy = rain_heavy * t_rain_h / SCALE;
        let snow_w = snow_w * t_snow / SCALE;
        let blizzard_w = blizzard_w * t_bliz / SCALE;

        if rain_light + rain_heavy + snow_w + blizzard_w <= 0 && arctic_w <= 0 {
            let rw = regions.get_mut(&rid).unwrap();
            rw.rain_light = false;
            rw.rain_heavy = false;
            rw.snow = false;
            rw.blizzard = false;
        } else {
            // phenomenon dice: cumulative pick (evidence)
            let total = per.no_phenomenon + rain_light + rain_heavy + snow_w + blizzard_w;
            let roll = weather_dice(region_id32, idx, seed) * total / SCALE;
            let c1 = rain_light;
            let c2 = c1 + rain_heavy;
            let c3 = c2 + snow_w;
            let rw = regions.get_mut(&rid).unwrap();
            if roll > c1 {
                if roll <= c2 {
                    rw.rain_light = false;
                    rw.rain_heavy = true;
                    rw.snow = false;
                    rw.blizzard = false;
                } else if roll <= c3 {
                    rw.rain_light = false;
                    rw.rain_heavy = false;
                    rw.snow = true;
                    rw.blizzard = false;
                } else {
                    rw.rain_light = false;
                    rw.rain_heavy = false;
                    rw.snow = false;
                    rw.blizzard = true;
                }
            } else {
                rw.rain_light = true;
                rw.rain_heavy = false;
                rw.snow = false;
                rw.blizzard = false;
            }
        }

        // arctic water hysteresis roll (freeze vs thaw band)
        if arctic_w > 0 {
            let (lo, hi) = {
                let rw = regions.get(&rid).unwrap();
                if rw.arctic_water { cfg.arctic_thaw } else { cfg.arctic_freeze }
            };
            let prob = if hi == lo {
                0
            } else {
                SCALE - ((avg_temp - lo) * SCALE / (hi - lo)).clamp(0, SCALE)
            };
            let roll = weather_dice(region_id32, idx, seed);
            let rw = regions.get_mut(&rid).unwrap();
            rw.arctic_water = prob * arctic_w / SCALE > roll;
        }

        // scheduling: next update after a duration draw (days × 24h)
        let phen = {
            let cur = regions.get(&rid).unwrap();
            if cur.rain_light {
                "rain_light"
            } else if cur.rain_heavy {
                "rain_heavy"
            } else if cur.snow {
                "snow"
            } else if cur.blizzard {
                "blizzard"
            } else if cur.sandstorm {
                "sandstorm"
            } else {
                "no_phenomenon"
            }
        };
        let (dmin, dmax) = self.cfg.durations.get(phen).copied().unwrap_or((5, 12));
        let d = duration_dice(region_id32, idx, seed);
        let hours = (dmax - dmin) * d * 24 / SCALE + dmin * 24;
        let rw = regions.get_mut(&rid).unwrap();
        rw.avg_temp = avg_temp;
        rw.next_hour = clock + hours;
    }

    // -- drivers --------------------------------------------------------

    /// The init pre-warm: `init_run_passes` passes over ALL provinces
    /// with the `<true>` core, pass p sampling the date
    /// (passes−1−p) days behind `clock` (evidence §"staggered clock").
    pub fn init(&mut self, clock: i64) {
        let n = self.cfg.init_run_passes.max(1) as i32;
        for p in 0..n {
            let idx = n - 1 - p;
            for pi in 0..self.provinces.len() {
                let sample = clock - idx as i64 * 24;
                let rid = self.province_region[pi];
                if rid < 0 {
                    continue;
                }
                if let Some(pidx) = self.find_pidx(rid, sample) {
                    self.init_temperature(pi, pidx);
                    self.evolve_snow_mud_roll(pi, idx, pidx);
                }
            }
            let rids = self.region_ids.clone();
            for rid in rids {
                self.update_region(rid, idx, clock);
            }
        }
        // steady-state pass at idx = 0 (the engine's first live hour)
        for pi in 0..self.provinces.len() {
            let rid = self.province_region[pi];
            if rid < 0 {
                continue;
            }
            if let Some(pidx) = self.find_pidx(rid, clock) {
                self.running_temperature(pi, 0, pidx);
            }
        }
    }

    /// One steady hourly update: rotating province batch (the
    /// `<false>` core + leaf smoothing) + due region updates
    /// (rotating batch). Cursors persist between hours.
    pub fn tick_hour(&mut self, clock: i64) {
        let batch = self.cfg.provinces_per_update.max(1) as usize;
        let n = self.provinces.len();
        if n > 0 {
            let mut cursor = self.province_cursor % n;
            let mut processed: Vec<usize> = Vec::with_capacity(batch.min(n));
            let mut done = 0;
            while done < batch && done < n {
                processed.push(cursor);
                cursor = (cursor + 1) % n;
                done += 1;
            }
            self.province_cursor = cursor;
            for &pi in &processed {
                let rid = self.province_region[pi];
                if rid < 0 {
                    continue;
                }
                if let Some(pidx) = self.find_pidx(rid, clock) {
                    self.running_temperature(pi, 0, pidx);
                    self.evolve_snow_mud_roll(pi, 0, pidx);
                }
            }
            for &pi in &processed {
                self.smooth_province(pi);
            }
        }
        // regions: rotating batch, each re-rolls when its clock is due
        if !self.region_ids.is_empty() {
            let rb = self.cfg.regions_per_update.max(1) as usize;
            let len = self.region_ids.len();
            let mut rc = self.region_cursor % len;
            let mut rdone = 0;
            while rdone < rb && rdone < len {
                let rid = self.region_ids[rc];
                rc = (rc + 1) % len;
                self.update_region(rid, 0, clock);
                rdone += 1;
            }
            self.region_cursor = rc;
        }
    }
}
