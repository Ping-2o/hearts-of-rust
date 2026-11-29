//! Clausewitz map formats (S8).
//!
//! Everything here loads the game's `map/` directory:
//!
//! * `map/default.map` — file references + the tree palette indices
//! * `map/definition.csv` — province id;r;g;b;type;coastal;terrain;continent
//!   (already parsed by cw-world::provinces; re-parsed standalone here)
//! * `map/adjacencies.csv` — strait / canal / impassable links
//!   (`From;To;Type;Through;start_x;start_y;stop_x;stop_y;rule;Comment`)
//! * `map/adjacency_rules.txt` — CW-syntax rules referenced from the CSV
//! * `map/railways.txt` — `level ? x y x y` pixel rows
//! * `map/weatherpositions.txt` — region;lon;lat;?;size CSV
//! * `map/colors.txt` — random country color pool
//! * `map/cities.txt`, `map/ambient_object.txt`, `map/seasons.txt`,
//!   `map/unitstacks.txt` — parsed + censused
//! * **`map/provinces.bmp`** — 24-bit BMP; each pixel's color identifies
//!   the province via definition.csv, black (0,0,0) = province borders.
//!   From it we build the province **contiguity adjacency graph**
//!   (neighboring provinces are separated by 1-px border lines, so
//!   adjacency = direct contact **or** contact across a single border
//!   pixel).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

pub mod pathfind;
pub use pathfind::{
    compute_province_centroids, find_land_path, find_land_path_scaled, find_shortest_land_path,
    Adjacency, EdgeKind, PathCostConfig,
};

// ---------------------------------------------------------------------------
// Province definitions (map/definition.csv)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProvinceType {
    Land,
    Sea,
    Lake,
}

impl ProvinceType {
    fn parse(s: &str) -> ProvinceType {
        match s {
            "land" => ProvinceType::Land,
            "sea" => ProvinceType::Sea,
            "lake" => ProvinceType::Lake,
            _ => ProvinceType::Land, // "unknown" rows: id 0 border
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProvinceDef {
    pub id: u32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub kind: ProvinceType,
    pub coastal: bool,
    pub terrain: String,
    pub continent: u32,
}

/// The province table from `map/definition.csv` (1-based continent index,
/// row `0;0;0;0;land;false;unknown;0` = the black border color, id 0).
#[derive(Default)]
pub struct ProvinceDefs {
    pub provinces: BTreeMap<u32, ProvinceDef>,
    /// color (r<<16|g<<8|b) -> province id (first row wins on collision)
    pub color_to_id: HashMap<u32, u32>,
}

impl ProvinceDefs {
    pub fn load(path: &Path) -> Result<ProvinceDefs, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let mut d = ProvinceDefs::default();
        for line in String::from_utf8_lossy(&data).lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split(';').collect();
            if f.len() < 8 {
                continue;
            }
            let id: u32 = f[0].parse().map_err(|_| format!("bad id: {line}"))?;
            let (r, g, b) = (
                f[1].parse::<u8>().unwrap_or(0),
                f[2].parse::<u8>().unwrap_or(0),
                f[3].parse::<u8>().unwrap_or(0),
            );
            let def = ProvinceDef {
                id,
                r,
                g,
                b,
                kind: ProvinceType::parse(f[4]),
                coastal: matches!(f[5], "true" | "yes"),
                terrain: f[6].to_string(),
                continent: f[7].parse().unwrap_or(0),
            };
            d.color_to_id
                .entry((r as u32) << 16 | (g as u32) << 8 | b as u32)
                .or_insert(id);
            d.provinces.insert(id, def);
        }
        Ok(d)
    }

    pub fn kind(&self, id: u32) -> Option<ProvinceType> {
        self.provinces.get(&id).map(|p| p.kind)
    }
}

// ---------------------------------------------------------------------------
// BMP reading (map/*.bmp — 24-bit uncompressed, bottom-up)
// ---------------------------------------------------------------------------

/// A minimal 24-bit BMP: pixel data only, accessed by (x, y) with
/// **mathematical orientation** (y grows north, like the game's map).
pub struct Bmp {
    pub width: u32,
    pub height: u32,
    /// pixels[y][x] = (r, g, b), y = 0 is the BOTTOM row of the image
    pixels: Vec<u8>,
}

impl Bmp {
    pub fn load(path: &Path) -> Result<Bmp, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        if data.len() < 54 || &data[0..2] != b"BM" {
            return Err(format!("{}: not a BMP", path.display()));
        }
        let u16at = |o: usize| u16::from_le_bytes(data[o..o + 2].try_into().unwrap());
        let u32at = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
        let width = u32at(18);
        let height = u32at(22) as i32;
        let bpp = u16at(28);
        if bpp != 24 {
            return Err(format!("{}: unsupported bpp {bpp}", path.display()));
        }
        let top_down = height < 0;
        let height = height.unsigned_abs();
        let off = u32at(10) as usize;
        let stride = (width as usize * 3 + 3) & !3;
        let mut pixels = vec![0u8; stride * height as usize];
        for row in 0..height as usize {
            // BMP rows are bottom-up unless top-down
            let src_row = if top_down { row } else { height as usize - 1 - row };
            let src = off + src_row * stride;
            pixels[row * stride..(row + 1) * stride]
                .copy_from_slice(&data[src..src + stride]);
        }
        Ok(Bmp { width, height, pixels, })
    }

