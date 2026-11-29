//! BMFont bitmap fonts: the `.fnt` text form shipped in
//! `gfx/fonts/` (fonts.gfx's `bitmapfont` entries point here),
//! with their page atlases (.dds/.tga).

use crate::Rgba;
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub ch: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub xoffset: i32,
    pub yoffset: i32,
    pub xadvance: i32,
    pub page: u32,
}

#[derive(Clone)]
pub struct BitmapFont {
    pub name: String,
    pub line_height: u32,
    pub base: u32,
    pub pages: Vec<Rgba>,
    pub chars: HashMap<u32, Glyph>,
    /// O(1) fast-path table for ASCII/Latin-1 codepoints `< 256`.
    ascii: [Option<Glyph>; 256],
}

impl BitmapFont {
    /// Fast glyph lookup: O(1) array indexing for codepoints `< 256`,
    /// falling back to `HashMap` for non-Latin-1 codepoints.
    #[inline]
    pub fn glyph(&self, code: u32) -> Option<&Glyph> {
        if code < 256 {
            self.ascii[code as usize].as_ref()
        } else {
            self.chars.get(&code)
        }
    }

    /// Parse `path` (the fonts.gfx `path` value, WITHOUT the
    /// `.fnt` extension) and load its page atlases.
    pub fn load(game_dir: &Path, path_no_ext: &str) -> Result<BitmapFont, String> {
        let fnt = game_dir.join(format!("{}.fnt", path_no_ext.trim_start_matches('/')));
        let text = std::fs::read_to_string(&fnt)
            .map_err(|e| format!("{}: {e}", fnt.display()))?;
        let mut line_height = 0u32;
        let mut base = 0u32;
        let mut page_files: Vec<String> = Vec::new();
        let mut chars: HashMap<u32, Glyph> = HashMap::with_capacity(256);
        let mut ascii: [Option<Glyph>; 256] = [None; 256];
        for line in text.lines() {
            let line = line.trim();
            let (tag, rest) = match line.split_once(' ') {
                Some((a, b)) => (a, b),
                None => continue,
            };
            match tag {
                "common" => {
                    for (k, v) in KvIter(rest) {
                        match k {
                            "lineHeight" => line_height = v.parse().unwrap_or(0),
                            "base" => base = v.parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                "page" => {
                    for (k, v) in KvIter(rest) {
                        if k == "file" {
                            page_files.push(v.trim_matches('"').to_string());
                        }
                    }
                }
                "chars" => {
                    for (k, v) in KvIter(rest) {
                        if k == "count" {
                            if let Ok(n) = v.parse::<usize>() {
                                chars.reserve(n);
                            }
                        }
                    }
                }
                "char" => {
                    let mut g = Glyph {
                        ch: 0,
                        x: 0,
                        y: 0,
                        w: 0,
                        h: 0,
                        xoffset: 0,
                        yoffset: 0,
                        xadvance: 0,
                        page: 0,
                    };
                    for (k, v) in KvIter(rest) {
                        match k {
                            "id" => g.ch = v.parse().unwrap_or(0),
                            "x" => g.x = v.parse().unwrap_or(0),
                            "y" => g.y = v.parse().unwrap_or(0),
                            "width" => g.w = v.parse().unwrap_or(0),
                            "height" => g.h = v.parse().unwrap_or(0),
                            "xoffset" => g.xoffset = v.parse().unwrap_or(0),
                            "yoffset" => g.yoffset = v.parse().unwrap_or(0),
                            "xadvance" => g.xadvance = v.parse().unwrap_or(0),
                            "page" => g.page = v.parse().unwrap_or(0),
                            _ => {}
                        }
                    }
                    if g.ch < 256 {
                        ascii[g.ch as usize] = Some(g);
                    }
                    chars.insert(g.ch, g);
                }
                _ => {}
            }
        }
        let mut pages = Vec::with_capacity(page_files.len());
        let stem = path_no_ext
            .rsplit('/')
            .next()
            .unwrap_or("font")
            .to_string();
        let dir = fnt.parent().unwrap_or(Path::new("."));
        for p in &page_files {
            // the page file line often names a stale name (Arial12.fnt
            // says "Arial.dds" — the ENGINE-side stem fallback); try
            // the named page first, then the fnt-stem variants
            let candidates = [
                dir.join(p),
                dir.join(format!("{stem}.dds")),
                dir.join(format!("{stem}.tga")),
            ];
            let pb = candidates.iter().find(|c| c.exists());
            let Some(pb) = pb else {
                return Err(format!("no page atlas for {path_no_ext} ({p})"));
            };
            let bytes = std::fs::read(pb).map_err(|e| format!("{}: {e}", pb.display()))?;
            let lower = pb.to_string_lossy().to_ascii_lowercase();
            let rgba = if lower.ends_with(".dds") {
                crate::dds::dds_rgba(&bytes)?
            } else if lower.ends_with(".tga") {
                crate::tga_rgba(&bytes)?
            } else {
                return Err(format!("unsupported font page {}", pb.display()));
            };
            pages.push(rgba);
        }
        Ok(BitmapFont { name: stem, line_height, base, pages, chars, ascii })
    }
}

/// Zero-allocation `key=val` / `key="val"` iterator over a BMFont `.fnt` line.
struct KvIter<'a>(&'a str);

impl<'a> Iterator for KvIter<'a> {
    type Item = (&'a str, &'a str);

    #[inline]
    fn next(&mut self) -> Option<(&'a str, &'a str)> {
        let eq = self.0.find('=')?;
        let key = self.0[..eq].trim();
        let rest = &self.0[eq + 1..];
        let (val, tail) = if let Some(after_q) = rest.strip_prefix('"') {
            match after_q.find('"') {
                Some(end) => (&after_q[..end], &after_q[end + 1..]),
                None => (after_q.trim(), ""),
            }
        } else {
            let end = rest.find(' ').unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        };
        self.0 = tail;
        Some((key, val))
    }
}
