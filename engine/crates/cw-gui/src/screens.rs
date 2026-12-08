//! Screen rendering: a parsed `.gui` window drawn with its real
//! sprites at `.gui`-specified positions, texts as BMFont glyph quads
//! (the game's own fonts + localisation + `§`-codes), and hit-testable
//! widget rects (click routing + button frames/states).
//!
//! Zero CPU `Rgba` retention: every sprite, flag, pie chart, and font
//! page is uploaded through [`TextureSink`] on cache miss and dropped
//! immediately.

use crate::ui_bind::{
    apply_mask, build_flag_rgba, build_pie_chart_rgba, decode_image_file, expand_loc,
    fill_override, frame_override, is_widget_hidden, normalize_tex_path, text_override,
};
pub use crate::ui_bind::UiViewState;
use crate::ui_widgets::ScrollbarGeom;

use cw_ui::fonts::{FontDb, MergedFont};
use cw_ui::loc::{styled_runs, LocDb};
use cw_ui::{GfxDb, GuiDb, Rgba, SpriteDef, SpriteKind, Widget};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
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
    /// Optional semantic click ID override (e.g. `"decision_take:GER_mefo"`),
    /// preserving the `.gui` widget's own `name`.
    pub click_id: Option<String>,
    /// Optional hover tooltip `(title, body_lines)`.
    pub tooltip: Option<(String, Vec<String>)>,
}

impl ScreenWidget {
    /// Semantic action key for click routing: `click_id` override if set,
    /// otherwise the `.gui` widget's own `name`.
    pub fn action_key(&self) -> &str {
        self.click_id.as_deref().unwrap_or(&self.name)
    }
}

/// Dynamic per-widget bindings and template instantiation rules for a `.gui` window.
#[derive(Clone, Debug, Default)]
pub struct GuiBindings {
    /// Exact widget names to hide (skips widget & subtree).
    pub hidden: HashSet<String>,
    /// Exact widget names to FORCE visible (overrides `hide = yes` or default rules).
    pub shown: HashSet<String>,
    /// Widget name -> live text string (replaces `.gui` text / `buttonText`).
    pub texts: HashMap<String, String>,
    /// Widget name -> `GFX_*` sprite name override (e.g. focus icon, idea icon, event picture, equipment icon).
    pub sprites: HashMap<String, String>,
    /// Widget name -> `(tag, ideology)` for per-widget `MaskedShield` flag override.
    pub flags: HashMap<String, (String, String)>,
    /// Widget name -> 0-based frame override.
    pub frames: HashMap<String, u32>,
    /// Widget name -> 0..=1 `ProgressBar` fill override.
    pub fills: HashMap<String, f32>,
    /// Widget name -> custom semantic click ID attached to `ScreenWidget.click_id`.
    pub click_ids: HashMap<String, String>,
    /// Widget name -> hover tooltip `(title, body_lines)` attached to `ScreenWidget.tooltip`.
    pub tooltips: HashMap<String, (String, Vec<String>)>,
    /// Widget name -> pixel scroll offset `(scroll_x, scroll_y)` for scrollable containers/gridboxes/listboxes.
    pub scroll_offsets: HashMap<String, (f32, f32)>,
    /// Container/GridBox/ListBox/OverlappingBox name -> dynamic `.gui` template entries to stamp inside it.
    pub grid_items: HashMap<String, Vec<GridEntrySpec>>,
    /// Container name -> raw quad overlays (ONLY for graph connector lines like focus/tech prereq edges, never boxes).
    pub pre_lines: HashMap<String, Vec<ConnectorLine>>,
}

/// One dynamic `.gui` window template instance to stamp inside a container/grid/list/overlapping box.
#[derive(Clone, Debug)]
pub struct GridEntrySpec {
    /// Name of the real shipped `.gui` window template (e.g. `"idea_entry"`, `"decision_item"`, `"production_military_line_entry"`).
    pub template: String,
    /// Optional explicit position override inside the container (used for X/Y graph nodes like focus tree & tech tree).
    pub pos_override: Option<(f32, f32)>,
    /// Per-entry bindings (texts, sprites, flags, frames, fills, click_ids, tooltips, hidden, nested grid_items).
    pub bindings: GuiBindings,
}

/// Graph prerequisite connector line rendered inside a clipped container before its `grid_items`.
#[derive(Clone, Debug)]
pub struct ConnectorLine {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub thickness: f32,
    pub color: [f32; 4],
    pub dashed: bool,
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
    LineChart {
        values: Vec<f32>,
        color: [f32; 4],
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
        Self::load_with_bindings(ui, window, viewport, state, &GuiBindings::default(), sink)
    }

    /// Build a screen by window name with dynamic [`GuiBindings`] (per-widget
    /// visibility, live text, sprite/flag/frame/fill overrides, semantic click IDs,
    /// hover tooltips, scroll offsets, prerequisite connector lines, and dynamic
    /// `.gui` template stamping).
    ///
    /// Animation time is taken from the process-wide monotonic clock so
    /// `frameAnimatedSpriteType` widgets play in the running game. Tests that
    /// need a fixed frame use [`Screen::load_with_bindings_at`].
    pub fn load_with_bindings(
        ui: &Ui,
        window: &str,
        viewport: (f32, f32, f32, f32),
        state: &UiViewState,
        bindings: &GuiBindings,
        sink: &mut impl TextureSink,
    ) -> Result<Screen, String> {
        Self::load_with_bindings_at(
            ui,
            window,
            viewport,
            state,
            bindings,
            animation_clock_secs(),
            sink,
        )
    }

    /// Deterministic variant of [`Screen::load_with_bindings`] with an explicit
    /// animation `time` in seconds (used to advance `frameAnimatedSpriteType`).
    #[allow(clippy::too_many_arguments)]
    pub fn load_with_bindings_at(
        ui: &Ui,
        window: &str,
        viewport: (f32, f32, f32, f32),
        state: &UiViewState,
        bindings: &GuiBindings,
        time: f32,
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
        s.walk(
            ui,
            window,
            root,
            viewport,
            viewport,
            None,
            state,
            bindings,
            false,
            time,
            sink,
        );
        Ok(s)
    }

