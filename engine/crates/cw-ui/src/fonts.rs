//! The `bitmapfonts` tree from `interface/*.gfx`: named font
//! definitions (`name`, `path` or `fontfiles` = a list of
//! BMFont `.fnt` stems — base + cryllic fallback), the `color`
//! tint, the §-code palette (`textcolors`, global + per-font),
//! and `bitmapfont_override` (per-language file swaps).
//!
//! Evidence: interface/core.gfx `bitmapfonts = { … }` (the
//! global textcolors block names the § codes: C/L/W/B/G/R/b/g/
//! Y/H/T/O + gradient steps 0-9/t), fonts.gfx, chatfonts.gfx;
//! atlases at gfx/fonts/* (BMFont text .fnt + page .dds/.tga —
//! fnt.rs). The engine merges the fontfiles list: first file
//! wins on duplicate glyphs, later files add glyphs.

use crate::fnt::BitmapFont;
use crate::gfx::plain_owned;
use cw_parser::{Doc, Format};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// §-code palette: code char → (r, g, b) 0-255.
pub type Palette = BTreeMap<char, [u8; 3]>;

#[derive(Clone, Debug)]
pub struct FontDef {
    pub name: String,
    /// BMFont stems, priority order (first = preferred glyphs).
    pub files: Vec<String>,
    /// Unpacked `[R, G, B, A]` tint from Direct3D `0xAARRGGBB` hex literals
    /// (e.g. `0xff000000` = opaque black `[0, 0, 0, 255]`,
    /// `0x44ffffff` = semi-transparent white `[255, 255, 255, 0x44]`).
    pub color: [u8; 4],
    /// per-font §-code overrides (merge over the global palette)
    pub textcolors: Palette,
    /// the override's languages (empty = base def)
    pub languages: Vec<String>,
}

#[derive(Default)]
pub struct FontDb {
    pub fonts: BTreeMap<String, FontDef>,
    /// the global §-code palette (core.gfx `bitmapfonts →
    /// textcolors`)
    pub textcolors: Palette,
    pub parse_errors: Vec<String>,
}

/// Extracted font definitions from one `.gfx` document (for deterministic
/// merge after parallel `.gfx` parsing).
#[derive(Default)]
pub(crate) struct FontFragment {
    pub textcolors: Palette,
    /// `(def, is_override)` in document order.
    pub defs: Vec<(FontDef, bool)>,
}

/// Unpack a `.gfx` Direct3D `0xAARRGGBB` color literal into `[R, G, B, A]`.
pub fn unpack_argb_hex(s: &str) -> Option<[u8; 4]> {
    let hex = s.trim().strip_prefix("0x").or_else(|| s.trim().strip_prefix("0X"))?;
    let raw = u32::from_str_radix(hex, 16).ok()?;
    Some([
        ((raw >> 16) & 0xFF) as u8, // R
        ((raw >> 8) & 0xFF) as u8,  // G
        (raw & 0xFF) as u8,         // B
        ((raw >> 24) & 0xFF) as u8, // A
    ])
}

impl FontDb {
    /// Parse every `interface/*.gfx`'s `bitmapfonts` tree for English
    /// (`l_english`, filtering out non-English `bitmapfont_override` blocks).
    pub fn load_dir(interface_dir: &Path) -> Result<FontDb, String> {
        Self::load_dir_for_lang(interface_dir, "l_english")
    }

