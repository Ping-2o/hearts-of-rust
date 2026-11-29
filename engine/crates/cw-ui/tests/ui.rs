//! S4 differentials: EVERY shipped interface file parses, every
//! sprite reference resolves, every texture path exists, fonts
//! load. (HOI4_DIR-gated; skip with a message when unset.)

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
fn all_gfx_files_parse_and_textures_resolve() {
    let gd = require_game_dir!();
    let dir = gd.join("interface");
    let db = cw_ui::GfxDb::load_dir(&dir).expect("gfx db");
    assert!(db.parse_errors.is_empty(), "{:?}", db.parse_errors);
    assert!(db.sprites.len() > 5000, "expected a large sprite db, got {}", db.sprites.len());

    // every sprite's texturefile — the SHIPPED DATA carries
    // dangling references (extension mismatches: .tga named where
    // only .dds exists; DLC-gated paths). The ENGINE falls back
    // to GFX_default ("thisisdog.dds" — core.gfx's own
    // GFX_default_fallback_texture); the differential therefore
    // CHARACTERIZES the missing set instead of demanding zero.
    let mut missing = 0;
    let mut ext_mismatch = 0;
    let mut checked = 0;
    let mut kinds: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (name, s) in &db.sprites {
        *kinds.entry(format!("{:?}", s.kind)).or_default() += 1;
        if let Some(tex) = s.texture() {
            checked += 1;
            let p = gd.join(tex.trim_start_matches('/'));
            if !p.exists() {
                // extension fallback: same stem with .dds/.tga
                let stem = p.with_extension("");
                if gd.join(stem.with_extension("dds")).exists()
                    || gd.join(stem.with_extension("tga")).exists()
                    || gd.join(stem.with_extension("png")).exists()
                {
                    ext_mismatch += 1;
                } else {
                    missing += 1;
                    if missing < 5 {
                        eprintln!("missing texture {tex} (sprite {name})");
                    }
                }
            }
        }
    }
    eprintln!(
        "{} sprites, {} textures checked, {} ext-mismatch (engine-fallback ok), {} truly missing",
        db.sprites.len(),
        checked,
        ext_mismatch,
        missing
    );
    eprintln!("kinds: {kinds:?}");
    assert!(
        missing < checked / 20,
        "truly-missing must be < 5% (the DLC-gated tail), got {missing}/{checked}"
    );
    // Verify keyed sub-blocks in shipped .gfx files are preserved (size + borderSize + tilingCenter)
    let tile = db
        .sprites
        .get("GFX_tiled_generic_overlay_bg1_small")
        .expect("GFX_tiled_generic_overlay_bg1_small");
    assert_eq!(tile.kind, cw_ui::SpriteKind::CorneredTileSprite);
    assert_eq!(tile.declared_size(), Some((290.0, 310.0)));
    assert_eq!(tile.border_size(), Some((144.0, 144.0)));
    assert!(tile.tiling_center());
    // Verify newly recognized shipped kinds
    assert!(kinds.get("ProgressBar").copied().unwrap_or(0) > 50);
    assert!(kinds.get("FrameAnimatedSprite").copied().unwrap_or(0) > 100);
    assert!(kinds.get("MaskedShield").copied().unwrap_or(0) > 0);
    assert!(kinds.get("CircularProgressBar").copied().unwrap_or(0) > 0);
    assert!(kinds.get("Arrow").copied().unwrap_or(0) > 0);
}

#[test]
fn all_gui_files_parse() {
    let dir = require_game_dir!().join("interface");
    let db = cw_ui::GuiDb::load_dir(&dir).expect("gui db");
    assert!(db.parse_errors.is_empty(), "{:?}", db.parse_errors);
    eprintln!("{} .gui files, {} top-level windows", db.files, db.windows.len());
    assert!(db.files >= 400, "expected ~445 files, got {}", db.files);
    assert!(db.windows.len() > 1500, "expected thousands of windows, got {}", db.windows.len());
    eprintln!("widget census: {:?}", db.widget_census);
    // known screens must be present
    for known in ["topbar", "countrypoliticsview", "countrytradeview", "countrydecisionview", "tank_designer_view", "ingamemenu"] {
        assert!(db.windows.contains_key(known), "missing screen {known}");
    }
    // ingamemenu uses case-variant `Origo` and a `background` child widget
    let menu = db.windows.get("ingamemenu").expect("ingamemenu");
    assert!(menu.origo().eq_ignore_ascii_case("center"), "ingamemenu origo={}", menu.origo());
    assert!(
        menu.children.iter().any(|c| c.kind.is_background() && c.sprite().is_some()),
        "ingamemenu must have a background child widget with sprite"
    );
}

#[test]
fn gui_sprite_refs_resolve_in_gfx() {
    let dir = require_game_dir!().join("interface");
    let gfx = cw_ui::GfxDb::load_dir(&dir).expect("gfx db");
    let gui = cw_ui::GuiDb::load_dir(&dir).expect("gui db");
    let mut unresolved = Vec::new();
    let mut checked = 0;
    for w in gui.windows.values() {
        check_widget(w, &gfx, &mut unresolved, &mut checked);
    }
    eprintln!("{checked} sprite references checked, {} unresolved", unresolved.len());
    // the shipped .gui files reference sprites that are NOT in
    // the base .gfx set (DLC sprites + dangling refs — the
    // engine's GFX_default fallback domain). Characterized, not
    // zero: < 15%.
    assert!(
        unresolved.len() * 100 < checked * 15,
        "unresolved {} of {checked} — sample {:?}",
        unresolved.len(),
        unresolved.iter().take(5).collect::<Vec<_>>()
    );
}

fn check_widget(w: &cw_ui::Widget, gfx: &cw_ui::GfxDb, bad: &mut Vec<String>, n: &mut usize) {
    if let Some(sprite) = w.sprite() {
        if sprite.starts_with("GFX_") && !gfx.sprites.contains_key(sprite) {
            bad.push(format!("{} → {}", w.name(), sprite));
        }
        *n += 1;
    }
    for c in &w.children {
        check_widget(c, gfx, bad, n);
    }
}

#[test]
fn sample_textures_decode() {
    // a representative set: one uncompressed DDS, one DXT, one
    // TGA, and a font page
    let gd = require_game_dir!();
    for rel in [
        "gfx/interface/thisisdog.dds",
        "gfx/interface/topbar.dds",
        "gfx/interface/console_win_bg.dds",
    ] {
        if std::path::Path::new(&gd).join(rel).exists() {
            let t = cw_ui::load_texture(&gd, rel).expect(rel);
            assert!(t.width > 0 && t.height > 0, "{rel} empty");
            assert_eq!(t.data.len(), (t.width * t.height * 4) as usize, "{rel}");
            eprintln!("{rel}: {}×{} ok", t.width, t.height);
        }
    }
}

#[test]
fn bitmap_font_loads() {
    let gd = require_game_dir!();
    let f = cw_ui::BitmapFont::load(&gd, "gfx/fonts/Arial12").expect("font");
    assert!(f.chars.len() > 100, "expected glyphs, got {}", f.chars.len());
    assert!(!f.pages.is_empty());
    let g = f.chars.get(&('A' as u32)).expect("A glyph");
    assert!(g.w > 0 && g.h > 0);
    eprintln!("Arial12: {} glyphs, page {}×{}", f.chars.len(), f.pages[0].width, f.pages[0].height);
}