    #[inline]
    pub fn px(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let stride = (self.width as usize * 3 + 3) & !3;
        let o = y as usize * stride + x as usize * 3;
        (self.pixels[o + 2], self.pixels[o + 1], self.pixels[o]) // BGR -> RGB
    }

    #[inline]
    pub fn color_key(&self, x: u32, y: u32) -> u32 {
        let stride = (self.width as usize * 3 + 3) & !3;
        let o = y as usize * stride + x as usize * 3;
        (self.pixels[o + 2] as u32) << 16
            | (self.pixels[o + 1] as u32) << 8
            | self.pixels[o] as u32
    }
}

/// An 8-bit indexed BMP (the engine's own map rasters:
/// heightmap/terrain/trees/cities/rivers are 8-bit paletted,
/// BMP3 with a 256-entry palette — evidence: the shipped files'
/// headers, and the loader in the binary reads `map/heightmap.bmp`
/// at 0x10303008e). Mathematical orientation (y grows north).
/// The INDEX is the payload (height / terrain type id); the
/// palette is kept for debugging.
pub struct Bmp8 {
    pub width: u32,
    pub height: u32,
    /// index per pixel, row-major, y = 0 is the BOTTOM row.
    pub idx: Vec<u8>,
}

impl Bmp8 {
    pub fn load(path: &Path) -> Result<Bmp8, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        if data.len() < 54 || &data[0..2] != b"BM" {
            return Err(format!("{}: not a BMP", path.display()));
        }
        let u16at = |o: usize| u16::from_le_bytes(data[o..o + 2].try_into().unwrap());
        let u32at = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
        let width = u32at(18);
        let height = u32at(22) as i32;
        let bpp = u16at(28);
        if bpp != 8 {
            return Err(format!("{}: not an 8-bit BMP (bpp {bpp})", path.display()));
        }
        let top_down = height < 0;
        let height = height.unsigned_abs();
        let off = u32at(10) as usize;
        let stride = (width as usize + 3) & !3;
        let mut idx = vec![0u8; stride * height as usize];
        for row in 0..height as usize {
            let src_row = if top_down { row } else { height as usize - 1 - row };
            let src = off + src_row * stride;
            idx[row * stride..(row + 1) * stride]
                .copy_from_slice(&data[src..src + stride]);
        }
        Ok(Bmp8 { width, height, idx })
    }

    #[inline]
    pub fn at(&self, x: u32, y: u32) -> u8 {
        let stride = (self.width as usize + 3) & !3;
        self.idx[y as usize * stride + x as usize]
    }
}

// ---------------------------------------------------------------------------
// The province bitmap -> adjacency graph
// ---------------------------------------------------------------------------

/// Adjacency kind between two provinces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AdjKind {
    /// Direct pixel contact (rare — borders usually intervene)
    Direct,
    /// Contact across a 1-px border line (the normal case)
    AcrossBorder,
    /// From adjacencies.csv (strait / canal / channel / impassable)
    Manual,
}

