#![allow(dead_code)]
//! Reusable Clausewitz UI widget primitives for Milestone 1 panels:
//! - [`ScrollState`]: vertical scroll offset clamping & proportional thumb geometry.
//! - [`GridLayout`]: `gridBoxType` slot positioning (`CGridBoxType`, `sub_1026b3c80`)
//!   with O(1) row-range viewport culling.
//! - [`DynamicListBuilder`]: pushes styled clickable rows (9-slice/sprite background,
//!   hover/selected highlights, optional icon, `§`-colored label & right-aligned value,
//!   inline action buttons) and scrollbars directly into `Screen` buffers respecting
//!   `scissor` and [`TextureSink`].
//! - [`TooltipContent`] + [`build_tooltip_screen`]: wrapped BMFont hover tooltips with
//!   automatic edge flipping/clamping and Clausewitz 9-slice backgrounds.

use crate::screens::{
    LoadedFont, Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui,
};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::fonts::{MergedFont, Palette};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef, SpriteKind, Widget};
use std::path::Path;

/// Minimum scrollbar thumb height in pixels so very long lists remain grabbable.
const MIN_THUMB_H: f32 = 16.0;

/// Maximum wrapped text width inside a hover tooltip (excluding padding).
pub const TOOLTIP_MAX_TEXT_WIDTH: f32 = 360.0;
/// Inner padding on all four sides of a hover tooltip box.
pub const TOOLTIP_PADDING: f32 = 10.0;
/// Default cursor offset `(dx, dy)` for hover tooltips before edge flipping.
pub const TOOLTIP_CURSOR_OFFSET: (f32, f32) = (18.0, 18.0);
/// Vertical gap between tooltip title and body paragraphs when both are present.
const TOOLTIP_TITLE_GAP: f32 = 6.0;

/// Authentic HOI4 `hoi_18mbs` gold (`Y` / `H` in `interface/core.gfx`) used as
/// the default title tint when a tooltip title has no explicit `§` color codes.
const TOOLTIP_TITLE_GOLD: [f32; 4] = [238.0 / 255.0, 201.0 / 255.0, 35.0 / 255.0, 1.0];

/// Synthetic [`TexKey::Sprite`] key for a shared 1×1 opaque white texture used
/// for tinted solid fills, borders, highlights, and scrollbar tracks/thumbs.
const SOLID_WHITE_KEY: &str = "__cw_solid_white__";

/// Vertical scroll state for a scrollable container or `gridBoxType`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollState {
    pub offset_y: f32,
    pub content_h: f32,
    pub view_h: f32,
}

impl ScrollState {
    pub fn new(content_h: f32, view_h: f32) -> Self {
        let mut s = Self {
            offset_y: 0.0,
            content_h: content_h.max(0.0),
            view_h: view_h.max(0.0),
        };
        s.clamp();
        s
    }

    /// Maximum valid `offset_y` (`(content_h - view_h).max(0.0)`).
    #[inline]
    pub fn max_offset(&self) -> f32 {
        (self.content_h - self.view_h).max(0.0)
    }

    /// Returns `true` when content overflows the viewport vertically.
    #[inline]
    pub fn is_scrollable(&self) -> bool {
        self.content_h > self.view_h + 0.5
    }

    /// Clamp `offset_y` into `0.0..=self.max_offset()`.
    #[inline]
    pub fn clamp(&mut self) {
        self.offset_y = self.offset_y.clamp(0.0, self.max_offset());
    }

    /// Adjust `offset_y` by `delta_px` (positive scrolls down) and clamp.
    #[inline]
    pub fn scroll_by(&mut self, delta_px: f32) {
        if delta_px.is_finite() {
            self.offset_y = (self.offset_y + delta_px).clamp(0.0, self.max_offset());
        }
    }

    /// Update `content_h` and `view_h` and re-clamp `offset_y`.
    #[inline]
    pub fn set_bounds(&mut self, content_h: f32, view_h: f32) {
        self.content_h = content_h.max(0.0);
        self.view_h = view_h.max(0.0);
        self.clamp();
    }

    /// Compute the scrollbar thumb rectangle `(x, y, w, h)` inside `track = (tx, ty, tw, th)`.
    ///
    /// When not scrollable, the thumb fills the entire track.
    pub fn thumb_rect(&self, track: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        let (tx, ty, tw, th) = track;
        let tw = tw.max(0.0);
        let th = th.max(0.0);
        if !self.is_scrollable() || th <= 0.0 || self.content_h <= 0.0 {
            return (tx, ty, tw, th);
        }
        let ratio = (self.view_h / self.content_h).clamp(0.0, 1.0);
        let thumb_h = (th * ratio).clamp(MIN_THUMB_H.min(th), th);
        let max_off = self.max_offset();
        let progress = if max_off > 0.0 {
            (self.offset_y / max_off).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let thumb_y = ty + progress * (th - thumb_h);
        (tx, thumb_y, tw, thumb_h)
    }
}

/// Value/geometry model for a Clausewitz `scrollbarType`.
///
/// The `.gui` members map directly: `minValue`, `maxValue`, `startValue`,
/// `stepSize`, `horizontal`, `priority`, plus the `sliderSize` / `buttonsize`
/// of the thumb. This is a pure model (no drawing) so scrollbar behaviour can
/// be unit-tested without a GPU; [`DynamicListBuilder::push_scrollbar`] and the
/// `.gui` screen walk consume it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarGeom {
    pub min: f32,
    pub max: f32,
    pub value: f32,
    /// Snap increment for drag/wheel (`0` = continuous).
    pub step: f32,
    pub horizontal: bool,
    pub priority: i32,
    /// Thumb length along the track axis (from `sliderSize`, else 16px).
    pub thumb_len: f32,
}

impl ScrollbarGeom {
    pub fn new(min: f32, max: f32, value: f32) -> Self {
        let mut g = Self {
            min,
            max,
            value,
            step: 0.0,
            horizontal: false,
            priority: 0,
            thumb_len: 16.0,
        };
        g.clamp();
        g
    }

    /// Construct from a parsed `.gui` `scrollbarType` [`Widget`].
    pub fn from_widget(widget: &Widget, value: f32) -> Self {
        let slider = widget.slider_size();
        Self {
            min: widget.scroll_min_value(),
            max: widget.scroll_max_value(),
            value,
            step: widget.scroll_step_size().max(0.0),
            horizontal: widget.scroll_horizontal(),
            priority: widget.scroll_priority(),
            thumb_len: if slider.1 > 0.0 {
                if widget.scroll_horizontal() { slider.0 } else { slider.1 }
            } else if slider.0 > 0.0 {
                slider.0
            } else {
                16.0
            },
        }
    }

    #[inline]
    pub fn span(&self) -> f32 {
        (self.max - self.min).max(0.0)
    }

    /// Clamp into `min..=max` (swapped bounds tolerated) and snap to `step`.
    pub fn clamp(&mut self) {
        let (lo, hi) = if self.min <= self.max {
            (self.min, self.max)
        } else {
            (self.max, self.min)
        };
        let mut v = self.value.clamp(lo, hi);
        if self.step > 0.0 {
            let base = self.min;
            v = base + ((v - base) / self.step).round() * self.step;
            v = v.clamp(lo, hi);
        }
        self.value = v;
    }

    /// Normalized thumb position in `0..=1`.
    #[inline]
    pub fn normalized(&self) -> f32 {
        if self.span() <= 0.0 {
            0.0
        } else {
            ((self.value - self.min) / self.span()).clamp(0.0, 1.0)
        }
    }

    /// Set the value (clamped/snapped).
    pub fn set_value(&mut self, v: f32) {
        if v.is_finite() {
            self.value = v;
            self.clamp();
        }
    }

    /// Move by `delta` in value units (clamped/snapped).
    pub fn scroll_by(&mut self, delta: f32) {
        self.set_value(self.value + delta);
    }