    /// Stamp ANY shipped `.gui` window template into `self` at `parent_rect`
    /// with optional clipping `scissor` and per-instance [`GuiBindings`].
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn stamp_template(
        &mut self,
        ui: &Ui,
        template: &str,
        parent_rect: (f32, f32, f32, f32),
        scissor: Option<[u32; 4]>,
        state: &UiViewState,
        bindings: &GuiBindings,
        sink: &mut impl TextureSink,
    ) {
        let Some(root) = ui.gui.windows.get(template) else {
            return;
        };
        let viewport = match scissor {
            Some([sx, sy, sw, sh]) => (
                0.0,
                0.0,
                (sx as f32 + sw as f32).max(parent_rect.0 + parent_rect.2),
                (sy as f32 + sh as f32).max(parent_rect.1 + parent_rect.3),
            ),
            None => (
                0.0,
                0.0,
                (parent_rect.0 + parent_rect.2).max(0.0),
                (parent_rect.1 + parent_rect.3).max(0.0),
            ),
        };
        self.walk(
            ui,
            template,
            root,
            parent_rect,
            viewport,
            scissor,
            state,
            bindings,
            true,
            animation_clock_secs(),
            sink,
        );
        self.dirty = true;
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
        bindings: &GuiBindings,
        is_template_root: bool,
        time: f32,
        sink: &mut impl TextureSink,
    ) {
        let wname = w.name();
        // 1. Skip hidden widgets (and their entire subtree).
        //    `bindings.hidden` always hides; `bindings.shown` overrides `hide = yes` & default rules.
        if !wname.is_empty() {
            if bindings.hidden.contains(wname) {
                return;
            }
            if !bindings.shown.contains(wname)
                && (w.is_hidden() || is_widget_hidden(window, wname, state))
            {
                return;
            }
        } else if w.is_hidden() {
            return;
        }
        // `dontrender = yes`: keep layout space but draw nothing.
        if w.dont_render() {
            return;
        }

        // 2. Sprite lookup + metadata (`bindings.sprites` overrides `.gui` sprite).
        let sprite_name = if wname.is_empty() {
            None
        } else {
            bindings.sprites.get(wname).map(String::as_str)
        }
        .or_else(|| w.sprite());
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
                    let (flag_tag, flag_ideol): (&str, &str) = if !wname.is_empty() {
                        match bindings.flags.get(wname) {
                            Some((t, id)) => (t.as_str(), id.as_str()),
                            None => (state.player_tag.as_str(), state.ruling_ideology.as_str()),
                        }
                    } else {
                        (state.player_tag.as_str(), state.ruling_ideology.as_str())
                    };
                    let key = TexKey::Flag(
                        sname.to_string(),
                        format!("{flag_tag}_{flag_ideol}"),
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
                            flag_tag,
                            flag_ideol,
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
                SpriteKind::MaskedSprite | SpriteKind::MaskingTexture => {
                    let base_rel = def.texture().or_else(|| def.texture_file1());
                    let mask_rel = def.masking_texture();
                    let key = TexKey::Sprite(format!(
                        "masked:{}|{}",
                        base_rel.unwrap_or(""),
                        mask_rel.unwrap_or("")
                    ));
                    let entry = if let Some(hit) = sink.get(&key) {
                        Some(hit)
                    } else {
                        let base = base_rel
                            .and_then(|rel| normalize_tex_path(&ui.game_dir, rel))
                            .and_then(|p| decode_image_file(&p));
                        let mask = mask_rel
                            .and_then(|rel| normalize_tex_path(&ui.game_dir, rel))
                            .and_then(|p| decode_image_file(&p));
                        base.map(|base| sink.upload(key, &apply_mask(&base, mask.as_ref())))
                    };
                    match entry {
                        Some(tex) => ResolvedSprite::Single { tex, is_tile: false },
                        None => ResolvedSprite::None,
                    }
                }
                SpriteKind::LineChart => ResolvedSprite::LineChart {
                    values: def.numeric_series(),
                    color: def
                        .color()
                        .map(|c| [c[0], c[1], c[2], 1.0])
                        .unwrap_or([0.80, 0.75, 0.30, 1.0]),
                },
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
                    ResolvedSprite::LineChart { .. } => None,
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
            let fallback = if (w.kind.is_background()
                && (kind == Some(SpriteKind::CorneredTileSprite) || tex_size.is_none()))
                || (is_template_root && tex_size.is_none())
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

        // Scrollbar thumb geometry: the `.gui` `slider` child is repositioned
        // along the track from the bound scroll value (or `startValue`).
        let scrollbar_geom = if w.kind.is_scrollbar() {
            let value = if wname.is_empty() {
                None
            } else {
                bindings.scroll_offsets.get(wname).map(|(sx, sy)| {
                    if w.scroll_horizontal() {
                        *sx
                    } else {
                        *sy
                    }
                })
            }
            .unwrap_or_else(|| w.scroll_start_value());
            Some(ScrollbarGeom::from_widget(w, value))
        } else {
            None
        };

        // 6. Frame selection (0-based, clamped to 0..frames).
        let raw_frame = if wname.is_empty() {
            None
        } else {
            bindings.frames.get(wname).copied()
        }
        .or_else(|| frame_override(window, wname, state))
        .unwrap_or_else(|| {
            // `frameAnimatedSpriteType` plays at `animation_rate_fps` unless a
            // binding or game-state override pinned a frame above.
            if kind == Some(SpriteKind::FrameAnimatedSprite) {
                if let Some(def) = sprite_def {
                    return animation_frame(def, frames, time);
                }
            }
            w.frame().map(|f| f.saturating_sub(1)).unwrap_or(0)
        });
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
                    let ratio = if wname.is_empty() {
                        None
                    } else {
                        bindings.fills.get(wname).copied()
                    }
                    .or_else(|| fill_override(window, wname, state))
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
            ResolvedSprite::LineChart { values, color } => {
                self.push_line_chart(
                    (x, y),
                    size,
                    &values,
                    color,
                    scissor,
                    sink,
                    &mut widget_quads,
                );
            }
            ResolvedSprite::None => {}
        }
        // 8. Text layer (`instantTextBoxType` / `textBoxType` / `editBoxType`) and `buttonText`.
        if w.kind.is_text() {
            let added = self.push_text(ui, window, w, (x, y), size, scissor, state, bindings, sink);
            self.text_quads += added;
        }
        if w.kind.is_button() {
            let custom_text = if wname.is_empty() {
                None
            } else {
                bindings.texts.get(wname).map(String::as_str)
            };
            let has_text = match custom_text {
                Some(s) => !s.is_empty(),
                None => w.button_text().map(|s| !s.is_empty()).unwrap_or(false),
            };
            if has_text {
                let added = self.push_button_text(
                    ui,
                    window,
                    w,
                    custom_text,
                    (x, y),
                    size,
                    scissor,
                    state,
                    sink,
                );
                self.text_quads += added;
            }
        }

        // 9. Record hit-testable widget metadata.
        //    In Clausewitz entry templates (`event_option_entry`, `savegame_item`,
        //    `national_focus_item`, `research_slot_entry`, `production_building_line_entry`),
        //    the clickable surface is often a `background` widget: mark `is_button = true`
        //    whenever `bindings.click_ids` binds this widget so hover/press/click work seamlessly.
        let sprite_transparent = sprite_def
            .and_then(|d| d.scalar_ci("alwaystransparent"))
            .map(|v| v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let click_id = if wname.is_empty() {
            None
        } else {
            bindings.click_ids.get(wname).cloned()
        };
        let tooltip = if wname.is_empty() {
            None
        } else if let Some(t) = bindings.tooltips.get(wname) {
            Some(t.clone())
        } else {
            // `.gui` `tooltip` / `tooltip_text` is a loc key (sometimes already
            // a literal); expand it against the live view state.
            w.tooltip_key()
                .map(|key| resolve_tooltip(&ui.loc, key, state))
                .filter(|(title, body)| !title.is_empty() || !body.is_empty())
        };
        let is_button = w.kind.is_button() || click_id.is_some();
        let always_transparent = if click_id.is_some() {
            false
        } else {
            w.always_transparent() || sprite_transparent
        };
        self.widgets.push(ScreenWidget {
            name: wname.to_string(),
            kind: w.kind.0,
            rect: (x, y, size.0, size.1),
            quads: widget_quads,
            frames,
            frame,
            frame_dir_y,
            state: 0,
            is_button,
            always_transparent,
            no_down_effect,
            only_disable,
            click_id,
            tooltip,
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
            let mut child_parent = if c.kind.is_background() {
                own_rect
            } else {
                inset_rect
            };
            if let Some(geom) = scrollbar_geom {
                let cn = c.name();
                let is_track = w
                    .track_name()
                    .map(|n| n.eq_ignore_ascii_case(cn))
                    .unwrap_or(false);
                let is_slider = w
                    .slider_name()
                    .map(|n| n.eq_ignore_ascii_case(cn))
                    .unwrap_or(false);
                if is_track {
                    child_parent = own_rect;
                } else if is_slider {
                    let thumb = geom.thumb_rect(own_rect);
                    // Cancel the slider child's own .gui position so it lands
                    // exactly on the computed thumb rect.
                    let ((px, px_pct), (py, py_pct)) = c.position_raw();
                    let off_x = if px_pct { 0 } else { px };
                    let off_y = if py_pct { 0 } else { py };
                    child_parent = (
                        thumb.0 - off_x as f32,
                        thumb.1 - off_y as f32,
                        thumb.2,
                        thumb.3,
                    );
                }
            }
            self.walk(
                ui,
                window,
                c,
                child_parent,
                viewport,
                child_scissor,
                state,
                bindings,
                false,
                time,
                sink,
            );
        }

        // 11. Dynamic connector lines (`pre_lines`) + `.gui` template entries (`grid_items`).
        if !wname.is_empty() {
            let pre_lines = bindings.pre_lines.get(wname).filter(|v| !v.is_empty());
            let grid_items = bindings.grid_items.get(wname).filter(|v| !v.is_empty());
            if pre_lines.is_some() || grid_items.is_some() {
                let (slot_w, _) = w.slot_size();
                let max_h = w.max_slots_horizontal();
                let parent_rem_w = (parent.0 + parent.2 - inset_rect.0).max(0.0);
                let parent_rem_h = (parent.1 + parent.3 - inset_rect.1).max(0.0);
                let grid_min_w =
                    if w.kind.is_gridbox() && !w.clipping() && slot_w > 1.0 && max_h > 0 {
                        slot_w * max_h as f32
                    } else {
                        0.0
                    };
                let eff_w = if inset_rect.2 <= 1.0 {
                    parent_rem_w
                } else if grid_min_w > inset_rect.2 {
                    parent_rem_w.max(inset_rect.2)
                } else {
                    inset_rect.2
                };
                let eff_h = if inset_rect.3 <= 1.0 {
                    parent_rem_h
                } else {
                    inset_rect.3
                };
                let clip_rect = (inset_rect.0, inset_rect.1, eff_w, eff_h);
                let container_scissor = intersect_scissor(child_scissor, clip_rect, viewport);
                let scroll = bindings.scroll_offsets.get(wname).copied().unwrap_or((0.0, 0.0));
                if let Some(lines) = pre_lines {
                    self.emit_pre_lines(lines, clip_rect, container_scissor, scroll, sink);
                }
                if let Some(entries) = grid_items {
                    self.stamp_grid_items(
                        ui,
                        w,
                        entries,
                        clip_rect,
                        container_scissor,
                        viewport,
                        scroll,
                        state,
                        time,
                        sink,
                    );
                }
            }
        }
    }

    /// Emit graph prerequisite connector lines clipped to `container_scissor`
    /// using a shared 1×1 white pixel texture (`TexKey::Sprite("__white_1x1__")`).
    fn emit_pre_lines(
        &mut self,
        lines: &[ConnectorLine],
        container_rect: (f32, f32, f32, f32),
        container_scissor: [u32; 4],
        scroll: (f32, f32),
        sink: &mut impl TextureSink,
    ) {
        if container_scissor[2] == 0 || container_scissor[3] == 0 {
            return;
        }
        let white_tex = resolve_white_1x1(sink);
        let (cx, cy, _, _) = container_rect;

        let mut push_seg = |px: f32, py: f32, pw: f32, ph: f32, color: [f32; 4]| {
            if pw > 0.0
                && ph > 0.0
                && rect_intersects_scissor((px, py, pw, ph), container_scissor)
            {
                self.quads.push(ScreenQuad {
                    pos: (px, py),
                    size: (pw, ph),
                    texture: white_tex,
                    uv: (0.0, 0.0, 1.0, 1.0),
                    color,
                    desat: 0.0,
                    scissor: Some(container_scissor),
                });
            }
        };

        for line in lines {
            let x0 = cx + line.x0 - scroll.0;
            let y0 = cy + line.y0 - scroll.1;
            let x1 = cx + line.x1 - scroll.0;
            let y1 = cy + line.y1 - scroll.1;
            let t = line.thickness.max(1.0);
            let dash = (t * 3.0).max(6.0);
            let gap = (t * 2.0).max(4.0);
            let stride = dash + gap;

            if (y1 - y0).abs() <= 0.5 {
                let lx = x0.min(x1);
                let rx = x0.max(x1);
                let top = (y0 + y1) * 0.5 - t * 0.5;
                if !line.dashed {
                    push_seg(lx, top, (rx - lx).max(t), t, line.color);
                } else {
                    let mut p = lx;
                    while p < rx {
                        let w = dash.min(rx - p);
                        push_seg(p, top, w, t, line.color);
                        p += stride;
                    }
                }
            } else if (x1 - x0).abs() <= 0.5 {
                let left = (x0 + x1) * 0.5 - t * 0.5;
                let ty = y0.min(y1);
                let by = y0.max(y1);
                if !line.dashed {
                    push_seg(left, ty, t, (by - ty).max(t), line.color);
                } else {
                    let mut p = ty;
                    while p < by {
                        let h = dash.min(by - p);
                        push_seg(left, p, t, h, line.color);
                        p += stride;
                    }
                }
            } else {
                let dx = x1 - x0;
                let dy = y1 - y0;
                let dist = dx.hypot(dy);
                let steps = ((dist / (t * 0.75).max(2.0)).ceil() as usize).clamp(1, 256);
                for i in 0..=steps {
                    if line.dashed && ((i / 2) % 2 == 1) {
                        continue;
                    }
                    let frac = i as f32 / steps as f32;
                    let px = x0 + dx * frac - t * 0.5;
                    let py = y0 + dy * frac - t * 0.5;
                    push_seg(px, py, t, t, line.color);
                }
            }
        }
    }

    /// Emit a `lineChartType`: a faint 4-line horizontal grid plus a step
    /// polyline through the numeric series, normalized to its own min..max
    /// (a flat series sits on the mid line). Every segment is an axis-aligned
    /// quad so it clips under the widget scissor like all other UI quads.
    #[allow(clippy::too_many_arguments)]
    fn push_line_chart(
        &mut self,
        pos: (f32, f32),
        size: (f32, f32),
        values: &[f32],
        color: [f32; 4],
        scissor: Option<[u32; 4]>,
        sink: &mut impl TextureSink,
        widget_quads: &mut Vec<usize>,
    ) {
        let (x, y) = pos;
        let (w, h) = size;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let white = resolve_white_1x1(sink);
        let emit = |quads: &mut Vec<ScreenQuad>,
                        wq: &mut Vec<usize>,
                        qx: f32,
                        qy: f32,
                        qw: f32,
                        qh: f32,
                        col: [f32; 4]| {
            if qw <= 0.0 || qh <= 0.0 {
                return;
            }
            wq.push(quads.len());
            quads.push(ScreenQuad {
                pos: (qx, qy),
                size: (qw, qh),
                texture: white,
                uv: (0.0, 0.0, 1.0, 1.0),
                color: col,
                desat: 0.0,
                scissor,
            });
        };

        // Faint grid.
        let grid = [1.0, 1.0, 1.0, 0.10];
        for i in 0..=4 {
            let gy = (y + h * i as f32 / 4.0).min(y + h - 1.0);
            emit(&mut self.quads, widget_quads, x, gy, w, 1.0, grid);
        }
        if values.len() < 2 {
            return;
        }
        let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
        for &v in values {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        if !lo.is_finite() {
            return;
        }
        if (hi - lo).abs() < 1e-6 {
            let mid = (lo + hi) * 0.5;
            lo = mid - 1.0;
            hi = mid + 1.0;
        }
        let n = values.len();
        let px = |i: usize| x + w * i as f32 / (n - 1) as f32;
        let py = |v: f32| {
            let v = if v.is_finite() { v } else { lo };
            let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
            (y + h - t * h).clamp(y, y + h - 1.0)
        };
        for i in 0..n - 1 {
            let x0 = px(i);
            let x1 = px(i + 1);
            let y0 = py(values[i]);
            let y1 = py(values[i + 1]);
            // horizontal segment at y0
            emit(&mut self.quads, widget_quads, x0, y0, (x1 - x0).max(1.0), 1.5, color);
            // vertical connector at x1
            let (top, bot) = if y1 < y0 { (y1, y0) } else { (y0, y1) };
            emit(&mut self.quads, widget_quads, x1, top, 1.5, (bot - top).max(1.0), color);
        }
    }

    /// Dynamically stamp `.gui` template entries inside a `gridBoxType`,
    /// `overlappingElementsBoxType`, `smoothListboxType`/`listBoxType`, or
    /// `containerWindowType`, with scissor culling and scroll offset support.
    #[allow(clippy::too_many_arguments)]
    fn stamp_grid_items(
        &mut self,
        ui: &Ui,
        container: &Widget,
        entries: &[GridEntrySpec],
        container_rect: (f32, f32, f32, f32),
        container_scissor: [u32; 4],
        viewport: (f32, f32, f32, f32),
        scroll: (f32, f32),
        state: &UiViewState,
        time: f32,
        sink: &mut impl TextureSink,
    ) {
        if container_scissor[2] == 0 || container_scissor[3] == 0 {
            return;
        }
        let (cx, cy, cw, ch) = container_rect;

        // First stamp any explicit `pos_override` entries (e.g. X/Y focus/tech graph nodes).
        let mut auto_indices: Vec<usize> = Vec::with_capacity(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            if let Some((ox, oy)) = entry.pos_override {
                let Some(tmpl) = ui.gui.windows.get(&entry.template) else {
                    continue;
                };
                let (ew, eh) = resolve_template_dims(ui, tmpl, (cw, ch), (cw, ch));
                let slot_rect = (cx + ox - scroll.0, cy + oy - scroll.1, ew, eh);
                if rect_intersects_scissor(slot_rect, container_scissor) {
                    self.walk(
                        ui,
                        &entry.template,
                        tmpl,
                        slot_rect,
                        viewport,
                        Some(container_scissor),
                        state,
                        &entry.bindings,
                        true,
                        time,
                        sink,
                    );
                }
            } else {
                auto_indices.push(i);
            }
        }
        if auto_indices.is_empty() {
            return;
        }

        if container.kind.is_gridbox() {
            let (slot_w, slot_h) = container.slot_size();
            let max_h = container.max_slots_horizontal() as usize;
            let max_v = container.max_slots_vertical() as usize;
            let add_horiz = container.add_horizontal();
            let spacing = container.spacing();
            let format = container.format_ci().unwrap_or("UPPER_LEFT");

            // Variable-height single-column grid: e.g. `production_lines/item_grid`
            // (`slotsize = { width=508 height=1 }`, `max_slots_horizontal = 1`, `add_horizontal = no`)
            // and `decision_grid` (`slotsize = { width=502 height=1 }`, `max_slots_horizontal = 1`).
            if max_h == 1 && slot_h <= 1.0 {
                let slot_w_eff = if slot_w > 1.0 { slot_w } else { cw };
                let fallback_h = container
                    .first_size()
                    .map(|(_, h)| h)
                    .filter(|h| *h > 0.0)
                    .unwrap_or(32.0);
                let mut cursor_y = 0.0f32;
                for &ei in &auto_indices {
                    let entry = &entries[ei];
                    let Some(tmpl) = ui.gui.windows.get(&entry.template) else {
                        continue;
                    };
                    let (ew, eh) =
                        resolve_template_dims(ui, tmpl, (slot_w_eff, ch), (slot_w_eff, fallback_h));
                    let row_h = eh.max(slot_h).max(1.0);
                    let slot_rect = (
                        cx - scroll.0,
                        cy + cursor_y - scroll.1,
                        slot_w_eff.max(ew),
                        row_h,
                    );
                    cursor_y += row_h + spacing;
                    if rect_intersects_scissor(slot_rect, container_scissor) {
                        self.walk(
                            ui,
                            &entry.template,
                            tmpl,
                            slot_rect,
                            viewport,
                            Some(container_scissor),
                            state,
                            &entry.bindings,
                            true,
                            time,
                            sink,
                        );
                    }
                }
                return;
            }

            // Standard fixed-slot Clausewitz `CGridBox` layout.
            // Fall back to the template's resolved dimensions whenever `slotsize` <= 1.0.
            let first_dims = auto_indices
                .first()
                .and_then(|&ei| ui.gui.windows.get(&entries[ei].template))
                .map(|t| resolve_template_dims(ui, t, (cw, ch), (cw.max(32.0), 32.0)))
                .unwrap_or((32.0, 32.0));
            let step_w = if slot_w > 1.0 { slot_w } else { first_dims.0.max(1.0) };
            let step_h = if slot_h > 1.0 { slot_h } else { first_dims.1.max(1.0) };
            let cols = if max_h > 0 {
                max_h
            } else if step_w > 0.0 && cw > 0.0 {
                ((cw / step_w).floor() as usize).max(1)
            } else {
                1
            };

            for (slot_idx, &ei) in auto_indices.iter().enumerate() {
                let entry = &entries[ei];
                let Some(tmpl) = ui.gui.windows.get(&entry.template) else {
                    continue;
                };
                let (col, row) = if add_horiz {
                    (slot_idx % cols, slot_idx / cols)
                } else if max_v > 0 {
                    (slot_idx / max_v, slot_idx % max_v)
                } else {
                    (0, slot_idx)
                };
                let (off_x, off_y) = if format.eq_ignore_ascii_case("UPPER_RIGHT") {
                    (cw - (col as f32 + 1.0) * step_w, row as f32 * step_h)
                } else if format.eq_ignore_ascii_case("LOWER_LEFT") {
                    (col as f32 * step_w, ch - (row as f32 + 1.0) * step_h)
                } else if format.eq_ignore_ascii_case("LOWER_RIGHT") {
                    (
                        cw - (col as f32 + 1.0) * step_w,
                        ch - (row as f32 + 1.0) * step_h,
                    )
                } else {
                    (col as f32 * step_w, row as f32 * step_h)
                };
                let slot_rect = (cx + off_x - scroll.0, cy + off_y - scroll.1, step_w, step_h);
                if rect_intersects_scissor(slot_rect, container_scissor) {
                    self.walk(
                        ui,
                        &entry.template,
                        tmpl,
                        slot_rect,
                        viewport,
                        Some(container_scissor),
                        state,
                        &entry.bindings,
                        true,
                        time,
                        sink,
                    );
                }
            }
        } else if container.kind.is_overlapping_box() {
            // Clausewitz `COverlappingElementsBox`: horizontal row with spacing;
            // compresses overlap evenly when natural width exceeds container width.
            let spacing = container.spacing();
            let fallback = container
                .first_size()
                .unwrap_or((ch.max(24.0), ch.max(24.0)));
            let mut items: Vec<(usize, &Widget, f32, f32)> = Vec::with_capacity(auto_indices.len());
            for &ei in &auto_indices {
                if let Some(tmpl) = ui.gui.windows.get(&entries[ei].template) {
                    let (ew, eh) = resolve_template_dims(ui, tmpl, (cw, ch), fallback);
                    items.push((ei, tmpl, ew.max(1.0), eh.max(1.0)));
                }
            }
            let n = items.len();
            if n == 0 {
                return;
            }
            let natural_w: f32 = items.iter().map(|(_, _, ew, _)| *ew).sum::<f32>()
                + spacing * (n.saturating_sub(1) as f32);
            let format = container.format_ci().unwrap_or("left");

            if n > 1 && cw > 0.0 && natural_w > cw {
                let last_w = items[n - 1].2;
                let step = (cw - last_w).max(0.0) / ((n - 1) as f32);
                for (i, &(ei, tmpl, ew, eh)) in items.iter().enumerate() {
                    let slot_rect = (cx + i as f32 * step - scroll.0, cy - scroll.1, ew, eh);
                    if rect_intersects_scissor(slot_rect, container_scissor) {
                        self.walk(
                            ui,
                            &entries[ei].template,
                            tmpl,
                            slot_rect,
                            viewport,
                            Some(container_scissor),
                            state,
                            &entries[ei].bindings,
                            true,
                            time,
                            sink,
                        );
                    }
                }
            } else {
                let mut cur_x = if format.eq_ignore_ascii_case("center")
                    || format.eq_ignore_ascii_case("centre")
                {
                    (cw - natural_w) * 0.5
                } else if format.eq_ignore_ascii_case("right") {
                    cw - natural_w
                } else {
                    0.0
                };
                for &(ei, tmpl, ew, eh) in &items {
                    let slot_rect = (cx + cur_x - scroll.0, cy - scroll.1, ew, eh);
                    cur_x += ew + spacing;
                    if rect_intersects_scissor(slot_rect, container_scissor) {
                        self.walk(
                            ui,
                            &entries[ei].template,
                            tmpl,
                            slot_rect,
                            viewport,
                            Some(container_scissor),
                            state,
                            &entries[ei].bindings,
                            true,
                            time,
                            sink,
                        );
                    }
                }
            }
        } else {
            // `smoothListboxType` / `listBoxType` / `listViewType` / `containerWindowType`:
            // vertical stack using each template's resolved height (+ `spacing`) minus `scroll.1`.
            let spacing = container.spacing();
            let fallback_h = container
                .first_size()
                .map(|(_, h)| h)
                .filter(|h| *h > 0.0)
                .unwrap_or(32.0);
            let mut cursor_y = 0.0f32;
            for &ei in &auto_indices {
                let entry = &entries[ei];
                let Some(tmpl) = ui.gui.windows.get(&entry.template) else {
                    continue;
                };
                let (ew, eh) = resolve_template_dims(ui, tmpl, (cw, ch), (cw, fallback_h));
                let row_h = eh.max(1.0);
                let slot_rect = (
                    cx - scroll.0,
                    cy + cursor_y - scroll.1,
                    cw.max(ew),
                    row_h,
                );
                cursor_y += row_h + spacing;
                if rect_intersects_scissor(slot_rect, container_scissor) {
                    self.walk(
                        ui,
                        &entry.template,
                        tmpl,
                        slot_rect,
                        viewport,
                        Some(container_scissor),
                        state,
                        &entry.bindings,
                        true,
                        time,
                        sink,
                    );
                }
            }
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
    /// `bindings.texts` → `text_override` → localisation lookup → literal → `§`-code runs →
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
        bindings: &GuiBindings,
        sink: &mut impl TextureSink,
    ) -> usize {
        let Some(font_name) = w.font() else {
            return 0;
        };
        let resolved: String = if !w.name().is_empty() && bindings.texts.contains_key(w.name()) {
            bindings.texts[w.name()].clone()
        } else if let Some(ov) = text_override(window, w.name(), state, &ui.loc) {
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
        // Expand `$VAR$` / `[Scripted.Command]` against the live view state.
        let resolved = expand_loc(&resolved, &ui.loc, state);
        if resolved.is_empty() {
            return 0;
        }
        // `text_color_code = g` tints the whole box: wrap the expanded text in
        // that `§` run so any inner code still overrides locally.
        let resolved = match w.text_color_code() {
            Some(code) => format!("§{code}{resolved}§!"),
            None => resolved,
        };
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
            w.truncate(),
            w.multiline(),
            scissor,
        )
    }

    /// Render a button's `buttonText` (or `bindings.texts` override) centered
    /// horizontally & vertically in `(pos.0, pos.1, size.0, size.1)`.
    #[allow(clippy::too_many_arguments)]
    fn push_button_text(
        &mut self,
        ui: &Ui,
        window: &str,
        w: &Widget,
        custom_text: Option<&str>,
        pos: (f32, f32),
        size: (f32, f32),
        scissor: Option<[u32; 4]>,
        state: &UiViewState,
        sink: &mut impl TextureSink,
    ) -> usize {
        let Some(font_name) = w
            .button_font()
            .or_else(|| w.font())
            .or_else(|| custom_text.map(|_| "hoi_18mbs"))
        else {
            return 0;
        };
        let resolved: String = if let Some(ov) = custom_text {
            ov.to_string()
        } else if let Some(ov) = text_override(window, w.name(), state, &ui.loc) {
            ov
        } else if let Some(button_text_key) = w.button_text() {
            ui.loc
                .get(button_text_key)
                .map(str::to_string)
                .unwrap_or_else(|| button_text_key.to_string())
        } else {
            return 0;
        };
        if resolved.is_empty() {
            return 0;
        }
        let resolved = expand_loc(&resolved, &ui.loc, state);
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
        ellipsis: bool,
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
        let advance_of = |ch: char, si: usize| -> f32 {
            if si != usize::MAX {
                font.sources
                    .get(si)
                    .and_then(|src| src.glyph(ch as u32))
                    .map(|g| g.xadvance as f32)
                    .unwrap_or(space_adv)
            } else {
                space_adv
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

        // `truncate = yes`: clip each overlong line and append `…` (or `.`
        // when the font has no ellipsis glyph) so the cut is legible.
        if ellipsis {
            let ell_char = if lookup_glyph(font, '…').is_some() { '…' } else { '.' };
            let ell_adv = lookup_glyph(font, ell_char)
                .map(|(_, g)| g.xadvance as f32)
                .unwrap_or(0.0);
            for line in lines.iter_mut() {
                let advances: Vec<f32> =
                    line.iter().map(|(c, _, si)| advance_of(*c, *si)).collect();
                let cut = ellipsis_cut(&advances, max_w, ell_adv);
                if cut >= line.len() {
                    continue;
                }
                let last_color = line
                    .get(cut.saturating_sub(1))
                    .map(|(_, col, _)| *col)
                    .unwrap_or(base);
                line.truncate(cut);
                if let Some((si, _)) = lookup_glyph(font, ell_char) {
                    line.push((ell_char, last_color, si));
                }
            }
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
    /// (`containerWindowType` / `windowType` with no sprite quads and no explicit
    /// `click_id`) so root layout containers like `topbar` never block map clicks.
    pub fn widget_at(&self, x: f32, y: f32) -> Option<&ScreenWidget> {
        self.widgets.iter().rev().find(|w| {
            if w.always_transparent {
                return false;
            }
            if w.quads.is_empty()
                && w.click_id.is_none()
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

    /// Topmost widget's hover tooltip `(title, body_lines)` at `(x, y)`, if any.
    pub fn hovered_tooltip(&self, x: f32, y: f32) -> Option<&(String, Vec<String>)> {
        self.widgets.iter().rev().find_map(|w| {
            if point_in_rect(x, y, w.rect) {
                w.tooltip.as_ref()
            } else {
                None
            }
        })
    }
}

/// Process-wide monotonic clock used for `frameAnimatedSpriteType` playback.
/// The epoch is initialised on first use so every `Screen` shares one timeline.
fn animation_clock_secs() -> f32 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// 0-based animation frame of `def` at `time` seconds, honouring
/// `animation_rate_fps` / `animation_time`, `looping` and `pause_on_loop`.
///
/// `play_on_show` (149 shipped uses) is not honoured yet: the retained screen
/// model has no per-widget "first shown" timestamp, so playback starts on the
/// shared process clock (`animation_clock_secs`). `pause_on_loop` is.
fn animation_frame(def: &SpriteDef, frames: u32, time: f32) -> u32 {
    if frames <= 1 || !time.is_finite() || time <= 0.0 {
        return 0;
    }
    let per = def.frame_duration().max(1e-4);
    let pause = if def.looping() { def.pause_on_loop().max(0.0) } else { 0.0 };
    let cycle = per * frames as f32 + pause;
    if def.looping() {
        let t = time % cycle.max(per);
        if t >= per * frames as f32 {
            // parked on the last frame during the pause
            frames - 1
        } else {
            (t / per) as u32 % frames
        }
    } else {
        ((time / per) as u32).min(frames - 1)
    }
}

#[inline]
fn resolve_white_1x1(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite("__white_1x1__".to_string());
    if let Some((id, _, _)) = sink.get(&key) {
        return id;
    }
    let rgba = Rgba {
        width: 1,
        height: 1,
        data: vec![255, 255, 255, 255],
    };
    sink.upload(key, &rgba).0
}

#[inline]
fn rect_intersects_scissor(rect: (f32, f32, f32, f32), scissor: [u32; 4]) -> bool {
    let [sx, sy, sw, sh] = scissor;
    if sw == 0 || sh == 0 {
        return false;
    }
    let (rx, ry, rw, rh) = rect;
    let sx0 = sx as f32;
    let sy0 = sy as f32;
    let sx1 = sx.saturating_add(sw) as f32;
    let sy1 = sy.saturating_add(sh) as f32;
    let rx1 = rx + rw.max(1.0);
    let ry1 = ry + rh.max(1.0);
    rx1 > sx0 && rx < sx1 && ry1 > sy0 && ry < sy1
}

/// Resolve a `.gui` entry template's effective `(width, height)` inside a container.
fn resolve_template_dims(
    ui: &Ui,
    tmpl: &Widget,
    container_size: (f32, f32),
    fallback: (f32, f32),
) -> (f32, f32) {
    let (sw, sh) = tmpl.size_raw((container_size.0 as i32, container_size.1 as i32));
    let scale = tmpl.scale();
    let bg_decl = tmpl
        .sprite()
        .or_else(|| {
            tmpl.children
                .iter()
                .find(|c| c.kind.is_background())
                .and_then(|c| c.sprite())
        })
        .and_then(|s| ui.gfx.sprites.get(s))
        .and_then(|d| d.declared_size());
    let w = if tmpl.has_size_x() {
        sw as f32 * scale
    } else if let Some((bw, _)) = bg_decl {
        bw * scale
    } else {
        fallback.0
    };
    let h = if tmpl.has_size_y() {
        sh as f32 * scale
    } else if let Some((_, bh)) = bg_decl {
        bh * scale
    } else {
        fallback.1
    };
    (w.max(0.0), h.max(0.0))
}

#[inline]
fn point_in_rect(x: f32, y: f32, rect: (f32, f32, f32, f32)) -> bool {
    let (wx, wy, ww, wh) = rect;
    ww > 0.0 && wh > 0.0 && x >= wx && y >= wy && x < wx + ww && y < wy + wh
}

/// Number of leading glyphs of `advances` that fit in `max_w` while leaving
/// room for an ellipsis glyph of width `ell_adv`. Returns `advances.len()`
/// when the whole line fits.
fn ellipsis_cut(advances: &[f32], max_w: f32, ell_adv: f32) -> usize {
    let mut acc = 0.0f32;
    for (i, &adv) in advances.iter().enumerate() {
        if acc + adv + ell_adv > max_w {
            return i;
        }
        acc += adv;
    }
    advances.len()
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

/// Resolve a `.gui` tooltip loc key into `(title, body_lines)` against the live
/// view state. Multi-line tooltips split on `\n`; the first non-empty line is
/// the title and the rest are body lines (empty lines dropped).
fn resolve_tooltip(loc: &LocDb, key: &str, state: &UiViewState) -> (String, Vec<String>) {
    let base = loc
        .get(key)
        .map(str::to_string)
        .unwrap_or_else(|| key.to_string());
    let expanded = expand_loc(&base, loc, state);
    let mut lines = expanded
        .split('\n')
        .map(|l| l.trim_end_matches('\r').to_string())
        .filter(|l| !l.is_empty());
    let title = lines.next().unwrap_or_default();
    (title, lines.collect())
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
                click_id: None,
                tooltip: None,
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
            false,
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
                    click_id: None,
                    tooltip: None,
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
                    click_id: None,
                    tooltip: None,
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
                    click_id: None,
                    tooltip: None,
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

    /// Build a minimal self-contained [`Ui`] in a temporary directory with real
    /// `.gui`, `.gfx`, BMFont, 1x1 TGA sprites, and flag textures (no `HOI4_DIR` needed).
    fn make_test_ui(tag: &str, gui_src: &str) -> (PathBuf, Ui) {
        let root = std::env::temp_dir().join(format!(
            "cw_gui_tpl_engine_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let iface = root.join("interface");
        let gfx_dir = root.join("gfx").join("interface");
        let flags_dir = root.join("gfx").join("flags");
        let font_dir = root.join("gfx").join("fonts");
        std::fs::create_dir_all(&iface).unwrap();
        std::fs::create_dir_all(&gfx_dir).unwrap();
        std::fs::create_dir_all(&flags_dir).unwrap();
        std::fs::create_dir_all(&font_dir).unwrap();

        // 4x2 uncompressed 32-bit TGA helper (non-zero width/height for frames & progress bars)
        fn write_tga(path: &Path, w: u16, h: u16, rgba: [u8; 4]) {
            let mut buf = vec![
                0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                (w & 0xff) as u8, (w >> 8) as u8,
                (h & 0xff) as u8, (h >> 8) as u8,
                32, 0x20,
            ];
            for _ in 0..(w as usize * h as usize) {
                buf.extend_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
            }
            std::fs::write(path, buf).unwrap();
        }

        write_tga(&gfx_dir.join("spr_a.tga"), 40, 20, [255, 0, 0, 255]);
        write_tga(&gfx_dir.join("spr_b.tga"), 80, 20, [0, 255, 0, 255]);
        write_tga(&gfx_dir.join("pbar_bg.tga"), 100, 10, [40, 40, 40, 255]);
        write_tga(&gfx_dir.join("pbar_fill.tga"), 100, 10, [0, 200, 0, 255]);
        write_tga(&gfx_dir.join("shield_ov.tga"), 32, 20, [255, 255, 255, 0]);
        write_tga(&gfx_dir.join("shield_mask.tga"), 32, 20, [255, 255, 255, 255]);
        write_tga(&flags_dir.join("GER_fascism.tga"), 32, 20, [200, 20, 20, 255]);
        write_tga(&flags_dir.join("FRA_democratic.tga"), 32, 20, [20, 20, 200, 255]);

        let mut fnt = String::from(
            "info face=\"test_font\" size=12\ncommon lineHeight=14 base=11\npage id=0 file=\"test_font.tga\"\nchars count=95\n",
        );
        for ch in 32u32..127u32 {
            let w = if ch == 32 { 0 } else { 6 };
            let h = if ch == 32 { 0 } else { 10 };
            let _ = writeln!(
                &mut fnt,
                "char id={ch} x=0 y=0 width={w} height={h} xoffset=0 yoffset=0 xadvance=6 page=0"
            );
        }
        std::fs::write(font_dir.join("test_font.fnt"), fnt).unwrap();
        write_tga(&font_dir.join("test_font.tga"), 8, 8, [255, 255, 255, 255]);

        let gfx_src = r#"
            bitmapfonts = {
                bitmapfont = {
                    name = "test_font"
                    path = "gfx/fonts/test_font"
                    color = 0xffffffff
                }
            }
            spriteTypes = {
                corneredTileSpriteType = {
                    name = "GFX_tiled_bg"
                    textureFile = "gfx/interface/spr_a.tga"
                    borderSize = { x = 4 y = 4 }
                    size = { x = 40 y = 20 }
                    tilingCenter = yes
                }
                spriteType = {
                    name = "GFX_spr_a"
                    texturefile = "gfx/interface/spr_a.tga"
                }
                spriteType = {
                    name = "GFX_spr_b"
                    texturefile = "gfx/interface/spr_b.tga"
                    noOfFrames = 4
                }
                frameAnimatedSpriteType = {
                    name = "GFX_anim"
                    texturefile = "gfx/interface/spr_b.tga"
                    noOfFrames = 4
                    animation_rate_fps = 2
                    looping = yes
                }
                progressbartype = {
                    name = "GFX_test_pbar"
                    textureFile1 = "gfx/interface/pbar_fill.tga"
                    textureFile2 = "gfx/interface/pbar_bg.tga"
                    size = { x = 100 y = 10 }
                    horizontal = yes
                }
                maskedShieldType = {
                    name = "GFX_test_flag"
                    textureFile1 = "gfx/interface/shield_ov.tga"
                    textureFile2 = "gfx/interface/shield_mask.tga"
                }
            }
        "#;
        std::fs::write(iface.join("test.gfx"), gfx_src).unwrap();
        std::fs::write(iface.join("test.gui"), gui_src).unwrap();

        let ui = Ui::load(&root).expect("Ui::load");
        (root, ui)
    }

    #[test]
    fn bindings_overrides_and_clickable_background() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "host_win"
                    position = { x = 0 y = 0 }
                    size = { width = 400 height = 200 }

                    background = {
                        name = "entry_bg"
                        quadTextureSprite = "GFX_tiled_bg"
                    }
                    iconType = {
                        name = "hidden_by_default"
                        position = { x = 10 y = 10 }
                        spriteType = "GFX_spr_a"
                        hide = yes
                    }
                    iconType = {
                        name = "to_hide"
                        position = { x = 60 y = 10 }
                        spriteType = "GFX_spr_a"
                    }
                    iconType = {
                        name = "swapped_icon"
                        position = { x = 120 y = 10 }
                        spriteType = "GFX_spr_a"
                    }
                    iconType = {
                        name = "flag_icon"
                        position = { x = 160 y = 10 }
                        spriteType = "GFX_test_flag"
                    }
                    iconType = {
                        name = "pbar"
                        position = { x = 10 y = 50 }
                        spriteType = "GFX_test_pbar"
                    }
                    instantTextBoxType = {
                        name = "label"
                        position = { x = 10 y = 80 }
                        font = "test_font"
                        text = "ORIG"
                        maxWidth = 200
                        maxHeight = 20
                    }
                    buttonType = {
                        name = "act_btn"
                        position = { x = 10 y = 110 }
                        spriteType = "GFX_spr_a"
                        buttonText = "BTN"
                        buttonFont = "test_font"
                    }
                }
            }
        "#;
        let (root, ui) = make_test_ui("overrides", gui_src);
        let mut sink = DummySink::new();
        let state = UiViewState::default();

        let mut b = GuiBindings::default();
        b.shown.insert("hidden_by_default".into());
        b.hidden.insert("to_hide".into());
        b.sprites.insert("swapped_icon".into(), "GFX_spr_b".into());
        b.frames.insert("swapped_icon".into(), 2);
        b.flags
            .insert("flag_icon".into(), ("FRA".into(), "democratic".into()));
        b.fills.insert("pbar".into(), 0.75);
        b.texts.insert("label".into(), "LIVE TEXT".into());
        b.texts.insert("act_btn".into(), "GO!".into());
        b.click_ids.insert("entry_bg".into(), "event_opt:0:2".into());
        b.tooltips.insert(
            "swapped_icon".into(),
            ("Focus".into(), vec!["Grants +50 PP".into()]),
        );

        let screen = Screen::load_with_bindings(
            &ui,
            "host_win",
            (0.0, 0.0, 400.0, 200.0),
            &state,
            &b,
            &mut sink,
        )
        .expect("load_with_bindings");

        // `shown` forced hidden_by_default visible; `hidden` skipped to_hide.
        assert!(screen.widgets.iter().any(|w| w.name == "hidden_by_default"));
        assert!(!screen.widgets.iter().any(|w| w.name == "to_hide"));

        // Clickable `background` widget becomes `is_button = true` with `action_key()`.
        let bg_idx = screen
            .widgets
            .iter()
            .position(|w| w.name == "entry_bg")
            .expect("entry_bg");
        assert!(screen.widgets[bg_idx].is_button);
        assert_eq!(screen.widgets[bg_idx].action_key(), "event_opt:0:2");
        assert_eq!(screen.button_at(350.0, 180.0), Some(bg_idx));

        // Sprite + frame override on `swapped_icon` (4-frame strip, frame 2 -> u: 0.5..0.75).
        let sw = screen
            .widgets
            .iter()
            .find(|w| w.name == "swapped_icon")
            .unwrap();
        assert_eq!(sw.frames, 4);
        assert_eq!(sw.frame, 2);
        assert_eq!(screen.quads[sw.quads[0]].uv, (0.5, 0.0, 0.75, 1.0));

        // Per-widget flag override uploaded FRA_democratic instead of default GER_fascism.
        assert!(sink
            .map
            .contains_key(&TexKey::Flag("GFX_test_flag".into(), "FRA_democratic".into())));

        // ProgressBar fill override = 0.75 of 100px width = 75px.
        let pb = screen.widgets.iter().find(|w| w.name == "pbar").unwrap();
        assert_eq!(pb.quads.len(), 2);
        assert_eq!(screen.quads[pb.quads[1]].size.0, 75.0);

        // Both textbox ("LIVE TEXT" = 8 non-space glyphs) and buttonText ("GO!" = 3 glyphs).
        assert_eq!(screen.text_quads, 8 + 3);

        // Tooltip hit-testing via `hovered_tooltip`.
        let tip = screen.hovered_tooltip(125.0, 15.0).expect("tooltip");
        assert_eq!(tip.0, "Focus");
        assert_eq!(tip.1, vec!["Grants +50 PP"]);
        assert!(screen.hovered_tooltip(350.0, 180.0).is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gridbox_height_one_template_fallback_and_multicolumn() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "grid_host"
                    position = { x = 0 y = 0 }
                    size = { width = 600 height = 400 }
                    clipping = yes

                    gridBoxType = {
                        name = "prod_grid"
                        position = { x = 10 y = 10 }
                        size = { width = 508 height = 300 }
                        slotsize = { width = 508 height = 1 }
                        max_slots_horizontal = 1
                        add_horizontal = no
                    }

                    gridBoxType = {
                        name = "ideas_grid"
                        position = { x = 10 y = 200 }
                        size = { width = 100 height = 1 }
                        slotsize = { width = 100 height = 40 }
                        max_slots_horizontal = 2
                        add_horizontal = yes
                    }
                }
                containerWindowType = {
                    name = "cat_hdr"
                    position = { x = 0 y = 0 }
                    size = { width = 508 height = 30 }
                    background = { name = "bg" spriteType = "GFX_tiled_bg" }
                }
                containerWindowType = {
                    name = "line_row"
                    position = { x = 0 y = 0 }
                    size = { width = 508 height = 52 }
                    background = { name = "bg" spriteType = "GFX_tiled_bg" }
                }
                containerWindowType = {
                    name = "idea_card"
                    position = { x = 0 y = 0 }
                    size = { width = 100 height = 40 }
                    background = { name = "bg" spriteType = "GFX_tiled_bg" }
                }
            }
        "#;
        let (root, ui) = make_test_ui("gridbox", gui_src);
        let mut sink = DummySink::new();
        let state = UiViewState::default();

        let mk_entry = |tpl: &str, cid: &str| {
            let mut b = GuiBindings::default();
            b.click_ids.insert("bg".into(), cid.into());
            GridEntrySpec {
                template: tpl.into(),
                pos_override: None,
                bindings: b,
            }
        };

        let mut b = GuiBindings::default();
        b.grid_items.insert(
            "prod_grid".into(),
            vec![
                mk_entry("cat_hdr", "hdr:0"),
                mk_entry("line_row", "row:0"),
                mk_entry("line_row", "row:1"),
            ],
        );
        b.grid_items.insert(
            "ideas_grid".into(),
            vec![
                mk_entry("idea_card", "idea:0"),
                mk_entry("idea_card", "idea:1"),
                mk_entry("idea_card", "idea:2"),
            ],
        );

        let screen = Screen::load_with_bindings(
            &ui,
            "grid_host",
            (0.0, 0.0, 600.0, 400.0),
            &state,
            &b,
            &mut sink,
        )
        .expect("load_with_bindings");

        // `prod_grid` has `slotsize.height = 1` + `add_horizontal = no`: MUST use each
        // template's own resolved height (30, 52, 52) starting at y=10 -> y=10, y=40, y=92!
        let hdr = screen.widgets.iter().find(|w| w.action_key() == "hdr:0").unwrap();
        let r0 = screen.widgets.iter().find(|w| w.action_key() == "row:0").unwrap();
        let r1 = screen.widgets.iter().find(|w| w.action_key() == "row:1").unwrap();
        assert_eq!(hdr.rect, (10.0, 10.0, 508.0, 30.0));
        assert_eq!(r0.rect, (10.0, 40.0, 508.0, 52.0));
        assert_eq!(r1.rect, (10.0, 92.0, 508.0, 52.0));

        // `ideas_grid` has `size = { width=100 height=1 }` (grow-to-fit) with 2 cols x 100px:
        // all 3 cards must render unculled at (10,200), (110,200), (10,240).
        let i0 = screen.widgets.iter().find(|w| w.action_key() == "idea:0").unwrap();
        let i1 = screen.widgets.iter().find(|w| w.action_key() == "idea:1").unwrap();
        let i2 = screen.widgets.iter().find(|w| w.action_key() == "idea:2").unwrap();
        assert_eq!(i0.rect, (10.0, 200.0, 100.0, 40.0));
        assert_eq!(i1.rect, (110.0, 200.0, 100.0, 40.0));
        assert_eq!(i2.rect, (10.0, 240.0, 100.0, 40.0));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overlapping_box_and_smooth_listbox_scroll_culling() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "list_host"
                    position = { x = 0 y = 0 }
                    size = { width = 500 height = 300 }

                    overlappingElementsBoxType = {
                        name = "overlap_tight"
                        position = { x = 10 y = 10 }
                        size = { width = 100 height = 30 }
                        spacing = 2
                    }

                    smoothListboxType = {
                        name = "scroll_list"
                        position = { x = 10 y = 60 }
                        size = { width = 200 height = 100 }
                        spacing = 5
                    }
                }
                containerWindowType = {
                    name = "chip_tpl"
                    position = { x = 0 y = 0 }
                    size = { width = 40 height = 30 }
                    background = { name = "bg" spriteType = "GFX_tiled_bg" }
                }
                containerWindowType = {
                    name = "list_row"
                    position = { x = 0 y = 0 }
                    size = { width = 200 height = 40 }
                    background = { name = "bg" spriteType = "GFX_tiled_bg" }
                }
            }
        "#;
        let (root, ui) = make_test_ui("overlap_list", gui_src);
        let mut sink = DummySink::new();
        let state = UiViewState::default();

        let mk = |tpl: &str, cid: &str| {
            let mut b = GuiBindings::default();
            b.click_ids.insert("bg".into(), cid.into());
            GridEntrySpec {
                template: tpl.into(),
                pos_override: None,
                bindings: b,
            }
        };

        // 4 chips of 40px each = 160px > 100px container -> compressed step = (100 - 40) / 3 = 20px!
        let mut b = GuiBindings::default();
        b.grid_items.insert(
            "overlap_tight".into(),
            vec![
                mk("chip_tpl", "c0"),
                mk("chip_tpl", "c1"),
                mk("chip_tpl", "c2"),
                mk("chip_tpl", "c3"),
            ],
        );
        // 6 list rows of 40px + 5px spacing (stride 45px) inside 100px box at y=60, scrolled by y=50:
        // y positions: 10(culled, bot=50<60), 55(vis), 100(vis), 145(vis), 190(culled, top=190>=160), 235(culled)
        b.scroll_offsets.insert("scroll_list".into(), (0.0, 50.0));
        b.grid_items.insert(
            "scroll_list".into(),
            (0..6).map(|i| mk("list_row", &format!("r{i}"))).collect(),
        );

        let screen = Screen::load_with_bindings(
            &ui,
            "list_host",
            (0.0, 0.0, 500.0, 300.0),
            &state,
            &b,
            &mut sink,
        )
        .expect("load_with_bindings");

        let chip_xs: Vec<f32> = (0..4)
            .map(|i| {
                let k = format!("c{i}");
                screen.widgets.iter().find(|w| w.action_key() == k).unwrap().rect.0
            })
            .collect();
        assert_eq!(chip_xs, vec![10.0, 30.0, 50.0, 70.0]);

        let vis_rows: Vec<&str> = screen
            .widgets
            .iter()
            .filter(|w| w.action_key().starts_with('r'))
            .map(|w| w.action_key())
            .collect();
        assert_eq!(vis_rows, vec!["r1", "r2", "r3"]);
        // Every visible list row quad carries the container scissor [10, 60, 200, 100].
        let r1 = screen.widgets.iter().find(|w| w.action_key() == "r1").unwrap();
        assert_eq!(r1.rect.1, 55.0);
        assert_eq!(screen.quads[r1.quads[0]].scissor, Some([10, 60, 200, 100]));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pos_override_graph_pre_lines_and_stamp_template() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "graph_host"
                    position = { x = 0 y = 0 }
                    size = { width = 400 height = 300 }

                    containerWindowType = {
                        name = "tree_canvas"
                        position = { x = 20 y = 20 }
                        size = { width = 300 height = 200 }
                        clipping = yes
                    }
                }
                containerWindowType = {
                    name = "focus_node_tpl"
                    position = { x = 0 y = 0 }
                    size = { width = 80 height = 40 }
                    background = { name = "bg" spriteType = "GFX_tiled_bg" }
                }
            }
        "#;
        let (root, ui) = make_test_ui("graph_stamp", gui_src);
        let mut sink = DummySink::new();
        let state = UiViewState::default();

        let mk_node = |cid: &str, pos: (f32, f32)| {
            let mut nb = GuiBindings::default();
            nb.click_ids.insert("bg".into(), cid.into());
            GridEntrySpec {
                template: "focus_node_tpl".into(),
                pos_override: Some(pos),
                bindings: nb,
            }
        };

        let mut b = GuiBindings::default();
        b.scroll_offsets.insert("tree_canvas".into(), (10.0, 5.0));
        b.pre_lines.insert(
            "tree_canvas".into(),
            vec![
                ConnectorLine {
                    x0: 40.0,
                    y0: 40.0,
                    x1: 140.0,
                    y1: 40.0,
                    thickness: 2.0,
                    color: [1.0, 0.8, 0.2, 1.0],
                    dashed: false,
                },
                ConnectorLine {
                    x0: 40.0,
                    y0: 40.0,
                    x1: 40.0,
                    y1: 120.0,
                    thickness: 2.0,
                    color: [0.5, 0.5, 0.5, 1.0],
                    dashed: true,
                },
            ],
        );
        b.grid_items.insert(
            "tree_canvas".into(),
            vec![
                mk_node("n_vis", (50.0, 30.0)),
                mk_node("n_offscreen", (500.0, 30.0)),
            ],
        );

        let mut screen = Screen::load_with_bindings(
            &ui,
            "graph_host",
            (0.0, 0.0, 400.0, 300.0),
            &state,
            &b,
            &mut sink,
        )
        .expect("load_with_bindings");

        // Off-screen node was culled; visible node placed at (20+50-10, 20+30-5) = (60, 45).
        assert!(!screen.widgets.iter().any(|w| w.action_key() == "n_offscreen"));
        let n_vis = screen.widgets.iter().find(|w| w.action_key() == "n_vis").unwrap();
        assert_eq!(n_vis.rect, (60.0, 45.0, 80.0, 40.0));
        // Connector lines were emitted BEFORE node quads, clipped to [20, 20, 300, 200].
        let node_first_q = n_vis.quads[0];
        assert!(node_first_q >= 2);
        assert_eq!(screen.quads[0].scissor, Some([20, 20, 300, 200]));

        // `Screen::stamp_template` stamps directly at `parent_rect` with scissor & bindings.
        let mut sb = GuiBindings::default();
        sb.click_ids.insert("bg".into(), "stamped:1".into());
        screen.stamp_template(
            &ui,
            "focus_node_tpl",
            (250.0, 240.0, 80.0, 40.0),
            Some([200, 200, 200, 100]),
            &state,
            &sb,
            &mut sink,
        );
        let st = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "stamped:1")
            .expect("stamped");
        assert!(st.is_button);
        assert_eq!(st.rect, (250.0, 240.0, 80.0, 40.0));
        assert_eq!(screen.quads[st.quads[0]].scissor, Some([200, 200, 200, 100]));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn line_chart_emits_grid_and_step_segments() {
        let mut screen = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: false,
        };
        let mut sink = DummySink::new();
        let mut wq = Vec::new();
        screen.push_line_chart(
            (10.0, 20.0),
            (100.0, 40.0),
            &[0.0, 1.0, 0.5],
            [1.0, 1.0, 0.0, 1.0],
            None,
            &mut sink,
            &mut wq,
        );
        // 5 grid lines + (2 segments × (horizontal + vertical)) = 9 quads.
        assert_eq!(wq.len(), 9);
        assert_eq!(screen.quads.len(), 9);
        // All quads stay inside the widget rect.
        for q in &screen.quads {
            assert!(q.pos.0 >= 10.0 && q.pos.0 <= 110.0);
            assert!(q.pos.1 >= 20.0 && q.pos.1 <= 60.0);
        }
        // A single value draws only the grid.
        let mut wq2 = Vec::new();
        screen.push_line_chart((0.0, 0.0), (50.0, 20.0), &[1.0], [1.0; 4], None, &mut sink, &mut wq2);
        assert_eq!(wq2.len(), 5);
    }

    #[test]
    fn ellipsis_cut_leaves_room_for_the_ellipsis() {
        let adv = [8.0f32; 5];
        assert_eq!(ellipsis_cut(&adv, 100.0, 8.0), 5); // whole line fits
        assert_eq!(ellipsis_cut(&adv, 25.0, 8.0), 2); // 2 glyphs + … = 24px
        assert_eq!(ellipsis_cut(&adv, 8.0, 8.0), 0); // no room at all
        assert_eq!(ellipsis_cut(&[], 10.0, 8.0), 0);
    }

    #[test]
    fn frame_animated_sprite_advances_with_time() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "anim_host"
                    position = { x = 0 y = 0 }
                    size = { width = 100 height = 100 }
                    iconType = {
                        name = "anim_icon"
                        position = { x = 0 y = 0 }
                        spriteType = "GFX_anim"
                    }
                }
            }
        "#;
        let (root, ui) = make_test_ui("anim", gui_src);
        let state = UiViewState::default();
        let bindings = GuiBindings::default();
        let frame_at = |t: f32| {
            let mut sink = DummySink::new();
            let s = Screen::load_with_bindings_at(
                &ui,
                "anim_host",
                (0.0, 0.0, 100.0, 100.0),
                &state,
                &bindings,
                t,
                &mut sink,
            )
            .expect("load");
            s.widgets
                .iter()
                .find(|w| w.name == "anim_icon")
                .expect("anim_icon")
                .frame
        };
        // 4 frames at 2 fps = 0.5 s per frame, looping every 2 s.
        assert_eq!(frame_at(0.0), 0);
        assert_eq!(frame_at(0.5), 1);
        assert_eq!(frame_at(1.0), 2);
        assert_eq!(frame_at(1.5), 3);
        assert_eq!(frame_at(2.5), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scrollbar_slider_follows_scroll_offset() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "sb_host"
                    position = { x = 0 y = 0 }
                    size = { width = 200 height = 100 }
                    scrollbarType = {
                        name = "sb"
                        position = { x = 10 y = 10 }
                        size = { x = 100 y = 20 }
                        horizontal = 1
                        minValue = 0
                        maxValue = 1
                        startValue = 0
                        sliderSize = { x = 10 y = 10 }
                        slider = "thumb"
                        track = "trk"
                        guiButtonType = {
                            name = "trk"
                            position = { x = 0 y = 0 }
                            size = { x = 100 y = 20 }
                            spriteType = "GFX_spr_a"
                        }
                        guiButtonType = {
                            name = "thumb"
                            position = { x = 0 y = 0 }
                            size = { x = 10 y = 10 }
                            spriteType = "GFX_spr_a"
                        }
                    }
                }
            }
        "#;
        let (root, ui) = make_test_ui("scrollbar", gui_src);
        let state = UiViewState::default();
        let thumb_x = |offset: f32| {
            let mut sink = DummySink::new();
            let mut b = GuiBindings::default();
            b.scroll_offsets.insert("sb".into(), (offset, 0.0));
            let s = Screen::load_with_bindings(
                &ui,
                "sb_host",
                (0.0, 0.0, 200.0, 100.0),
                &state,
                &b,
                &mut sink,
            )
            .expect("load");
            s.widgets
                .iter()
                .find(|w| w.name == "thumb")
                .expect("thumb")
                .rect
                .0
        };
        assert_eq!(thumb_x(0.0), 10.0);
        assert_eq!(thumb_x(0.5), 55.0);
        assert_eq!(thumb_x(1.0), 100.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gui_tooltip_and_dynamic_text_expand_from_view_state() {
        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "loc_host"
                    position = { x = 0 y = 0 }
                    size = { width = 300 height = 100 }
                    iconType = {
                        name = "tip_icon"
                        position = { x = 10 y = 10 }
                        size = { width = 40 height = 20 }
                        spriteType = "GFX_spr_a"
                        pdx_tooltip = "MY_TIP"
                    }
                    iconType = {
                        name = "invisible_icon"
                        position = { x = 60 y = 10 }
                        size = { width = 40 height = 20 }
                        spriteType = "GFX_spr_a"
                        dontrender = yes
                    }
                    instantTextBoxType = {
                        name = "single"
                        position = { x = 10 y = 70 }
                        size = { width = 60 height = 40 }
                        font = "test_font"
                        text = "AAAA BBBB CCCC DDDD EEEE"
                        maxWidth = 60
                        maxHeight = 40
                        multiline = no
                    }
                    instantTextBoxType = {
                        name = "greet"
                        position = { x = 10 y = 50 }
                        size = { width = 200 height = 20 }
                        font = "test_font"
                        text = "GREETING"
                        maxWidth = 200
                        maxHeight = 20
                    }
                }
            }
        "#;
        let (root, mut ui) = make_test_ui("loctip", gui_src);
        ui.loc
            .entries
            .insert("my_tip".into(), "Tip for [Root.GetName]".into());
        ui.loc
            .entries
            .insert("greeting".into(), "Hi [Root.GetName] on $DATE$".into());
        let mut sink = DummySink::new();
        let state = UiViewState {
            country_name: "Germany".into(),
            date_text: "1936.01.01".into(),
            ..Default::default()
        };
        let screen = Screen::load_with_bindings(
            &ui,
            "loc_host",
            (0.0, 0.0, 300.0, 100.0),
            &state,
            &GuiBindings::default(),
            &mut sink,
        )
        .expect("load");
        let tip = screen.hovered_tooltip(20.0, 15.0).expect("tooltip");
        assert_eq!(tip.0, "Tip for Germany");
        assert!(screen.text_quads > 0, "dynamic text must emit glyph quads");
        // `dontrender = yes` widget is laid out but not emitted.
        assert!(!screen.widgets.iter().any(|w| w.name == "invisible_icon"));
        // `multiline = no`: every glyph of the long text stays on one line.
        // Text quads are not recorded in `widget.quads`, so look at the quads
        // in the text's own region (the only widget below y = 70).
        let ys: std::collections::BTreeSet<u32> = screen
            .quads
            .iter()
            .filter(|q| q.pos.1 >= 70.0)
            .map(|q| q.pos.1 as u32)
            .collect();
        assert_eq!(ys.len(), 1, "multiline=no must not wrap (ys={ys:?})");
        let _ = std::fs::remove_dir_all(&root);
    }
}
