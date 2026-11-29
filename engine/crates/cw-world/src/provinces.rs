//! Map province definitions (`map/definition.csv` + `map/continent.txt`).
//!
//! definition.csv is a raw CSV (not Clausewitz text): 8 columns,
//! `id;red;green;blue;type;coastal;terrain;continent` where `type` is
//! `land`/`sea`/`lake`, `coastal` is `true`/`false` and `continent`
//! is the 1-based index into `map/continent.txt`'s `continents = {…}`
//! list (0 = none; province 0 is the map's "unknown" padding row).
//! Verified against the real game data: 13,382 rows — 10,123 land
//! (incl. id 0), 3,133 sea, 126 lake.

use crate::{text_doc, Error};
use std::path::Path;

/// Province terrain classification from definition.csv column 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvinceKind {
    Land,
    Sea,
    Lake,
}

impl ProvinceKind {
    fn parse(s: &str) -> Option<ProvinceKind> {
        match s {
            "land" => Some(ProvinceKind::Land),
            "sea" => Some(ProvinceKind::Sea),
            "lake" => Some(ProvinceKind::Lake),
            _ => None,
        }
    }
}

/// One province definition row.
#[derive(Clone, Debug)]
pub struct Province {
    pub id: i64,
    /// The provinces.bmp paint color (red, green, blue).
    pub rgb: (i64, i64, i64),
    pub kind: ProvinceKind,
    pub coastal: bool,
    /// Terrain type key (`hills`, `urban`, …; `unknown` for id 0).
    pub terrain: String,
    /// Continent name (1-based index into map/continent.txt; 0 → None).
    pub continent: Option<String>,
}

/// The continent list from `map/continent.txt` (1-based indexed by
/// definition.csv's continent column).
#[derive(Clone, Debug, Default)]
pub struct Continents {
    pub names: Vec<String>,
}

impl Continents {
    /// 1-based lookup.
    pub fn get(&self, idx: i64) -> Option<&str> {
        if idx >= 1 {
            self.names.get(idx as usize - 1).map(|s| s.as_str())
        } else {
            None
        }
    }
}

/// Parse `map/continent.txt` — a single `continents = { europe … }`
/// container of bareword elements.
pub fn load_continents(map_dir: &Path) -> Result<Continents, Error> {
    let doc = text_doc(&map_dir.join("continent.txt"))?;
    let mut names = Vec::new();
    for m in doc.members_ro(0) {
        if m.key == Some("continents") {
            for e in doc.members_ro(m.idx) {
                if e.key.is_none() {
                    if let Some(s) = crate::ro_text(&doc, e.idx) {
                        names.push(s);
                    }
                }
            }
        }
    }
    Ok(Continents { names })
}

/// Parse `map/definition.csv` (raw CSV, `;`-separated, 8 columns).
pub fn load_definition_csv(path: &Path, continents: &Continents) -> Result<Vec<Province>, Error> {
    let data =
        std::fs::read(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&data);
    let mut out = Vec::with_capacity(14_000);
    for line in text.lines() {
        let line = line.trim_end_matches('\r').trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        let mut it = line.split(';');
        let (Some(c0), Some(c1), Some(c2), Some(c3), Some(c4), Some(c5), Some(c6), Some(c7), None) = (
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
        ) else {
            let count = line.split(';').count();
            return Err(Error(format!(
                "{}: expected 8 CSV columns, got {count}: {line:?}",
                path.display(),
            )));
        };
        let Some(id) = c0.parse::<i64>().ok() else { continue };
        let Some((r, g, b)) = (|| {
            Some((c1.parse().ok()?, c2.parse().ok()?, c3.parse().ok()?))
        })() else {
            continue;
        };
        let Some(kind) = ProvinceKind::parse(c4) else {
            return Err(Error(format!(
                "{}: unknown province type {:?} in row {id}",
                path.display(),
                c4
            )));
        };
        let coastal = c5 == "true";
        let terrain = c6.to_string();
        let continent = c7
            .parse::<i64>()
            .ok()
            .and_then(|idx| continents.get(idx).map(|s| s.to_string()));
        out.push(Province { id, rgb: (r, g, b), kind, coastal, terrain, continent });
    }
    Ok(out)
}