    /// One wheel notch: `step` when declared, else 10% of the span.
    pub fn wheel_step(&self) -> f32 {
        if self.step > 0.0 {
            self.step
        } else {
            (self.span() * 0.1).max(1.0)
        }
    }

    /// One page (click in the track beside the thumb): a full viewport, i.e.
    /// the span minus the thumb's own fraction.
    pub fn page_step(&self) -> f32 {
        (self.span() * 0.9).max(self.wheel_step())
    }

    /// Thumb rectangle inside `track = (x, y, w, h)` along the scroll axis.
    pub fn thumb_rect(&self, track: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        let (tx, ty, tw, th) = track;
        if self.horizontal {
            let usable = (tw - self.thumb_len).max(0.0);
            (tx + self.normalized() * usable, ty, self.thumb_len.min(tw), th)
        } else {
            let usable = (th - self.thumb_len).max(0.0);
            (tx, ty + self.normalized() * usable, tw, self.thumb_len.min(th))
        }
    }

    /// The value represented by a click at `px` (along the track axis) inside
    /// `track`: the thumb centres on the click, clamped to the track.
    pub fn value_at(&self, track: (f32, f32, f32, f32), px: f32) -> f32 {
        let (tx, ty, tw, th) = track;
        let (origin, len) = if self.horizontal {
            (tx, tw)
        } else {
            (ty, th)
        };
        let usable = (len - self.thumb_len).max(1.0);
        let rel = (px - origin - self.thumb_len * 0.5).clamp(0.0, usable);
        self.min + (rel / usable) * self.span()
    }

    /// Click-in-track jump: if `px` is outside the thumb, page towards it
    /// (returns the new value); clicking the thumb itself is a no-op.
    pub fn click(&mut self, track: (f32, f32, f32, f32), px: f32) -> bool {
        let thumb = self.thumb_rect(track);
        let (t0, t1) = if self.horizontal {
            (thumb.0, thumb.0 + thumb.2)
        } else {
            (thumb.1, thumb.1 + thumb.3)
        };
        if px >= t0 && px <= t1 {
            return false;
        }
        let target = self.value_at(track, px);
        let dir = if target > self.value { 1.0 } else { -1.0 };
        let page = self.page_step();
        // Jump at least a page, but never past the click target.
        let next = if dir > 0.0 {
            (self.value + page).min(target.max(self.value + self.step.max(1e-3)))
        } else {
            (self.value - page).max(target.min(self.value - self.step.max(1e-3)))
        };
        self.set_value(next);
        true
    }

    /// Drag the thumb so its centre follows `px` along the track.
    pub fn drag_to(&mut self, track: (f32, f32, f32, f32), px: f32) {
        self.set_value(self.value_at(track, px));
    }
}


///
/// Slot layout calculator for Clausewitz `gridBoxType` containers.
/// Matches `CGridBoxType` (`sub_1026b3c80`, `sub_1026b3f30`):
/// when `add_horizontal` is `true` (default), items fill left-to-right in rows of
/// `cols` slots; when `false`, items fill top-to-bottom in columns of `cols` slots.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLayout {
    pub origin: (f32, f32),
    pub slot_size: (f32, f32),
    /// Slots per primary line (`max_slots_horizontal` when `add_horizontal`,
    /// or `max_slots_vertical` when vertical). Treated as at least `1`.
    pub cols: u32,
    pub add_horizontal: bool,
    pub scroll_y: f32,
    /// Optional viewport clip rect `(x, y, w, h)` for culling off-screen items.
    pub viewport: Option<(f32, f32, f32, f32)>,
}

impl GridLayout {
    pub fn new(
        origin: (f32, f32),
        slot_size: (f32, f32),
        cols: u32,
        add_horizontal: bool,
        scroll_y: f32,
    ) -> Self {
        Self {
            origin,
            slot_size: (slot_size.0.max(0.0), slot_size.1.max(0.0)),
            cols: cols.max(1),
            add_horizontal,
            scroll_y,
            viewport: None,
        }
    }

    /// Attach a viewport/scissor clip rectangle `(x, y, w, h)` for culling.
    #[inline]
    pub fn with_viewport(mut self, viewport: (f32, f32, f32, f32)) -> Self {
        self.viewport = Some(viewport);
        self
    }

    /// Construct a [`GridLayout`] directly from a parsed `.gui` `gridBoxType` [`Widget`].
    pub fn from_widget(
        widget: &Widget,
        origin: (f32, f32),
        view_size: (f32, f32),
        scroll_y: f32,
    ) -> Self {
        let mut slot = widget.slot_size();
        if slot.0 <= 0.0 {
            slot.0 = view_size.0.max(1.0);
        }
        if slot.1 <= 0.0 {
            slot.1 = 24.0;
        }
        let add_h = widget.add_horizontal();
        let cols = if add_h {
            let max_h = widget.max_slots_horizontal();
            if max_h > 0 {
                max_h
            } else {
                (view_size.0 / slot.0).floor().max(1.0) as u32
            }
        } else {
            let max_v = widget.max_slots_vertical();
            if max_v > 0 {
                max_v
            } else {
                (view_size.1 / slot.1).floor().max(1.0) as u32
            }
        };
        Self::new(origin, slot, cols, add_h, scroll_y)
            .with_viewport((origin.0, origin.1, view_size.0, view_size.1))
    }

    /// Screen-space top-left `(x, y)` of item `index`.
    #[inline]
    pub fn item_pos(&self, index: usize) -> (f32, f32) {
        let stride = self.cols.max(1) as usize;
        let (col, row) = if self.add_horizontal {
            (index % stride, index / stride)
        } else {
            (index / stride, index % stride)
        };
        (
            self.origin.0 + col as f32 * self.slot_size.0,
            self.origin.1 + row as f32 * self.slot_size.1 - self.scroll_y,
        )
    }

    /// Screen-space rectangle `(x, y, w, h)` of item `index`.
    #[inline]
    pub fn item_rect(&self, index: usize) -> (f32, f32, f32, f32) {
        let (x, y) = self.item_pos(index);
        (x, y, self.slot_size.0, self.slot_size.1)
    }

    /// Total content height in pixels for `count` items (feeds [`ScrollState::content_h`]).
    pub fn content_height(&self, count: usize) -> f32 {
        if count == 0 {
            return 0.0;
        }
        let stride = self.cols.max(1) as usize;
        let rows = if self.add_horizontal {
            count.div_ceil(stride)
        } else {
            count.min(stride)
        };
        rows as f32 * self.slot_size.1
    }

    /// Returns `true` if item `index` intersects `self.viewport` (or if `viewport` is `None`).
    #[inline]
    pub fn is_visible(&self, index: usize) -> bool {
        let Some((vx, vy, vw, vh)) = self.viewport else {
            return true;
        };
        if vw <= 0.0 || vh <= 0.0 || self.slot_size.0 <= 0.0 || self.slot_size.1 <= 0.0 {
            return false;
        }
        let (x, y) = self.item_pos(index);
        x + self.slot_size.0 > vx
            && x < vx + vw
            && y + self.slot_size.1 > vy
            && y < vy + vh
    }

    /// Compute `(index, (x, y))` for all items in `0..count` visible inside `self.viewport`.
    ///
    /// For row-major layouts (`add_horizontal == true`), skips off-screen rows in O(1)
    /// without touching culled items.
    pub fn visible_items(&self, count: usize) -> Vec<(usize, (f32, f32))> {
        if count == 0 {
            return Vec::new();
        }
        let stride = self.cols.max(1) as usize;
        if self.add_horizontal {
            if let Some((_, vy, _, vh)) = self.viewport {
                if self.slot_size.1 <= 0.0 || vh <= 0.0 {
                    return Vec::new();
                }
                let total_rows = count.div_ceil(stride);
                let rel_top = vy - self.origin.1 + self.scroll_y;
                let rel_bot = rel_top + vh;
                let first_row = (rel_top / self.slot_size.1).floor().max(0.0) as usize;
                let last_row_excl = ((rel_bot / self.slot_size.1).ceil().max(0.0) as usize)
                    .min(total_rows);
                if first_row >= last_row_excl {
                    return Vec::new();
                }
                let start_idx = first_row * stride;
                let end_idx = (last_row_excl * stride).min(count);
                let mut out = Vec::with_capacity(end_idx.saturating_sub(start_idx));
                for i in start_idx..end_idx {
                    if self.is_visible(i) {
                        out.push((i, self.item_pos(i)));
                    }
                }
                return out;
            }
        }
        let mut out = Vec::new();
        for i in 0..count {
            if self.is_visible(i) {
                out.push((i, self.item_pos(i)));
            }
        }
        out
    }
}