    /// Parse every `interface/*.gfx`'s `bitmapfonts` tree for the specified
    /// localisation language tag (e.g. `"l_english"`, `"l_russian"`).
    pub fn load_dir_for_lang(interface_dir: &Path, lang: &str) -> Result<FontDb, String> {
        let mut files = crate::gui::walk(interface_dir, "gfx");
        files.sort();
        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(files.len().max(1));
        let next = AtomicUsize::new(0);
        let per_thread: Vec<Vec<(usize, Result<FontFragment, String>)>> = std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(n_threads);
            for _ in 0..n_threads {
                handles.push(s.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= files.len() {
                            break;
                        }
                        let f = &files[i];
                        let res = match std::fs::read(f) {
                            Err(e) => Err(format!("{}: {e}", f.display())),
                            Ok(data) => {
                                // Fast skip: files without "bitmapfonts" (ASCII case-insensitive)
                                if !contains_ascii_ci(&data, b"bitmapfonts") {
                                    Ok(FontFragment::default())
                                } else if let Ok(parsed) = cw_parser::text::parse(&data, 0) {
                                    let doc = Doc {
                                        path: f.to_string_lossy().into_owned(),
                                        data,
                                        nodes: parsed.nodes,
                                        strkeys: parsed.strkeys,
                                        binkeys: Vec::new(),
                                        fmt: Format::Text,
                                        start: 0,
                                        tokens: cw_tokens::Tokens::default(),
                                    };
                                    Ok(extract_font_fragment(&doc, lang))
                                } else {
                                    Ok(FontFragment::default())
                                }
                            }
                        };
                        local.push((i, res));
                    }
                    local
                }));
            }
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

        let mut ordered: Vec<(usize, Result<FontFragment, String>)> =
            per_thread.into_iter().flatten().collect();
        ordered.sort_unstable_by_key(|(i, _)| *i);

        let mut db = FontDb::default();
        for (_, res) in ordered {
            match res {
                Ok(frag) => db.merge_fragment(frag),
                Err(e) => db.parse_errors.push(e),
            }
        }
        Ok(db)
    }

    /// Populate this `FontDb` from an already-parsed `.gfx` `Doc`, applying
    /// only `bitmapfont_override` blocks matching `lang`.
    pub fn load_doc(&mut self, doc: &Doc, lang: &str) {
        let frag = extract_font_fragment(doc, lang);
        self.merge_fragment(frag);
    }

    pub(crate) fn merge_fragment(&mut self, frag: FontFragment) {
        self.textcolors.extend(frag.textcolors);
        for (def, is_override) in frag.defs {
            match self.fonts.get_mut(&def.name) {
                Some(existing) => {
                    if !is_override {
                        // a second base def — last wins
                        *existing = def;
                    } else {
                        // Matching-language override replaces the file list
                        // (and merges any per-font palette overrides).
                        existing.files = def.files;
                        existing.languages = def.languages;
                        if !def.textcolors.is_empty() {
                            existing.textcolors.extend(def.textcolors);
                        }
                    }
                }
                None => {
                    self.fonts.insert(def.name.clone(), def);
                }
            }
        }
    }

    /// The palette for a font: global table overridden by the
    /// font's own textcolors (core.gfx ships both — e.g. §G is
    /// 86 172 91 in hoi_18mbs vs 0 159 3 globally).
    pub fn palette_for(&self, font: &str) -> Palette {
        let mut p = self.textcolors.clone();
        if let Some(f) = self.fonts.get(font) {
            p.extend(f.textcolors.clone());
        }
        p
    }

    /// Load a font definition's BMFont files, merged (first
    /// wins on duplicate glyphs; later files add glyphs and
    /// their own pages).
    pub fn load_font(&self, game_dir: &Path, name: &str) -> Option<MergedFont> {
        let def = self.fonts.get(name)?;
        let mut sources = Vec::new();
        for stem in &def.files {
            match BitmapFont::load(game_dir, stem) {
                Ok(f) => sources.push(f),
                Err(_) => continue,
            }
        }
        if sources.is_empty() {
            return None;
        }
        Some(MergedFont { name: def.name.clone(), color: def.color, sources })
    }
}

/// Several BMFont files acting as one font (the fontfiles list):
/// glyph lookup walks the sources in order.
pub struct MergedFont {
    pub name: String,
    pub color: [u8; 4],
    pub sources: Vec<BitmapFont>,
}

impl MergedFont {
    /// (source index, glyph) — first file that defines the char.
    #[inline]
    pub fn glyph(&self, ch: char) -> Option<(usize, &crate::fnt::Glyph)> {
        let code = ch as u32;
        for (i, s) in self.sources.iter().enumerate() {
            if let Some(g) = s.glyph(code) {
                return Some((i, g));
            }
        }
        None
    }
    pub fn line_height(&self) -> u32 {
        self.sources.first().map(|s| s.line_height).unwrap_or(14)
    }
    pub fn base(&self) -> u32 {
        self.sources.first().map(|s| s.base).unwrap_or(12)
    }
    /// measure a plain (single-color) string in px.
    pub fn width(&self, text: &str) -> i32 {
        text.chars()
            .map(|c| self.glyph(c).map(|(_, g)| g.xadvance).unwrap_or(0))
            .sum()
    }
}

