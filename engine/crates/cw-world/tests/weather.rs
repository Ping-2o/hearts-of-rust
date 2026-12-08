//! Session 31 — the strategic-region WEATHER model (queue item 6):
//! `weather = { period = {…} ×12 }` in map/strategicregions/*.txt.
//! Data evidence: ALL 3,576 shipped periods follow
//! `between = { 0.<m> <month_len-1>.<m> }` (day-of-month `.`
//! 0-based-month), one per calendar month in order; the phenomenon
//! keys are engine token-table entries (no_phenomenon=0x2f3d,
//! rain_light=0x2f02, …). Period selection/sampling semantics are
//! the S9 weather manager's (future); this is the data model.

#[test]
fn weather_periods_all_regions() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let w = cw_world::World::load(&dir).expect("world loads");
    let month_len = [31i64, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut total = 0usize;
    for (id, r) in &w.strategic_regions {
        assert_eq!(r.weather.len(), 12, "region {id}: 12 periods");
        for (m, p) in r.weather.iter().enumerate() {
            // the between window = calendar month m (0-based):
            // 0.<m> ..<m> (len-1).<m> — the window length is the
            // exact check (0.10 and 0.1 parse identically as f64)
            let width = (p.between.1 - p.between.0).round() as i64;
            assert_eq!(width, month_len[m] - 1, "region {id} period {m}");
            assert_eq!(p.between.0.floor() as i64, 0, "region {id} period {m} starts day 0");
            // every period carries the universal weight surface
            // (arctic_water is absent from ALL 12 periods of
            // 15-Asia.txt — the one shipped exception, 3564/3576)
            for key in [
                "no_phenomenon",
                "rain_light",
                "rain_heavy",
                "snow",
                "blizzard",
                "mud",
                "sandstorm",
                "min_snow_level",
            ] {
                assert!(
                    p.weights.contains_key(key),
                    "region {id} period {m} missing {key}"
                );
            }
            total += 1;
        }
    }
    assert!(w.strategic_regions.len() > 250, "sanity: {}", w.strategic_regions.len());
    assert_eq!(
        total,
        w.strategic_regions.len() * 12,
        "every loaded region × 12 periods"
    );
}

#[test]
fn weather_region1_january_shape() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let w = cw_world::World::load(&dir).expect("world loads");
    let r = w.strategic_regions.get(&1).expect("region 1 (Southern England)");
    let jan = r.period_for_month(0).expect("January period");
    assert_eq!(jan.between, (0.0, 30.0));
    assert_eq!(jan.temperature, (-6.0, 12.0));
    assert_eq!(jan.weights.get("no_phenomenon"), Some(&0.5));
    assert_eq!(jan.weights.get("rain_light"), Some(&1.0));
    assert_eq!(jan.weights.get("rain_heavy"), Some(&0.15));
    assert_eq!(jan.weights.get("snow"), Some(&0.2));
    assert_eq!(jan.weights.get("blizzard"), Some(&0.0));
    assert_eq!(jan.weights.get("arctic_water"), Some(&0.0));
    assert_eq!(jan.weights.get("mud"), Some(&0.3));
    assert_eq!(jan.weights.get("sandstorm"), Some(&0.0));
    assert_eq!(jan.weights.get("min_snow_level"), Some(&0.0));
    // December is period index 11
    let dec = r.period_for_month(11).expect("December period");
    assert_eq!((dec.between.1 - dec.between.0).round() as i64, 30);
}

fn game_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}