/// An optional inline clickable action button placed at the right edge of a list row.
#[derive(Clone, Debug)]
pub struct ListRowAction<'a> {
    /// Widget name stored on the resulting [`ScreenWidget`] for click routing.
    pub name: String,
    /// Optional sprite name from `GfxDb` (falls back to a crisp tinted button quad).
    pub sprite: Option<&'a str>,
    /// Optional centered button label (supports `§` color codes).
    pub label: Option<&'a str>,
    /// Button width in pixels (height automatically fits the row with vertical padding).
    pub width: f32,
    /// 0-based sprite frame index (when `sprite` is a multi-frame strip).
    pub frame: u32,
}

/// Specification for one clickable row emitted by [`DynamicListBuilder`].
#[derive(Clone, Debug, Default)]
pub struct ListRowSpec<'a> {
    /// Hit-test widget name (e.g. `"decision_row_0"`).
    pub name: String,
    /// Row screen rectangle `(x, y, w, h)`.
    pub rect: (f32, f32, f32, f32),
    /// Optional background sprite from `GfxDb` (supports 9-slice or plain sprite;
    /// falls back to a dark row fill when absent/unloaded).
    pub bg_sprite: Option<&'a str>,
    /// Optional left-side icon sprite name from `GfxDb`.
    pub icon_sprite: Option<&'a str>,
    /// 0-based frame index for `icon_sprite`.
    pub icon_frame: u32,
    /// Primary left-aligned label (supports `§` color codes).
    pub label: &'a str,
    /// Optional right-aligned value string (supports `§` color codes).
    pub value: Option<&'a str>,
    /// Optional inline action buttons placed along the right edge.
    pub actions: Vec<ListRowAction<'a>>,
    /// Draw hover highlight tint on this row.
    pub hovered: bool,
    /// Draw selected highlight tint on this row.
    pub selected: bool,
    /// Optional font name override (defaults to the builder's font, `"hoi_16mbs"`).
    pub font: Option<&'a str>,
}

/// Builder that appends styled clickable list rows and scrollbars directly into
/// a [`Screen`]'s `quads` and `widgets` vectors while respecting `scissor` clipping
/// and [`TextureSink`] deduplication.
pub struct DynamicListBuilder<'a> {
    pub quads: &'a mut Vec<ScreenQuad>,
    pub widgets: &'a mut Vec<ScreenWidget>,
    pub scissor: Option<[u32; 4]>,
    pub default_font: &'a str,
    text_quads_added: usize,
}

impl<'a> DynamicListBuilder<'a> {
    pub fn new(
        quads: &'a mut Vec<ScreenQuad>,
        widgets: &'a mut Vec<ScreenWidget>,
        scissor: Option<[u32; 4]>,
    ) -> Self {
        Self {
            quads,
            widgets,
            scissor,
            default_font: "hoi_16mbs",
            text_quads_added: 0,
        }
    }

    /// Borrow `screen.quads` and `screen.widgets` directly and mark `screen.dirty = true`.
    pub fn for_screen(screen: &'a mut Screen, scissor: Option<[u32; 4]>) -> Self {
        screen.dirty = true;
        Self::new(&mut screen.quads, &mut screen.widgets, scissor)
    }

    pub fn with_font(mut self, font: &'a str) -> Self {
        self.default_font = font;
        self
    }

    /// Total glyph quads emitted by this builder so callers can add to `Screen::text_quads`.
    pub fn text_quads_added(&self) -> usize {
        self.text_quads_added
    }

    /// Push one clickable styled row into `self.quads` / `self.widgets`.
    /// Returns the index of the row's [`ScreenWidget`] in `self.widgets`.
    pub fn push_row(
        &mut self,
        ui: &Ui,
        row: &ListRowSpec<'_>,
        sink: &mut impl TextureSink,
    ) -> usize {
        let (rx, ry, rw, rh) = row.rect;
        let mut row_quads: Vec<usize> = Vec::new();
        let mut row_frames = 1u32;
        let mut row_frame_dir_y = false;

        // 1. Row background (sprite/9-slice or crisp dark fallback).
        let bg_drawn = row.bg_sprite.is_some_and(|sname| {
            let drew = push_named_sprite(
                self.quads,
                ui,
                sname,
                (rx, ry),
                (rw, rh),
                0,
                [1.0; 4],
                self.scissor,
                sink,
                &mut row_quads,
            );
            if let Some(def) = ui.gfx.sprites.get(sname) {
                row_frames = def.no_of_frames();
                row_frame_dir_y = def.frame_dir_y();
            }
            drew
        });
        if !bg_drawn && rw > 0.0 && rh > 0.0 {
            let fill = if row.selected {
                [0.20, 0.27, 0.36, 0.92]
            } else if row.hovered {
                [0.16, 0.20, 0.26, 0.90]
            } else {
                [0.10, 0.12, 0.15, 0.86]
            };
            push_solid_rect(
                self.quads,
                (rx, ry),
                (rw, rh),
                fill,
                self.scissor,
                sink,
                Some(&mut row_quads),
            );
            // Subtle bottom separator hairline.
            push_solid_rect(
                self.quads,
                (rx, ry + (rh - 1.0).max(0.0)),
                (rw, 1.0),
                [0.28, 0.28, 0.26, 0.55],
                self.scissor,
                sink,
                None,
            );
        } else if (row.selected || row.hovered) && rw > 0.0 && rh > 0.0 {
            let tint = if row.selected {
                [0.85, 0.72, 0.32, 0.24]
            } else {
                [1.0, 1.0, 1.0, 0.12]
            };
            push_solid_rect(self.quads, (rx, ry), (rw, rh), tint, self.scissor, sink, None);
        }

        // Record the row widget BEFORE inline action buttons so action buttons win hit-testing.
        let row_widget_idx = self.widgets.len();
        self.widgets.push(ScreenWidget {
            name: row.name.clone(),
            kind: "buttonType",
            rect: (rx, ry, rw, rh),
            quads: row_quads,
            frames: row_frames,
            frame: 0,
            frame_dir_y: row_frame_dir_y,
            state: if row.hovered { 3 } else { 0 },
            is_button: true,
            always_transparent: false,
            no_down_effect: false,
            only_disable: false,
            click_id: None,
            tooltip: None,
        });

        let pad_x = 8.0f32;
        let mut left_x = rx + pad_x;
        let mut right_x = rx + rw - pad_x;

        // 2. Optional left icon.
        if let Some(icon_name) = row.icon_sprite {
            let icon_h = (rh - 6.0).clamp(12.0, 36.0);
            let icon_w = icon_h;
            let icon_y = ry + (rh - icon_h) * 0.5;
            let mut icon_quads = Vec::new();
            if push_named_sprite(
                self.quads,
                ui,
                icon_name,
                (left_x, icon_y),
                (icon_w, icon_h),
                row.icon_frame,
                [1.0; 4],
                self.scissor,
                sink,
                &mut icon_quads,
            ) {
                left_x += icon_w + 6.0;
            }
        }

        // 3. Inline clickable action buttons packed right-to-left.
        let font_name = row.font.unwrap_or(self.default_font);
        let loaded_font = ui.load_font_uploaded(font_name, sink);
        let palette = ui.fonts.palette_for(font_name);

        let btn_pad_y = 4.0f32;
        let btn_h = (rh - 2.0 * btn_pad_y).max(12.0);
        let btn_y = ry + (rh - btn_h) * 0.5;
        for action in row.actions.iter().rev() {
            let bw = action.width.max(16.0);
            let bx = right_x - bw;
            let mut bquads = Vec::new();
            let mut bframes = 1u32;
            let mut bdir_y = false;
            let drew_btn = action.sprite.is_some_and(|sname| {
                let ok = push_named_sprite(
                    self.quads,
                    ui,
                    sname,
                    (bx, btn_y),
                    (bw, btn_h),
                    action.frame,
                    [1.0; 4],
                    self.scissor,
                    sink,
                    &mut bquads,
                );
                if let Some(def) = ui.gfx.sprites.get(sname) {
                    bframes = def.no_of_frames();
                    bdir_y = def.frame_dir_y();
                }
                ok
            });
            if !drew_btn {
                push_solid_rect(
                    self.quads,
                    (bx, btn_y),
                    (bw, btn_h),
                    [0.24, 0.28, 0.34, 0.95],
                    self.scissor,
                    sink,
                    Some(&mut bquads),
                );
            }
            if let (Some(lbl), Some(lf)) = (action.label, loaded_font.as_ref()) {
                let base = font_base_color(&lf.font);
                self.text_quads_added += emit_text_box(
                    self.quads,
                    lf,
                    &palette,
                    base,
                    lbl,
                    (bx + 2.0, btn_y),
                    (bw - 4.0).max(1.0),
                    btn_h,
                    TextAlign::Center,
                    true,
                    false,
                    self.scissor,
                );
            }
            self.widgets.push(ScreenWidget {
                name: action.name.clone(),
                kind: "buttonType",
                rect: (bx, btn_y, bw, btn_h),
                quads: bquads,
                frames: bframes,
                frame: action.frame.min(bframes.saturating_sub(1)),
                frame_dir_y: bdir_y,
                state: 0,
                is_button: true,
                always_transparent: false,
                no_down_effect: false,
                only_disable: false,
                click_id: None,
                tooltip: None,
            });
            right_x = bx - 4.0;
        }

        // 4. Optional right-aligned value + primary left-aligned label.
        if let Some(lf) = loaded_font.as_ref() {
            let base = font_base_color(&lf.font);
            if let Some(val_text) = row.value.filter(|s| !s.is_empty()) {
                let avail_w = (right_x - left_x).max(1.0);
                let (val_w, _) = measure_styled_text(&lf.font, val_text, avail_w, false);
                let val_box_w = val_w.min(avail_w).max(1.0);
                let val_x = right_x - val_box_w;
                self.text_quads_added += emit_text_box(
                    self.quads,
                    lf,
                    &palette,
                    base,
                    val_text,
                    (val_x, ry),
                    val_box_w,
                    rh,
                    TextAlign::Right,
                    true,
                    false,
                    self.scissor,
                );
                right_x = (val_x - 8.0).max(left_x);
            }

            if !row.label.is_empty() {
                let label_w = (right_x - left_x).max(1.0);
                self.text_quads_added += emit_text_box(
                    self.quads,
                    lf,
                    &palette,
                    base,
                    row.label,
                    (left_x, ry),
                    label_w,
                    rh,
                    TextAlign::Left,
                    true,
                    false,
                    self.scissor,
                );
            }
        }

        row_widget_idx
    }