/// The adjacency graph from `map/provinces.bmp`.
pub struct ProvinceGraph {
    /// undirected edges (min_id, max_id, kind)
    pub edges: BTreeSet<(u32, u32, AdjKind)>,
    /// province -> neighbors
    pub neighbors: BTreeMap<u32, BTreeSet<u32>>,
    /// pixels per province id (province 0 = border color; None-pixels
    /// for colors not in definition.csv are counted as `unknown_pixels`)
    pub pixel_counts: BTreeMap<u32, u64>,
    pub unknown_pixels: u64,
    pub width: u32,
    pub height: u32,
}

impl ProvinceGraph {
    /// Build the contiguity graph from the province bitmap.
    ///
    /// Provinces are outlined with the border color (0,0,0 = id 0); two
    /// provinces are adjacent when their colored regions touch directly
    /// or across a single border pixel. Both contact forms are recorded
    /// separately ([`AdjKind::Direct`] / [`AdjKind::AcrossBorder`]).
    pub fn from_bmp(bmp: &Bmp, defs: &ProvinceDefs) -> ProvinceGraph {
        let mut g = ProvinceGraph {
            edges: BTreeSet::new(),
            neighbors: BTreeMap::new(),
            pixel_counts: BTreeMap::new(),
            unknown_pixels: 0,
            width: bmp.width,
            height: bmp.height,
        };
        // pass 1: classify every pixel's province (0 = border)
        let mut prov = vec![u32::MAX; (bmp.width * bmp.height) as usize];
        for y in 0..bmp.height {
            for x in 0..bmp.width {
                let c = bmp.color_key(x, y);
                let id = match defs.color_to_id.get(&c) {
                    Some(&id) => id,
                    None => {
                        g.unknown_pixels += 1;
                        u32::MAX
                    }
                };
                prov[(y * bmp.width + x) as usize] = id;
                if id != u32::MAX {
                    *g.pixel_counts.entry(id).or_insert(0) += 1;
                }
            }
        }
        let at = |x: u32, y: u32| -> u32 {
            if x >= bmp.width || y >= bmp.height {
                u32::MAX
            } else {
                prov[(y * bmp.width + x) as usize]
            }
        };
        let mut link = |a: u32, b: u32, kind: AdjKind, g: &mut ProvinceGraph| {
            if a == b || a == u32::MAX || b == u32::MAX || a == 0 || b == 0 {
                return;
            }
            let (a, b) = (a.min(b), a.max(b));
            g.edges.insert((a, b, kind));
        };
        // pass 2: direct contact (right / down)
        for y in 0..bmp.height {
            for x in 0..bmp.width {
                let p = at(x, y);
                if p == u32::MAX || p == 0 {
                    continue;
                }
                let r = at(x + 1, y);
                let d = at(x, y + 1);
                if r != u32::MAX && r != 0 {
                    link(p, r, AdjKind::Direct, &mut g);
                }
                if d != u32::MAX && d != 0 {
                    link(p, d, AdjKind::Direct, &mut g);
                }
            }
        }
        // pass 3: across-border contact (right2 / down2 with a border
        // or unknown pixel between)
        for y in 0..bmp.height {
            for x in 0..bmp.width {
                let p = at(x, y);
                if p == u32::MAX || p == 0 {
                    continue;
                }
                let mid_r = at(x + 1, y);
                let r = at(x + 2, y);
                if mid_r != p && r != u32::MAX && r != 0 && r != p {
                    // require the between-pixel to be border/unknown (not
                    // a third province)
                    if mid_r == 0 || mid_r == u32::MAX {
                        link(p, r, AdjKind::AcrossBorder, &mut g);
                    }
                }
                let mid_d = at(x, y + 1);
                let d = at(x, y + 2);
                if mid_d != p && d != u32::MAX && d != 0 && d != p {
                    if mid_d == 0 || mid_d == u32::MAX {
                        link(p, d, AdjKind::AcrossBorder, &mut g);
                    }
                }
            }
        }
        // build neighbor lists
        for &(a, b, _) in &g.edges {
            g.neighbors.entry(a).or_default().insert(b);
            g.neighbors.entry(b).or_default().insert(a);
        }
        g
    }

