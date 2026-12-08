//! The `.gfx` sprite database (spriteTypes/bitmapfonts trees).

use cw_parser::{Doc, Format};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::fonts::{extract_font_fragment, FontDb, FontFragment};
use crate::gui::walk;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpriteKind {
    Sprite,
    CorneredTileSprite,
    AnimatedSprite,
    FrameAnimatedSprite,
    TextSprite,
    MaskingTexture,
    MaskedSprite,
    MaskedShield,
    ObjectiveSprite,
    ProgressBar,
    CircularProgressBar,
    PieChart,
    LineChart,
    Arrow,
    BitmapFont,
}

impl SpriteKind {
    /// Case-insensitive match against every shipped `.gfx` block kind.
    pub fn from_key(k: &str) -> Option<SpriteKind> {
        if k.eq_ignore_ascii_case("spriteType") {
            Some(SpriteKind::Sprite)
        } else if k.eq_ignore_ascii_case("corneredTileSpriteType") {
            Some(SpriteKind::CorneredTileSprite)
        } else if k.eq_ignore_ascii_case("animatedSpriteType") {
            Some(SpriteKind::AnimatedSprite)
        } else if k.eq_ignore_ascii_case("frameAnimatedSpriteType") {
            Some(SpriteKind::FrameAnimatedSprite)
        } else if k.eq_ignore_ascii_case("textSpriteType") {
            Some(SpriteKind::TextSprite)
        } else if k.eq_ignore_ascii_case("maskingTextureType") {
            Some(SpriteKind::MaskingTexture)
        } else if k.eq_ignore_ascii_case("maskedSpriteType") {
            Some(SpriteKind::MaskedSprite)
        } else if k.eq_ignore_ascii_case("maskedShieldType") {
            Some(SpriteKind::MaskedShield)
        } else if k.eq_ignore_ascii_case("objectiveSpriteType") {
            Some(SpriteKind::ObjectiveSprite)
        } else if k.eq_ignore_ascii_case("progressbartype")
            || k.eq_ignore_ascii_case("progressBackgroundType")
            || k.eq_ignore_ascii_case("progressType")
        {
            Some(SpriteKind::ProgressBar)
        } else if k.eq_ignore_ascii_case("circularProgressBarType") {
            Some(SpriteKind::CircularProgressBar)
        } else if k.eq_ignore_ascii_case("pieChartType") {
            Some(SpriteKind::PieChart)
        } else if k.eq_ignore_ascii_case("lineChartType") {
            Some(SpriteKind::LineChart)
        } else if k.eq_ignore_ascii_case("arrowType") {
            Some(SpriteKind::Arrow)
        } else if k.eq_ignore_ascii_case("bitmapfont") {
            Some(SpriteKind::BitmapFont)
        } else {
            None
        }
    }
}

/// One sprite/font definition: kind + raw property map
/// (`name`, `texturefile`, `noOfFrames`, `loadType`, …).
#[derive(Clone, Debug)]
pub struct SpriteDef {
    pub kind: SpriteKind,
    pub props: BTreeMap<String, Prop>,
}

#[derive(Clone, Debug)]
pub enum Prop {
    Scalar(String),
    /// A container block — keyed members stored as `"key=val"`, bare elements
    /// stored as `"val"`, in document order.
    List(Vec<String>),
}