    /// Draw a vertical scrollbar track + proportional thumb for `scroll` inside `track`.
    pub fn push_scrollbar(
        &mut self,
        scroll: &ScrollState,
        track: (f32, f32, f32, f32),
        sink: &mut impl TextureSink,
    ) {
        let (tx, ty, tw, th) = track;
        if tw <= 0.0 || th <= 0.0 || !scroll.is_scrollable() {
            return;
        }
        push_solid_rect(
            self.quads,
            (tx, ty),
            (tw, th),
            [0.06, 0.07, 0.09, 0.78],
            self.scissor,
            sink,
            None,
        );
        let (bx, by, bw, bh) = scroll.thumb_rect(track);
        push_solid_rect(
            self.quads,
            (bx + 1.0, by),
            ((bw - 2.0).max(2.0), bh),
            [0.52, 0.49, 0.40, 0.92],
            self.scissor,
            sink,
            None,
        );
    }

    /// Draw a value-driven scrollbar (track + thumb) for `geom` inside `track`
    /// and record the thumb as a draggable button widget named `name`.
    pub fn push_scrollbar_geom(
        &mut self,
        name: &str,
        geom: &ScrollbarGeom,
        track: (f32, f32, f32, f32),
        sink: &mut impl TextureSink,
    ) {
        let (tx, ty, tw, th) = track;
        if tw <= 0.0 || th <= 0.0 {
            return;
        }
        // Track.
        push_solid_rect(
            self.quads,
            (tx, ty),
            (tw, th),
            [0.06, 0.07, 0.09, 0.78],
            self.scissor,
            sink,
            None,
        );
        // Thumb.
        let thumb = geom.thumb_rect(track);
        let mut thumb_quads = Vec::new();
        push_solid_rect(
            self.quads,
            (thumb.0 + 1.0, thumb.1 + 1.0),
            ((thumb.2 - 2.0).max(2.0), (thumb.3 - 2.0).max(2.0)),
            [0.52, 0.49, 0.40, 0.92],
            self.scissor,
            sink,
            Some(&mut thumb_quads),
        );
        self.widgets.push(ScreenWidget {
            name: name.to_string(),
            kind: "scrollbarType",
            rect: thumb,
            quads: thumb_quads,
            frames: 1,
            frame: 0,
            frame_dir_y: false,
            state: 0,
            is_button: true,
            always_transparent: false,
            no_down_effect: true,
            only_disable: false,
            click_id: None,
            tooltip: None,
        });
    }
}

/// Content rendered inside a hover tooltip overlay.
///
/// Both `title` and every entry of `body` support Clausewitz `§` color codes
/// (`§G`, `§R`, `§Y`, `§W`, `§H`, `§!`, etc.).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TooltipContent {
    pub title: String,
    pub body: Vec<String>,
}

impl TooltipContent {
    pub fn new(title: impl Into<String>, body: Vec<String>) -> Self {
        Self { title: title.into(), body }
    }

    pub fn is_empty(&self) -> bool {
        self.title.is_empty() && self.body.iter().all(|l| l.is_empty())
    }
}

/// Position a tooltip box of size `box_size` relative to `cursor` with a
/// `(18, 18)` offset, flipping left/up if it would overflow `viewport` and
/// clamping cleanly inside `(0..viewport.0, 0..viewport.1)`.
pub fn clamp_tooltip_rect(
    cursor: (f32, f32),
    box_size: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    let (bw, bh) = (box_size.0.max(0.0), box_size.1.max(0.0));
    let (vw, vh) = (viewport.0.max(0.0), viewport.1.max(0.0));

    let mut x = cursor.0 + TOOLTIP_CURSOR_OFFSET.0;
    let mut y = cursor.1 + TOOLTIP_CURSOR_OFFSET.1;

    if x + bw > vw {
        x = cursor.0 - TOOLTIP_CURSOR_OFFSET.0 - bw;
    }
    if y + bh > vh {
        y = cursor.1 - TOOLTIP_CURSOR_OFFSET.1 - bh;
    }

    let max_x = (vw - bw).max(0.0);
    let max_y = (vh - bh).max(0.0);
    (x.clamp(0.0, max_x), y.clamp(0.0, max_y))
}

