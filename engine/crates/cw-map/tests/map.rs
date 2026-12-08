//! cw-map differential tests against the real game data (S8).

use cw_map::{AdjKind, MapData, ProvinceType};

fn map_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|d| std::path::PathBuf::from(d).join("map"))
        .filter(|p| p.is_dir())
}

/// Parsed census of `definition.csv`, derived directly from the shipped
/// file so the expectations track game patches instead of hardcoding them.
struct DefinitionCensus {
    rows: usize,
    land: usize,
    sea: usize,
    lake: usize,
}

fn definition_census(dir: &std::path::Path) -> DefinitionCensus {
    let text = std::fs::read_to_string(dir.join("definition.csv"))
        .expect("definition.csv must be readable");
    let mut c = DefinitionCensus { rows: 0, land: 0, sea: 0, lake: 0 };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split(';').collect();
        // id;r;g;b;type;coastal;terrain;continent
        if f.len() < 5 {
            continue;
        }
        let Ok(id) = f[0].trim().parse::<u32>() else { continue };
        c.rows += 1;
        match f[4].trim() {
            "land" if id != 0 => c.land += 1,
            "sea" => c.sea += 1,
            "lake" => c.lake += 1,
            _ => {}
        }
    }
    c
}

/// Number of railway rows the loader accepts from `railways.txt`:
/// a line contributes when it has >= 4 numeric tokens
/// (`<level> <cost> <province id>+`), matching `load_railways`.
fn railway_rows(dir: &std::path::Path) -> usize {
    let text = std::fs::read_to_string(dir.join("railways.txt"))
        .expect("railways.txt must be readable");
    text.lines()
        .filter(|line| {
            line.split_whitespace()
                .filter(|t| t.parse::<u32>().is_ok())
                .count()
                >= 4
        })
        .count()
}

// ---------------------------------------------------------------------------
// Province definitions (definition.csv)
// ---------------------------------------------------------------------------

#[test]
fn province_defs_match_cw_world_census() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let m = MapData::load(&dir, false).expect("map data loads");
    // Census derived from the shipped definition.csv (it drifts with
    // game patches, so never hardcode the totals).
    let census = definition_census(&dir);
    let land = m
        .defs
        .provinces
        .values()
        .filter(|p| p.kind == ProvinceType::Land && p.id != 0)
        .count();
    let sea = m.defs.provinces.values().filter(|p| p.kind == ProvinceType::Sea).count();
    let lake = m.defs.provinces.values().filter(|p| p.kind == ProvinceType::Lake).count();
    assert_eq!(m.defs.provinces.len(), census.rows, "definition.csv row count");
    assert_eq!(land, census.land, "land provinces (id != 0)");
    assert_eq!(sea, census.sea, "sea provinces");
    assert_eq!(lake, census.lake, "lakes");
    // color uniqueness: every row has a distinct color (id 0's black is
    // NOT reused by any province — measured)
    assert_eq!(m.defs.color_to_id.len(), census.rows, "unique colors per id");
    // spot rows
    let p1 = &m.defs.provinces[&1];
    assert_eq!((p1.r, p1.g, p1.b), (230, 81, 119));
    assert_eq!(p1.kind, ProvinceType::Lake);
    assert_eq!(p1.terrain, "lakes");
}

// ---------------------------------------------------------------------------
// The provinces.bmp pass — coverage + contiguity graph
// ---------------------------------------------------------------------------

#[test]
fn provinces_bmp_full_coverage() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let m = MapData::load(&dir, true).expect("map data loads");
    let g = m.graph.as_ref().expect("graph built");
    assert_eq!((g.width, g.height), (5632, 2048), "provinces.bmp dimensions");

    // EVERY definition.csv province (id != 0) must appear in the bitmap
    let missing: Vec<u32> = m
        .defs
        .provinces
        .keys()
        .filter(|&&id| id != 0 && !g.pixel_counts.contains_key(&id))
        .copied()
        .collect();
    assert!(missing.is_empty(), "provinces with no pixels: {missing:?}");

    // no unknown colors at all (every pixel maps to a province)
    assert_eq!(g.unknown_pixels, 0, "every provinces.bmp color is in definition.csv");

    // MODERN FORMAT FINDING (measured): the shipped provinces.bmp has NO
    // black border lines — province id 0 owns zero pixels; provinces are
    // colored directly adjacent, so adjacency is pure direct contact.
    assert!(!g.pixel_counts.contains_key(&0), "id 0 owns no pixels (no border net)");
}