pub(crate) fn extract_font_fragment(doc: &Doc, lang: &str) -> FontFragment {
    let mut frag = FontFragment::default();
    for root_member in doc.members_ro(doc.root()) {
        let Some(rk) = root_member.key else { continue };
        if !rk.eq_ignore_ascii_case("bitmapfonts") {
            continue;
        }
        for block in doc.members_ro(root_member.idx) {
            let Some(kind) = block.key else { continue };
            if kind.eq_ignore_ascii_case("textcolors") {
                frag.textcolors.extend(parse_palette(doc, block.idx));
            } else if kind.eq_ignore_ascii_case("bitmapfont") {
                if let Some(def) = parse_font(doc, block.idx, false) {
                    frag.defs.push((def, false));
                }
            } else if kind.eq_ignore_ascii_case("bitmapfont_override") {
                if let Some(def) = parse_font(doc, block.idx, true) {
                    // Only apply overrides matching the active language.
                    if def.languages.iter().any(|l| l.eq_ignore_ascii_case(lang)) {
                        frag.defs.push((def, true));
                    }
                }
            }
        }
    }
    frag
}

fn parse_font(doc: &Doc, idx: u32, is_override: bool) -> Option<FontDef> {
    let mut name = None;
    let mut files: Vec<String> = Vec::new();
    let mut color = [255u8, 255, 255, 255];
    let mut textcolors = Palette::default();
    let mut languages: Vec<String> = Vec::new();
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("name") {
            name = Some(plain_owned(doc, m.idx));
        } else if k.eq_ignore_ascii_case("path") {
            files.push(plain_owned(doc, m.idx));
        } else if k.eq_ignore_ascii_case("fontfiles") {
            for e in doc.members_ro(m.idx) {
                if e.key.is_none() {
                    files.push(plain_owned(doc, e.idx));
                }
            }
        } else if k.eq_ignore_ascii_case("color") {
            let v = doc.val_str(m.idx);
            let parsed = match v {
                Some(s) => unpack_argb_hex(s),
                None => unpack_argb_hex(&doc.plain(m.idx)),
            };
            if let Some(c) = parsed {
                color = c;
            }
        } else if k.eq_ignore_ascii_case("textcolors") {
            textcolors.extend(parse_palette(doc, m.idx));
        } else if k.eq_ignore_ascii_case("languages") && is_override {
            for e in doc.members_ro(m.idx) {
                if e.key.is_none() {
                    languages.push(plain_owned(doc, e.idx));
                }
            }
        }
    }
    let name = name?;
    if files.is_empty() {
        return None;
    }
    Some(FontDef { name, files, color, textcolors, languages })
}

fn parse_palette(doc: &Doc, idx: u32) -> Palette {
    let mut p = Palette::default();
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        let Some(ch) = k.chars().next() else { continue };
        let mut rgb = [0u8; 3];
        let mut n = 0usize;
        for e in doc.members_ro(m.idx) {
            if e.key.is_some() {
                continue;
            }
            if n < 3 {
                let parsed = doc
                    .val_str(e.idx)
                    .and_then(|s| s.parse::<u8>().ok())
                    .or_else(|| doc.plain(e.idx).parse::<u8>().ok());
                if let Some(v) = parsed {
                    rgb[n] = v;
                    n += 1;
                }
            }
        }
        if n == 3 {
            p.insert(ch, rgb);
        }
    }
    p
}

fn contains_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() || haystack.len() < needle_lower.len() {
        return false;
    }
    let first = needle_lower[0];
    let first_upper = first.to_ascii_uppercase();
    let end = haystack.len() - needle_lower.len();
    let mut i = 0;
    while i <= end {
        let b = haystack[i];
        if (b == first || b == first_upper)
            && haystack[i..i + needle_lower.len()].eq_ignore_ascii_case(needle_lower)
        {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_hex_unpacks_d3d_order() {
        // 0xff000000 = opaque black (A=ff, R=00, G=00, B=00)
        assert_eq!(unpack_argb_hex("0xff000000"), Some([0, 0, 0, 255]));
        // 0x44ffffff = semi-transparent white (A=44, R=ff, G=ff, B=ff)
        assert_eq!(unpack_argb_hex("0x44ffffff"), Some([255, 255, 255, 0x44]));
        // 0xff7799ff = opaque light blue (A=ff, R=77, G=99, B=ff)
        assert_eq!(unpack_argb_hex("0xff7799ff"), Some([0x77, 0x99, 0xff, 0xff]));
        // 0xffffffff = opaque white
        assert_eq!(unpack_argb_hex("0xffffffff"), Some([255, 255, 255, 255]));
    }
}
