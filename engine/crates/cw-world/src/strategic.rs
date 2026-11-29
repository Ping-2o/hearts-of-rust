//! Strategic regions, supply areas, supply nodes and the weather
//! period model (map/strategicregions/, map/supplyareas/,
//! map/supply_nodes.txt).
//!
//! Measured against the real game data:
//! * 298 region files; the union of region provinces is EXACTLY the
//!   definition.csv province set minus province 0 (13,381) — an
//!   exact cover, with 56 province ENTRIES duplicated across two
//!   regions (region membership is not a strict partition).
//! * ONE supply area ships (`id=1`, SUPPLYAREA_1, value 12, states
//!   {5 85 763 807}); `supply_nodes.txt` = 727 `<area> <province>`
//!   pairs, all area refs and province refs valid.
//!
//! Region `weather` blocks (session 31): every region ships 12
//! `period` containers, one per calendar month in order. The
//! `between` window encodes `<day-of-month>.<0-based-month>` —
//! verified across ALL 3,576 shipped periods: period i is always
//! `between = { 0.<i> <month_len-1>.<i> }` (Jan `0.0 30.0`, Feb
//! `0.1 27.1`, …, Dec `0.11 30.11`), zero exceptions. The
//! phenomenon keys (no_phenomenon/rain_light/…/min_snow_level)
//! are engine token-table entries (0x2f3d, 0x2f02, …). Period
//! selection semantics (weighted sampling) are the S9 weather
//! manager's; the data model is ported here.

use crate::{par_map_indexed, ro_text, text_doc, Error};
use std::collections::BTreeMap;
use std::path::Path;

/// One weather period of a strategic region
/// (`weather = { period = {…} ×12 }`).
#[derive(Clone, Debug, Default)]
pub struct WeatherPeriod {
    /// `between = { 0.<m> <len-1>.<m> }` — day-of-month `.`
    /// 0-based-month window (empirical, see module docs). The
    /// period's month = its index in [`StrategicRegion::weather`]
    /// (all 298 shipped files order periods Jan..Dec).
    pub between: (f64, f64),
    /// The window as the ENGINE reads it: ((day, 0-based month) of the
    /// window start, (day, month) of the end) parsed from the raw
    /// token STRING — the month is the decimal fraction of `D.M`, so
    /// months 10/11 are `0.10`/`0.11` and an f64 read would collapse
    /// them onto month 1 (S9 evidence:
    /// analysis/decomp/sim/S9_WEATHER_GENERATION.md; shipped:
    /// 1-Southern England.txt `between={ 0.10 29.10 }`).
    pub between_dm: ((u32, u32), (u32, u32)),
    /// `temperature = { min max }`.
    pub temperature: (f64, f64),
    /// The remaining scalar weights by key (no_phenomenon,
    /// rain_light, rain_heavy, snow, blizzard, arctic_water, mud,
    /// sandstorm, min_snow_level).
    pub weights: BTreeMap<String, f64>,
}

impl WeatherPeriod {
    /// The 0-based month this period covers — its index in the
    /// region's period list (order-evidenced; see module docs).
    pub fn month(&self, idx: usize) -> u32 {
        idx as u32
    }
}

/// One strategic region (air/weather map layer).
#[derive(Clone, Debug, Default)]
pub struct StrategicRegion {
    pub id: i64,
    /// Localization key (`STRATEGICREGION_1`).
    pub name: String,
    /// Province ids in file order (duplicates preserved).
    pub provinces: Vec<i64>,
    /// The 12 weather periods (Jan..Dec order).
    pub weather: Vec<WeatherPeriod>,
}

impl StrategicRegion {
    /// The weather period for 0-based month `m` (12 shipped, one
    /// per month — the list IS the calendar).
    pub fn period_for_month(&self, m: u32) -> Option<&WeatherPeriod> {
        self.weather.get(m as usize)
    }
}

/// One supply area.
#[derive(Clone, Debug, Default)]
pub struct SupplyArea {
    pub id: i64,
    /// Localization key (`SUPPLYAREA_1`).
    pub name: String,
    pub value: i64,
    /// Member state ids.
    pub states: Vec<i64>,
}

/// One `supply_nodes.txt` line: `<area id> <province id>`.
#[derive(Clone, Copy, Debug)]
pub struct SupplyNode {
    pub area: i64,
    pub province: i64,
}