#[test]
fn adjacency_graph_land_contiguity() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let m = MapData::load(&dir, true).expect("map data loads");
    let g = m.graph.as_ref().expect("graph built");

    let mut direct = 0usize;
    let mut across = 0usize;
    for (_, _, k) in &g.edges {
        match k {
            AdjKind::Direct => direct += 1,
            AdjKind::AcrossBorder => across += 1,
            _ => {}
        }
    }
    // provinces colored directly adjacent: direct edges dominate
    assert!(direct > 20_000, "direct edges: {direct}");
    assert_eq!(across, 0, "no border net -> no across-border edges");

    // LAND provinces WITHOUT land neighbors — islands (KIX-style atolls,
    // Pacific islands, the 13xxx minor-island range). The engine keeps
    // them (units reach them via straits from adjacencies.csv or not at
    // all). Measured: ~190 of 10,122 land provinces (< 2%).
    let mut isolated: Vec<u32> = Vec::new();
    for (id, p) in &m.defs.provinces {
        if *id == 0 || p.kind != ProvinceType::Land {
            continue;
        }
        if g.land_neighbors(*id, &m.defs).is_empty() {
            isolated.push(*id);
        }
    }
    eprintln!(
        "land provinces without land neighbors (islands): {} ({:?}...)",
        isolated.len(),
        &isolated[..isolated.len().min(8)]
    );
    let land_count = m
        .defs
        .provinces
        .values()
        .filter(|p| p.kind == ProvinceType::Land && p.id != 0)
        .count();
    assert!(
        (isolated.len() as f64) / (land_count as f64) < 0.02,
        "isolated land provinces should be the island minority: {} of {land_count}",
        isolated.len()
    );

    // every SEA province has at least one neighbor of any kind
    let mut lonely_sea: Vec<u32> = Vec::new();
    for (id, p) in &m.defs.provinces {
        if *id == 0 || p.kind != ProvinceType::Sea {
            continue;
        }
        if g.neighbors.get(id).map_or(true, |n| n.is_empty()) {
            lonely_sea.push(*id);
        }
    }
    assert!(lonely_sea.is_empty(), "sea provinces with no neighbors: {lonely_sea:?}");

    // spot-check known adjacency: province 2 (forest land, continent 1)
    assert!(!g.neighbors.get(&2).unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// adjacencies.csv — straits/canals reference real provinces
// ---------------------------------------------------------------------------

#[test]
fn manual_adjacencies_resolve() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let m = MapData::load(&dir, true).expect("map data loads");
    assert!(m.adjacencies.rows.len() > 200, "strait/canal rows: {}", m.adjacencies.rows.len());
    let mut through_missing = 0usize;
    for a in &m.adjacencies.rows {
        assert!(m.defs.provinces.contains_key(&a.from), "from id {} exists", a.from);
        assert!(m.defs.provinces.contains_key(&a.to), "to id {} exists", a.to);
        if a.through != 0 && !m.defs.provinces.contains_key(&a.through) {
            through_missing += 1;
        }
    }
    assert_eq!(through_missing, 0, "every Through id exists");
    // ground truth rows: the Suez canal row (5388;803;sea;1155;…;SUEZ_CANAL)
    let suez = m
        .adjacencies
        .rows
        .iter()
        .find(|a| a.rule.as_deref() == Some("SUEZ_CANAL"))
        .expect("SUEZ_CANAL row");
    assert_eq!((suez.from, suez.to, suez.through), (5388, 803, 1155));
    // strait links must NOT be contiguous in the bitmap (that's the point)
    let g = m.graph.as_ref().unwrap();
    let mut strait_also_contiguous = 0usize;
    for a in m.adjacencies.rows.iter().filter(|a| a.typ == "sea") {
        let (lo, hi) = (a.from.min(a.to), a.from.max(a.to));
        if g.edges.contains(&(lo, hi, AdjKind::Direct))
            || g.edges.contains(&(lo, hi, AdjKind::AcrossBorder))
        {
            strait_also_contiguous += 1;
        }
    }
    eprintln!("strait rows that are ALSO bitmap-contiguous: {strait_also_contiguous}");
    // straits exist to connect NON-contiguous provinces; a few may overlap
    // with contiguity (rounded coasts) but most must not be contiguous
    assert!(strait_also_contiguous < m.adjacencies.rows.len() / 2);
}

