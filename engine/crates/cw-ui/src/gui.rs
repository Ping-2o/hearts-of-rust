//! The `.gui` screen trees: `guiTypes = { containerWindowType =
//! { … } }` with the nested widget blocks.

use crate::gfx::plain_owned;
use cw_parser::{Doc, Format};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Recursive `*.<ext>` walk (interface/ has subdirectories —
/// 445 .gui files vs 123 at top level).
pub fn walk(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.filter_map(|e| e.ok()) {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().map(|x| x == ext).unwrap_or(false) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// The widget kinds (census-verified against all shipped .gui
/// files — see tests). Matching is CASE-INSENSITIVE: the shipped data
/// is inconsistent and the engine's own parser is too — `instantTextBoxType`
/// appears 1065 times but `instantTextboxType` 1669, plus `ButtonType` 104
/// and `checkboxType` 68.
pub const WIDGET_KINDS: &[&str] = &[
    "containerWindowType",
    "windowType",
    "background",
    "iconType",
    "instantTextBoxType",
    "textBoxType",
    "buttonType",
    "checkBoxType",
    "gridBoxType",
    "scrollbarType",
    "scrollableWindowType",
    "overlappingElementsBoxType",
    "progressBarType",
    "dropListType",
    "contextMenuType",
    "treeNodeListType",
    "templatesListType",
    "listViewType",
    "smoothListboxType",
    "listBoxType",
    "maskType",
    "textSpriteType",
    "editBoxType",
    "flowListType",
    "iconGridBoxType",
    // the remaining shipped spellings (guiButtonType is a button)
    "guiButtonType",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetKind(pub &'static str);

impl WidgetKind {
    /// Zero-allocation case-insensitive match against `WIDGET_KINDS`.
    pub fn from_key(k: &str) -> Option<WidgetKind> {
        WIDGET_KINDS
            .iter()
            .find(|w| w.eq_ignore_ascii_case(k))
            .map(|w| WidgetKind(w))
    }

    /// Is this widget a text box (`instantTextBoxType`, `textBoxType`, `editBoxType`)?
    pub fn is_text(&self) -> bool {
        self.0.eq_ignore_ascii_case("instantTextBoxType")
            || self.0.eq_ignore_ascii_case("textBoxType")
            || self.0.eq_ignore_ascii_case("editBoxType")
    }

    /// Is this widget a container `background = { … }` child widget?
    pub fn is_background(&self) -> bool {
        self.0.eq_ignore_ascii_case("background")
    }

    /// Is this widget a button (either shipped spelling)?
    pub fn is_button(&self) -> bool {
        self.0.eq_ignore_ascii_case("buttonType") || self.0.eq_ignore_ascii_case("guiButtonType")
    }

    /// Is this widget a grid box (`gridBoxType` or `iconGridBoxType`)?
    pub fn is_gridbox(&self) -> bool {
        self.0.eq_ignore_ascii_case("gridBoxType")
            || self.0.eq_ignore_ascii_case("iconGridBoxType")
    }

    /// Is this widget a scrollbar (`scrollbarType`)?
    pub fn is_scrollbar(&self) -> bool {
        self.0.eq_ignore_ascii_case("scrollbarType")
    }

    /// Is this widget a list box (`smoothListboxType`, `listBoxType`, `listViewType`)?
    pub fn is_list_box(&self) -> bool {
        self.0.eq_ignore_ascii_case("smoothListboxType")
            || self.0.eq_ignore_ascii_case("listBoxType")
            || self.0.eq_ignore_ascii_case("listViewType")
    }

    /// Is this widget an overlapping elements box (`overlappingElementsBoxType`)?
    pub fn is_overlapping_box(&self) -> bool {
        self.0.eq_ignore_ascii_case("overlappingElementsBoxType")
    }
}

/// One widget: kind + name + raw properties + children.
#[derive(Clone, Debug)]
pub struct Widget {
    pub kind: WidgetKind,
    pub props: BTreeMap<String, crate::gfx::Prop>,
    pub children: Vec<Widget>,
}

impl Widget {
    /// Case-insensitive property lookup (fast exact path, zero-alloc fallback).
    pub fn prop_ci(&self, key: &str) -> Option<&crate::gfx::Prop> {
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
            Some(crate::gfx::Prop::Scalar(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn name(&self) -> &str {
        self.scalar_ci("name").unwrap_or("")
    }

    pub fn scalar(&self, key: &str) -> Option<&str> {
        match self.props.get(key) {
            Some(crate::gfx::Prop::Scalar(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    /// `position = { x=… y=… }` (pixels).
    pub fn position(&self) -> Option<(f32, f32)> {
        self.xy("position")
    }

    pub fn size(&self) -> Option<(f32, f32)> {
        self.num_pair("size")
    }

    fn xy(&self, key: &str) -> Option<(f32, f32)> {
        let crate::gfx::Prop::List(l) = self.prop_ci(key)? else {
            return None;
        };
        parse_f32_pair(l, false)
    }

    fn num_pair(&self, key: &str) -> Option<(f32, f32)> {
        let crate::gfx::Prop::List(l) = self.prop_ci(key)? else {
            return None;
        };
        parse_f32_pair(l, true)
    }

    pub fn orientation(&self) -> &str {
        self.scalar_ci("orientation").unwrap_or("UPPER_LEFT")
    }

    pub fn origo(&self) -> &str {
        self.scalar_ci("origo").unwrap_or("UPPER_LEFT")
    }

    /// A length member with the percent marker: `(value, is_percent)`.
    /// Position members use `x`/`y` keys; SIZE members ship as
    /// `width`/`height` (5,651 `size = { width=… height=… }` blocks) —
    /// both aliases accepted case-insensitively, as well as scalar props
    /// (`maxWidth = 320`, `maxHeight = 24`).
    fn len_prop(&self, container: &str, key: &str) -> Option<(i32, bool)> {
        match self.prop_ci(container)? {
            crate::gfx::Prop::Scalar(s) => Some(crate::layout::len_of(s)),
            crate::gfx::Prop::List(list) => {
                let keys: &[&str] = match key {
                    "x" => &["x", "width"],
                    "y" => &["y", "height"],
                    _ => &[key],
                };
                // keyed members first (case-insensitive x=… / width=…)
                for item in list.iter() {
                    if let Some((k, v)) = item.split_once('=') {
                        let kt = k.trim();
                        if keys.iter().any(|cand| cand.eq_ignore_ascii_case(kt)) {
                            return Some(crate::layout::len_of(v));
                        }
                    }
                }
                // bare element order for x/y: first = x, second = y
                let idx = if key == "x" { 0 } else { 1 };
                list.iter()
                    .filter(|s| !s.contains('='))
                    .nth(idx)
                    .map(|v| crate::layout::len_of(v))
            }
        }
    }

    /// `position` with `%%` markers. A window that defines `show_position`
    /// PRESENTS itself at that position (`show_position` + `orientation`
    /// is the visible slot; `position` is the hidden/off-screen slot the
    /// open animation interpolates from).
    pub fn position_raw(&self) -> ((i32, bool), (i32, bool)) {
        (
            self.len_prop("show_position", "x")
                .or_else(|| self.len_prop("position", "x"))
                .unwrap_or((0, false)),
            self.len_prop("show_position", "y")
                .or_else(|| self.len_prop("position", "y"))
                .unwrap_or((0, false)),
        )
    }

    /// The raw `position` member, ignoring `show_position` (the closed
    /// state — used by the open/close animation, not by layout).
    pub fn hidden_position_raw(&self) -> ((i32, bool), (i32, bool)) {
        (
            self.len_prop("position", "x").unwrap_or((0, false)),
            self.len_prop("position", "y").unwrap_or((0, false)),
        )
    }

    /// `size` with `%%` markers, negative non-percent inset resolution
    /// (`width = -20` → `(parent_w - 20).max(0)`), and `maxWidth`/`maxHeight`
    /// clamps via `layout::size_axis` (`sub_102658bd0`).
    pub fn size_raw(&self, parent: (i32, i32)) -> (i32, i32) {
        let (w_raw, w_pct) = self.len_prop("size", "x").unwrap_or((0, false));
        let (h_raw, h_pct) = self.len_prop("size", "y").unwrap_or((0, false));
        let w = if !w_pct && w_raw < 0 {
            (parent.0 + w_raw).max(0)
        } else {
            w_raw
        };
        let h = if !h_pct && h_raw < 0 {
            (parent.1 + h_raw).max(0)
        } else {
            h_raw
        };
        let maxw = self.len_prop("maxWidth", "x");
        let maxh = self.len_prop("maxHeight", "y");
        (
            crate::layout::size_axis(w, parent.0, w_pct, None, maxw),
            crate::layout::size_axis(h, parent.1, h_pct, None, maxh),
        )
    }

    /// Does the `size` member carry an explicit x (resp. y)?
    pub fn has_size_x(&self) -> bool {
        self.len_prop("size", "x").is_some()
    }

    pub fn has_size_y(&self) -> bool {
        self.len_prop("size", "y").is_some()
    }

    /// The widget's rect inside `parent` — **the engine's own law**
    /// (`layout.rs` = the `sub_102658930`/`sub_102658bd0` port):
    /// `top_left = parent.top_left + position(%) +
    /// oriented(size, ORIGO) + originated(parent_size, ORIENTATION)`.
    pub fn anchored_pos(&self, parent: (f32, f32, f32, f32), size: (f32, f32)) -> (f32, f32) {
        let (px, py, pw, ph) = parent;
        let o = crate::layout::Orientation::parse(self.orientation());
        let origo = self
            .scalar_ci("origo")
            .map(crate::layout::Orientation::parse)
            .unwrap_or(crate::layout::Orientation::UpperLeft);
        let ((x, x_pct), (y, y_pct)) = self.position_raw();
        let x = if x_pct { crate::layout::percent(x, pw as i32) } else { x };
        let y = if y_pct { crate::layout::percent(y, ph as i32) } else { y };
        let (dx, dy) = crate::layout::anchored_pos(
            (x, y),
            (size.0 as i32, size.1 as i32),
            (pw as i32, ph as i32),
            o,
            origo,
        );
        (px + dx as f32, py + dy as f32)
    }

    /// The sprite reference (`spriteType` or `quadTextureSprite`, case-insensitive).
    /// Note: `background = { … }` is parsed as a child widget (`WidgetKind("background")`),
    /// not a scalar prop.
    pub fn sprite(&self) -> Option<&str> {
        self.scalar_ci("spriteType")
            .or_else(|| self.scalar_ci("quadTextureSprite"))
    }

    pub fn font(&self) -> Option<&str> {
        self.scalar_ci("font")
    }

    pub fn text_key(&self) -> Option<&str> {
        self.scalar_ci("text")
    }

    pub fn always_transparent(&self) -> bool {
        self.bool_ci("alwaystransparent")
    }

    pub fn center_position(&self) -> bool {
        self.bool_ci("centerposition")
    }

    pub fn is_hidden(&self) -> bool {
        self.bool_ci("hide")
    }

    pub fn clipping(&self) -> bool {
        self.bool_ci("clipping")
    }

    pub fn scale(&self) -> f32 {
        self.scalar_ci("scale")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(1.0)
    }

    pub fn frame(&self) -> Option<u32> {
        self.scalar_ci("frame")
            .and_then(|s| s.trim().parse::<u32>().ok())
    }

    pub fn button_text(&self) -> Option<&str> {
        self.scalar_ci("buttonText")
    }

    pub fn button_font(&self) -> Option<&str> {
        self.scalar_ci("buttonFont")
    }

    pub fn vertical_alignment(&self) -> &str {
        self.scalar_ci("vertical_alignment").unwrap_or("top")
    }

    pub fn fixed_size(&self) -> bool {
        self.bool_ci("fixedsize")
    }

    pub fn truncate(&self) -> bool {
        self.bool_ci("truncate")
    }

    /// `borderSize = { x=… y=… }` (case-insensitive, default `(0.0, 0.0)`).
    pub fn border_size(&self) -> (f32, f32) {
        self.xy("borderSize").unwrap_or((0.0, 0.0))
    }

    /// `slotsize = { width=… height=… }` (or `x=… y=…`) for `gridBoxType`
    /// (`CGridBoxType+0x124`, `sub_1026b3f30` token `0x26b`). Defaults to `(0.0, 0.0)`.
    pub fn slot_size(&self) -> (f32, f32) {
        self.num_pair("slotsize").unwrap_or((0.0, 0.0))
    }

    /// `max_slots_horizontal = N` (or `max_slots = { x=N … }`) for `gridBoxType`
    /// (`CGridBoxType+0x188`, `sub_1026b3c80` default `-1` = unbounded -> `0`).
    pub fn max_slots_horizontal(&self) -> u32 {
        if let Some(n) = self
            .scalar_ci("max_slots_horizontal")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            return n.max(0) as u32;
        }
        self.num_pair("max_slots")
            .map(|(x, _)| x.max(0.0) as u32)
            .unwrap_or(0)
    }

    /// `max_slots_vertical = N` (or `max_slots = { … y=N }`) for `gridBoxType`
    /// (`CGridBoxType+0x18c`, `sub_1026b3c80` default `-1` = unbounded -> `0`).
    pub fn max_slots_vertical(&self) -> u32 {
        if let Some(n) = self
            .scalar_ci("max_slots_vertical")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            return n.max(0) as u32;
        }
        self.num_pair("max_slots")
            .map(|(_, y)| y.max(0.0) as u32)
            .unwrap_or(0)
    }

    /// `add_horizontal = yes|no` for `gridBoxType`.
    /// Defaults to `true` (`CGridBoxType::CGridBoxType` at `0x1026b3c80` sets `+0x198 = 1`).
    pub fn add_horizontal(&self) -> bool {
        self.scalar_ci("add_horizontal")
            .map(|v| !v.eq_ignore_ascii_case("no") && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true)
    }

    /// `verticalScrollbar = "<name>"` on scrollable containers (`0x10306e5ed`).
    pub fn vertical_scrollbar(&self) -> Option<&str> {
        self.scalar_ci("verticalScrollbar")
    }

    /// `horizontalScrollbar = "<name>"` on scrollable containers.
    pub fn horizontal_scrollbar(&self) -> Option<&str> {
        self.scalar_ci("horizontalScrollbar")
    }

    /// The widget's own tooltip loc key, in engine priority order.
    ///
    /// Census of the shipped `interface/**/*.gui` files: `pdx_tooltip`
    /// (851), `tooltip` (176), `context_aware_tooltip` (48),
    /// `pdx_tooltip_delayed` (46), `tooltiptext` (4), `delayedtooltiptext`
    /// (4), `pdx_disabled_tooltip(_delayed)` (2 each), `bound_tooltip` (1).
    /// All of them are loc keys resolved through `LocDb` at draw time; the
    /// delayed/disabled variants differ only in *when* the engine shows them.
    pub fn tooltip_key(&self) -> Option<&str> {
        self.scalar_ci("pdx_tooltip")
            .or_else(|| self.scalar_ci("tooltip"))
            .or_else(|| self.scalar_ci("tooltip_text"))
            .or_else(|| self.scalar_ci("tooltiptext"))
            .or_else(|| self.scalar_ci("context_aware_tooltip"))
            .or_else(|| self.scalar_ci("pdx_tooltip_delayed"))
            .or_else(|| self.scalar_ci("delayedtooltiptext"))
            .or_else(|| self.scalar_ci("pdx_disabled_tooltip"))
            .or_else(|| self.scalar_ci("pdx_disabled_tooltip_delayed"))
            .or_else(|| self.scalar_ci("bound_tooltip"))
    }

    /// `multiline = yes|no` (default `yes`): `no` keeps the text on one line
    /// instead of word-wrapping (184 shipped uses, mostly `no`).
    pub fn multiline(&self) -> bool {
        self.scalar_ci("multiline")
            .map(|v| !v.eq_ignore_ascii_case("no") && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true)
    }

    /// `dontrender = yes`: the widget occupies layout space but is never
    /// drawn (53 uses in the shipped `.gui` files, mostly invisible spacers
    /// and hit areas).
    pub fn dont_render(&self) -> bool {
        self.bool_ci("dontrender")
    }

    /// `text_color_code = g|L|…`: a one-letter `§` color code that tints the
    /// whole text box when the text carries no explicit code of its own
    /// (148 uses in the shipped `.gui` files).
    pub fn text_color_code(&self) -> Option<&str> {
        self.scalar_ci("text_color_code")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// `slider = "<child name>"` on a `scrollbarType` (the draggable thumb).
    pub fn slider_name(&self) -> Option<&str> {
        self.scalar_ci("slider")
    }

    /// `track = "<child name>"` on a `scrollbarType` (the track sprite).
    pub fn track_name(&self) -> Option<&str> {
        self.scalar_ci("track")
    }

    /// `leftbutton` / `rightbutton` child names of a `scrollbarType`.
    pub fn left_button_name(&self) -> Option<&str> {
        self.scalar_ci("leftbutton")
    }

    pub fn right_button_name(&self) -> Option<&str> {
        self.scalar_ci("rightbutton")
    }

    fn f32_ci(&self, key: &str, default: f32) -> f32 {
        self.scalar_ci(key)
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    }

    /// `minValue` of a `scrollbarType` (default `0`).
    pub fn scroll_min_value(&self) -> f32 {
        self.f32_ci("minValue", 0.0)
    }

    /// `maxValue` of a `scrollbarType` (default `1`).
    pub fn scroll_max_value(&self) -> f32 {
        self.f32_ci("maxValue", 1.0)
    }

    /// `stepSize` of a `scrollbarType` (default `0` = continuous).
    pub fn scroll_step_size(&self) -> f32 {
        self.f32_ci("stepSize", 0.0)
    }

    /// `startValue` of a `scrollbarType` (default `0`).
    pub fn scroll_start_value(&self) -> f32 {
        self.f32_ci("startValue", 0.0)
    }

    /// `scroll_speed` (wheel / arrow step in pixels) of a `scrollbarType`.
    pub fn scroll_speed(&self) -> f32 {
        self.f32_ci("scroll_speed", 40.0)
    }

    /// `priority` of a `scrollbarType` (higher wins when several are bound).
    pub fn scroll_priority(&self) -> i32 {
        self.scalar_ci("priority")
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0)
    }

    /// `horizontal = 1|0` on a `scrollbarType` (`true` = horizontal).
    pub fn scroll_horizontal(&self) -> bool {
        self.scalar_ci("horizontal")
            .map(|v| {
                let t = v.trim();
                t == "1" || t.eq_ignore_ascii_case("yes") || t.eq_ignore_ascii_case("true")
            })
            .unwrap_or(false)
    }

    /// `buttonsize = { x=… y=… }` (or `width/height`) on a `scrollbarType`.
    pub fn button_size(&self) -> (f32, f32) {
        self.num_pair("buttonsize").unwrap_or((0.0, 0.0))
    }

    /// `sliderSize = { x=… y=… }` (or `width/height`) on a `scrollbarType`.
    pub fn slider_size(&self) -> (f32, f32) {
        self.num_pair("sliderSize").unwrap_or((0.0, 0.0))
    }

    /// `spacing = <f32>` for `overlappingElementsBoxType` / `smoothListboxType` / `listBoxType`
    /// (case-insensitive, defaults to `0.0`).
    pub fn spacing(&self) -> f32 {
        self.scalar_ci("spacing")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0)
    }

    /// `first_size = { width=… height=… }` (or `x=… y=…`, case-insensitive).
    pub fn first_size(&self) -> Option<(f32, f32)> {
        self.num_pair("first_size")
    }

    /// `format = left|center|right|UPPER_LEFT|…` (case-insensitive).
    pub fn format_ci(&self) -> Option<&str> {
        self.scalar_ci("format")
    }

    /// `margin = { left=… top=… right=… bottom=… }` (sparse, case-insensitive).
    /// Returns `(left, top, right, bottom)`, defaulting absent sides to `0.0`.
    pub fn margin(&self) -> (f32, f32, f32, f32) {
        let Some(crate::gfx::Prop::List(l)) = self.prop_ci("margin") else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let (mut left, mut top, mut right, mut bottom) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for e in l {
            if let Some((k, v)) = e.split_once('=') {
                let kt = k.trim();
                if let Ok(n) = v.trim().parse::<f32>() {
                    if kt.eq_ignore_ascii_case("left") {
                        left = n;
                    } else if kt.eq_ignore_ascii_case("top") {
                        top = n;
                    } else if kt.eq_ignore_ascii_case("right") {
                        right = n;
                    } else if kt.eq_ignore_ascii_case("bottom") {
                        bottom = n;
                    }
                }
            }
        }
        (left, top, right, bottom)
    }

    fn bool_ci(&self, key: &str) -> bool {
        self.scalar_ci(key)
            .map(|v| v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }
}

fn parse_f32_pair(l: &[String], strip_pct: bool) -> Option<(f32, f32)> {
    let parse_v = |s: &str| -> Option<f32> {
        let t = s.trim();
        let t = if strip_pct { t.trim_end_matches('%').trim() } else { t };
        t.parse::<f32>().ok()
    };
    let mut x = None;
    let mut y = None;
    for e in l {
        if let Some((k, v)) = e.split_once('=') {
            let kt = k.trim();
            if kt.eq_ignore_ascii_case("x") || kt.eq_ignore_ascii_case("width") {
                x = parse_v(v);
            } else if kt.eq_ignore_ascii_case("y") || kt.eq_ignore_ascii_case("height") {
                y = parse_v(v);
            }
        }
    }
    if let (Some(x), Some(y)) = (x, y) {
        return Some((x, y));
    }
    let mut bare = l.iter().filter(|s| !s.contains('='));
    let bx = parse_v(bare.next()?)?;
    let by = parse_v(bare.next()?)?;
    Some((bx, by))
}

/// A parsed `.gui` file: the top-level windows by name.
#[derive(Default)]
pub struct GuiDb {
    pub windows: BTreeMap<String, Widget>,
    pub widget_census: BTreeMap<String, usize>,
    pub parse_errors: Vec<String>,
    pub files: usize,
    /// `@`-constant definitions per file (the .gui dialect's own
    /// substitution layer — `@combat_column = 260` then
    /// `size = { width = @combat_column … }`).
    pub constants: BTreeMap<String, BTreeMap<String, String>>,
}

#[inline]
fn trim_ascii(mut b: &[u8]) -> &[u8] {
    while let Some(&first) = b.first() {
        if matches!(first, b' ' | b'\t' | b'\r') {
            b = &b[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = b.last() {
        if matches!(last, b' ' | b'\t' | b'\r') {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

/// The `@name = value` definition lines of one .gui file (the
/// engine's gui loader reads them before substituting into the
/// widget blocks). Values are plain scalars or quoted strings; a
/// trailing `#` comment is stripped.
pub fn scan_constants(data: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !data.contains(&b'@') {
        return out;
    }
    for line in data.split(|&b| b == b'\n') {
        let mut s = trim_ascii(line);
        if let Some(rest) = s.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
            s = trim_ascii(rest);
        }
        let Some(rest) = s.strip_prefix(b"@") else {
            continue;
        };
        let Some(eq) = rest.iter().position(|&b| b == b'=') else {
            continue;
        };
        let name_bytes = trim_ascii(&rest[..eq]);
        if name_bytes.is_empty()
            || !name_bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            continue;
        }
        let mut val_bytes = &rest[eq + 1..];
        if let Some(h) = val_bytes.iter().position(|&b| b == b'#') {
            val_bytes = &val_bytes[..h];
        }
        val_bytes = trim_ascii(val_bytes);
        while val_bytes.first() == Some(&b'"') {
            val_bytes = &val_bytes[1..];
        }
        while val_bytes.last() == Some(&b'"') {
            val_bytes = &val_bytes[..val_bytes.len() - 1];
        }
        val_bytes = trim_ascii(val_bytes);
        if !val_bytes.is_empty() {
            let name = String::from_utf8_lossy(name_bytes).into_owned();
            let val = String::from_utf8_lossy(val_bytes).into_owned();
            out.insert(name, val);
        }
    }
    out
}

/// Substitute a prop value: `@Name` → the constant (missing → the
/// raw string, which parses to 0 downstream like the engine's
/// error path).
fn subst(s: &str, consts: &BTreeMap<String, String>) -> String {
    if !consts.is_empty() {
        if let Some(name) = s.strip_prefix('@') {
            if let Some(v) = consts.get(name) {
                return v.clone();
            }
        }
    }
    s.to_string()
}

struct GuiFileOutcome {
    path_str: String,
    windows: Vec<(String, Widget)>,
    census: BTreeMap<String, usize>,
    consts: BTreeMap<String, String>,
}

impl GuiDb {
    pub fn load_dir(interface_dir: &Path) -> Result<GuiDb, String> {
        let mut files: Vec<_> = walk(interface_dir, "gui");
        files.sort();
        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(files.len().max(1));
        let next = AtomicUsize::new(0);
        let per_thread: Vec<Vec<(usize, Result<GuiFileOutcome, Option<String>>)>> =
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(n_threads);
                for _ in 0..n_threads {
                    handles.push(s.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= files.len() {
                                break;
                            }
                            local.push((i, parse_gui_file(&files[i])));
                        }
                        local
                    }));
                }
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });

        let mut ordered: Vec<(usize, Result<GuiFileOutcome, Option<String>>)> =
            per_thread.into_iter().flatten().collect();
        ordered.sort_unstable_by_key(|(i, _)| *i);

        let mut db = GuiDb::default();
        for (_, res) in ordered {
            match res {
                Ok(outcome) => {
                    db.files += 1;
                    for (k, n) in outcome.census {
                        *db.widget_census.entry(k).or_default() += n;
                    }
                    for (name, w) in outcome.windows {
                        db.windows.insert(name, w);
                    }
                    db.constants.insert(outcome.path_str, outcome.consts);
                }
                Err(Some(parse_err)) => {
                    db.parse_errors.push(parse_err);
                }
                Err(None) => {}
            }
        }
        Ok(db)
    }

    pub fn load_file(&mut self, path: &Path) -> Result<(), String> {
        match parse_gui_file(path) {
            Ok(outcome) => {
                self.files += 1;
                for (k, n) in outcome.census {
                    *self.widget_census.entry(k).or_default() += n;
                }
                for (name, w) in outcome.windows {
                    self.windows.insert(name, w);
                }
                self.constants.insert(outcome.path_str, outcome.consts);
                Ok(())
            }
            Err(Some(e)) => {
                self.parse_errors.push(e.clone());
                Err(e)
            }
            Err(None) => Err(format!("{}: read failed", path.display())),
        }
    }
}

/// Parse one `.gui` file. Returns `Err(Some(msg))` for parse errors (recorded
/// into `GuiDb::parse_errors`) and `Err(None)` for I/O errors (matches prior
/// `load_dir` behavior).
fn parse_gui_file(path: &Path) -> Result<GuiFileOutcome, Option<String>> {
    let data = std::fs::read(path).map_err(|_| None)?;
    let consts = scan_constants(&data);
    let parsed = cw_parser::text::parse(&data, 0)
        .map_err(|e| Some(format!("{}: {e}", path.display())))?;
    let path_str = path.to_string_lossy().into_owned();
    let doc = Doc {
        path: path_str.clone(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    };
    let mut windows = Vec::new();
    let mut census = BTreeMap::new();
    for root_member in doc.members_ro(doc.root()) {
        for block in doc.members_ro(root_member.idx) {
            let Some(kind_key) = block.key else { continue };
            let Some(kind) = WidgetKind::from_key(kind_key) else { continue };
            let w = parse_widget(&doc, block.idx, kind, &consts);
            count_tree(&w, &mut census);
            let name = w.name().to_string();
            if !name.is_empty() {
                windows.push((name, w));
            }
        }
    }
    Ok(GuiFileOutcome { path_str, windows, census, consts })
}

fn count_tree(w: &Widget, census: &mut BTreeMap<String, usize>) {
    *census.entry(w.kind.0.to_string()).or_default() += 1;
    for c in &w.children {
        count_tree(c, census);
    }
}

fn parse_widget(doc: &Doc, idx: u32, kind: WidgetKind, consts: &BTreeMap<String, String>) -> Widget {
    let mut props = BTreeMap::new();
    let mut children = Vec::new();
    for m in doc.members_ro(idx) {
        let node = &doc.nodes[m.idx as usize];
        if let Some(k) = m.key {
            if let Some(ck) = WidgetKind::from_key(k) {
                if doc.is_container(m.idx) {
                    children.push(parse_widget(doc, m.idx, ck, consts));
                    continue;
                }
            }
            if node.nkids > 0 {
                // Preserve BOTH keyed members (`width=100`, `top=14`) and bare
                // elements (`4`) in exact document order without dropping keys.
                let elems: Vec<String> = doc
                    .members_ro(m.idx)
                    .map(|e| {
                        let raw = plain_owned(doc, e.idx);
                        let val = subst(&raw, consts);
                        match e.key {
                            Some(ek) => format!("{ek}={val}"),
                            None => val,
                        }
                    })
                    .collect();
                props.insert(k.to_string(), crate::gfx::Prop::List(elems));
            } else {
                let v = plain_owned(doc, m.idx);
                props.insert(k.to_string(), crate::gfx::Prop::Scalar(subst(&v, consts)));
            }
        } else {
            let e = plain_owned(doc, m.idx);
            props
                .entry("elements".to_string())
                .and_modify(|v| {
                    if let crate::gfx::Prop::List(l) = v {
                        l.push(e.clone());
                    }
                })
                .or_insert_with(|| crate::gfx::Prop::List(vec![e]));
        }
    }
    Widget { kind, props, children }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_gui_snippet(src: &str) -> BTreeMap<String, Widget> {
        let consts = scan_constants(src.as_bytes());
        let parsed = cw_parser::text::parse(src.as_bytes(), 0).expect("parse");
        let doc = Doc {
            path: "test.gui".into(),
            data: src.as_bytes().to_vec(),
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        let mut windows = BTreeMap::new();
        for root_member in doc.members_ro(doc.root()) {
            for block in doc.members_ro(root_member.idx) {
                let Some(kind_key) = block.key else { continue };
                let Some(kind) = WidgetKind::from_key(kind_key) else { continue };
                let w = parse_widget(&doc, block.idx, kind, &consts);
                let name = w.name().to_string();
                if !name.is_empty() {
                    windows.insert(name, w);
                }
            }
        }
        windows
    }

    #[test]
    fn background_widget_origo_keyed_props_and_helpers() {
        let wins = parse_gui_snippet(
            r#"
            guiTypes = {
                containerWindowType = {
                    name = "ingamemenu"
                    size = { height=50 width=100 }
                    position = { y=10 x=20 }
                    Orientation = center
                    Origo = center
                    margin = { top=14 bottom=13 }
                    clipping = yes
                    alwaystransparent = yes
                    hide = no

                    background = {
                        name = "bg"
                        quadTextureSprite = "GFX_tiled_bg"
                    }

                    buttonType = {
                        name = "resume_btn"
                        spriteType = "GFX_btn"
                        buttonText = "MENU_RESUME"
                        buttonFont = "hoi_18mbs"
                        frame = 2
                        scale = 0.75
                        centerPosition = yes
                    }

                    textBoxType = {
                        name = "legacy_txt"
                        font = "hoi_16mbs"
                        text = "HELLO"
                        vertical_alignment = center
                        fixedSize = yes
                        truncate = yes
                        borderSize = { x=4 y=6 }
                    }

                    containerWindowType = {
                        name = "inset_child"
                        size = { width=-20 height=-98 }
                    }
                }
            }
            "#,
        );
        let win = wins.get("ingamemenu").expect("ingamemenu");
        // Swapped key order preserved!
        assert_eq!(win.size(), Some((100.0, 50.0)));
        assert_eq!(win.position(), Some((20.0, 10.0)));
        assert_eq!(win.size_raw((1000, 800)), (100, 50));
        // Case-insensitive Origo = center centers the 100x50 box in 1000x800
        assert_eq!(win.anchored_pos((0.0, 0.0, 1000.0, 800.0), (100.0, 50.0)), (470.0, 385.0));
        assert_eq!(win.margin(), (0.0, 14.0, 0.0, 13.0));
        assert!(win.clipping());
        assert!(win.always_transparent());
        assert!(!win.is_hidden());
        // background is a child widget, not a scalar prop on container
        assert_eq!(win.sprite(), None);
        let bg = win.children.iter().find(|c| c.kind.is_background()).expect("background child");
        assert_eq!(bg.name(), "bg");
        assert_eq!(bg.sprite(), Some("GFX_tiled_bg"));

        let btn = win.children.iter().find(|c| c.name() == "resume_btn").expect("btn");
        assert!(btn.kind.is_button());
        assert_eq!(btn.button_text(), Some("MENU_RESUME"));
        assert_eq!(btn.button_font(), Some("hoi_18mbs"));
        assert_eq!(btn.frame(), Some(2));
        assert_eq!(btn.scale(), 0.75);
        assert!(btn.center_position());

        let txt = win.children.iter().find(|c| c.name() == "legacy_txt").expect("txt");
        assert!(txt.kind.is_text());
        assert_eq!(txt.vertical_alignment(), "center");
        assert!(txt.fixed_size());
        assert!(txt.truncate());
        assert_eq!(txt.border_size(), (4.0, 6.0));

        let inset = win.children.iter().find(|c| c.name() == "inset_child").expect("inset");
        assert_eq!(inset.size_raw((1000, 800)), (980, 702));
        assert_eq!(inset.size_raw((10, 50)), (0, 0));
    }

    #[test]
    fn gridbox_and_scrollbar_helpers() {
        let wins = parse_gui_snippet(
            r#"
            guiTypes = {
                containerWindowType = {
                    name = "list_panel"
                    verticalScrollbar = "right_vertical_slider"

                    gridBoxType = {
                        name = "items_grid"
                        slotsize = { width = 247 height = 69 }
                        max_slots_horizontal = 2
                        max_slots_vertical = 5
                    }

                    gridBoxType = {
                        name = "vertical_grid"
                        slotsize = { x = 60 y = 40 }
                        max_slots = { x = 3 y = 4 }
                        add_horizontal = no
                    }

                    scrollbarType = {
                        name = "right_vertical_slider"
                    }
                }
            }
            "#,
        );
        let panel = wins.get("list_panel").expect("list_panel");
        assert_eq!(panel.vertical_scrollbar(), Some("right_vertical_slider"));

        let grid = panel.children.iter().find(|c| c.name() == "items_grid").expect("grid");
        assert!(grid.kind.is_gridbox());
        assert_eq!(grid.slot_size(), (247.0, 69.0));
        assert_eq!(grid.max_slots_horizontal(), 2);
        assert_eq!(grid.max_slots_vertical(), 5);
        assert!(grid.add_horizontal());

        let vgrid = panel.children.iter().find(|c| c.name() == "vertical_grid").expect("vgrid");
        assert_eq!(vgrid.slot_size(), (60.0, 40.0));
        assert_eq!(vgrid.max_slots_horizontal(), 3);
        assert_eq!(vgrid.max_slots_vertical(), 4);
        assert!(!vgrid.add_horizontal());

        let sb = panel.children.iter().find(|c| c.name() == "right_vertical_slider").expect("sb");
        assert!(sb.kind.is_scrollbar());
    }

    #[test]
    fn scrollbar_and_tooltip_helpers() {
        let wins = parse_gui_snippet(
            r#"
            guiTypes = {
                containerWindowType = {
                    name = "scroll_host"
                    horizontalScrollbar = "h_slider"
                    scrollbarType = {
                        name = "v_slider"
                        slider = "thumb"
                        track = "track"
                        leftbutton = "down"
                        rightbutton = "up"
                        minValue = 0
                        maxValue = 10
                        stepSize = 0.5
                        startValue = 2
                        scroll_speed = 60
                        priority = 100
                        horizontal = 1
                        sliderSize = { x = 12 y = 12 }
                        buttonsize = { x = 16 y = 16 }
                        tooltip = "SCROLL_TIP"
                    }
                }
            }
            "#,
        );
        let host = wins.get("scroll_host").expect("host");
        assert_eq!(host.horizontal_scrollbar(), Some("h_slider"));
        let sb = host.children.iter().find(|c| c.name() == "v_slider").expect("sb");
        assert_eq!(sb.slider_name(), Some("thumb"));
        assert_eq!(sb.track_name(), Some("track"));
        assert_eq!(sb.left_button_name(), Some("down"));
        assert_eq!(sb.right_button_name(), Some("up"));
        assert_eq!(sb.scroll_min_value(), 0.0);
        assert_eq!(sb.scroll_max_value(), 10.0);
        assert_eq!(sb.scroll_step_size(), 0.5);
        assert_eq!(sb.scroll_start_value(), 2.0);
        assert_eq!(sb.scroll_speed(), 60.0);
        assert_eq!(sb.scroll_priority(), 100);
        assert!(sb.scroll_horizontal());
        assert_eq!(sb.slider_size(), (12.0, 12.0));
        assert_eq!(sb.button_size(), (16.0, 16.0));
        assert_eq!(sb.tooltip_key(), Some("SCROLL_TIP"));
    }

    #[test]
    fn listbox_overlapping_spacing_first_size_and_format_helpers() {
        let wins = parse_gui_snippet(
            r#"
            guiTypes = {
                containerWindowType = {
                    name = "dynamic_host"

                    smoothListBoxType = {
                        name = "traits_list"
                        size = { x = 400 y = 300 }
                        spacing = 4.5
                        first_size = { width = 400 height = 42 }
                    }

                    listboxType = {
                        name = "legacy_list"
                        size = { x = 200 y = 100 }
                    }

                    listViewType = {
                        name = "view_list"
                    }

                    OverlappingElementsBoxType = {
                        name = "flags_row"
                        size = { x = 220 y = 32 }
                        Format = center
                        spacing = 1.5
                    }
                }
            }
            "#,
        );
        let host = wins.get("dynamic_host").expect("dynamic_host");
        let smooth = host.children.iter().find(|c| c.name() == "traits_list").expect("traits_list");
        assert!(smooth.kind.is_list_box());
        assert!(!smooth.kind.is_overlapping_box());
        assert_eq!(smooth.spacing(), 4.5);
        assert_eq!(smooth.first_size(), Some((400.0, 42.0)));
        assert_eq!(smooth.format_ci(), None);

        let legacy = host.children.iter().find(|c| c.name() == "legacy_list").expect("legacy_list");
        assert!(legacy.kind.is_list_box());
        assert_eq!(legacy.spacing(), 0.0);
        assert_eq!(legacy.first_size(), None);

        let lview = host.children.iter().find(|c| c.name() == "view_list").expect("view_list");
        assert!(lview.kind.is_list_box());

        let overlap = host.children.iter().find(|c| c.name() == "flags_row").expect("flags_row");
        assert!(overlap.kind.is_overlapping_box());
        assert!(!overlap.kind.is_list_box());
        assert_eq!(overlap.spacing(), 1.5);
        assert_eq!(overlap.format_ci(), Some("center"));
    }

    #[test]
    fn tooltip_priority_dontrender_and_text_color_code() {
        let wins = parse_gui_snippet(
            r#"
            guiTypes = {
                containerWindowType = {
                    name = "host"
                    pdx_tooltip = "PDX_TIP"
                    tooltip = "PLAIN_TIP"
                    dontrender = yes

                    instantTextBoxType = {
                        name = "colored"
                        font = "hoi_16mbs"
                        text = "HELLO"
                        text_color_code = g
                    }
                }
            }
            "#,
        );
        let w = wins.get("host").expect("host");
        // pdx_tooltip wins over the plain tooltip key.
        assert_eq!(w.tooltip_key(), Some("PDX_TIP"));
        assert!(w.dont_render());
        let t = w.children.iter().find(|c| c.name() == "colored").expect("text");
        assert_eq!(t.text_color_code(), Some("g"));
        assert!(!t.dont_render());
    }
}