/// Build a ready-to-draw [`Screen`] containing a positioned hover tooltip.
///
/// - Uses `hoi_18mbs` for `content.title` and `hoi_16mbs` for `content.body`,
///   wrapping lines to `360px` with `10px` padding.
/// - Flips and clamps inside `(0..viewport.0, 0..viewport.1)`.
/// - Draws the game's 9-slice `GFX_tiled_window_1b_thin_border` (or
///   `GFX_tiled_plain_bg`) background when loaded, falling back to a crisp dark
///   panel with a 1px metallic border if neither sprite is available.
pub fn build_tooltip_screen(
    ui: &Ui,
    content: &TooltipContent,
    cursor: (f32, f32),
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    if content.is_empty() {
        return screen;
    }

    let title_font_name = "hoi_18mbs";
    let body_font_name = "hoi_16mbs";
    let title_font = ui.load_font_uploaded(title_font_name, sink);
    let body_font = ui
        .load_font_uploaded(body_font_name, sink)
        .or_else(|| title_font.clone());

    let title_palette = ui.fonts.palette_for(title_font_name);
    let body_palette = ui.fonts.palette_for(body_font_name);

    // 1. Measure title + body wrapped bounds.
    let mut max_line_w = 0.0f32;
    let mut total_h = 0.0f32;

    let title_h = if !content.title.is_empty() {
        let (tw, th) = match title_font.as_ref() {
            Some(lf) => measure_styled_text(&lf.font, &content.title, TOOLTIP_MAX_TEXT_WIDTH, true),
            None => estimate_text_bounds(&content.title, 8.0, 18.0, TOOLTIP_MAX_TEXT_WIDTH),
        };
        max_line_w = max_line_w.max(tw);
        total_h += th;
        th
    } else {
        0.0
    };

    let has_body = content.body.iter().any(|l| !l.is_empty());
    if !content.title.is_empty() && has_body {
        total_h += TOOLTIP_TITLE_GAP;
    }

    let mut body_heights: Vec<f32> = Vec::with_capacity(content.body.len());
    for line in &content.body {
        if line.is_empty() {
            let gap = body_font
                .as_ref()
                .map(|lf| (lf.font.line_height().max(1) as f32) * 0.5)
                .unwrap_or(8.0);
            body_heights.push(gap);
            total_h += gap;
        } else {
            let (bw, bh) = match body_font.as_ref() {
                Some(lf) => measure_styled_text(&lf.font, line, TOOLTIP_MAX_TEXT_WIDTH, true),
                None => estimate_text_bounds(line, 7.0, 16.0, TOOLTIP_MAX_TEXT_WIDTH),
            };
            max_line_w = max_line_w.max(bw);
            body_heights.push(bh);
            total_h += bh;
        }
    }

    let text_w = max_line_w.min(TOOLTIP_MAX_TEXT_WIDTH).max(20.0);
    let box_w = (text_w + 2.0 * TOOLTIP_PADDING).max(40.0);
    let box_h = (total_h + 2.0 * TOOLTIP_PADDING).max(28.0);

    let (tx, ty) = clamp_tooltip_rect(cursor, (box_w, box_h), viewport);

    // 2. Background: real shipped 9-slice tooltip frame (`GFX_tiled_window_1b_thin_border`,
    //    exact 1:1 unscaled corners + tiled edges + `tilingCenter`), falling back to a raw
    //    solid rectangle ONLY when `ui.gfx` has no shipped tooltip sprite (headless tests).
    let mut bg_quads = Vec::new();
    let drew_bg = ["GFX_tiled_window_1b_thin_border", "GFX_tiled_window_thin_border", "GFX_tiled_plain_bg"]
        .iter()
        .any(|&sprite| {
            push_named_sprite(
                &mut screen.quads,
                ui,
                sprite,
                (tx, ty),
                (box_w, box_h),
                0,
                [1.0; 4],
                None,
                sink,
                &mut bg_quads,
            )
        });

    if !drew_bg {
        push_solid_rect(
            &mut screen.quads,
            (tx, ty),
            (box_w, box_h),
            [0.07, 0.08, 0.10, 0.94],
            None,
            sink,
            Some(&mut bg_quads),
        );
        // 1px metallic border around the fallback box.
        let border_col = [0.46, 0.43, 0.35, 0.95];
        push_solid_rect(&mut screen.quads, (tx, ty), (box_w, 1.0), border_col, None, sink, Some(&mut bg_quads));
        push_solid_rect(&mut screen.quads, (tx, ty + box_h - 1.0), (box_w, 1.0), border_col, None, sink, Some(&mut bg_quads));
        push_solid_rect(&mut screen.quads, (tx, ty), (1.0, box_h), border_col, None, sink, Some(&mut bg_quads));
        push_solid_rect(&mut screen.quads, (tx + box_w - 1.0, ty), (1.0, box_h), border_col, None, sink, Some(&mut bg_quads));
    }

    screen.widgets.push(ScreenWidget {
        name: "tooltip".to_string(),
        kind: "containerWindowType",
        rect: (tx, ty, box_w, box_h),
        quads: bg_quads,
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: true,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // 3. Emit title (`hoi_18mbs`, authentic HOI4 gold for plain titles or white+§ palette)
    //    and body (`hoi_16mbs`, crisp white + § palette) BMFont glyph quads.
    let mut pen_y = ty + TOOLTIP_PADDING;
    let content_x = tx + TOOLTIP_PADDING;

    if !content.title.is_empty() {
        if let Some(lf) = title_font.as_ref() {
            let base = if content.title.contains('§') {
                font_base_color(&lf.font)
            } else {
                TOOLTIP_TITLE_GOLD
            };
            screen.text_quads += emit_text_box(
                &mut screen.quads,
                lf,
                &title_palette,
                base,
                &content.title,
                (content_x, pen_y),
                text_w,
                title_h + 4.0,
                TextAlign::Left,
                false,
                true,
                None,
            );
        }
        pen_y += title_h;
        if has_body {
            pen_y += TOOLTIP_TITLE_GAP;
        }
    }

    for (line, &lh) in content.body.iter().zip(body_heights.iter()) {
        if !line.is_empty() {
            if let Some(lf) = body_font.as_ref() {
                let base = font_base_color(&lf.font);
                screen.text_quads += emit_text_box(
                    &mut screen.quads,
                    lf,
                    &body_palette,
                    base,
                    line,
                    (content_x, pen_y),
                    text_w,
                    lh + 4.0,
                    TextAlign::Left,
                    false,
                    true,
                    None,
                );
            }
        }
        pen_y += lh;
    }

    screen
}

// ---------------------------------------------------------------------------
// Internal sprite, 9-slice, and BMFont styled-text helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextAlign {
    Left,
    Center,
    Right,
}

fn ensure_solid_white(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite(SOLID_WHITE_KEY.to_string());
    if let Some((id, _, _)) = sink.get(&key) {
        return id;
    }
    let white = Rgba { width: 1, height: 1, data: vec![255, 255, 255, 255] };
    sink.upload(key, &white).0
}

fn push_solid_rect(
    quads: &mut Vec<ScreenQuad>,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    mut record: Option<&mut Vec<usize>>,
) {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let tex = ensure_solid_white(sink);
    if let Some(r) = record.as_deref_mut() {
        r.push(quads.len());
    }
    quads.push(ScreenQuad {
        pos,
        size,
        texture: tex,
        uv: (0.0, 0.0, 1.0, 1.0),
        color,
        desat: 0.0,
        scissor,
    });
}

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

#[allow(clippy::too_many_arguments)]
fn push_named_sprite(
    quads: &mut Vec<ScreenQuad>,
    ui: &Ui,
    sprite_name: &str,
    pos: (f32, f32),
    size: (f32, f32),
    frame: u32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    widget_quads: &mut Vec<usize>,
) -> bool {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return false;
    }
    let Some(def) = ui.gfx.sprites.get(sprite_name) else {
        return false;
    };
    let Some(tex_rel) = def.texture().or_else(|| def.texture_file1()) else {
        return false;
    };
    let Some(tex) = resolve_sprite_file(&ui.game_dir, tex_rel, sink) else {
        return false;
    };
    if def.kind == SpriteKind::CorneredTileSprite {
        push_nine_slice(quads, pos, size, tex, def, color, scissor, widget_quads);
    } else {
        let frames = def.no_of_frames();
        let dir_y = def.frame_dir_y();
        let uv = frame_uv(frame.min(frames.saturating_sub(1)), frames, dir_y);
        widget_quads.push(quads.len());
        quads.push(ScreenQuad {
            pos,
            size,
            texture: tex.0,
            uv,
            color,
            desat: 0.0,
            scissor,
        });
    }
    true
}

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