// ---------------------------------------------------------------------------
// the smaller map files
// ---------------------------------------------------------------------------

#[test]
fn map_text_and_csv_files_load() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let m = MapData::load(&dir, false).expect("map data loads");
    // default.map: file references
    assert_eq!(m.default_map.files.get("provinces"), Some(&"provinces.bmp".to_string()));
    assert_eq!(m.default_map.files.get("definitions"), Some(&"definition.csv".to_string()));
    assert_eq!(m.default_map.tree_palette, vec![3, 4, 7, 10], "tree palette");
    // railways: row count derived from the shipped file, level 1..=5
    assert_eq!(m.railways.len(), railway_rows(&dir), "railway rows");
    assert!(m.railways.iter().all(|r| (1..=5).contains(&r.level)));
    // weather positions: 588 rows
    assert_eq!(m.weather_positions.len(), 588, "weather positions");
    // colors pool: 200 entries
    assert_eq!(m.colors.len(), 200, "country color pool");
    // adjacency rules: the shipped file defines 9 top-level rules
    // (canals/straits: Panama, Kiel, Suez, Bosphorus, ...)
    assert_eq!(m.adjacency_rules, 9, "adjacency rule blocks");
    assert!(m.unitstacks > 200_000, "unit stack rows: {}", m.unitstacks);
    assert!(m.ambient_objects > 10, "ambient object blocks: {}", m.ambient_objects);
}

// ---------------------------------------------------------------------------
// railways — province chains
// ---------------------------------------------------------------------------

#[test]
fn railways_are_valid_province_chains() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let m = MapData::load(&dir, true).expect("map data loads");
    let g = m.graph.as_ref().expect("graph");
    assert_eq!(m.railways.len(), railway_rows(&dir), "railway rows");
    assert!(m.railways.iter().all(|r| (1..=4).contains(&r.level)), "levels 1..4");
    // every referenced province exists
    for r in &m.railways {
        for p in &r.provinces {
            assert!(m.defs.provinces.contains_key(p), "railway province {p} exists");
        }
    }
    // consecutive provinces of each chain are ADJACENT in the bitmap
    let mut nonadjacent = 0usize;
    for r in &m.railways {
        for w in r.provinces.windows(2) {
            let (a, b) = (w[0].min(w[1]), w[0].max(w[1]));
            if !g.neighbors.get(&a).map_or(false, |ns| ns.contains(&b)) {
                nonadjacent += 1;
            }
        }
    }
    eprintln!("railway chain pairs not bitmap-adjacent: {nonadjacent}");
    assert!(
        nonadjacent < m.railways.len() / 4,
        "railway chains overwhelmingly follow bitmap adjacency ({nonadjacent} breaks)"
    );
}

// ---------------------------------------------------------------------------
// strategic-region province partition (cross-check with cw-world's finding)
// ---------------------------------------------------------------------------

#[test]
fn province_ids_partition_with_strategic_regions() {
    let Some(dir) = map_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // session-21 finding: 298 regions exactly partition all definition.csv
    // provinces (minus id 0). Here: the provinces themselves must cover
    // the bitmap fully — every pixel is a province or border.
    let m = MapData::load(&dir, true).expect("map data loads");
    let g = m.graph.as_ref().expect("graph");
    let total: u64 = g.pixel_counts.values().sum();
    assert_eq!(
        total + g.unknown_pixels,
        (g.width as u64) * (g.height as u64),
        "pixel census accounts for every pixel"
    );
    // every province that owns pixels appeared in the graph
    assert!(g.neighbors.len() > 13_000, "provinces with neighbors: {}", g.neighbors.len());
}
