//! S9 weather system config: `common/weather.txt`.
//!
//! This is the parameter table the decompiled weather manager loads
//! (session-29/32 evidence, `analysis/decomp/sim/S9_WEATHER_AND_PHASE_BODIES.md`):
//!
//! * `CWeatherManager::HourlyUpdate` 0x100ae3280 — object offsets that
//!   map 1:1 onto the settings blocks below:
//!     - the temperature range bands (`weather_extreme_cold` …
//!       `weather_extreme_hot`) = the start/stop thresholds the
//!       generation core (0x100af0a60) compares sampled temperature
//!       against — the session-29 "+0x280/+0x288 start/stop" question
//!       resolves to THESE weather.txt settings, not Lua defines
//!     - `weather_ground_snow_medium/high` = the intensity bands
//!       ("+0x228/+0x230")
//!     - mud water-gain / dryout = the "snow/mud accumulation bands"
//!       of the generation core
//! * per-province **terrain adjustments** (the generation core's
//!   per-province temperature adjustment + phenomenon probability
//!   modifiers) come from `terrain_modifiers`:
//!   `value` = chance increase (probability delta), EXCEPT in
//!   `temperature` where it is degrees Celsius.
//! * the phenomena named here are exactly the strategic-region period
//!   weight keys (cw-world::strategic weather periods,
//!   session-31 evidence) — regions define WHEN, this file defines
//!   HOW MUCH.

use std::collections::BTreeMap;
use std::path::Path;

/// One `terrain = { type = X value = V }` entry.
#[derive(Clone, Debug)]
pub struct TerrainModifier {
    pub terrain: String,
    pub value: f64,
}

/// `terrain_modifiers = { <phenomenon> = { terrain = {...} … } }`
/// (plus the `temperature` special case).
#[derive(Default)]
pub struct WeatherTerrainModifiers {
    pub phenomena: BTreeMap<String, Vec<TerrainModifier>>,
}

/// `settings = { … }` — the decompiled manager's numeric config.
#[derive(Default, Clone, Debug)]
pub struct WeatherSettings {
    // temperature
    pub temperature_variation: f64,
    pub max_temperature_change: f64,
    pub temperature_neighbor_smoothing: f64,
    pub temperature_change_neighbor_smoothing: f64,
    /// static-modifier id -> (low, high) temperature band
    pub temperature_bands: BTreeMap<String, (f64, f64)>,
    // mud
    pub water_gain_on_rain_light: f64,
    pub water_gain_on_rain_heavy: f64,
    pub water_gain_max: f64,
    pub water_gain_min: f64,
    pub water_dryout_temperature: (f64, f64),
    pub water_dryout_multiplier: (f64, f64),
    pub mud_min_temperature: f64,
    pub visual_mud_effects: Vec<String>,
    // snowing
    pub snow_gain_on_snowing: f64,
    pub snow_gain_on_blizzard: f64,
    pub snow_gain_max: f64,
    pub snow_visual_min: i64,
    pub snow_melt_temperature: (f64, f64),
    pub snow_melt_multiplier: (f64, f64),
    pub snowing_temperature: (f64, f64),
    pub ground_snow_bands: BTreeMap<String, (f64, f64)>,
    // arctic water
    pub arctic_water_temperature: (f64, f64),
    pub arctic_water_end_temperature: (f64, f64),
    /// chance_increase: phenomenon -> (threshold, factor)
    pub chance_increase: BTreeMap<String, (f64, f64)>,
    /// `duration = { <phenomenon> = { min max } }` — days a region
    /// phenomenon persists once started (min-of-two-dice weighted;
    /// S9 evidence: sub_100aedb80 + the file's own comment).
    pub durations: BTreeMap<String, (i64, i64)>,
    /// `performance = { provinces_per_update regions_per_update
    /// init_run_passes }` (manager +0x2f0/+0x2f4/+0x2f8).
    pub provinces_per_update: i64,
    pub regions_per_update: i64,
    pub init_run_passes: i64,
}

/// The full `common/weather.txt`.
#[derive(Default)]
pub struct WeatherConfig {
    pub terrain_modifiers: WeatherTerrainModifiers,
    pub settings: WeatherSettings,
}

fn f64_of(v: &cw_parser::Val) -> Option<f64> {
    match v {
        cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) => s.parse().ok(),
        cw_parser::Val::F32(f) | cw_parser::Val::F64(f) => Some(*f),
        cw_parser::Val::I32(i) => Some(*i as f64),
        _ => None,
    }
}

/// bare 2-element list container -> (a, b)
fn pair(doc: &cw_parser::Doc, i: u32) -> Option<(f64, f64)> {
    let els: Vec<f64> = doc
        .elements(i)
        .filter_map(|m| f64_of(&m.val))
        .collect();
    if els.len() == 2 {
        Some((els[0], els[1]))
    } else {
        None
    }
}