/// 9-slice quad emission matching `SPRITE_QUAD_LAW.md` Q3 (unscaled 1:1 corners +
/// tiled edges + `tilingCenter` interior).
#[allow(clippy::too_many_arguments)]
fn push_nine_slice(
    quads: &mut Vec<ScreenQuad>,
    pos: (f32, f32),
    size: (f32, f32),
    tex: (TexId, u32, u32),
    def: &SpriteDef,
    color: [f32; 4],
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
    let (raw_bw, raw_bh) = def.border_size().unwrap_or((tw * 0.5, th * 0.5));
    let bw = raw_bw.max(0.0).min(tw * 0.5).min(w * 0.5);
    let bh = raw_bh.max(0.0).min(th * 0.5).min(h * 0.5);
    let ub = bw / tw;
    let vb = bh / th;
    let ur = (tw - bw) / tw;
    let vb2 = (th - bh) / th;

    let mut push = |qx: f32, qy: f32, qw: f32, qh: f32, uv: (f32, f32, f32, f32)| {
        if qw > 0.0 && qh > 0.0 {
            widget_quads.push(quads.len());
            quads.push(ScreenQuad {
                pos: (qx, qy),
                size: (qw, qh),
                texture: tex_id,
                uv,
                color,
                desat: 0.0,
                scissor,
            });
        }
    };

    if bw > 0.0 && bh > 0.0 {
        push(x, y, bw, bh, (0.0, 0.0, ub, vb));
        push(x + w - bw, y, bw, bh, (ur, 0.0, 1.0, vb));
        push(x, y + h - bh, bw, bh, (0.0, vb2, ub, 1.0));
        push(x + w - bw, y + h - bh, bw, bh, (ur, vb2, 1.0, 1.0));
    }

    let inner_dx = w - 2.0 * bw;
    let inner_dy = h - 2.0 * bh;
    let inner_sx = tw - 2.0 * bw;
    let inner_sy = th - 2.0 * bh;

    let spans = |start: f32, dest: f32, src: f32, u0: f32, u1: f32, cap: usize| -> Vec<(f32, f32, f32)> {
        if dest <= 0.5 {
            return Vec::new();
        }
        if src <= 0.5 {
            return vec![(start, dest, u1)];
        }
        let full = (dest / src).floor() as usize;
        let reps = full.min(cap);
        let mut out = Vec::with_capacity(reps + 1);
        let mut c = start;
        for _ in 0..reps {
            out.push((c, src, u1));
            c += src;
        }
        let rem = (start + dest) - c;
        if rem > 0.5 {
            let ue = if full > cap {
                u1
            } else {
                u0 + (rem / src).clamp(0.0, 1.0) * (u1 - u0)
            };
            out.push((c, rem, ue));
        }
        out
    };

    let edge_xs = spans(x + bw, inner_dx, inner_sx, ub, ur, MAX_EDGE_REPEATS);
    let edge_ys = spans(y + bh, inner_dy, inner_sy, vb, vb2, MAX_EDGE_REPEATS);

    if bh > 0.0 {
        for &(sx, sw, ue) in &edge_xs {
            push(sx, y, sw, bh, (ub, 0.0, ue, vb));
            push(sx, y + h - bh, sw, bh, (ub, vb2, ue, 1.0));
        }
    }
    if bw > 0.0 {
        for &(sy, sh, ve) in &edge_ys {
            push(x, sy, bw, sh, (0.0, vb, ub, ve));
            push(x + w - bw, sy, bw, sh, (ur, vb, 1.0, ve));
        }
    }
    if def.tiling_center() {
        let ctr_xs = spans(x + bw, inner_dx, inner_sx, ub, ur, MAX_CENTER_REPEATS);
        let ctr_ys = spans(y + bh, inner_dy, inner_sy, vb, vb2, MAX_CENTER_REPEATS);
        for &(sy, sh, ve) in &ctr_ys {
            for &(sx, sw, ue) in &ctr_xs {
                push(sx, sy, sw, sh, (ub, vb, ue, ve));
            }
        }
    }
}

#[inline]
fn font_base_color(font: &MergedFont) -> [f32; 4] {
    [
        font.color[0] as f32 / 255.0,
        font.color[1] as f32 / 255.0,
        font.color[2] as f32 / 255.0,
        font.color[3] as f32 / 255.0,
    ]
}

fn estimate_text_bounds(text: &str, char_w: f32, line_h: f32, max_w: f32) -> (f32, f32) {
    let mut plain = String::new();
    for run in styled_runs(text) {
        plain.push_str(&run.text);
    }
    let mut max_line_w = 0.0f32;
    let mut lines = 0usize;
    let max_chars = ((max_w / char_w).floor() as usize).max(1);
    for para in plain.split('\n') {
        let mut cur_len = 0usize;
        let mut para_lines = 0usize;
        for word in para.split(' ') {
            let wlen = word.chars().count();
            if cur_len == 0 {
                cur_len = wlen;
            } else if cur_len + 1 + wlen <= max_chars {
                cur_len += 1 + wlen;
            } else {
                max_line_w = max_line_w.max((cur_len as f32 * char_w).min(max_w));
                para_lines += 1;
                cur_len = wlen;
            }
        }
        max_line_w = max_line_w.max((cur_len as f32 * char_w).min(max_w));
        para_lines += 1;
        lines += para_lines;
    }
    (max_line_w, lines.max(1) as f32 * line_h)
}

type StyledGlyph = (char, [f32; 4], usize, f32);

/// Wrap `§`-colored text into lines using BMFont glyph advances.
/// Returns `(lines_with_widths, max_line_width, line_height)`.
fn layout_styled_lines(
    font: &MergedFont,
    palette: &Palette,
    base: [f32; 4],
    text: &str,
    max_w: f32,
    word_wrap: bool,
) -> (Vec<(Vec<StyledGlyph>, f32)>, f32, f32) {
    let lh = font.line_height().max(1) as f32;
    let space_adv = font
        .glyph(' ')
        .map(|(_, g)| g.xadvance as f32)
        .unwrap_or((font.line_height() as i32 / 3).max(1) as f32);

    let glyph_adv = |ch: char| -> (usize, f32) {
        match font.glyph(ch) {
            Some((si, g)) => (si, g.xadvance as f32),
            None => (usize::MAX, space_adv),
        }
    };

    let mut lines: Vec<Vec<StyledGlyph>> = Vec::new();
    let mut cur: Vec<StyledGlyph> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut word: Vec<StyledGlyph> = Vec::new();
    let mut word_w = 0.0f32;
    let mut pending_space: Option<(StyledGlyph, f32)> = None;

    let flush_word = |lines: &mut Vec<Vec<StyledGlyph>>,
                      cur: &mut Vec<StyledGlyph>,
                      cur_w: &mut f32,
                      word: &mut Vec<StyledGlyph>,
                      word_w: &mut f32,
                      pending_space: &mut Option<(StyledGlyph, f32)>| {
        if word.is_empty() {
            return;
        }
        let sp_w = pending_space.as_ref().map(|(_, w)| *w).unwrap_or(0.0);
        if word_wrap && !cur.is_empty() && (*cur_w + sp_w + *word_w) > max_w {
            lines.push(std::mem::take(cur));
            *cur_w = 0.0;
            *pending_space = None;
        } else if let Some((sp_g, w_sp)) = pending_space.take() {
            cur.push(sp_g);
            *cur_w += w_sp;
        }
        cur.append(word);
        *cur_w += *word_w;
        *word_w = 0.0;
    };

    for run in styled_runs(text) {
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
                flush_word(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w, &mut pending_space);
                pending_space = None;
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            } else if ch == ' ' {
                flush_word(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w, &mut pending_space);
                let (si, adv) = glyph_adv(' ');
                if let Some((prev_sp, prev_w)) = pending_space.take() {
                    cur.push(prev_sp);
                    cur_w += prev_w;
                }
                if cur.is_empty() {
                    cur.push((' ', col, si, adv));
                    cur_w += adv;
                } else {
                    pending_space = Some(((' ', col, si, adv), adv));
                }
            } else {
                let (si, adv) = glyph_adv(ch);
                word.push((ch, col, si, adv));
                word_w += adv;
            }
        }
    }
    flush_word(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w, &mut pending_space);
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }

    let mut max_line_w = 0.0f32;
    let measured = lines
        .into_iter()
        .map(|line| {
            let trimmed = line
                .iter()
                .rposition(|(c, _, _, _)| *c != ' ')
                .map(|i| i + 1)
                .unwrap_or(0);
            let lw: f32 = line[..trimmed].iter().map(|(_, _, _, adv)| *adv).sum();
            max_line_w = max_line_w.max(lw);
            (line, lw)
        })
        .collect();
    (measured, max_line_w, lh)
}

