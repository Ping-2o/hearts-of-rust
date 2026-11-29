//! Screen rendering: a parsed `.gui` window drawn with its real
//! sprites at `.gui`-specified positions, texts as BMFont glyph quads
//! (the game's own fonts + localisation + `§`-codes), and hit-testable
//! widget rects (click routing + button frames/states).
//!
//! Zero CPU `Rgba` retention: every sprite, flag, pie chart, and font
//! page is uploaded through [`TextureSink`] on cache miss and dropped
//! immediately.

use crate::ui_bind::{
    build_flag_rgba, build_pie_chart_rgba, decode_image_file, fill_override, frame_override,
    is_widget_hidden, normalize_tex_path, text_override,
};
pub use crate::ui_bind::UiViewState;

use cw_ui::fonts::{FontDb, MergedFont};
use cw_ui::loc::{styled_runs, LocDb};
use cw_ui::{GfxDb, GuiDb, Rgba, SpriteDef, SpriteKind, Widget};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Opaque GPU texture handle returned by [`TextureSink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TexId(pub usize);

/// Stable deduplication key for textures uploaded via [`TextureSink`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TexKey {
    Sprite(String),
    Flag(String, String),
    PieChart(String),
    FontPage(String, usize, usize),
}

/// Texture cache / GPU upload sink implemented by the renderer.
pub trait TextureSink {
    fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)>;
    fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32);
}

/// One screen-space textured quad to be batched by the UI renderer.
pub struct ScreenQuad {
    /// `(x, y)` top-left on screen.
    pub pos: (f32, f32),
    pub size: (f32, f32),
    /// Texture handle from [`TextureSink`].
    pub texture: TexId,
    /// UV sub-rect `(u0, v0, u1, v1)`.
    pub uv: (f32, f32, f32, f32),
    /// RGBA tint in `0.0..=1.0`.
    pub color: [f32; 4],
    /// `buttonstate.shader` `PixelShaderDisable` grayscale factor
    /// (`0.0` = normal, `1.0` = luma-desaturated disabled state).
    pub desat: f32,
    /// Optional clip rect `[x, y, w, h]` in viewport pixels.
    pub scissor: Option<[u32; 4]>,
}

/// A hit-testable widget on the built screen.
pub struct ScreenWidget {
    pub name: String,
    pub kind: &'static str,
    /// Absolute screen rect `(x, y, w, h)`.
    pub rect: (f32, f32, f32, f32),
    /// Indices into [`Screen::quads`] belonging to this widget's sprite.
    pub quads: Vec<usize>,
    /// Frame-sprite count (`1` = static sprite).
    pub frames: u32,
    /// Active 0-based frame index.
    pub frame: u32,
    /// `framedirectiony = yes` (`CSpriteType+0xfc` = 1: vertical strip).
    pub frame_dir_y: bool,
    /// `CButtonStandard` state: `0` normal, `1` up, `2` down, `3` over,
    /// `4` disabled (`sub_102649150`-family, session-52).
    pub state: u32,
    pub is_button: bool,
    pub always_transparent: bool,
    pub no_down_effect: bool,
    pub only_disable: bool,
}

/// Built draw list + hit-test table for one `.gui` window.
pub struct Screen {
    pub quads: Vec<ScreenQuad>,
    /// Hit-rects in paint order (topmost = last).
    pub widgets: Vec<ScreenWidget>,
    /// Plain-text debug census (glyph quads emitted).
    pub text_quads: usize,
    /// Set whenever quads or states change and the GPU buffer needs re-upload.
    pub dirty: bool,
}

/// Cached BMFont metadata whose pixel atlases have already been uploaded
/// via [`TextureSink`] and cleared from CPU RAM.
pub struct LoadedFont {
    pub font: MergedFont,
    /// `page_tex[source_idx][page_idx] = (TexId, width, height)`.
    pub page_tex: Vec<Vec<(TexId, u32, u32)>>,
}

/// Shared UI resource databases (loaded once at startup).
pub struct Ui {
    pub gui: GuiDb,
    pub gfx: GfxDb,
    pub loc: LocDb,
    pub fonts: FontDb,
    pub game_dir: PathBuf,
    /// `RefCell` lets [`Screen::load`] borrow `&Widget` directly from
    /// `&ui.gui.windows` with zero `Widget` tree cloning.
    loaded_fonts: RefCell<HashMap<String, Rc<LoadedFont>>>,
}

impl Ui {
    /// Load `.gui`, `.gfx` + `bitmapfonts`, and English localisation
    /// concurrently via `std::thread::scope`.
    pub fn load(game_dir: &Path) -> Result<Ui, String> {
        let interface = game_dir.join("interface");
        let (gui_res, gfx_fonts_res, loc_res) = std::thread::scope(|s| {
            let h_gui = s.spawn(|| GuiDb::load_dir(&interface));
            let h_gfx = s.spawn(|| GfxDb::load_dir_with_fonts(&interface));
            let h_loc = s.spawn(|| LocDb::load_language(game_dir, "english"));
            (
                h_gui.join().unwrap(),
                h_gfx.join().unwrap(),
                h_loc.join().unwrap(),
            )
        });
        let gui = gui_res?;
        let (gfx, fonts) = gfx_fonts_res?;
        let loc = loc_res?;
        Ok(Ui {
            gui,
            gfx,
            loc,
            fonts,
            game_dir: game_dir.to_path_buf(),
            loaded_fonts: RefCell::new(HashMap::new()),
        })
    }

    /// Load a bitmap font on demand, upload every page through `sink`,
    /// clear all CPU page pixels (`src.pages.clear()`), and cache the
    /// resulting [`LoadedFont`].
    pub fn load_font_uploaded(
        &self,
        name: &str,
        sink: &mut impl TextureSink,
    ) -> Option<Rc<LoadedFont>> {
        if let Some(cached) = self.loaded_fonts.borrow().get(name) {
            return Some(cached.clone());
        }
        let mut font = self.fonts.load_font(&self.game_dir, name)?;
        let mut page_tex = Vec::with_capacity(font.sources.len());
        for (si, src) in font.sources.iter_mut().enumerate() {
            let mut src_pages = Vec::with_capacity(src.pages.len());
            for (pi, page) in src.pages.iter().enumerate() {
                let key = TexKey::FontPage(name.to_string(), si, pi);
                let entry = if let Some(hit) = sink.get(&key) {
                    hit
                } else {
                    sink.upload(key, page)
                };
                src_pages.push(entry);
            }
            src.pages.clear();
            src.pages.shrink_to_fit();
            page_tex.push(src_pages);
        }
        let loaded = Rc::new(LoadedFont { font, page_tex });
        self.loaded_fonts
            .borrow_mut()
            .insert(name.to_string(), loaded.clone());
        Some(loaded)
    }

    /// `noOfFrames` of a sprite (`1` when absent).
    #[allow(dead_code)]
    pub fn frames_of(&self, sprite: &str) -> u32 {
        self.gfx
            .sprites
            .get(sprite)
            .map(|d| d.no_of_frames())
            .unwrap_or(1)
    }
}

/// Resolved GPU texture handle(s) for a widget's sprite before quad emission.
enum ResolvedSprite {
    None,
    Single {
        tex: (TexId, u32, u32),
        is_tile: bool,
    },
    ProgressBar {
        bg: Option<(TexId, u32, u32)>,
        fill: Option<(TexId, u32, u32)>,
        horizontal: bool,
    },
}

impl Screen {
    /// Build a screen by window name against the current `viewport`
    /// `(x, y, w, h)`. Re-run on resize or view-state changes.
    pub fn load(
        ui: &Ui,
        window: &str,
        viewport: (f32, f32, f32, f32),
        state: &UiViewState,
        sink: &mut impl TextureSink,
    ) -> Result<Screen, String> {
        let root = ui
            .gui
            .windows
            .get(window)
            .ok_or_else(|| format!("no window {window}"))?;
        let mut s = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: true,
        };
        // Root window walks against `viewport` directly (never double-applying
        // root position) with initial `scissor: None`.
        s.walk(ui, window, root, viewport, viewport, None, state, sink);
        Ok(s)
    }

    #[allow(clippy::too_many_arguments)]
    fn walk(
        &mut self,
        ui: &Ui,
        window: &str,
        w: &Widget,
        parent: (f32, f32, f32, f32),
        viewport: (f32, f32, f32, f32),
        scissor: Option<[u32; 4]>,
        state: &UiViewState,
        sink: &mut impl TextureSink,
    ) {
        // 1. Skip hidden widgets (and their entire subtree).
        if w.is_hidden() || is_widget_hidden(window, w.name(), state) {
            return;
        }

        // 2. Sprite lookup + metadata.
        let sprite_name = w.sprite();
        let sprite_def = sprite_name.and_then(|s| ui.gfx.sprites.get(s));
        let frames = sprite_def.map(|d| d.no_of_frames()).unwrap_or(1);
        let frame_dir_y = sprite_def.map(|d| d.frame_dir_y()).unwrap_or(false);
        let kind = sprite_def.map(|d| d.kind);
        let effect = sprite_def.and_then(|d| d.effect_file()).unwrap_or("");
        let effect_lower = effect.to_ascii_lowercase();
        let no_down_effect = effect_lower.contains("nodowneffect");
        let only_disable = effect_lower.contains("onlydisable");

        // 3. Texture resolution via TextureSink (0 CPU Rgba retention).
        let resolved = match (sprite_name, sprite_def) {
            (Some(sname), Some(def)) => match def.kind {
                SpriteKind::MaskedShield => {
                    let key = TexKey::Flag(
                        sname.to_string(),
                        format!("{}_{}", state.player_tag, state.ruling_ideology),
                    );
                    let entry = if let Some(hit) = sink.get(&key) {
                        Some(hit)
                    } else {
                        let ov = def.texture_file1().unwrap_or("");
                        let mask = def.texture_file2().unwrap_or("");
                        build_flag_rgba(
                            &ui.game_dir,
                            ov,
                            mask,
                            &state.player_tag,
                            &state.ruling_ideology,
                        )
                        .map(|rgba| sink.upload(key, &rgba))
                    };
                    match entry {
                        Some(tex) => ResolvedSprite::Single { tex, is_tile: false },
                        None => ResolvedSprite::None,
                    }
                }
                SpriteKind::PieChart => {
                    let r = def.pie_radius().unwrap_or(27.0).round().max(4.0) as u32;
                    let mut key_str = format!("r{r}");
                    for (ideol, pct) in &state.popularities {
                        let _ = write!(&mut key_str, ";{}:{}", ideol, pct.round() as i32);
                    }
                    let key = TexKey::PieChart(key_str);
                    let tex = if let Some(hit) = sink.get(&key) {
                        hit
                    } else {
                        let rgba = build_pie_chart_rgba(r, &state.popularities);
                        sink.upload(key, &rgba)
                    };
                    ResolvedSprite::Single { tex, is_tile: false }
                }
                SpriteKind::ProgressBar => {
                    let bg = def
                        .texture_file2()
                        .and_then(|rel| resolve_sprite_file(&ui.game_dir, rel, sink));
                    let fill = def
                        .texture_file1()
                        .and_then(|rel| resolve_sprite_file(&ui.game_dir, rel, sink));
                    ResolvedSprite::ProgressBar {
                        bg,
                        fill,
                        horizontal: def.horizontal(),
                    }
                }
                _ => {
                    let entry = def
                        .texture()
                        .or_else(|| def.texture_file1())
                        .and_then(|rel| resolve_sprite_file(&ui.game_dir, rel, sink));
                    match entry {
                        Some(tex) => ResolvedSprite::Single {
                            tex,
                            is_tile: def.kind == SpriteKind::CorneredTileSprite,
                        },
                        None => ResolvedSprite::None,
                    }
                }
            },
            _ => ResolvedSprite::None,
        };

        // 4. Intrinsic `tex_size` (SPRITE_QUAD_LAW.md Q1/Q2).
        let tex_size: Option<(f32, f32)> = match kind {
            Some(SpriteKind::CorneredTileSprite)
            | Some(SpriteKind::ProgressBar)
            | Some(SpriteKind::CircularProgressBar) => sprite_def
                .and_then(|d| d.declared_size())
                .or_else(|| match &resolved {
                    ResolvedSprite::Single { tex: (_, tw, th), .. } => {
                        Some((*tw as f32, *th as f32))
                    }
                    ResolvedSprite::ProgressBar { bg, fill, .. } => bg
                        .or(*fill)
                        .map(|(_, tw, th)| (tw as f32, th as f32)),
                    ResolvedSprite::None => None,
                }),
            Some(SpriteKind::PieChart) => {
                let r = sprite_def
                    .and_then(|d| d.pie_radius())
                    .unwrap_or(27.0)
                    .round()
                    .max(4.0);
                sprite_def
                    .and_then(|d| d.declared_size())
                    .or(Some((r * 2.0, r * 2.0)))
            }
            _ => {
                // Plain SpriteType / FrameAnimatedSprite / TextSprite / MaskedShield:
                // NEVER use declared_size (SPRITE_QUAD_LAW.md Q2).
                match &resolved {
                    ResolvedSprite::Single { tex: (_, tw, th), .. } => {
                        let (tw, th) = (*tw as f32, *th as f32);
                        if frames > 1 {
                            if frame_dir_y {
                                Some((tw, th / frames as f32))
                            } else {
                                Some((tw / frames as f32, th))
                            }
                        } else {
                            Some((tw, th))
                        }
                    }
                    _ => None,
                }
            }
        };

        // 5. Widget size & position (WIDGET_LAYOUT_CONSUMER.md).
        let raw_size = if w.kind.is_background() && !w.has_size_x() && !w.has_size_y() {
            if kind == Some(SpriteKind::CorneredTileSprite) || tex_size.is_none() {
                (parent.2, parent.3)
            } else {
                tex_size.unwrap()
            }
        } else {
            let fallback = if w.kind.is_background()
                && (kind == Some(SpriteKind::CorneredTileSprite) || tex_size.is_none())
            {
                Some((parent.2, parent.3))
            } else {
                tex_size
            };
            resolve_size(w, parent, fallback)
        };
        let scale = w.scale();
        let size = (raw_size.0 * scale, raw_size.1 * scale);
        let (mut x, mut y) = w.anchored_pos(parent, size);
        if w.center_position() {
            x -= size.0 * 0.5;
            y -= size.1 * 0.5;
        }

        // 6. Frame selection (0-based, clamped to 0..frames).
        let raw_frame = frame_override(window, w.name(), state)
            .unwrap_or_else(|| w.frame().map(|f| f.saturating_sub(1)).unwrap_or(0));
        let frame = if raw_frame >= frames { 0 } else { raw_frame };

        // 7. Quad emission.
        let mut widget_quads: Vec<usize> = Vec::new();
        match resolved {
            ResolvedSprite::ProgressBar { bg, fill, horizontal } => {
                if let Some((bg_id, _, _)) = bg {
                    if size.0 > 0.0 && size.1 > 0.0 {
                        widget_quads.push(self.quads.len());
                        self.quads.push(ScreenQuad {
                            pos: (x, y),
                            size,
                            texture: bg_id,
                            uv: (0.0, 0.0, 1.0, 1.0),
                            color: [1.0; 4],
                            desat: 0.0,
                            scissor,
                        });
                    }
                }
                if let Some((fill_id, _, _)) = fill {
                    let ratio = fill_override(window, w.name(), state)
                        .unwrap_or_else(|| {
                            w.frame()
                                .map(|f| (f as f32 / 100.0).clamp(0.0, 1.0))
                                .unwrap_or(0.5)
                        })
                        .clamp(0.0, 1.0);
                    if ratio > 0.0 && size.0 > 0.0 && size.1 > 0.0 {
                        let (fx, fy, fw, fh, uv) = if horizontal {
                            (x, y, size.0 * ratio, size.1, (0.0, 0.0, ratio, 1.0))
                        } else {
                            let h_fill = size.1 * ratio;
                            (
                                x,
                                y + (size.1 - h_fill),
                                size.0,
                                h_fill,
                                (0.0, 1.0 - ratio, 1.0, 1.0),
                            )
                        };
                        widget_quads.push(self.quads.len());
                        self.quads.push(ScreenQuad {
                            pos: (fx, fy),
                            size: (fw, fh),
                            texture: fill_id,
                            uv,
                            color: [1.0; 4],
                            desat: 0.0,
                            scissor,
                        });
                    }
                }
            }
            ResolvedSprite::Single { tex, is_tile: true } => {
                if let Some(def) = sprite_def {
                    self.push_nine_slice(
                        (x, y),
                        size,
                        tex,
                        def,
                        scissor,
                        &mut widget_quads,
                    );
                }
            }
            ResolvedSprite::Single { tex: (tex_id, _, _), is_tile: false } => {
                if size.0 > 0.0 && size.1 > 0.0 {
                    let uv = frame_uv(frame, frames, frame_dir_y);
                    widget_quads.push(self.quads.len());
                    self.quads.push(ScreenQuad {
                        pos: (x, y),
                        size,
                        texture: tex_id,
                        uv,
                        color: [1.0; 4],
                        desat: 0.0,
                        scissor,
                    });
                }
            }
            ResolvedSprite::None => {}
        }

        // 8. Text layer (`instantTextBoxType` / `textBoxType` / `editBoxType`) and `buttonText`.
        if w.kind.is_text() {
            let added = self.push_text(ui, window, w, (x, y), size, scissor, state, sink);
            self.text_quads += added;
        }
        if w.kind.is_button() {
            if let Some(bt) = w.button_text() {
                if !bt.is_empty() {
                    let added = self.push_button_text(
                        ui,
                        window,
                        w,
                        bt,
                        (x, y),
                        size,
                        scissor,
                        state,
                        sink,
                    );
                    self.text_quads += added;
                }
            }
        }

        // 9. Record hit-testable widget metadata.
        let sprite_transparent = sprite_def
            .and_then(|d| d.scalar_ci("alwaystransparent"))
            .map(|v| v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        self.widgets.push(ScreenWidget {
            name: w.name().to_string(),
            kind: w.kind.0,
            rect: (x, y, size.0, size.1),
            quads: widget_quads,
            frames,
            frame,
            frame_dir_y,
            state: 0,
            is_button: w.kind.is_button(),
            always_transparent: w.always_transparent() || sprite_transparent,
            no_down_effect,
            only_disable,
        });

        // 10. Recurse into children with clipping scissor + container margin inset.
        let child_scissor = if w.clipping() {
            Some(intersect_scissor(scissor, (x, y, size.0, size.1), viewport))
        } else {
            scissor
        };
        let (ml, mt, mr, mb) = w.margin();
        let own_rect = (x, y, size.0, size.1);
        let inset_rect = (
            x + ml,
            y + mt,
            (size.0 - ml - mr).max(0.0),
            (size.1 - mt - mb).max(0.0),
        );
        for c in &w.children {
            let child_parent = if c.kind.is_background() {
                own_rect
            } else {
                inset_rect
            };
            self.walk(ui, window, c, child_parent, viewport, child_scissor, state, sink);
        }
    }

    /// Exact 9-slice emission (`SPRITE_QUAD_LAW.md` Q3):
    /// 4 unscaled 1:1 corners + tiled edges + optional `tilingCenter` center.
    fn push_nine_slice(
        &mut self,
        pos: (f32, f32),
        size: (f32, f32),
        tex: (TexId, u32, u32),
        sprite_def: &SpriteDef,
        scissor: Option<[u32; 4]>,
        widget_quads: &mut Vec<usize>,
    ) {
        const MAX_EDGE_REPEATS: usize = 128;
        const MAX_CENTER_REPEATS: usize = 64;

        let (tex_id, tw_u, th_u) = tex;
        let (tw, th) = (tw_u as f32, th_u as f32);
        let (x, y) = pos;
        let (w, h) = size;
        if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }

        // Borders 1:1 unscaled (NO declared/texture ratio — SPRITE_QUAD_LAW.md Q3).
        let (raw_bw, raw_bh) = sprite_def
            .border_size()
            .unwrap_or((tw * 0.5, th * 0.5));
        let bw = raw_bw.max(0.0).min(tw * 0.5).min(w * 0.5);
        let bh = raw_bh.max(0.0).min(th * 0.5).min(h * 0.5);

        let ub = bw / tw;
        let vb = bh / th;
        let u_right = (tw - bw) / tw;
        let v_bot = (th - bh) / th;

        let mut push_q = |qx: f32, qy: f32, qw: f32, qh: f32, uv: (f32, f32, f32, f32)| {
            if qw > 0.0 && qh > 0.0 {
                widget_quads.push(self.quads.len());
                self.quads.push(ScreenQuad {
                    pos: (qx, qy),
                    size: (qw, qh),
                    texture: tex_id,
                    uv,
                    color: [1.0; 4],
                    desat: 0.0,
                    scissor,
                });
            }
        };

        // 4 corners at exact 1:1 pixels (bw, bh).
        if bw > 0.0 && bh > 0.0 {
            push_q(x, y, bw, bh, (0.0, 0.0, ub, vb));
            push_q(x + w - bw, y, bw, bh, (u_right, 0.0, 1.0, vb));
            push_q(x, y + h - bh, bw, bh, (0.0, v_bot, ub, 1.0));
            push_q(x + w - bw, y + h - bh, bw, bh, (u_right, v_bot, 1.0, 1.0));
        }

        // Fit gate for edges and center.
        let has_h_edge = w > 2.0 * bw + 0.5;
        let has_v_edge = h > 2.0 * bh + 0.5;
        let inner_dest_x = w - 2.0 * bw;
        let inner_dest_y = h - 2.0 * bh;
        let inner_src_x = tw - 2.0 * bw;
        let inner_src_y = th - 2.0 * bh;

        // Horizontal edges (top & bottom).
        if has_h_edge && bh > 0.0 {
            if inner_src_x <= 0.5 {
                push_q(x + bw, y, inner_dest_x, bh, (ub, 0.0, u_right, vb));
                push_q(x + bw, y + h - bh, inner_dest_x, bh, (ub, v_bot, u_right, 1.0));
            } else {
                let total_full = (inner_dest_x / inner_src_x).floor() as usize;
                let reps = total_full.min(MAX_EDGE_REPEATS);
                let mut cx = x + bw;
                for _ in 0..reps {
                    push_q(cx, y, inner_src_x, bh, (ub, 0.0, u_right, vb));
                    push_q(cx, y + h - bh, inner_src_x, bh, (ub, v_bot, u_right, 1.0));
                    cx += inner_src_x;
                }
                let rem = (x + w - bw) - cx;
                if rem > 0.5 {
                    let u_end = if total_full > MAX_EDGE_REPEATS {
                        u_right
                    } else {
                        ub + (rem / inner_src_x).clamp(0.0, 1.0) * (u_right - ub)
                    };
                    push_q(cx, y, rem, bh, (ub, 0.0, u_end, vb));
                    push_q(cx, y + h - bh, rem, bh, (ub, v_bot, u_end, 1.0));
                }
            }
        }

        // Vertical edges (left & right).
        if has_v_edge && bw > 0.0 {
            if inner_src_y <= 0.5 {
                push_q(x, y + bh, bw, inner_dest_y, (0.0, vb, ub, v_bot));
                push_q(x + w - bw, y + bh, bw, inner_dest_y, (u_right, vb, 1.0, v_bot));
            } else {
                let total_full = (inner_dest_y / inner_src_y).floor() as usize;
                let reps = total_full.min(MAX_EDGE_REPEATS);
                let mut cy = y + bh;
                for _ in 0..reps {
                    push_q(x, cy, bw, inner_src_y, (0.0, vb, ub, v_bot));
                    push_q(x + w - bw, cy, bw, inner_src_y, (u_right, vb, 1.0, v_bot));
                    cy += inner_src_y;
                }
                let rem = (y + h - bh) - cy;
                if rem > 0.5 {
                    let v_end = if total_full > MAX_EDGE_REPEATS {
                        v_bot
                    } else {
                        vb + (rem / inner_src_y).clamp(0.0, 1.0) * (v_bot - vb)
                    };
                    push_q(x, cy, bw, rem, (0.0, vb, ub, v_end));
                    push_q(x + w - bw, cy, bw, rem, (u_right, vb, 1.0, v_end));
                }
            }
        }

        // Center region (only when BOTH edges fit AND `tilingCenter = yes`).
        if has_h_edge && has_v_edge && sprite_def.tiling_center() {
            if inner_src_x <= 0.5 || inner_src_y <= 0.5 {
                push_q(
                    x + bw,
                    y + bh,
                    inner_dest_x,
                    inner_dest_y,
                    (ub, vb, u_right, v_bot),
                );
            } else {
                let full_x = (inner_dest_x / inner_src_x).floor() as usize;
                let full_y = (inner_dest_y / inner_src_y).floor() as usize;
                let reps_x = full_x.min(MAX_CENTER_REPEATS);
                let reps_y = full_y.min(MAX_CENTER_REPEATS);

                // Build per-axis spans (pos, len, uv_end) up to cap + 1 partial.
                let mut x_spans: Vec<(f32, f32, f32)> = Vec::with_capacity(reps_x + 1);
                let mut cx = x + bw;
                for _ in 0..reps_x {
                    x_spans.push((cx, inner_src_x, u_right));
                    cx += inner_src_x;
                }
                let rem_x = (x + w - bw) - cx;
                if rem_x > 0.5 {
                    let u_end = if full_x > MAX_CENTER_REPEATS {
                        u_right
                    } else {
                        ub + (rem_x / inner_src_x).clamp(0.0, 1.0) * (u_right - ub)
                    };
                    x_spans.push((cx, rem_x, u_end));
                }

                let mut y_spans: Vec<(f32, f32, f32)> = Vec::with_capacity(reps_y + 1);
                let mut cy = y + bh;
                for _ in 0..reps_y {
                    y_spans.push((cy, inner_src_y, v_bot));
                    cy += inner_src_y;
                }
                let rem_y = (y + h - bh) - cy;
                if rem_y > 0.5 {
                    let v_end = if full_y > MAX_CENTER_REPEATS {
                        v_bot
                    } else {
                        vb + (rem_y / inner_src_y).clamp(0.0, 1.0) * (v_bot - vb)
                    };
                    y_spans.push((cy, rem_y, v_end));
                }

                for &(sy, sh, v_end) in &y_spans {
                    for &(sx, sw, u_end) in &x_spans {
                        push_q(sx, sy, sw, sh, (ub, vb, u_end, v_end));
                    }
                }
            }
        }
    }

    /// Render a text box (`instantTextBoxType` / `textBoxType` / `editBoxType`):
    /// `text_override` → localisation lookup → literal → `§`-code runs →
    /// word-wrapped BMFont glyph quads.
    #[allow(clippy::too_many_arguments)]
    fn push_text(
        &mut self,
        ui: &Ui,
        window: &str,
        w: &Widget,
        pos: (f32, f32),
        size: (f32, f32),
        scissor: Option<[u32; 4]>,
        state: &UiViewState,
        sink: &mut impl TextureSink,
    ) -> usize {
        let Some(font_name) = w.font() else {
            return 0;
        };
        let resolved: String = if let Some(ov) = text_override(window, w.name(), state, &ui.loc) {
            ov
        } else if let Some(raw) = w.text_key() {
            ui.loc
                .get(raw)
                .map(str::to_string)
                .unwrap_or_else(|| raw.to_string())
        } else {
            return 0;
        };
        if resolved.is_empty() {
            return 0;
        }
        let Some(loaded) = ui.load_font_uploaded(font_name, sink) else {
            return 0;
        };
        let font = &loaded.font;
        let palette = ui.fonts.palette_for(font_name);
        let base = [
            font.color[0] as f32 / 255.0,
            font.color[1] as f32 / 255.0,
            font.color[2] as f32 / 255.0,
            font.color[3] as f32 / 255.0,
        ];

        // Apply `borderSize = (bx, by)` inset to origin and effective box dimensions.
        let (bx, by) = w.border_size();
        let origin = (pos.0 + bx, pos.1 + by);

        // `maxWidth` / `maxHeight` read case-insensitively (`CInstantTextBox`
        // defaults to 200 when absent; session-52 BN evidence).
        let raw_max_w = w
            .scalar_ci("maxWidth")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or_else(|| if size.0 > 0.0 { size.0 } else { 200.0 });
        let raw_max_h = w
            .scalar_ci("maxHeight")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or_else(|| if size.1 > 0.0 { size.1 } else { 200.0 });
        let max_w = (raw_max_w - 2.0 * bx).max(1.0);
        let max_h = (raw_max_h - 2.0 * by).max(1.0);

        let format = w
            .scalar_ci("format")
            .unwrap_or("left")
            .to_ascii_lowercase();
        let valign = w.vertical_alignment().to_ascii_lowercase();
        let clip_horiz = w.fixed_size() || w.truncate();

        self.emit_styled_text(
            &loaded,
            &palette,
            base,
            &resolved,
            origin,
            max_w,
            max_h,
            &format,
            &valign,
            clip_horiz,
            true,
            scissor,
        )
    }

    /// Render a button's `buttonText` centered horizontally & vertically in
    /// `(pos.0, pos.1, size.0, size.1)`.
    #[allow(clippy::too_many_arguments)]
    fn push_button_text(
        &mut self,
        ui: &Ui,
        window: &str,
        w: &Widget,
        button_text_key: &str,
        pos: (f32, f32),
        size: (f32, f32),
        scissor: Option<[u32; 4]>,
        state: &UiViewState,
        sink: &mut impl TextureSink,
    ) -> usize {
        let Some(font_name) = w.button_font().or_else(|| w.font()) else {
            return 0;
        };
        let resolved: String = if let Some(ov) = text_override(window, w.name(), state, &ui.loc) {
            ov
        } else {
            ui.loc
                .get(button_text_key)
                .map(str::to_string)
                .unwrap_or_else(|| button_text_key.to_string())
        };
        if resolved.is_empty() {
            return 0;
        }
        let Some(loaded) = ui.load_font_uploaded(font_name, sink) else {
            return 0;
        };
        let font = &loaded.font;
        let palette = ui.fonts.palette_for(font_name);
        let base = [
            font.color[0] as f32 / 255.0,
            font.color[1] as f32 / 255.0,
            font.color[2] as f32 / 255.0,
            font.color[3] as f32 / 255.0,
        ];

        let max_w = size.0.max(1.0);
        let max_h = size.1.max(1.0);
        self.emit_styled_text(
            &loaded,
            &palette,
            base,
            &resolved,
            pos,
            max_w,
            max_h,
            "center",
            "center",
            false,
            false,
            scissor,
        )
    }

    /// Core BMFont styled text layout + quad emitter.
    ///
    /// Tracks the active line (`cur`, `cur_w`) ACROSS `§`-code color runs so
    /// color switches never introduce spurious line breaks or extra spaces.
    #[allow(clippy::too_many_arguments)]
    fn emit_styled_text(
        &mut self,
        loaded: &LoadedFont,
        palette: &cw_ui::fonts::Palette,
        base: [f32; 4],
        resolved: &str,
        origin: (f32, f32),
        max_w: f32,
        max_h: f32,
        format: &str,
        valign: &str,
        clip_horiz: bool,
        word_wrap: bool,
        scissor: Option<[u32; 4]>,
    ) -> usize {
        let font = &loaded.font;
        let lh = font.line_height().max(1) as f32;
        let space_adv = lookup_glyph(font, ' ')
            .map(|(_, g)| g.xadvance as f32)
            .unwrap_or((font.line_height() as i32 / 3).max(1) as f32);

        let glyph_adv = |ch: char| -> (usize, f32) {
            match lookup_glyph(font, ch) {
                Some((si, g)) => (si, g.xadvance as f32),
                None => (usize::MAX, space_adv),
            }
        };

        // Build colored lines across ALL §-code runs without breaking on run boundaries.
        type StyledChar = (char, [f32; 4], usize);
        let runs = styled_runs(resolved);
        let mut lines: Vec<Vec<StyledChar>> = Vec::new();
        let mut cur: Vec<StyledChar> = Vec::new();
        let mut cur_w: f32 = 0.0;
        let mut word: Vec<StyledChar> = Vec::new();
        let mut word_w: f32 = 0.0;
        let mut pending_space: Option<(StyledChar, f32)> = None;

        let flush_word = |lines: &mut Vec<Vec<StyledChar>>,
                          cur: &mut Vec<StyledChar>,
                          cur_w: &mut f32,
                          word: &mut Vec<StyledChar>,
                          word_w: &mut f32,
                          pending_space: &mut Option<(StyledChar, f32)>| {
            if word.is_empty() {
                return;
            }
            let sp_w = pending_space.as_ref().map(|(_, w)| *w).unwrap_or(0.0);
            if word_wrap && !cur.is_empty() && (*cur_w + sp_w + *word_w) > max_w {
                lines.push(std::mem::take(cur));
                *cur_w = 0.0;
                *pending_space = None;
            } else if let Some((sp_ch, w_sp)) = pending_space.take() {
                cur.push(sp_ch);
                *cur_w += w_sp;
            }
            cur.append(word);
            *cur_w += *word_w;
            *word_w = 0.0;
        };

        for run in runs {
            let mut col = base;
            if let Some(k) = run.color {
                if let Some(rgb) = palette.get(&k) {
                    col = [
                        rgb[0] as f32 / 255.0,
                        rgb[1] as f32 / 255.0,
                        rgb[2] as f32 / 255.0,
                        base[3],
                    ];
                }
            }
            for ch in run.text.chars() {
                if ch == '\r' {
                    continue;
                }
                if ch == '\n' {
                    flush_word(
                        &mut lines,
                        &mut cur,
                        &mut cur_w,
                        &mut word,
                        &mut word_w,
                        &mut pending_space,
                    );
                    pending_space = None;
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0.0;
                } else if ch == ' ' {
                    flush_word(
                        &mut lines,
                        &mut cur,
                        &mut cur_w,
                        &mut word,
                        &mut word_w,
                        &mut pending_space,
                    );
                    let (si, adv) = glyph_adv(' ');
                    if let Some((prev_sp, prev_w)) = pending_space.take() {
                        // Preserve consecutive spaces.
                        cur.push(prev_sp);
                        cur_w += prev_w;
                    }
                    if cur.is_empty() {
                        // Explicit leading space on a line.
                        cur.push((' ', col, si));
                        cur_w += adv;
                    } else {
                        pending_space = Some(((' ', col, si), adv));
                    }
                } else {
                    let (si, adv) = glyph_adv(ch);
                    word.push((ch, col, si));
                    word_w += adv;
                }
            }
        }
        flush_word(
            &mut lines,
            &mut cur,
            &mut cur_w,
            &mut word,
            &mut word_w,
            &mut pending_space,
        );
        if !cur.is_empty() || lines.is_empty() {
            lines.push(cur);
        }

        // `maxHeight` clip: keep the lines that fit.
        let max_lines = ((max_h / lh).floor() as usize).max(1);
        if lines.len() > max_lines {
            lines.truncate(max_lines);
        }

        let total_h = lines.len() as f32 * lh;
        let y_off = match valign {
            "center" | "centre" => ((max_h - total_h) * 0.5).max(0.0),
            "bottom" => (max_h - total_h).max(0.0),
            _ => 0.0,
        };

        let mut added = 0usize;
        for (li, line) in lines.iter().enumerate() {
            // Trim trailing whitespace only for alignment width calculation.
            let trimmed_len = line
                .iter()
                .rposition(|(c, _, _)| *c != ' ')
                .map(|i| i + 1)
                .unwrap_or(0);
            let lw: f32 = line[..trimmed_len]
                .iter()
                .map(|(c, _, si)| {
                    if *si != usize::MAX {
                        font.sources[*si]
                            .glyph(*c as u32)
                            .map(|g| g.xadvance as f32)
                            .unwrap_or(space_adv)
                    } else {
                        space_adv
                    }
                })
                .sum();

            let line_x = match format {
                "center" | "centre" => {
                    if word_wrap {
                        origin.0 + (max_w - lw).max(0.0) * 0.5
                    } else {
                        origin.0 + (max_w - lw) * 0.5
                    }
                }
                "right" => origin.0 + (max_w - lw).max(0.0),
                _ => origin.0,
            };
            let line_y = origin.1 + y_off + li as f32 * lh;
            let right_limit = origin.0 + max_w;
            let mut pen = line_x;

            for &(ch, col, si) in line {
                let glyph = if si != usize::MAX {
                    font.sources[si].glyph(ch as u32)
                } else {
                    None
                };
                let Some(g) = glyph else {
                    pen += space_adv;
                    if clip_horiz && pen > right_limit {
                        break;
                    }
                    continue;
                };
                if clip_horiz && (pen + g.xoffset as f32 + g.w as f32) > right_limit + 0.5 {
                    break;
                }
                if g.w > 0 && g.h > 0 {
                    if let Some(&(tex_id, pw_u, ph_u)) =
                        loaded.page_tex.get(si).and_then(|sp| sp.get(g.page as usize))
                    {
                        let (pw, ph) = (pw_u as f32, ph_u as f32);
                        if pw > 0.0 && ph > 0.0 {
                            added += 1;
                            self.quads.push(ScreenQuad {
                                pos: (pen + g.xoffset as f32, line_y + g.yoffset as f32),
                                size: (g.w as f32, g.h as f32),
                                texture: tex_id,
                                uv: (
                                    g.x as f32 / pw,
                                    g.y as f32 / ph,
                                    (g.x + g.w) as f32 / pw,
                                    (g.y + g.h) as f32 / ph,
                                ),
                                color: col,
                                desat: 0.0,
                                scissor,
                            });
                        }
                    }
                }
                pen += g.xadvance as f32;
                if clip_horiz && pen > right_limit {
                    break;
                }
            }
        }
        added
    }

    /// Set a frame-sprite widget's frame from a `CButtonStandard` state
    /// (`frame = state - 1`, unsigned-clamped to `0..frames` — `SPRITE_QUAD_LAW.md` Q4).
    /// Handles both horizontal and `framedirectiony = yes` vertical strips.
    pub fn set_widget_frame(&mut self, idx: usize, state_or_frame: u32) {
        let Some(w) = self.widgets.get(idx) else {
            return;
        };
        let frames = w.frames;
        if frames <= 1 {
            return;
        }
        let frame_dir_y = w.frame_dir_y;
        let raw = state_or_frame.wrapping_sub(1);
        let f = if raw >= frames { 0 } else { raw };
        self.widgets[idx].frame = f;
        let uv = frame_uv(f, frames, frame_dir_y);
        for &qi in &self.widgets[idx].quads {
            if let Some(q) = self.quads.get_mut(qi) {
                q.uv = uv;
            }
        }
        self.dirty = true;
    }

    /// Apply `CButtonStandard` state (`0` normal, `1` up, `2` down, `3` over,
    /// `4` disabled). Always resets `color` and `desat` before applying state
    /// effects so repeated hover/press transitions never accumulate drift.
    pub fn set_widget_state(&mut self, idx: usize, state: u32) {
        if idx >= self.widgets.len() {
            return;
        }
        self.set_widget_frame(idx, state);
        self.widgets[idx].state = state;
        let no_down_effect = self.widgets[idx].no_down_effect;
        let only_disable = self.widgets[idx].only_disable;
        for &qi in &self.widgets[idx].quads {
            if let Some(q) = self.quads.get_mut(qi) {
                q.color = [1.0, 1.0, 1.0, 1.0];
                q.desat = 0.0;
                match state {
                    2 => {
                        if !no_down_effect && !only_disable {
                            q.color = [0.818, 0.818, 0.818, 1.0];
                        }
                    }
                    3 => {
                        if !only_disable {
                            q.color = [1.182, 1.182, 1.182, 1.0];
                        }
                    }
                    4 => {
                        q.desat = 1.0;
                    }
                    _ => {}
                }
            }
        }
        self.dirty = true;
    }

    /// Topmost interactive widget containing `(x, y)`.
    /// Skips `always_transparent` widgets and empty container windows
    /// (`containerWindowType` / `windowType` with no sprite quads) so root
    /// layout containers like `topbar` never block map clicks.
    pub fn widget_at(&self, x: f32, y: f32) -> Option<&ScreenWidget> {
        self.widgets.iter().rev().find(|w| {
            if w.always_transparent {
                return false;
            }
            if w.quads.is_empty()
                && (w.kind.eq_ignore_ascii_case("containerWindowType")
                    || w.kind.eq_ignore_ascii_case("windowType"))
            {
                return false;
            }
            point_in_rect(x, y, w.rect)
        })
    }

    /// Topmost clickable button index (`self.widgets` index) containing `(x, y)`.
    pub fn button_at(&self, x: f32, y: f32) -> Option<usize> {
        self.widgets.iter().enumerate().rev().find_map(|(i, w)| {
            if w.is_button && !w.always_transparent && point_in_rect(x, y, w.rect) {
                Some(i)
            } else {
                None
            }
        })
    }
}

#[inline]
fn point_in_rect(x: f32, y: f32, rect: (f32, f32, f32, f32)) -> bool {
    let (wx, wy, ww, wh) = rect;
    ww > 0.0 && wh > 0.0 && x >= wx && y >= wy && x < wx + ww && y < wy + wh
}

/// UV sub-rect for 0-based `frame` out of `frames` (horizontal default,
/// vertical when `frame_dir_y == true`; `SPRITE_QUAD_LAW.md` Q4).
#[inline]
fn frame_uv(frame: u32, frames: u32, frame_dir_y: bool) -> (f32, f32, f32, f32) {
    if frames <= 1 {
        return (0.0, 0.0, 1.0, 1.0);
    }
    let step = 1.0 / frames as f32;
    let f = frame.min(frames - 1) as f32;
    if frame_dir_y {
        (0.0, f * step, 1.0, (f + 1.0) * step)
    } else {
        (f * step, 0.0, (f + 1.0) * step, 1.0)
    }
}

/// O(1) ASCII fast-path glyph lookup across a `MergedFont`'s sources.
#[inline]
fn lookup_glyph<'a>(font: &'a MergedFont, ch: char) -> Option<(usize, &'a cw_ui::fnt::Glyph)> {
    let code = ch as u32;
    for (si, src) in font.sources.iter().enumerate() {
        if let Some(g) = src.glyph(code) {
            return Some((si, g));
        }
    }
    None
}

/// Resolve a `.gfx`-relative texture path through `normalize_tex_path` and
/// `TextureSink` (decoding via `decode_image_file` only on cache miss).
fn resolve_sprite_file(
    game_dir: &Path,
    tex_rel: &str,
    sink: &mut impl TextureSink,
) -> Option<(TexId, u32, u32)> {
    let path = normalize_tex_path(game_dir, tex_rel)?;
    let key = TexKey::Sprite(path.to_string_lossy().into_owned());
    if let Some(hit) = sink.get(&key) {
        return Some(hit);
    }
    let rgba = decode_image_file(&path)?;
    Some(sink.upload(key, &rgba))
}

/// Intersect an optional parent scissor with `rect = (x, y, w, h)` clamped to
/// `(0..viewport.2, 0..viewport.3)`.
fn intersect_scissor(
    current: Option<[u32; 4]>,
    rect: (f32, f32, f32, f32),
    viewport: (f32, f32, f32, f32),
) -> [u32; 4] {
    let vp_w = viewport.2.max(0.0).floor() as u32;
    let vp_h = viewport.3.max(0.0).floor() as u32;

    let rx0 = rect.0.floor().clamp(0.0, vp_w as f32) as u32;
    let ry0 = rect.1.floor().clamp(0.0, vp_h as f32) as u32;
    let rx1 = (rect.0 + rect.2.max(0.0)).ceil().clamp(0.0, vp_w as f32) as u32;
    let ry1 = (rect.1 + rect.3.max(0.0)).ceil().clamp(0.0, vp_h as f32) as u32;

    let (x0, y0, x1, y1) = match current {
        Some([cx, cy, cw, ch]) => (
            rx0.max(cx),
            ry0.max(cy),
            rx1.min(cx.saturating_add(cw)),
            ry1.min(cy.saturating_add(ch)),
        ),
        None => (rx0, ry0, rx1, ry1),
    };
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    [x0.min(vp_w), y0.min(vp_h), w, h]
}

/// Size resolution (`sub_102658bd0`, via `cw_ui::layout`): explicit `size`
/// (with `%%` percent + negative insets + `maxWidth`/`maxHeight` clamps) →
/// fallback texture/intrinsic size → `0×0`.
fn resolve_size(w: &Widget, parent: (f32, f32, f32, f32), tex: Option<(f32, f32)>) -> (f32, f32) {
    let (_px, _py, pw, ph) = parent;
    let (tw, th) = tex.unwrap_or((0.0, 0.0));
    let (sw, sh) = w.size_raw((pw as i32, ph as i32));
    let width = if w.has_size_x() { sw as f32 } else { tw };
    let height = if w.has_size_y() { sh as f32 } else { th };
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_ui::fnt::BitmapFont;
    use cw_ui::fonts::Palette;
    use cw_ui::gfx::Prop;
    use std::collections::BTreeMap;

    struct DummySink {
        map: HashMap<TexKey, (TexId, u32, u32)>,
        next: usize,
    }

    impl DummySink {
        fn new() -> Self {
            Self { map: HashMap::new(), next: 1 }
        }
    }

    impl TextureSink for DummySink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }
        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            let entry = (TexId(self.next), rgba.width, rgba.height);
            self.next += 1;
            self.map.insert(key, entry);
            entry
        }
    }

    fn make_tile_def(bw: f32, bh: f32, tiling_center: bool) -> SpriteDef {
        let mut props = BTreeMap::new();
        props.insert(
            "borderSize".to_string(),
            Prop::List(vec![format!("x={bw}"), format!("y={bh}")]),
        );
        props.insert(
            "size".to_string(),
            Prop::List(vec!["x=192".to_string(), "y=192".to_string()]),
        );
        if tiling_center {
            props.insert("tilingCenter".to_string(), Prop::Scalar("yes".to_string()));
        }
        SpriteDef { kind: SpriteKind::CorneredTileSprite, props }
    }

    #[test]
    fn nine_slice_unscaled_corners_and_tiling_center() {
        let mut screen = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: false,
        };
        // 64x64 texture with 16x16 borders (inner_src = 32x32), drawn at 100x80
        // => 4 corners (16x16 unscaled, ignoring declared size 192x192!),
        // inner_dest_x = 68 => 2 full tiles (32+32) + 1 partial (4) per horizontal edge = 6 edge quads,
        // inner_dest_y = 48 => 1 full tile (32) + 1 partial (16) per vertical edge = 4 edge quads,
        // center = 0 when tilingCenter=no.
        let def_no = make_tile_def(16.0, 16.0, false);
        let mut wq = Vec::new();
        screen.push_nine_slice((10.0, 20.0), (100.0, 80.0), (TexId(1), 64, 64), &def_no, None, &mut wq);
        assert_eq!(wq.len(), 4 + 6 + 4);
        // Top-left corner is exact 16x16 at (10,20) with UV (0,0,0.25,0.25)
        let tl = &screen.quads[wq[0]];
        assert_eq!(tl.pos, (10.0, 20.0));
        assert_eq!(tl.size, (16.0, 16.0));
        assert_eq!(tl.uv, (0.0, 0.0, 0.25, 0.25));

        // With tilingCenter=yes: adds 3 * 2 = 6 center tiles.
        let def_yes = make_tile_def(16.0, 16.0, true);
        let mut wq2 = Vec::new();
        screen.push_nine_slice((10.0, 20.0), (100.0, 80.0), (TexId(1), 64, 64), &def_yes, None, &mut wq2);
        assert_eq!(wq2.len(), 4 + 6 + 4 + 6);
    }

    #[test]
    fn frame_uv_and_button_state_no_drift() {
        let mut screen = Screen {
            quads: vec![ScreenQuad {
                pos: (0.0, 0.0),
                size: (40.0, 20.0),
                texture: TexId(1),
                uv: (0.0, 0.0, 0.5, 1.0),
                color: [1.0; 4],
                desat: 0.0,
                scissor: None,
            }],
            widgets: vec![ScreenWidget {
                name: "btn".to_string(),
                kind: "buttonType",
                rect: (0.0, 0.0, 40.0, 20.0),
                quads: vec![0],
                frames: 2,
                frame: 0,
                frame_dir_y: true,
                state: 0,
                is_button: true,
                always_transparent: false,
                no_down_effect: false,
                only_disable: false,
            }],
            text_quads: 0,
            dirty: false,
        };

        // Repeated hover (state 3) must NOT accumulate color drift, and on 2-frame
        // vertical strip state 3 -> raw 2 >= 2 clamps to frame 0 (v: 0.0..0.5).
        screen.set_widget_state(0, 3);
        screen.set_widget_state(0, 3);
        assert!(screen.dirty);
        assert_eq!(screen.widgets[0].frame, 0);
        assert_eq!(screen.quads[0].uv, (0.0, 0.0, 1.0, 0.5));
        assert_eq!(screen.quads[0].color, [1.182, 1.182, 1.182, 1.0]);
        assert_eq!(screen.quads[0].desat, 0.0);

        // Down (state 2) -> frame 1 (v: 0.5..1.0), darkened to 0.818.
        screen.set_widget_state(0, 2);
        assert_eq!(screen.widgets[0].frame, 1);
        assert_eq!(screen.quads[0].uv, (0.0, 0.5, 1.0, 1.0));
        assert_eq!(screen.quads[0].color, [0.818, 0.818, 0.818, 1.0]);

        // Disabled (state 4) -> white color + desat = 1.0.
        screen.set_widget_state(0, 4);
        assert_eq!(screen.quads[0].color, [1.0; 4]);
        assert_eq!(screen.quads[0].desat, 1.0);

        // no_down_effect suppresses state 2 darkening; only_disable suppresses 2 & 3.
        screen.widgets[0].no_down_effect = true;
        screen.set_widget_state(0, 2);
        assert_eq!(screen.quads[0].color, [1.0; 4]);
        screen.widgets[0].only_disable = true;
        screen.set_widget_state(0, 3);
        assert_eq!(screen.quads[0].color, [1.0; 4]);
    }

    #[test]
    fn multi_run_text_no_spurious_breaks_and_alignment() {
        let tmp = std::env::temp_dir().join("cw_gui_screens_test_font");
        let _ = std::fs::create_dir_all(&tmp);
        let mut fnt = String::from("info face=\"T\" size=12\ncommon lineHeight=16 base=12\npage id=0 file=\"t.tga\"\nchars count=95\n");
        for ch in 32u32..127u32 {
            let w = if ch == 32 { 0 } else { 8 };
            let h = if ch == 32 { 0 } else { 12 };
            let _ = writeln!(
                &mut fnt,
                "char id={ch} x=0 y=0 width={w} height={h} xoffset=0 yoffset=0 xadvance=8 page=0"
            );
        }
        std::fs::write(tmp.join("t.fnt"), &fnt).unwrap();
        // Minimal 1x1 uncompressed 32-bit TGA
        let tga: [u8; 22] = [
            0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 0x20, 255, 255, 255, 255,
        ];
        std::fs::write(tmp.join("t.tga"), tga).unwrap();
        let mut bf = BitmapFont::load(&tmp, "t").unwrap();
        let mut sink = DummySink::new();
        let entry = sink.upload(TexKey::FontPage("t".into(), 0, 0), &bf.pages[0]);
        bf.pages.clear();
        assert!(bf.pages.is_empty());

        let loaded = LoadedFont {
            font: MergedFont { name: "t".into(), color: [255; 4], sources: vec![bf] },
            page_tex: vec![vec![entry]],
        };
        let mut palette = Palette::new();
        palette.insert('Y', [255, 255, 0]);
        palette.insert('G', [0, 255, 0]);

        let mut screen = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: false,
        };
        let added = screen.emit_styled_text(
            &loaded,
            &palette,
            [1.0; 4],
            "§Y100§!% (+§G0.50§!/day)",
            (10.0, 20.0),
            300.0,
            40.0,
            "left",
            "center",
            false,
            true,
            None,
        );
        // "100% (+0.50/day)" has 15 visible non-space chars, ALL on ONE line
        // (no spurious line break across § runs!).
        assert_eq!(added, 15);
        let expected_y = 20.0 + (40.0 - 16.0) * 0.5;
        for q in &screen.quads {
            assert_eq!(q.pos.1, expected_y);
        }
        // Check §-code colors & preserved space gap between '%' (idx 3) and '(' (idx 4).
        assert_eq!(screen.quads[0].color, [1.0, 1.0, 0.0, 1.0]); // §Y '1'
        assert_eq!(screen.quads[3].color, [1.0, 1.0, 1.0, 1.0]); // §! '%'
        assert_eq!(screen.quads[4].pos.0 - screen.quads[3].pos.0, 16.0); // '%' + ' ' = 16px
        assert_eq!(screen.quads[6].color, [0.0, 1.0, 0.0, 1.0]); // §G '0'
        // Horizontal clip with fixed_size/truncate: max_w = 24px -> at most 3 glyphs of 8px.
        screen.quads.clear();
        let clipped = screen.emit_styled_text(
            &loaded,
            &palette,
            [1.0; 4],
            "ABCDEFGH",
            (0.0, 0.0),
            24.0,
            16.0,
            "left",
            "top",
            true,
            true,
            None,
        );
        assert_eq!(clipped, 3);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn hit_testing_and_scissor_intersection() {
        let screen = Screen {
            quads: Vec::new(),
            widgets: vec![
                ScreenWidget {
                    name: "topbar".into(),
                    kind: "containerWindowType",
                    rect: (0.0, 0.0, 1280.0, 720.0),
                    quads: Vec::new(),
                    frames: 1,
                    frame: 0,
                    frame_dir_y: false,
                    state: 0,
                    is_button: false,
                    always_transparent: false,
                    no_down_effect: false,
                    only_disable: false,
                },
                ScreenWidget {
                    name: "play_btn".into(),
                    kind: "buttonType",
                    rect: (10.0, 10.0, 50.0, 30.0),
                    quads: vec![0],
                    frames: 1,
                    frame: 0,
                    frame_dir_y: false,
                    state: 0,
                    is_button: true,
                    always_transparent: false,
                    no_down_effect: false,
                    only_disable: false,
                },
                ScreenWidget {
                    name: "overlay".into(),
                    kind: "iconType",
                    rect: (10.0, 10.0, 50.0, 30.0),
                    quads: vec![1],
                    frames: 1,
                    frame: 0,
                    frame_dir_y: false,
                    state: 0,
                    is_button: false,
                    always_transparent: true,
                    no_down_effect: false,
                    only_disable: false,
                },
            ],
            text_quads: 0,
            dirty: false,
        };
        // Empty containerWindowType must NOT block map clicks.
        assert!(screen.widget_at(500.0, 500.0).is_none());
        // always_transparent overlay must NOT block play_btn.
        assert_eq!(screen.widget_at(20.0, 20.0).map(|w| w.name.as_str()), Some("play_btn"));
        assert_eq!(screen.button_at(20.0, 20.0), Some(1));

        // Scissor intersection clamps to viewport and parent scissor.
        let s1 = intersect_scissor(None, (-10.0, 5.0, 110.0, 50.0), (0.0, 0.0, 200.0, 100.0));
        assert_eq!(s1, [0, 5, 100, 50]);
        let s2 = intersect_scissor(Some(s1), (50.0, 20.0, 200.0, 20.0), (0.0, 0.0, 200.0, 100.0));
        assert_eq!(s2, [50, 20, 50, 20]);
    }
}