impl SpriteDef {
    /// Case-insensitive property lookup (fast exact path, zero-alloc fallback).
    pub fn prop_ci(&self, key: &str) -> Option<&Prop> {
        if let Some(p) = self.props.get(key) {
            return Some(p);
        }
        self.props
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    /// Case-insensitive scalar property lookup.
    pub fn scalar_ci(&self, key: &str) -> Option<&str> {
        match self.prop_ci(key) {
            Some(Prop::Scalar(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&str> {
        self.scalar_ci("name")
    }

    /// Single scalar radius (`size = 27`) used by `PieChart` and
    /// `CircularProgressBar`.
    pub fn pie_radius(&self) -> Option<f32> {
        match self.prop_ci("size")? {
            Prop::Scalar(s) => s.trim().parse::<f32>().ok(),
            Prop::List(_) => None,
        }
    }

    /// `size = { x=W y=H }` (or `{ width=W height=H }`, case-insensitive) —
    /// the sprite's DECLARED destination size (for `corneredTileSpriteType`,
    /// `progressbartype`, etc.). For a scalar `size = R` (`PieChart` /
    /// `CircularProgressBar`), returns diameter `(2*R, 2*R)`. Absent → `None`.
    pub fn declared_size(&self) -> Option<(f32, f32)> {
        match self.prop_ci("size")? {
            Prop::List(l) => parse_xy_pair(l),
            Prop::Scalar(s) => {
                let r = s.trim().parse::<f32>().ok()?;
                Some((r * 2.0, r * 2.0))
            }
        }
    }

    /// `borderSize = { x=B y=B }` (case-insensitive) — the 9-slice
    /// corner/edge thickness (`CCorneredTileSpriteType+0x6c/+0x70`).
    pub fn border_size(&self) -> Option<(f32, f32)> {
        match self.prop_ci("borderSize")? {
            Prop::List(l) => parse_xy_pair(l),
            Prop::Scalar(_) => None,
        }
    }

    /// `tilingCenter = yes` — gates the 9-slice centre quad
    /// (`CCorneredTileSpriteType+0xb1`, token `0x171`).
    pub fn tiling_center(&self) -> bool {
        self.scalar_ci("tilingCenter")
            .map(|v| v.eq_ignore_ascii_case("yes"))
            .unwrap_or(false)
    }

    /// `framedirectiony = yes` — switches a frame strip from horizontal
    /// (default) to vertical (`CSpriteType+0xfc`, token `0x23b`).
    pub fn frame_dir_y(&self) -> bool {
        self.scalar_ci("framedirectiony")
            .map(|v| v.eq_ignore_ascii_case("yes"))
            .unwrap_or(false)
    }

    /// `noOfFrames = N` (case-insensitive, default 1, clamped `>= 1`).
    pub fn no_of_frames(&self) -> u32 {
        let n = match self.prop_ci("noOfFrames") {
            Some(Prop::Scalar(s)) => s.trim().parse::<u32>().ok(),
            Some(Prop::List(l)) => l.first().and_then(|s| s.trim().parse::<u32>().ok()),
            None => None,
        };
        n.unwrap_or(1).max(1)
    }

    pub fn texture(&self) -> Option<&str> {
        self.scalar_ci("texturefile")
            .or_else(|| self.scalar_ci("texture_file"))
    }

    pub fn texture_file1(&self) -> Option<&str> {
        self.scalar_ci("textureFile1")
    }

    pub fn texture_file2(&self) -> Option<&str> {
        self.scalar_ci("textureFile2")
    }

    pub fn effect_file(&self) -> Option<&str> {
        self.scalar_ci("effectFile")
    }

    /// `animation_rate_fps = N` for `frameAnimatedSpriteType` (frames per
    /// second). Defaults to 30 when absent, matching the engine's nominal
    /// animation tick.
    pub fn animation_rate_fps(&self) -> f32 {
        self.scalar_ci("animation_rate_fps")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(30.0)
    }

    /// `animation_time = N` (seconds per frame) when the sprite declares it
    /// instead of `animation_rate_fps`.
    pub fn animation_time(&self) -> Option<f32> {
        self.scalar_ci("animation_time")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
    }

    /// Seconds each animation frame is shown: `animation_time` wins, else
    /// `1 / animation_rate_fps`.
    pub fn frame_duration(&self) -> f32 {
        self.animation_time()
            .unwrap_or_else(|| 1.0 / self.animation_rate_fps())
    }

    /// `looping = yes|no` for `frameAnimatedSpriteType` (default `true`).
    pub fn looping(&self) -> bool {
        self.scalar_ci("looping")
            .map(|v| !v.eq_ignore_ascii_case("no") && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true)
    }

    /// `play_on_show = yes|no` for `frameAnimatedSpriteType`.
    pub fn play_on_show(&self) -> bool {
        self.scalar_ci("play_on_show")
            .map(|v| v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }

    /// `pause_on_loop = N` seconds to hold on the last frame before looping.
    pub fn pause_on_loop(&self) -> f32 {
        self.scalar_ci("pause_on_loop")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0)
    }

    /// The mask texture of a `maskedSpriteType` / `maskingTextureType`
    /// (`maskingTexture`, `maskTexture`, or the second texture file).
    pub fn masking_texture(&self) -> Option<&str> {
        self.scalar_ci("maskingTexture")
            .or_else(|| self.scalar_ci("maskTexture"))
            .or_else(|| self.texture_file2())
    }

    /// Numeric series carried by a `lineChartType` (`data = { … }`,
    /// `elements = { … }`, or bare keyed members like `0=0.25`), in document
    /// order. Empty when the sprite declares no numbers.
    pub fn numeric_series(&self) -> Vec<f32> {
        let mut out = Vec::new();
        for key in ["data", "elements"] {
            let Some(Prop::List(l)) = self.prop_ci(key) else {
                continue;
            };
            for e in l {
                let v = e.split_once('=').map(|(_, v)| v).unwrap_or(e.as_str());
                if let Ok(n) = v.trim().parse::<f32>() {
                    out.push(n);
                }
            }
            if !out.is_empty() {
                break;
            }
        }
        out
    }

    /// Progress bar orientation: defaults to `true` (horizontal) unless
    /// `horizontal = no`.
    pub fn horizontal(&self) -> bool {
        self.scalar_ci("horizontal")
            .map(|v| !v.eq_ignore_ascii_case("no") && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true)
    }

    /// Primary RGB tint for progress bars (`color = { r g b }`).
    pub fn color(&self) -> Option<[f32; 3]> {
        parse_rgb_prop(self.prop_ci("color")?)
    }

    /// Secondary RGB tint for progress bars (`colortwo = { r g b }`).
    pub fn color_two(&self) -> Option<[f32; 3]> {
        parse_rgb_prop(self.prop_ci("colortwo")?)
    }
}

fn parse_xy_pair(l: &[String]) -> Option<(f32, f32)> {
    let mut w = None;
    let mut h = None;
    for e in l {
        if let Some((k, val)) = e.split_once('=') {
            let k = k.trim();
            if k.eq_ignore_ascii_case("x") || k.eq_ignore_ascii_case("width") {
                w = val.trim().parse::<f32>().ok();
            } else if k.eq_ignore_ascii_case("y") || k.eq_ignore_ascii_case("height") {
                h = val.trim().parse::<f32>().ok();
            }
        }
    }
    if let (Some(w), Some(h)) = (w, h) {
        return Some((w, h));
    }
    let mut bare = l.iter().filter(|s| !s.contains('='));
    let x = bare.next()?.trim().parse::<f32>().ok()?;
    let y = bare.next()?.trim().parse::<f32>().ok()?;
    Some((x, y))
}

fn parse_rgb_prop(prop: &Prop) -> Option<[f32; 3]> {
    let Prop::List(l) = prop else { return None };
    let mut vals = [0.0f32; 3];
    let mut n = 0usize;
    for e in l {
        if e.contains('=') {
            continue;
        }
        if n < 3 {
            vals[n] = e.trim().parse::<f32>().ok()?;
            n += 1;
        }
    }
    if n == 3 { Some(vals) } else { None }
}

/// Zero-alloc fast path for text-doc scalar extraction.
#[inline]
pub(crate) fn plain_owned(doc: &Doc, idx: u32) -> String {
    doc.val_str(idx)
        .map(str::to_owned)
        .unwrap_or_else(|| doc.plain(idx))
}

/// Extracted sprite definitions from one `.gfx` file (for parallel parsing).
struct GfxFileOutcome {
    sprites: Vec<(String, SpriteDef)>,
    errors: Vec<String>,
    fonts: Option<FontFragment>,
}

/// The full interface sprite database: every `.gfx` file in
/// `interface/` (and any nested dirs), name → def.
#[derive(Default)]
pub struct GfxDb {
    pub sprites: BTreeMap<String, SpriteDef>,
    pub parse_errors: Vec<String>,
}

impl GfxDb {
    pub fn load_dir(interface_dir: &Path) -> Result<GfxDb, String> {
        let (gfx, _) = load_dir_internal(interface_dir, None)?;
        Ok(gfx)
    }

    /// Parse every `.gfx` file in `dir` ONCE in parallel and return both
    /// `GfxDb` and `FontDb` (filtered to `l_english`).
    pub fn load_dir_with_fonts(dir: &Path) -> Result<(GfxDb, FontDb), String> {
        Self::load_dir_with_fonts_for_lang(dir, "l_english")
    }

    /// Parse every `.gfx` file in `dir` ONCE in parallel and return both
    /// `GfxDb` and `FontDb` for the specified language tag.
    pub fn load_dir_with_fonts_for_lang(
        dir: &Path,
        lang: &str,
    ) -> Result<(GfxDb, FontDb), String> {
        load_dir_internal(dir, Some(lang))
    }

    pub fn load_file(&mut self, path: &Path) -> Result<(), String> {
        let outcome = parse_gfx_file(path, None)?;
        for (name, def) in outcome.sprites {
            self.sprites.insert(name, def);
        }
        self.parse_errors.extend(outcome.errors);
        Ok(())
    }

    pub fn texture_of(&self, name: &str) -> Option<&str> {
        self.sprites.get(name).and_then(|s| s.texture())
    }
}

fn load_dir_internal(
    interface_dir: &Path,
    font_lang: Option<&str>,
) -> Result<(GfxDb, FontDb), String> {
    let mut files: Vec<_> = walk(interface_dir, "gfx");
    files.sort();
    let n_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(files.len().max(1));
    let next = AtomicUsize::new(0);
    let per_thread: Vec<Vec<(usize, Result<GfxFileOutcome, String>)>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(n_threads);
        for _ in 0..n_threads {
            handles.push(s.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= files.len() {
                        break;
                    }
                    local.push((i, parse_gfx_file(&files[i], font_lang)));
                }
                local
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut ordered: Vec<(usize, Result<GfxFileOutcome, String>)> =
        per_thread.into_iter().flatten().collect();
    ordered.sort_unstable_by_key(|(i, _)| *i);

    let mut gfx = GfxDb::default();
    let mut fonts = FontDb::default();
    for (_, res) in ordered {
        let outcome = res?;
        for (name, def) in outcome.sprites {
            gfx.sprites.insert(name, def);
        }
        gfx.parse_errors.extend(outcome.errors);
        if let Some(frag) = outcome.fonts {
            fonts.merge_fragment(frag);
        }
    }
    Ok((gfx, fonts))
}

fn parse_gfx_file(path: &Path, font_lang: Option<&str>) -> Result<GfxFileOutcome, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let parsed = cw_parser::text::parse(&data, 0)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let doc = Doc {
        path: path.to_string_lossy().into_owned(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    };
    let mut sprites = Vec::new();
    let mut errors = Vec::new();
    // root → guiTypes/spriteTypes/bitmapfonts → entries
    for root_member in doc.members_ro(doc.root()) {
        for block in doc.members_ro(root_member.idx) {
            let Some(kind_key) = block.key else { continue };
            let Some(kind) = SpriteKind::from_key(kind_key) else { continue };
            let mut props = BTreeMap::new();
            for p in doc.members_ro(block.idx) {
                if let Some(k) = p.key {
                    let node = &doc.nodes[p.idx as usize];
                    if node.nkids > 0 {
                        // Preserve BOTH keyed members (`x=192`, `y=192`) and
                        // bare elements (`1.0`, `1.0`, `1.0`) in document order.
                        let elems: Vec<String> = doc
                            .members_ro(p.idx)
                            .map(|e| {
                                let val = plain_owned(&doc, e.idx);
                                match e.key {
                                    Some(ek) => format!("{ek}={val}"),
                                    None => val,
                                }
                            })
                            .collect();
                        props.insert(k.to_string(), Prop::List(elems));
                    } else {
                        props.insert(k.to_string(), Prop::Scalar(plain_owned(&doc, p.idx)));
                    }
                } else {
                    // shorthand element entries (e.g. frames lists) — append to `elements`
                    let e = plain_owned(&doc, p.idx);
                    props
                        .entry("elements".to_string())
                        .and_modify(|v| {
                            if let Prop::List(l) = v {
                                l.push(e.clone());
                            }
                        })
                        .or_insert_with(|| Prop::List(vec![e]));
                }
            }
            let def = SpriteDef { kind, props };
            let name = def.name().unwrap_or("").to_string();
            if !name.is_empty() {
                sprites.push((name, def));
            } else {
                errors.push(format!("{}: unnamed sprite block", path.display()));
            }
        }
    }
    let fonts = font_lang.map(|lang| extract_font_fragment(&doc, lang));
    Ok(GfxFileOutcome { sprites, errors, fonts })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_snippet(src: &str) -> GfxDb {
        let parsed = cw_parser::text::parse(src.as_bytes(), 0).expect("parse");
        let doc = Doc {
            path: "test.gfx".into(),
            data: src.as_bytes().to_vec(),
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        let mut db = GfxDb::default();
        for root_member in doc.members_ro(doc.root()) {
            for block in doc.members_ro(root_member.idx) {
                let Some(kind_key) = block.key else { continue };
                let Some(kind) = SpriteKind::from_key(kind_key) else { continue };
                let mut props = BTreeMap::new();
                for p in doc.members_ro(block.idx) {
                    if let Some(k) = p.key {
                        let node = &doc.nodes[p.idx as usize];
                        if node.nkids > 0 {
                            let elems: Vec<String> = doc
                                .members_ro(p.idx)
                                .map(|e| {
                                    let val = plain_owned(&doc, e.idx);
                                    match e.key {
                                        Some(ek) => format!("{ek}={val}"),
                                        None => val,
                                    }
                                })
                                .collect();
                            props.insert(k.to_string(), Prop::List(elems));
                        } else {
                            props.insert(k.to_string(), Prop::Scalar(plain_owned(&doc, p.idx)));
                        }
                    }
                }
                let def = SpriteDef { kind, props };
                if let Some(name) = def.name().map(str::to_owned) {
                    db.sprites.insert(name, def);
                }
            }
        }
        db
    }

    #[test]
    fn sprite_kind_case_insensitive_and_all_variants() {
        assert_eq!(SpriteKind::from_key("SpriteType"), Some(SpriteKind::Sprite));
        assert_eq!(SpriteKind::from_key("SPRITETYPE"), Some(SpriteKind::Sprite));
        assert_eq!(SpriteKind::from_key("corneredTileSpriteType"), Some(SpriteKind::CorneredTileSprite));
        assert_eq!(SpriteKind::from_key("frameAnimatedSpriteType"), Some(SpriteKind::FrameAnimatedSprite));
        assert_eq!(SpriteKind::from_key("FRAMEANIMATEDSPRITETYPE"), Some(SpriteKind::FrameAnimatedSprite));
        assert_eq!(SpriteKind::from_key("progressbartype"), Some(SpriteKind::ProgressBar));
        assert_eq!(SpriteKind::from_key("progressBarType"), Some(SpriteKind::ProgressBar));
        assert_eq!(SpriteKind::from_key("progressBackgroundType"), Some(SpriteKind::ProgressBar));
        assert_eq!(SpriteKind::from_key("progressType"), Some(SpriteKind::ProgressBar));
        assert_eq!(SpriteKind::from_key("maskedShieldType"), Some(SpriteKind::MaskedShield));
        assert_eq!(SpriteKind::from_key("circularProgressBarType"), Some(SpriteKind::CircularProgressBar));
        assert_eq!(SpriteKind::from_key("arrowType"), Some(SpriteKind::Arrow));
        assert_eq!(SpriteKind::from_key("pieChartType"), Some(SpriteKind::PieChart));
        assert_eq!(SpriteKind::from_key("lineChartType"), Some(SpriteKind::LineChart));
        assert_eq!(SpriteKind::from_key("bitmapfont"), Some(SpriteKind::BitmapFont));
    }

    #[test]
    fn keyed_size_bordersize_and_flags_parse() {
        let db = parse_snippet(
            r#"
            spriteTypes = {
                corneredTileSpriteType = {
                    name = "GFX_tile"
                    size = { x=192 y=192 }
                    borderSize = { x=64 y=48 }
                    tilingCenter = yes
                    textureFile = "gfx/tile.dds"
                    effectFile = "gfx/FX/buttonstate.lua"
                }
                spriteType = {
                    name = "GFX_vstrip"
                    texturefile = "gfx/strip.dds"
                    noOfFrames = 4
                    framedirectiony = yes
                }
                progressbartype = {
                    name = "GFX_bar"
                    color = { 0.1 0.5 0.9 }
                    colortwo = { 0.2 0.3 0.4 }
                    textureFile1 = "gfx/fg.dds"
                    textureFile2 = "gfx/bg.dds"
                    size = { x = 200 y = 20 }
                    horizontal = no
                }
                pieChartType = {
                    name = "GFX_pie"
                    size = 27
                }
            }
            "#,
        );
        let tile = db.sprites.get("GFX_tile").expect("tile");
        assert_eq!(tile.declared_size(), Some((192.0, 192.0)));
        assert_eq!(tile.border_size(), Some((64.0, 48.0)));
        assert!(tile.tiling_center());
        assert!(!tile.frame_dir_y());
        assert_eq!(tile.no_of_frames(), 1);
        assert_eq!(tile.texture(), Some("gfx/tile.dds"));
        assert_eq!(tile.effect_file(), Some("gfx/FX/buttonstate.lua"));

        let strip = db.sprites.get("GFX_vstrip").expect("strip");
        assert!(strip.frame_dir_y());
        assert_eq!(strip.no_of_frames(), 4);

        let bar = db.sprites.get("GFX_bar").expect("bar");
        assert_eq!(bar.kind, SpriteKind::ProgressBar);
        assert_eq!(bar.declared_size(), Some((200.0, 20.0)));
        assert_eq!(bar.texture_file1(), Some("gfx/fg.dds"));
        assert_eq!(bar.texture_file2(), Some("gfx/bg.dds"));
        assert!(!bar.horizontal());
        assert_eq!(bar.color(), Some([0.1, 0.5, 0.9]));
        assert_eq!(bar.color_two(), Some([0.2, 0.3, 0.4]));

        let pie = db.sprites.get("GFX_pie").expect("pie");
        assert_eq!(pie.pie_radius(), Some(27.0));
        assert_eq!(pie.declared_size(), Some((54.0, 54.0)));
    }

    #[test]
    fn animation_mask_and_series_accessors() {
        let db = parse_snippet(
            r#"
            spriteTypes = {
                frameAnimatedSpriteType = {
                    name = "GFX_anim"
                    texturefile = "gfx/anim.dds"
                    noOfFrames = 8
                    animation_rate_fps = 12
                    looping = no
                    play_on_show = yes
                    pause_on_loop = 0.5
                }
                frameAnimatedSpriteType = {
                    name = "GFX_anim_time"
                    noOfFrames = 3
                    animation_time = 0.25
                }
                maskedSpriteType = {
                    name = "GFX_masked"
                    texturefile = "gfx/base.dds"
                    maskingTexture = "gfx/mask.dds"
                }
                lineChartType = {
                    name = "GFX_line"
                    data = { 0.0 0.5 1.0 0.25 }
                }
            }
            "#,
        );
        let a = db.sprites.get("GFX_anim").expect("anim");
        assert_eq!(a.no_of_frames(), 8);
        assert_eq!(a.animation_rate_fps(), 12.0);
        assert!((a.frame_duration() - 1.0 / 12.0).abs() < 1e-6);
        assert!(!a.looping());
        assert!(a.play_on_show());
        assert_eq!(a.pause_on_loop(), 0.5);

        let t = db.sprites.get("GFX_anim_time").expect("anim_time");
        assert_eq!(t.animation_time(), Some(0.25));
        assert_eq!(t.frame_duration(), 0.25);

        let m = db.sprites.get("GFX_masked").expect("masked");
        assert_eq!(m.masking_texture(), Some("gfx/mask.dds"));

        let l = db.sprites.get("GFX_line").expect("line");
        assert_eq!(l.numeric_series(), vec![0.0, 0.5, 1.0, 0.25]);
    }
}
