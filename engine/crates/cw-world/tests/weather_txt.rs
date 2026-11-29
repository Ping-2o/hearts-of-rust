//! S9 weather config differential — `common/weather.txt` is the
//! parameter table the decompiled weather manager loads
//! (analysis/decomp/sim/S9_WEATHER_AND_PHASE_BODIES.md).

use cw_world::WeatherConfig;

fn game_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

#[test]
fn weather_txt_loads_with_ground_truth() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let cfg = WeatherConfig::load(&dir.join("common/weather.txt")).unwrap();
    // ground truth rows from the shipped file:
    let s = &cfg.settings;
    assert_eq!(s.temperature_variation, 2.0);
    assert_eq!(s.max_temperature_change, 6.0);
    assert_eq!(s.temperature_neighbor_smoothing, 0.3);
    assert_eq!(
        s.temperature_bands.get("weather_extreme_cold"),
        Some(&(-100.0, -12.0))
    );
    assert_eq!(s.temperature_bands.get("weather_very_hot"), Some(&(20.0, 28.0)));
    assert_eq!(
        s.ground_snow_bands.get("weather_ground_snow_medium"),
        Some(&(20.0, 40.0))
    );
    assert_eq!(s.water_gain_on_rain_light, 0.5);
    assert_eq!(s.water_gain_on_rain_heavy, 1.8);
    assert_eq!(s.snow_gain_on_blizzard, 5.0);
    assert_eq!(s.arctic_water_temperature, (-5.0, 0.0));
    // terrain modifiers: the temperature special case (mountain = -7.0)
    let tm = &cfg.terrain_modifiers;
    let temp = tm.phenomena.get("temperature").unwrap();
    let mountain = temp
        .iter()
        .find(|m| m.terrain == "mountain")
        .expect("mountain temperature adjustment");
    assert_eq!(mountain.value, -7.0);
    // snow on desert = -1.0 probability delta
    let snow = tm.phenomena.get("snow").unwrap();
    let desert = snow.iter().find(|m| m.terrain == "desert").unwrap();
    assert_eq!(desert.value, -1.0);
    // the phenomena set matches the strategic-region period weight keys
    // (session-31: regions define WHEN, weather.txt defines HOW MUCH)
    for key in [
        "no_phenomenon",
        "mud",
        "rain_light",
        "rain_heavy",
        "snow",
        "blizzard",
        "sandstorm",
        "temperature",
    ] {
        assert!(
            tm.phenomena.contains_key(key),
            "weather.txt phenomenon {key} mirrors the period weight keys"
        );
    }
}

#[test]
fn weather_terrain_names_exist() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // every terrain referenced in weather.txt must exist in
    // common/terrain (the terrain database)
    let cfg = WeatherConfig::load(&dir.join("common/weather.txt")).unwrap();
    let terrain_dir = dir.join("common/terrain");
    let mut terrain_names: std::collections::BTreeSet<String> = Default::default();
    for f in sorted_txt(&terrain_dir) {
        let data = std::fs::read(&f).unwrap();
        if let Ok(parsed) = cw_parser::text::parse(&data, 0) {
            let doc = cw_parser::Doc {
                path: f.to_string_lossy().into_owned(),
                data,
                nodes: parsed.nodes,
                strkeys: parsed.strkeys,
                binkeys: Vec::new(),
                fmt: cw_parser::Format::Text,
                start: 0,
                tokens: cw_tokens::Tokens::default(),
            };
            for m in doc.members(0) {
                // `categories = { unknown = {...} … }` and `terrain = {…}` blocks
                if let cw_parser::Val::Container(_) = m.val {
                    let c = m.idx;
                    for sub in doc.members(c) {
                        if sub.key.is_some() {
                            terrain_names.insert(sub.key.clone().unwrap());
                        }
                    }
                }
            }
        }
    }
    assert!(terrain_names.len() > 30, "terrain db entries: {}", terrain_names.len());
    let mut missing = Vec::new();
    for (phen, mods) in &cfg.terrain_modifiers.phenomena {
        for m in mods {
            if !terrain_names.contains(&m.terrain) {
                missing.push(format!("{phen}: {}", m.terrain));
            }
        }
    }
    assert!(missing.is_empty(), "weather.txt terrains missing from the terrain db: {missing:?}");
}

#[test]
fn weather_static_modifier_bands_exist() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    // the temperature bands key on STATIC MODIFIER ids — they must exist
    // in the builtin static-modifier token cache (cw-modifier's
    // BUILTIN_STATIC_MODIFIERS — sub_1007c05e0 evidence)
    let cfg = WeatherConfig::load(&dir.join("common/weather.txt")).unwrap();
    let band_ids = cfg.settings.temperature_bands.keys().collect::<Vec<_>>();
    assert_eq!(band_ids.len(), 4, "extreme/very cold + very/extreme hot");
    for id in [
        "weather_extreme_cold",
        "weather_very_cold",
        "weather_very_hot",
        "weather_extreme_hot",
    ] {
        assert!(
            cfg.settings.temperature_bands.contains_key(id),
            "band {id} present"
        );
    }
    for id in ["weather_ground_snow_medium", "weather_ground_snow_high"] {
        assert!(cfg.settings.ground_snow_bands.contains_key(id), "band {id} present");
    }
}

fn sorted_txt(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    files
}
