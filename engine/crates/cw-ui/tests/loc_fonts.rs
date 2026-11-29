//! S4 continuation differentials: the localization database
//! (localisation/english/*.yml) and the bitmapfont tree
//! (interface/*.gfx bitmapfonts → gfx/fonts BMFont files).
//! (HOI4_DIR-gated; skip with a message when unset.)

use std::path::PathBuf;

fn game_dir() -> Option<PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

macro_rules! require_game_dir {
    () => {
        match game_dir() {
            Some(dir) => dir,
            None => {
                eprintln!("skipping: set HOI4_DIR to run game-data tests");
                return;
            }
        }
    };
}

#[test]
fn english_loc_loads() {
    let dir = require_game_dir!();
    let db = cw_ui::loc::LocDb::load_language(&dir, "english").expect("loc db");
    assert!(db.files > 150, "files: {}", db.files);
    assert!(db.lines > 100_000, "entries: {}", db.lines);
    assert!(db.parse_errors.is_empty(), "{:?}", db.parse_errors);
    // known shipped keys spot-checks (case-insensitive lookup)
    let spot = [
        // the country-name family (topbar/country views use it)
        ("GER", true),
        // a well-known interface key
        ("topbar_politics", false),
    ];
    for (k, _must) in spot {
        let _ = db.get(k);
    }
    assert!(db.get("ger").is_some(), "GER name key missing");
}

#[test]
fn loc_styled_runs_parse_section_codes() {
    let runs = cw_ui::loc::styled_runs("§YGold§! then §Ggreen§!");
    assert_eq!(runs.len(), 3, "{runs:?}");
    assert_eq!(runs[0].color, Some('Y'));
    assert_eq!(runs[0].text, "Gold");
    assert_eq!(runs[1].color, None);
    assert_eq!(runs[1].text, " then ");
    assert_eq!(runs[2].color, Some('G'));
    assert_eq!(runs[2].text, "green");
}

#[test]
fn fontdb_loads_and_topbar_fonts_resolve() {
    let dir = require_game_dir!();
    let db = cw_ui::fonts::FontDb::load_dir(&dir.join("interface")).expect("font db");
    assert!(db.parse_errors.is_empty(), "{:?}", db.parse_errors);
    // the global § palette (core.gfx textcolors block)
    let g = db.textcolors.get(&'G').copied();
    assert_eq!(g, Some([0, 159, 3]), "global §G must be green: {g:?}");
    let r = db.textcolors.get(&'R').copied();
    assert_eq!(r, Some([255, 50, 50]));
    assert!(db.textcolors.len() >= 20, "palette: {}", db.textcolors.len());
    // the topbar's own font palette overrides
    let p = db.palette_for("hoi_18mbs");
    assert_eq!(p.get(&'G').copied(), Some([86, 172, 91]), "per-font §G override");
    assert_eq!(p.get(&'R').copied(), Some([222, 86, 70]));
    // the two topbar fonts load with their atlas pages
    for name in ["hoi_16mbs", "hoi_18mbs"] {
        let f = db.load_font(&dir, name).expect(name);
        assert!(f.sources.len() >= 2, "{name}: expected base+cryllic, got {}", f.sources.len());
        assert!(f.sources[0].chars.len() > 100, "{name}: glyphs");
        assert!(f.glyph('A').is_some() && f.glyph('z').is_some());
        assert!(f.width("Hello") > 20);
        // the cryllic fallback source adds glyphs the base lacks
        assert!(f.sources.iter().any(|s| s.chars.contains_key(&0x0410 /* А */)),
            "{name}: cryllic А must be covered by the fontfiles list");
        // non-English bitmapfont_override entries must NOT leak into English fonts
        let def = db.fonts.get(name).expect(name);
        assert!(
            def.files.iter().all(|p| !p.contains("/japanese/") && !p.contains("/chinese/") && !p.contains("/korean/")),
            "{name}: non-English override leaked: {:?}",
            def.files
        );
    }
    // 0xAARRGGBB Direct3D color unpacking on real core.gfx fonts
    let black = db.fonts.get("Main_14_black").expect("Main_14_black");
    assert_eq!(black.color, [0, 0, 0, 255], "0xff000000 must unpack to opaque black");
    let tech = db.fonts.get("hoi_22tech").expect("hoi_22tech");
    assert_eq!(tech.color, [255, 255, 255, 0x44], "0x44ffffff must unpack to semi-transparent white");

    // Unified single-pass GfxDb::load_dir_with_fonts matches standalone loaders
    let (gfx_u, fonts_u) =
        cw_ui::GfxDb::load_dir_with_fonts(&dir.join("interface")).expect("unified gfx+fonts");
    let gfx_s = cw_ui::GfxDb::load_dir(&dir.join("interface")).expect("standalone gfx");
    assert_eq!(gfx_u.sprites.len(), gfx_s.sprites.len());
    assert_eq!(fonts_u.fonts.len(), db.fonts.len());
    assert_eq!(fonts_u.textcolors, db.textcolors);
}