    pub fn land_neighbors(&self, id: u32, defs: &ProvinceDefs) -> Vec<u32> {
        self.neighbors
            .get(&id)
            .map(|ns| {
                ns.iter()
                    .filter(|&&n| defs.kind(n) == Some(ProvinceType::Land))
                    .copied()
                    .collect()
            })
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// adjacencies.csv (strait / canal / channel / impassable links)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ManualAdjacency {
    pub from: u32,
    pub to: u32,
    /// sea (strait), canal, channel, impassable...
    pub typ: String,
    /// the province the crossing runs THROUGH (0 = none)
    pub through: u32,
    pub start: Option<(i32, i32)>,
    pub stop: Option<(i32, i32)>,
    pub rule: Option<String>,
    pub comment: String,
}

#[derive(Default)]
pub struct Adjacencies {
    pub rows: Vec<ManualAdjacency>,
}

impl Adjacencies {
    pub fn load(path: &Path) -> Result<Adjacencies, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let mut a = Adjacencies::default();
        for (i, line) in String::from_utf8_lossy(&data).lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split(';').collect();
            if i == 0 && f.first() == Some(&"From") {
                continue; // header
            }
            if f.len() < 9 {
                continue;
            }
            let num = |s: &str| s.trim().parse::<i32>().ok();
            let coord = |x: &str, y: &str| -> Option<(i32, i32)> {
                match (num(x), num(y)) {
                    (Some(a), Some(b)) if a >= 0 && b >= 0 => Some((a, b)),
                    _ => None,
                }
            };
            a.rows.push(ManualAdjacency {
                from: f[0].trim().parse().unwrap_or(0),
                to: f[1].trim().parse().unwrap_or(0),
                typ: f[2].trim().to_string(),
                through: f[3].trim().parse().unwrap_or(0),
                start: coord(f[4], f[5]),
                stop: coord(f[6], f[7]),
                rule: (!f[8].trim().is_empty()).then(|| f[8].trim().to_string()),
                comment: f.get(9).unwrap_or(&"").trim().to_string(),
            });
        }
        Ok(a)
    }
}

// ---------------------------------------------------------------------------
// default.map + the smaller map files
// ---------------------------------------------------------------------------

/// `map/default.map` — `key = "value"` file references plus bare lists.
#[derive(Default)]
pub struct DefaultMap {
    pub files: BTreeMap<String, String>,
    /// the `tree = { 3 4 7 10 }` palette indices (present in shipped data)
    pub tree_palette: Vec<u32>,
}

impl DefaultMap {
    pub fn load(path: &Path) -> Result<DefaultMap, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&data);
        let mut dm = DefaultMap::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim().trim_matches('"');
                if k.trim() == "tree" {
                    // `tree = { 3 4 7 10 }` — values on the same line
                    for tok in v.trim_matches(&['{', '}', ' '][..]).split_whitespace() {
                        if let Ok(n) = tok.parse() {
                            dm.tree_palette.push(n);
                        }
                    }
                } else {
                    dm.files.insert(k.trim().to_string(), v.to_string());
                }
            }
        }
        Ok(dm)
    }
}

/// `map/railways.txt` — railway segments as **province chains**:
/// `<level> <cost> <province id>+` (measured: every ref resolves in
/// definition.csv; ids ≤ 13379 < the 13,382-row table).
#[derive(Clone, Debug)]
pub struct Railway {
    pub level: u32,
    pub cost: u32,
    /// province chain the railway runs through (each consecutive pair
    /// is bitmap-adjacent)
    pub provinces: Vec<u32>,
}

pub fn load_railways(path: &Path) -> Result<Vec<Railway>, String> {
    let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(&data).lines() {
        let f: Vec<u32> = line
            .split_whitespace()
            .filter_map(|t| t.parse().ok())
            .collect();
        if f.len() >= 4 {
            out.push(Railway {
                level: f[0],
                cost: f[1],
                provinces: f[2..].to_vec(),
            });
        }
    }
    Ok(out)
}

/// `map/weatherpositions.txt` — `region;lon;lat;?;size` CSV.
#[derive(Clone, Debug)]
pub struct WeatherPosition {
    pub region: u32,
    pub lon: f64,
    pub lat: f64,
    pub size: String,
}