impl WeatherConfig {
    pub fn load(path: &Path) -> Result<WeatherConfig, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let parsed =
            cw_parser::text::parse(&data, 0).map_err(|e| format!("{}: {e}", path.display()))?;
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
        let mut cfg = WeatherConfig::default();
        for top in doc.members(0) {
            match top.key.as_deref() {
                Some("terrain_modifiers") => {
                    let cw_parser::Val::Container(_) = top.val else { continue };
                    for phen in doc.members(top.idx) {
                        let Some(name) = &phen.key else { continue };
                        let mut mods = Vec::new();
                        for row in doc.members(phen.idx) {
                            if row.key.as_deref() != Some("terrain") {
                                continue;
                            }
                            let mut tm = TerrainModifier { terrain: String::new(), value: 0.0 };
                            for f in doc.members(row.idx) {
                                match f.key.as_deref() {
                                    Some("type") => {
                                        if let cw_parser::Val::Str(t) | cw_parser::Val::Bare(t) =
                                            &f.val
                                        {
                                            tm.terrain = t.clone();
                                        }
                                    }
                                    Some("value") => tm.value = f64_of(&f.val).unwrap_or(0.0),
                                    _ => {}
                                }
                            }
                            mods.push(tm);
                        }
                        cfg.terrain_modifiers.phenomena.insert(name.clone(), mods);
                    }
                }
                Some("settings") => {
                    let cw_parser::Val::Container(_) = top.val else { continue };
                    for block in doc.members(top.idx) {
                        let Some(name) = &block.key else { continue };
                        match name.as_str() {
                            "temperature" => {
                                for f in doc.members(block.idx) {
                                    match f.key.as_deref() {
                                        Some("temperature_variation") => {
                                            cfg.settings.temperature_variation =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("max_temperature_change") => {
                                            cfg.settings.max_temperature_change =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("temperature_neighbor_smoothing") => {
                                            cfg.settings.temperature_neighbor_smoothing =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("temperature_change_neighbor_smoothing") => {
                                            cfg.settings
                                                .temperature_change_neighbor_smoothing =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        // the static-modifier bands:
                                        // weather_extreme_cold = { -100.0 -12.0 } etc.
                                        Some(k) if k.starts_with("weather_") => {
                                            if let Some(p) = pair(&doc, f.idx) {
                                                cfg.settings.temperature_bands
                                                    .insert(k.to_string(), p);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            "mud" => {
                                for f in doc.members(block.idx) {
                                    match f.key.as_deref() {
                                        Some("water_gain_on_rain_light") => {
                                            cfg.settings.water_gain_on_rain_light =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("water_gain_on_rain_heavy") => {
                                            cfg.settings.water_gain_on_rain_heavy =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("water_gain_max") => {
                                            cfg.settings.water_gain_max =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("water_gain_min") => {
                                            cfg.settings.water_gain_min =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("water_dryout_temperature") => {
                                            cfg.settings.water_dryout_temperature =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        Some("water_dryout_multiplier") => {
                                            cfg.settings.water_dryout_multiplier =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        Some("min_temperature") => {
                                            cfg.settings.mud_min_temperature =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            "visual_mud_effects" => {
                                for el in doc.elements(block.idx) {
                                    if let cw_parser::Val::Bare(v) | cw_parser::Val::Str(v) =
                                        &el.val
                                    {
                                        cfg.settings.visual_mud_effects.push(v.clone());
                                    }
                                }
                            }
                            "snowing" => {
                                for f in doc.members(block.idx) {
                                    match f.key.as_deref() {
                                        Some("snow_gain_on_snowing") => {
                                            cfg.settings.snow_gain_on_snowing =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("snow_gain_on_blizzard") => {
                                            cfg.settings.snow_gain_on_blizzard =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("snow_gain_max") => {
                                            cfg.settings.snow_gain_max =
                                                f64_of(&f.val).unwrap_or(0.0)
                                        }
                                        Some("snow_visual_min") => {
                                            cfg.settings.snow_visual_min = match &f.val {
                                                cw_parser::Val::Bare(s) => s.parse().unwrap_or(0),
                                                _ => 0,
                                            }
                                        }
                                        Some("snow_melt_temperature") => {
                                            cfg.settings.snow_melt_temperature =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        Some("snow_melt_multiplier") => {
                                            cfg.settings.snow_melt_multiplier =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        Some("temperature") => {
                                            cfg.settings.snowing_temperature =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        Some(k) if k.starts_with("weather_ground_snow") => {
                                            if let Some(p) = pair(&doc, f.idx) {
                                                cfg.settings
                                                    .ground_snow_bands
                                                    .insert(k.to_string(), p);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            "arctic_water" => {
                                for f in doc.members(block.idx) {
                                    match f.key.as_deref() {
                                        Some("arctic_water_temperature") => {
                                            cfg.settings.arctic_water_temperature =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        Some("arctic_water_end_temperature") => {
                                            cfg.settings.arctic_water_end_temperature =
                                                pair(&doc, f.idx).unwrap_or((0.0, 0.0))
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            "chance_increase" => {
                                for f in doc.members(block.idx) {
                                    if let (Some(k), Some(p)) = (&f.key, pair(&doc, f.idx)) {
                                        cfg.settings.chance_increase.insert(k.clone(), p);
                                    }
                                }
                            }
                            "duration" => {
                                for f in doc.members(block.idx) {
                                    let Some(k) = &f.key else { continue };
                                    let els: Vec<i64> = doc
                                        .elements(f.idx)
                                        .filter_map(|m| match &m.val {
                                            cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) => {
                                                s.parse().ok()
                                            }
                                            cw_parser::Val::I32(i) => Some(*i as i64),
                                            _ => None,
                                        })
                                        .collect();
                                    if els.len() == 2 {
                                        cfg.settings.durations.insert(k.clone(), (els[0], els[1]));
                                    }
                                }
                            }
                            "performance" => {
                                for f in doc.members(block.idx) {
                                    match f.key.as_deref() {
                                        Some("provinces_per_update") => {
                                            cfg.settings.provinces_per_update =
                                                f64_of(&f.val).unwrap_or(0.0) as i64
                                        }
                                        Some("regions_per_update") => {
                                            cfg.settings.regions_per_update =
                                                f64_of(&f.val).unwrap_or(0.0) as i64
                                        }
                                        Some("init_run_passes") => {
                                            cfg.settings.init_run_passes =
                                                f64_of(&f.val).unwrap_or(0.0) as i64
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(cfg)
    }
}