/// Measure wrapped `(width, height)` of `§`-colored text in `font`.
fn measure_styled_text(font: &MergedFont, text: &str, max_w: f32, word_wrap: bool) -> (f32, f32) {
    let empty_pal = Palette::new();
    let (lines, max_line_w, lh) =
        layout_styled_lines(font, &empty_pal, [1.0; 4], text, max_w, word_wrap);
    (max_line_w, lines.len().max(1) as f32 * lh)
}

#[allow(clippy::too_many_arguments)]
fn emit_text_box(
    quads: &mut Vec<ScreenQuad>,
    loaded: &LoadedFont,
    palette: &Palette,
    base: [f32; 4],
    text: &str,
    origin: (f32, f32),
    max_w: f32,
    max_h: f32,
    align: TextAlign,
    vcenter: bool,
    word_wrap: bool,
    scissor: Option<[u32; 4]>,
) -> usize {
    let font = &loaded.font;
    let (mut lines, _, lh) = layout_styled_lines(font, palette, base, text, max_w, word_wrap);
    let max_lines = ((max_h / lh).floor() as usize).max(1);
    if lines.len() > max_lines {
        lines.truncate(max_lines);
    }
    let total_h = lines.len() as f32 * lh;
    let y_off = if vcenter { ((max_h - total_h) * 0.5).max(0.0) } else { 0.0 };
    let right_limit = origin.0 + max_w;
    let mut added = 0usize;

    for (li, (line, lw)) in lines.iter().enumerate() {
        let mut pen = match align {
            TextAlign::Left => origin.0,
            TextAlign::Center => origin.0 + (max_w - *lw).max(0.0) * 0.5,
            TextAlign::Right => origin.0 + (max_w - *lw).max(0.0),
        };
        let line_y = origin.1 + y_off + li as f32 * lh;
        for &(ch, col, si, adv) in line {
            let glyph = if si != usize::MAX {
                font.sources[si].glyph(ch as u32)
            } else {
                None
            };
            if let Some(g) = glyph {
                if !word_wrap && (pen + g.xoffset as f32 + g.w as f32) > right_limit + 0.5 {
                    break;
                }
                if g.w > 0 && g.h > 0 {
                    if let Some(&(tex_id, pw_u, ph_u)) =
                        loaded.page_tex.get(si).and_then(|sp| sp.get(g.page as usize))
                    {
                        let (pw, ph) = (pw_u as f32, ph_u as f32);
                        if pw > 0.0 && ph > 0.0 {
                            added += 1;
                            quads.push(ScreenQuad {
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
            }
            pen += adv;
            if !word_wrap && pen > right_limit {
                break;
            }
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    #[test]
    fn scrollbar_geom_clamps_steps_and_thumb() {
        let mut g = ScrollbarGeom::new(0.0, 1.0, 0.5);
        g.step = 0.25;
        assert_eq!(g.normalized(), 0.5);
        g.set_value(0.6);
        assert_eq!(g.value, 0.5); // snapped to the 0.25 grid
        g.set_value(2.0);
        assert_eq!(g.value, 1.0); // clamped to max
        g.scroll_by(-5.0);
        assert_eq!(g.value, 0.0);

        // Vertical thumb: 16px thumb in a 0..100 track.
        g.horizontal = false;
        g.thumb_len = 16.0;
        g.set_value(0.5);
        let (_, ty, _, th) = g.thumb_rect((0.0, 0.0, 10.0, 100.0));
        assert!((ty - 42.0).abs() < 1e-3);
        assert_eq!(th, 16.0);

        // Horizontal thumb mirrors the axis.
        g.horizontal = true;
        let (tx, _, tw, _) = g.thumb_rect((0.0, 0.0, 100.0, 10.0));
        assert!((tx - 42.0).abs() < 1e-3);
        assert_eq!(tw, 16.0);

        // Clicking past the thumb jumps forward, clicking on it is a no-op.
        g.set_value(0.0);
        assert!(g.click((0.0, 0.0, 100.0, 10.0), 90.0));
        assert!(g.value > 0.0);
        let thumb = g.thumb_rect((0.0, 0.0, 100.0, 10.0));
        assert!(!g.click((0.0, 0.0, 100.0, 10.0), thumb.0 + thumb.2 * 0.5));

        // Degenerate span never divides by zero.
        let z = ScrollbarGeom::new(5.0, 5.0, 5.0);
        assert_eq!(z.normalized(), 0.0);
        assert_eq!(z.thumb_rect((0.0, 0.0, 20.0, 20.0)), (0.0, 0.0, 20.0, 16.0));
    }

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

    fn empty_ui() -> Ui {
        let dir = std::env::temp_dir().join("cw_ui_widgets_nonexistent_dir");
        Ui::load(&dir).expect("empty Ui load")
    }

    #[test]
    fn scroll_state_clamping_and_thumb_geometry() {
        let mut s = ScrollState::new(1000.0, 250.0);
        assert!(s.is_scrollable());
        assert_eq!(s.max_offset(), 750.0);

        s.scroll_by(-50.0);
        assert_eq!(s.offset_y, 0.0);

        let track = (500.0, 100.0, 12.0, 200.0);
        let top_thumb = s.thumb_rect(track);
        assert_eq!(top_thumb, (500.0, 100.0, 12.0, 50.0));

        s.scroll_by(375.0); // halfway
        let mid_thumb = s.thumb_rect(track);
        assert!((mid_thumb.1 - 175.0).abs() < 1e-3);
        assert!((mid_thumb.3 - 50.0).abs() < 1e-3);

        s.scroll_by(9999.0);
        assert_eq!(s.offset_y, 750.0);
        let bot_thumb = s.thumb_rect(track);
        assert!((bot_thumb.1 - 250.0).abs() < 1e-3);

        // Non-scrollable content fills entire track
        let flat = ScrollState::new(100.0, 250.0);
        assert!(!flat.is_scrollable());
        assert_eq!(flat.thumb_rect(track), track);
    }

    #[test]
    fn grid_layout_horizontal_vertical_and_viewport_culling() {
        // 3 columns × 40px rows, 300 items (100 rows), scrolled down 200px (rows 5..10 visible)
        let grid = GridLayout::new((10.0, 20.0), (100.0, 40.0), 3, true, 200.0)
            .with_viewport((10.0, 20.0, 300.0, 120.0));
        assert_eq!(grid.content_height(300), 4000.0);
        assert_eq!(grid.item_pos(0), (10.0, -180.0));
        assert_eq!(grid.item_pos(15), (10.0, 20.0)); // row 5, col 0
        assert_eq!(grid.item_pos(16), (110.0, 20.0)); // row 5, col 1

        let vis = grid.visible_items(300);
        // Only rows 5, 6, 7 (3 rows × 3 cols = 9 items) intersect y in [20, 140)
        assert_eq!(vis.len(), 9);
        assert_eq!(vis.first().unwrap().0, 15);
        assert_eq!(vis.last().unwrap().0, 23);

        // Vertical-first fill (`add_horizontal = false`, 2 rows per column)
        let vgrid = GridLayout::new((0.0, 0.0), (50.0, 30.0), 2, false, 0.0);
        assert_eq!(vgrid.item_pos(0), (0.0, 0.0));
        assert_eq!(vgrid.item_pos(1), (0.0, 30.0));
        assert_eq!(vgrid.item_pos(2), (50.0, 0.0));
        assert_eq!(vgrid.item_pos(3), (50.0, 30.0));
    }

    #[test]
    fn dynamic_list_builder_pushes_rows_actions_highlights_and_scissor() {
        let ui = empty_ui();
        let mut sink = DummySink::new();
        let mut screen = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: false,
        };
        let scissor = Some([10, 20, 320, 200]);
        {
            let mut list = DynamicListBuilder::for_screen(&mut screen, scissor);
            let idx = list.push_row(
                &ui,
                &ListRowSpec {
                    name: "row_0".into(),
                    rect: (10.0, 20.0, 300.0, 32.0),
                    label: "Infantry Equipment I",
                    value: Some("§G+12.4/day§!"),
                    actions: vec![ListRowAction {
                        name: "row_0_add".into(),
                        sprite: None,
                        label: Some("+"),
                        width: 24.0,
                        frame: 0,
                    }],
                    hovered: true,
                    selected: false,
                    ..Default::default()
                },
                &mut sink,
            );
            assert_eq!(idx, 0);
            let scroll = ScrollState::new(600.0, 200.0);
            list.push_scrollbar(&scroll, (314.0, 20.0, 10.0, 200.0), &mut sink);
        }

        assert!(screen.dirty);
        assert_eq!(screen.widgets.len(), 2);
        assert_eq!(screen.widgets[0].name, "row_0");
        assert_eq!(screen.widgets[1].name, "row_0_add");
        // Action button wins hit-test over the row background
        assert_eq!(screen.button_at(290.0, 36.0), Some(1));
        assert_eq!(screen.button_at(50.0, 36.0), Some(0));
        // Every emitted quad respects the list scissor
        assert!(!screen.quads.is_empty());
        assert!(screen.quads.iter().all(|q| q.scissor == scissor));
    }

    #[test]
    fn tooltip_clamping_flips_and_stays_inside_viewport() {
        let vp = (1280.0, 720.0);
        let box_sz = (240.0, 120.0);

        // Normal interior position: cursor + (18, 18)
        assert_eq!(clamp_tooltip_rect((100.0, 100.0), box_sz, vp), (118.0, 118.0));

        // Near right edge: flips left of cursor
        let (rx, ry) = clamp_tooltip_rect((1200.0, 100.0), box_sz, vp);
        assert_eq!((rx, ry), (1200.0 - 18.0 - 240.0, 118.0));
        assert!(rx >= 0.0 && rx + box_sz.0 <= vp.0);

        // Near bottom edge: flips above cursor
        let (bx, by) = clamp_tooltip_rect((100.0, 680.0), box_sz, vp);
        assert_eq!((bx, by), (118.0, 680.0 - 18.0 - 120.0));
        assert!(by >= 0.0 && by + box_sz.1 <= vp.1);

        // Near bottom-right corner: flips both axes
        let (cx, cy) = clamp_tooltip_rect((1250.0, 700.0), box_sz, vp);
        assert!(cx >= 0.0 && cx + box_sz.0 <= vp.0);
        assert!(cy >= 0.0 && cy + box_sz.1 <= vp.1);

        // Tiny viewport: clamps cleanly to (0, 0), never negative
        assert_eq!(clamp_tooltip_rect((50.0, 50.0), box_sz, (100.0, 80.0)), (0.0, 0.0));
    }

    #[test]
    fn build_tooltip_screen_fallback_and_game_data() {
        let content = TooltipContent::new(
            "§YPolitical Power§!",
            vec![
                "Base Gain: §G+2.00§!".into(),
                "National Focus: §R-1.00§!".into(),
            ],
        );

        // 1. Always works headlessly without HOI4_DIR (solid dark fallback + border)
        let ui_empty = empty_ui();
        let mut sink = DummySink::new();
        let s = build_tooltip_screen(&ui_empty, &content, (1240.0, 690.0), (1280.0, 720.0), &mut sink);
        assert_eq!(s.widgets.len(), 1);
        let rect = s.widgets[0].rect;
        assert!(rect.0 >= 0.0 && rect.0 + rect.2 <= 1280.0);
        assert!(rect.1 >= 0.0 && rect.1 + rect.3 <= 720.0);
        assert!(s.quads.len() >= 5, "expected solid bg + 4 border quads");

        // 2. When HOI4_DIR is set, uses real GFX_tiled_window_1b_thin_border 9-slice + BMFont glyph quads!
        if let Some(dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from).filter(|p| p.is_dir()) {
            let ui_live = Ui::load(&dir).expect("Ui::load");
            let mut live_sink = DummySink::new();
            let live = build_tooltip_screen(
                &ui_live,
                &content,
                (400.0, 300.0),
                (1280.0, 720.0),
                &mut live_sink,
            );
            assert!(live.text_quads > 20, "expected real BMFont glyph quads, got {}", live.text_quads);
            assert!(live.quads.len() > live.text_quads, "expected 9-slice bg quads + text quads");
            assert!(
                !live_sink.map.contains_key(&TexKey::Sprite(SOLID_WHITE_KEY.to_string())),
                "tooltip with shipped GFX_tiled_window_1b_thin_border must never draw raw solid rectangles"
            );
            assert!(
                live_sink.map.keys().any(|k| matches!(
                    k,
                    TexKey::Sprite(p) if p.contains("tiled_window_1b_thin_border")
                )),
                "expected GFX_tiled_window_1b_thin_border sprite texture"
            );
            let lr = live.widgets[0].rect;
            assert!(lr.2 <= TOOLTIP_MAX_TEXT_WIDTH + 2.0 * TOOLTIP_PADDING + 1.0);

            // Tall multi-line tooltip (>128px height) exercises 9-slice corners + edges + tilingCenter interior
            // and plain title gets authentic HOI4 gold tint.
            let tall_content = TooltipContent::new(
                "National Stability",
                vec![
                    "Base Stability: §G+50.0%§!".into(),
                    "Ruling Party Popularity: §G+15.0%§!".into(),
                    "War Support Modifier: §Y+5.0%§!".into(),
                    "Consumer Goods Impact: §R-3.0%§!".into(),
                    "Factory Output: §G+10.0%§!".into(),
                    "Political Power Gain: §G+5.0%§!".into(),
                    "Daily Compliance Gain: §G+0.02%§!".into(),
                ],
            );
            let mut tall_sink = DummySink::new();
            let tall = build_tooltip_screen(
                &ui_live,
                &tall_content,
                (200.0, 200.0),
                (1280.0, 720.0),
                &mut tall_sink,
            );
            assert!(
                !tall_sink.map.contains_key(&TexKey::Sprite(SOLID_WHITE_KEY.to_string())),
                "tall tooltip must never draw raw solid rectangles"
            );
            assert!(
                tall.widgets[0].quads.len() >= 9,
                "expected >= 9 nine-slice quads (4 corners + edges + tilingCenter), got {}",
                tall.widgets[0].quads.len()
            );
            let first_title_quad = &tall.quads[tall.widgets[0].quads.len()];
            assert!(
                (first_title_quad.color[0] - TOOLTIP_TITLE_GOLD[0]).abs() < 1e-3
                    && (first_title_quad.color[1] - TOOLTIP_TITLE_GOLD[1]).abs() < 1e-3
                    && (first_title_quad.color[2] - TOOLTIP_TITLE_GOLD[2]).abs() < 1e-3,
                "expected plain tooltip title in authentic HOI4 gold, got {:?}",
                first_title_quad.color
            );
        }
    }
}