pub fn load_weather_positions(path: &Path) -> Result<Vec<WeatherPosition>, String> {
    let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(&data).lines() {
        let f: Vec<&str> = line.split(';').collect();
        if f.len() < 5 {
            continue;
        }
        if let (Ok(region), Ok(lon), Ok(lat)) =
            (f[0].trim().parse(), f[1].trim().parse(), f[2].trim().parse())
        {
            out.push(WeatherPosition {
                region,
                lon,
                lat,
                size: f[4].trim().to_string(),
            });
        }
    }
    Ok(out)
}

/// `map/colors.txt` — the random country color pool (`color = { r g b }`).
pub fn load_colors(path: &Path) -> Result<Vec<(u8, u8, u8)>, String> {
    let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(&data).lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some(rest) = line.split_once('=') {
            let f: Vec<u8> = rest
                .1
                .trim()
                .trim_matches(&['{', '}', ' '][..])
                .split_whitespace()
                .filter_map(|t| t.parse().ok())
                .collect();
            if f.len() == 3 {
                out.push((f[0], f[1], f[2]));
            }
        }
    }
    Ok(out)
}

/// One pass over the whole `map/` directory: the S8 census.
#[derive(Default)]
pub struct MapData {
    pub default_map: DefaultMap,
    pub defs: ProvinceDefs,
    pub graph: Option<ProvinceGraph>,
    pub adjacencies: Adjacencies,
    pub adjacency_rules: usize, // top-level rule blocks
    pub railways: Vec<Railway>,
    pub weather_positions: Vec<WeatherPosition>,
    pub colors: Vec<(u8, u8, u8)>,
    pub ambient_objects: usize,
    pub unitstacks: usize,
    pub seasons_blocks: usize,
}

impl MapData {
    /// Load every map format. `with_graph` also runs the provinces.bmp
    /// adjacency pass (one ~11.5M-pixel scan).
    pub fn load(map_dir: &Path, with_graph: bool) -> Result<MapData, String> {
        let mut m = MapData::default();
        m.default_map = DefaultMap::load(&map_dir.join("default.map"))?;
        m.defs = ProvinceDefs::load(&map_dir.join("definition.csv"))?;
        m.adjacencies = Adjacencies::load(&map_dir.join("adjacencies.csv"))?;
        if with_graph {
            let bmp = Bmp::load(&map_dir.join("provinces.bmp"))?;
            m.graph = Some(ProvinceGraph::from_bmp(&bmp, &m.defs));
        }
        // adjacency_rules.txt: CW syntax — count top-level blocks
        if let Ok(data) = std::fs::read(map_dir.join("adjacency_rules.txt")) {
            if let Ok(parsed) = cw_parser::text::parse(&data, 0) {
                let doc = cw_parser::Doc {
                    path: "adjacency_rules".into(),
                    data,
                    nodes: parsed.nodes,
                    strkeys: parsed.strkeys,
                    binkeys: Vec::new(),
                    fmt: cw_parser::Format::Text,
                    start: 0,
                    tokens: cw_tokens::Tokens::default(),
                };
                m.adjacency_rules = doc.members(0).filter(|mm| mm.key.is_some()).count();
            }
        }
        m.railways = load_railways(&map_dir.join("railways.txt"))?;
        m.weather_positions = load_weather_positions(&map_dir.join("weatherpositions.txt"))?;
        m.colors = load_colors(&map_dir.join("colors.txt"))?;
        // ambient_object.txt: nested CW-ish structure with quoted strings;
        // census the `object = {` blocks
        if let Ok(data) = std::fs::read(map_dir.join("ambient_object.txt")) {
            let t = String::from_utf8_lossy(&data);
            m.ambient_objects = t.matches("object={").count()
                + t.matches("object = {").count();
        }
        // unitstacks.txt: `id x y ...` rows
        if let Ok(data) = std::fs::read(map_dir.join("unitstacks.txt")) {
            m.unitstacks = String::from_utf8_lossy(&data)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count();
        }
        // seasons.txt: count non-comment blocks
        if let Ok(data) = std::fs::read(map_dir.join("seasons.txt")) {
            let t = String::from_utf8_lossy(&data);
            m.seasons_blocks = t
                .lines()
                .filter(|l| {
                    let l = l.trim();
                    l.ends_with('{') && !l.starts_with('#') && l != "type={"
                })
                .count();
        }
        Ok(m)
    }
}