/// Parse one `period = { between = {a b} temperature = {lo hi}
/// <weight-key> = <f64> … }` container.
fn parse_weather_period(doc: &cw_parser::model::Doc, idx: u32) -> WeatherPeriod {
    let mut p = WeatherPeriod::default();
    p.between_dm = ((0, 0), (0, 0));
    let mut between: Vec<f64> = Vec::with_capacity(2);
    let mut between_txt: Vec<String> = Vec::with_capacity(2);
    let mut temperature: Vec<f64> = Vec::with_capacity(2);
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("between") {
            if doc.is_container(m.idx) {
                for e in doc.members_ro(m.idx) {
                    if e.key.is_some() {
                        continue;
                    }
                    // keep the raw token text: "0.10" is day 0,
                    // month 10 — the fraction is the month.
                    if let Some(s) = ro_text(doc, e.idx) {
                        between_txt.push(s);
                    }
                    if let Some(x) = doc.val_num(e.idx) {
                        between.push(x);
                    }
                }
            }
        } else if k.eq_ignore_ascii_case("temperature") {
            if doc.is_container(m.idx) {
                for e in doc.members_ro(m.idx) {
                    if e.key.is_some() {
                        continue;
                    }
                    if let Some(x) = doc.val_num(e.idx) {
                        temperature.push(x);
                    }
                }
            }
        } else if let Some(w) = doc.val_num(m.idx) {
            p.weights.insert(k.to_ascii_lowercase(), w);
        }
    }
    if between.len() == 2 {
        p.between = (between[0], between[1]);
    }
    if temperature.len() == 2 {
        p.temperature = (temperature[0], temperature[1]);
    }
    // Engine-exact window parse: "D.M" string split (month = the
    // digits after '.', 0-based; day = 0-based day-of-month).
    if between_txt.len() == 2 {
        let parse = |s: &str| -> Option<(u32, u32)> {
            let (d, m) = s.split_once('.')?;
            Some((d.parse().ok()?, m.parse().ok()?))
        };
        if let (Some(a), Some(b)) = (parse(&between_txt[0]), parse(&between_txt[1])) {
            p.between_dm = (a, b);
        }
    }
    p
}

/// Load every `map/strategicregions/*.txt` (one
/// `strategic_region = {…}` block per file), keyed by id.
pub fn load_strategic_regions(dir: &Path) -> Result<BTreeMap<i64, StrategicRegion>, Error> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| Error(format!("{}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    let parsed = par_map_indexed(&files, |_i, file| -> Result<Vec<StrategicRegion>, Error> {
        let doc = text_doc(file)?;
        let mut regions = Vec::new();
        for m in doc.members_ro(0) {
            if !m.key.map(|k| k.eq_ignore_ascii_case("strategic_region")).unwrap_or(false) {
                continue;
            }
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut r = StrategicRegion::default();
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("id") {
                    r.id = doc.val_int(f.idx).unwrap_or(0);
                } else if k.eq_ignore_ascii_case("name") {
                    r.name = ro_text(&doc, f.idx).unwrap_or_default();
                } else if k.eq_ignore_ascii_case("provinces") {
                    if doc.is_container(f.idx) {
                        for e in doc.members_ro(f.idx) {
                            if e.key.is_none() {
                                if let Some(p) = doc.val_int(e.idx) {
                                    r.provinces.push(p);
                                }
                            }
                        }
                    }
                } else if k.eq_ignore_ascii_case("weather") {
                    // weather = { period = {…} ×12 } — session 31
                    if doc.is_container(f.idx) {
                        for p in doc.members_ro(f.idx) {
                            if p.key.map(|k| k.eq_ignore_ascii_case("period")).unwrap_or(false)
                                && doc.is_container(p.idx)
                            {
                                r.weather.push(parse_weather_period(&doc, p.idx));
                            }
                        }
                    }
                }
            }
            if r.id != 0 {
                regions.push(r);
            }
        }
        Ok(regions)
    })?;
    let mut out = BTreeMap::new();
    for batch in parsed {
        for r in batch {
            out.insert(r.id, r);
        }
    }
    Ok(out)
}

/// Load every `map/supplyareas/*.txt` (`supply_area = {…}`
/// blocks), keyed by id.
pub fn load_supply_areas(dir: &Path) -> Result<BTreeMap<i64, SupplyArea>, Error> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| Error(format!("{}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    let mut out = BTreeMap::new();
    for file in files {
        let doc = text_doc(&file)?;
        for m in doc.members_ro(0) {
            if !m.key.map(|k| k.eq_ignore_ascii_case("supply_area")).unwrap_or(false) {
                continue;
            }
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut a = SupplyArea::default();
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("id") {
                    a.id = doc.val_int(f.idx).unwrap_or(0);
                } else if k.eq_ignore_ascii_case("name") {
                    a.name = ro_text(&doc, f.idx).unwrap_or_default();
                } else if k.eq_ignore_ascii_case("value") {
                    a.value = doc.val_int(f.idx).unwrap_or(0);
                } else if k.eq_ignore_ascii_case("states") && doc.is_container(f.idx) {
                    for e in doc.members_ro(f.idx) {
                        if e.key.is_none() {
                            if let Some(s) = doc.val_int(e.idx) {
                                a.states.push(s);
                            }
                        }
                    }
                }
            }
            if a.id != 0 {
                out.insert(a.id, a);
            }
        }
    }
    Ok(out)
}

/// Load `map/supply_nodes.txt` — raw whitespace `<area> <province>`
/// pairs.
pub fn load_supply_nodes(path: &Path) -> Result<Vec<SupplyNode>, Error> {
    let data =
        std::fs::read(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&data);
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() != 2 {
            return Err(Error(format!(
                "{}:{}: expected `<area> <province>`, got {line:?}",
                path.display(),
                n + 1
            )));
        }
        let (Some(area), Some(province)) =
            (cols[0].parse().ok(), cols[1].parse().ok())
        else {
            return Err(Error(format!("{}:{}: bad number(s): {line:?}", path.display(), n + 1)));
        };
        out.push(SupplyNode { area, province });
    }
    Ok(out)
}
