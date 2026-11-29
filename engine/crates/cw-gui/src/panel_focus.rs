//! Interactive National Focus Tree panel (`panel_focus`).
//!
//! Renders a country's national focus tree from `cw_world::World::focus_db`
//! into a [`Screen`] draw list with orthogonal prerequisite connectors,
//! mutually-exclusive links, pan/zoom frustum culling, sprite/icon resolution,
//! progress bars, BMFont labels, hit-testable node widgets, and tooltips.

use crate::screens::{LoadedFont, Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::loc::{styled_runs, LocDb};
use cw_ui::{Rgba, SpriteDef, SpriteKind};
use cw_world::runtime::FOCUS_POINT_DAYS;
use cw_world::{Focus, FocusDb, FocusTree, World};
use std::collections::{HashMap, HashSet};

/// Persistent UI interaction state for the National Focus Tree panel.
#[derive(Clone, Debug)]
pub struct FocusPanelState {
    pub pan: (f32, f32),
    pub zoom: f32,
    pub hovered_focus: Option<String>,
    pub selected_focus: Option<String>,
}

impl Default for FocusPanelState {
    fn default() -> Self {
        Self {
            pan: (0.0, 0.0),
            zoom: 1.0,
            hovered_focus: None,
            selected_focus: None,
        }
    }
}

impl FocusPanelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan.0 += dx;
        self.pan.1 += dy;
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(0.35, 2.5);
    }
}

/// High-level action produced by interacting with the focus panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FocusPanelAction {
    None,
    SelectFocus(String),
    CancelFocus,
    Close,
}

/// Computed availability/completion state of one focus node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FocusStatus {
    Completed,
    InProgress(f32),
    Available,
    Unavailable,
    MutuallyExclusiveLocked,
}

/// Laid-out view model for one node in a country's focus tree.
#[derive(Clone, Debug)]
pub struct FocusNodeView {
    pub id: String,
    pub name: String,
    pub icon_sprite: String,
    pub grid_x: f32,
    pub grid_y: f32,
    pub cost_days: f32,
    pub status: FocusStatus,
    pub prerequisites: Vec<Vec<String>>,
    pub mutually_exclusive: Vec<String>,
}

/// Pick the active focus tree for `tag` (explicit country match, else `generic_focus`, else first).
fn pick_focus_tree<'a>(db: &'a FocusDb, tag: &str) -> Option<&'a FocusTree> {
    if let Some(t) = db
        .trees
        .iter()
        .find(|t| t.countries.iter().any(|c| c.eq_ignore_ascii_case(tag)))
    {
        return Some(t);
    }
    if let Some(t) = db
        .trees
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case("generic_focus"))
    {
        return Some(t);
    }
    if let Some(t) = db
        .trees
        .iter()
        .find(|t| t.id.to_ascii_lowercase().contains("generic"))
    {
        return Some(t);
    }
    db.trees.first()
}

/// Collect all focuses belonging to `tree`, including `shared_refs` and any
/// shared focuses chained off them via `relative_position_id` or `prerequisite`.
fn collect_tree_focuses<'a>(db: &'a FocusDb, tree: &'a FocusTree) -> Vec<&'a Focus> {
    let mut out: Vec<&'a Focus> = Vec::with_capacity(tree.focuses.len() + tree.shared_refs.len());
    let mut seen: HashSet<&'a str> = HashSet::new();

    for f in &tree.focuses {
        if !f.id.is_empty() && seen.insert(f.id.as_str()) {
            out.push(f);
        }
    }

    let mut shared_added = false;
    for r in &tree.shared_refs {
        if let Some(sf) = db.shared.get(r) {
            if seen.insert(sf.id.as_str()) {
                out.push(sf);
                shared_added = true;
            }
        }
    }

    // Pull in transitive shared focuses whose parent/prerequisite is already in the tree.
    if shared_added && !db.shared.is_empty() {
        let mut changed = true;
        while changed {
            changed = false;
            for sf in db.shared.values() {
                if seen.contains(sf.id.as_str()) {
                    continue;
                }
                let linked_rel = sf
                    .relative_position_id
                    .as_deref()
                    .is_some_and(|p| seen.contains(p));
                let linked_pre = sf
                    .prerequisites
                    .iter()
                    .any(|grp| grp.iter().any(|p| seen.contains(p.as_str())));
                if linked_rel || linked_pre {
                    seen.insert(sf.id.as_str());
                    out.push(sf);
                    changed = true;
                }
            }
        }
    }

    out
}

/// Cycle-safe recursive resolution of `(x, y)` through `relative_position_id` chains.
fn resolve_grid_pos<'a>(
    id: &'a str,
    by_id: &HashMap<&'a str, &'a Focus>,
    memo: &mut HashMap<&'a str, (f32, f32)>,
    visiting: &mut HashSet<&'a str>,
) -> (f32, f32) {
    if let Some(&pos) = memo.get(id) {
        return pos;
    }
    let Some(&f) = by_id.get(id) else {
        return (0.0, 0.0);
    };
    let own_x = f.x.unwrap_or(0.0) as f32;
    let own_y = f.y.unwrap_or(0.0) as f32;

    if !visiting.insert(id) {
        return (own_x, own_y);
    }

    let (base_x, base_y) = match f.relative_position_id.as_deref() {
        Some(parent_id) if !parent_id.is_empty() && parent_id != id => {
            if visiting.contains(parent_id) {
                (0.0, 0.0)
            } else if let Some((&canonical_parent, _)) = by_id.get_key_value(parent_id) {
                resolve_grid_pos(canonical_parent, by_id, memo, visiting)
            } else {
                (0.0, 0.0)
            }
        }
        _ => (0.0, 0.0),
    };

    visiting.remove(id);
    let resolved = (base_x + own_x, base_y + own_y);
    memo.insert(id, resolved);
    resolved
}

fn prettify_id(id: &str) -> String {
    id.split('_')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn localized_focus_name(id: &str, loc: &LocDb) -> String {
    loc.get(id)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| prettify_id(id))
}

/// Lay out all focuses in `tag`'s active national focus tree with resolved
/// `relative_position_id` coordinates and live completion/availability status.
pub fn layout_focus_tree(world: &World, tag: &str, loc: &LocDb) -> Vec<FocusNodeView> {
    let Some(tree) = pick_focus_tree(&world.focus_db, tag) else {
        return Vec::new();
    };
    let focuses = collect_tree_focuses(&world.focus_db, tree);
    if focuses.is_empty() {
        return Vec::new();
    }

    let mut by_id: HashMap<&str, &Focus> = HashMap::with_capacity(focuses.len());
    for &f in &focuses {
        by_id.insert(f.id.as_str(), f);
    }

    // Build symmetric mutually-exclusive adjacency map (lowercased keys).
    let mut mx_peers: HashMap<String, HashSet<String>> = HashMap::new();
    for &f in &focuses {
        let a = f.id.to_ascii_lowercase();
        for peer in &f.mutually_exclusive {
            let b = peer.to_ascii_lowercase();
            if b != a && !b.is_empty() {
                mx_peers.entry(a.clone()).or_default().insert(b.clone());
                mx_peers.entry(b).or_default().insert(a.clone());
            }
        }
    }

    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let completed: HashSet<String> = country_state
        .map(|st| {
            st.completed_focuses
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let active_focus_lc: Option<String> = country_state
        .and_then(|st| st.focus.as_ref())
        .map(|s| s.to_ascii_lowercase());
    let active_progress: f32 = country_state.map(|st| st.focus_progress as f32).unwrap_or(0.0);

    let mut memo: HashMap<&str, (f32, f32)> = HashMap::with_capacity(focuses.len());
    let mut visiting: HashSet<&str> = HashSet::new();
    let mut out = Vec::with_capacity(focuses.len());

    for &f in &focuses {
        let (grid_x, grid_y) = resolve_grid_pos(f.id.as_str(), &by_id, &mut memo, &mut visiting);
        let cost_days = (f.cost.unwrap_or(10).max(0) as f32) * (FOCUS_POINT_DAYS as f32);
        let id_lc = f.id.to_ascii_lowercase();

        let status = if completed.contains(&id_lc) {
            FocusStatus::Completed
        } else if active_focus_lc.as_deref() == Some(id_lc.as_str()) {
            let frac = if cost_days > 0.0 {
                (active_progress / cost_days).clamp(0.0, 1.0)
            } else {
                1.0
            };
            FocusStatus::InProgress(frac)
        } else {
            let mx_blocked = mx_peers.get(&id_lc).is_some_and(|peers| {
                peers.iter().any(|p| {
                    completed.contains(p) || active_focus_lc.as_deref() == Some(p.as_str())
                })
            });
            if mx_blocked {
                FocusStatus::MutuallyExclusiveLocked
            } else {
                let prereqs_met = f.prerequisites.iter().all(|group| {
                    group.is_empty()
                        || group
                            .iter()
                            .any(|req| completed.contains(&req.to_ascii_lowercase()))
                });
                if prereqs_met {
                    FocusStatus::Available
                } else {
                    FocusStatus::Unavailable
                }
            }
        };

        out.push(FocusNodeView {
            id: f.id.clone(),
            name: localized_focus_name(&f.id, loc),
            icon_sprite: f
                .icon
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "GFX_goal_unknown".to_string()),
            grid_x,
            grid_y,
            cost_days,
            status,
            prerequisites: f.prerequisites.clone(),
            mutually_exclusive: f.mutually_exclusive.clone(),
        });
    }

    out
}

/// Route a widget click inside the focus panel to a [`FocusPanelAction`].
pub fn handle_focus_click(widget_name: &str, world: &World, tag: &str) -> FocusPanelAction {
    if widget_name == "close_button" {
        return FocusPanelAction::Close;
    }
    if matches!(
        widget_name,
        "focus_cancel_button" | "cancel_focus" | "drop_focus_button"
    ) {
        return FocusPanelAction::CancelFocus;
    }
    if let Some(focus_id) = widget_name.strip_prefix("focus_node:") {
        let empty_loc = LocDb::default();
        let nodes = layout_focus_tree(world, tag, &empty_loc);
        if let Some(node) = nodes
            .iter()
            .find(|n| n.id.eq_ignore_ascii_case(focus_id))
        {
            if node.status == FocusStatus::Available {
                return FocusPanelAction::SelectFocus(node.id.clone());
            }
        }
    }
    FocusPanelAction::None
}

/// Build tooltip `(title, lines)` for a hovered focus node.
pub fn focus_tooltip_lines(
    world: &World,
    tag: &str,
    focus_id: &str,
    loc: &LocDb,
) -> (String, Vec<String>) {
    let nodes = layout_focus_tree(world, tag, loc);
    let Some(node) = nodes
        .iter()
        .find(|n| n.id.eq_ignore_ascii_case(focus_id))
    else {
        let title = localized_focus_name(focus_id, loc);
        return (title, vec!["Focus not in active tree".to_string()]);
    };

    let completed: HashSet<String> = world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .map(|st| {
            st.completed_focuses
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();

    let mut lines = Vec::new();
    lines.push(format!("Cost: {:.0} days", node.cost_days));

    let status_line = match node.status {
        FocusStatus::Completed => "Status: Completed".to_string(),
        FocusStatus::InProgress(frac) => {
            let rem = (node.cost_days * (1.0 - frac)).ceil().max(0.0);
            format!(
                "Status: In Progress ({:.0}%, {:.0} days remaining)",
                frac * 100.0,
                rem
            )
        }
        FocusStatus::Available => "Status: Available (Click to start)".to_string(),
        FocusStatus::Unavailable => "Status: Unavailable (Prerequisites not met)".to_string(),
        FocusStatus::MutuallyExclusiveLocked => {
            "Status: Locked (Mutually exclusive focus taken)".to_string()
        }
    };
    lines.push(status_line);

    for group in &node.prerequisites {
        if group.is_empty() {
            continue;
        }
        if group.len() == 1 {
            let req = &group[0];
            let done = completed.contains(&req.to_ascii_lowercase());
            let mark = if done { "Done" } else { "Missing" };
            lines.push(format!(
                "Requires: {} [{}]",
                localized_focus_name(req, loc),
                mark
            ));
        } else {
            let alts: Vec<String> = group
                .iter()
                .map(|req| {
                    let done = completed.contains(&req.to_ascii_lowercase());
                    let tag_s = if done { "*" } else { "" };
                    format!("{}{}", localized_focus_name(req, loc), tag_s)
                })
                .collect();
            lines.push(format!("Requires one of: {}", alts.join(" OR ")));
        }
    }

    if !node.mutually_exclusive.is_empty() {
        let peers: Vec<String> = node
            .mutually_exclusive
            .iter()
            .map(|p| localized_focus_name(p, loc))
            .collect();
        lines.push(format!("Mutually exclusive with: {}", peers.join(", ")));
    }

    let desc_key = format!("{}_desc", node.id);
    if let Some(desc) = loc.get(&desc_key).filter(|s| !s.is_empty()) {
        lines.push(desc.to_string());
    }

    (node.name.clone(), lines)
}

// ---------------------------------------------------------------------------
// Low-level Screen quad & BMFont drawing helpers
// ---------------------------------------------------------------------------

fn white_tex(sink: &mut impl TextureSink) -> TexId {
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

fn resolve_gfx_sprite<'a>(
    ui: &'a Ui,
    sprite_name: &str,
    sink: &mut impl TextureSink,
) -> Option<(TexId, u32, u32, &'a SpriteDef)> {
    let def = ui.gfx.sprites.get(sprite_name)?;
    let tex_rel = def.texture().or_else(|| def.texture_file1())?;
    let path = normalize_tex_path(&ui.game_dir, tex_rel)?;
    let key = TexKey::Sprite(path.to_string_lossy().into_owned());
    let (id, w, h) = if let Some(hit) = sink.get(&key) {
        hit
    } else {
        let rgba = decode_image_file(&path)?;
        sink.upload(key, &rgba)
    };
    Some((id, w, h, def))
}

fn resolve_first_sprite<'a>(
    ui: &'a Ui,
    candidates: &[&str],
    sink: &mut impl TextureSink,
) -> Option<(TexId, u32, u32, &'a SpriteDef)> {
    for &name in candidates {
        if let Some(res) = resolve_gfx_sprite(ui, name, sink) {
            return Some(res);
        }
    }
    None
}

fn push_solid_rect(
    screen: &mut Screen,
    white: TexId,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    out_quads: Option<&mut Vec<usize>>,
) {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let qi = screen.quads.len();
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: white,
        uv: (0.0, 0.0, 1.0, 1.0),
        color,
        desat: 0.0,
        scissor,
    });
    if let Some(v) = out_quads {
        v.push(qi);
    }
}

fn push_rect_border(
    screen: &mut Screen,
    white: TexId,
    rect: (f32, f32, f32, f32),
    thickness: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
) {
    let (x, y, w, h) = rect;
    let t = thickness.max(1.0);
    push_solid_rect(screen, white, (x, y), (w, t), color, scissor, None);
    push_solid_rect(screen, white, (x, y + h - t), (w, t), color, scissor, None);
    push_solid_rect(screen, white, (x, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, None);
    push_solid_rect(
        screen,
        white,
        (x + w - t, y + t),
        (t, (h - 2.0 * t).max(0.0)),
        color,
        scissor,
        None,
    );
}

fn push_sprite_fitted(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    tex: (TexId, u32, u32),
    def: &SpriteDef,
    color: [f32; 4],
    desat: f32,
    scissor: Option<[u32; 4]>,
    out_quads: Option<&mut Vec<usize>>,
) {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let frames = def.no_of_frames();
    let uv = if def.kind == SpriteKind::CorneredTileSprite || frames <= 1 {
        (0.0, 0.0, 1.0, 1.0)
    } else if def.frame_dir_y() {
        (0.0, 0.0, 1.0, 1.0 / frames as f32)
    } else {
        (0.0, 0.0, 1.0 / frames as f32, 1.0)
    };
    let qi = screen.quads.len();
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: tex.0,
        uv,
        color,
        desat,
        scissor,
    });
    if let Some(v) = out_quads {
        v.push(qi);
    }
}

/// Draw an axis-aligned segment from `(x0, y0)` to `(x1, y1)` using `white`.
fn push_axis_seg(
    screen: &mut Screen,
    white: TexId,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
) {
    let half = thickness * 0.5;
    let min_x = x0.min(x1);
    let max_x = x0.max(x1);
    let min_y = y0.min(y1);
    let max_y = y0.max(y1);
    let (pos, size) = if (max_x - min_x) >= (max_y - min_y) {
        ((min_x, min_y - half), ((max_x - min_x).max(thickness), thickness))
    } else {
        ((min_x - half, min_y), (thickness, (max_y - min_y).max(thickness)))
    };
    push_solid_rect(screen, white, pos, size, color, scissor, None);
}

/// Draw an orthogonal (Manhattan) connector from parent bottom `(x0, y0)` to child top `(x1, y1)`.
fn push_ortho_connector(
    screen: &mut Screen,
    white: TexId,
    from: (f32, f32),
    to: (f32, f32),
    thickness: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
) {
    let mid_y = (from.1 + to.1) * 0.5;
    push_axis_seg(screen, white, from.0, from.1, from.0, mid_y, thickness, color, scissor);
    if (from.0 - to.0).abs() > 0.5 {
        push_axis_seg(screen, white, from.0, mid_y, to.0, mid_y, thickness, color, scissor);
    }
    push_axis_seg(screen, white, to.0, mid_y, to.0, to.1, thickness, color, scissor);
}

/// Draw a dashed link between two mutually-exclusive nodes.
fn push_dashed_link(
    screen: &mut Screen,
    white: TexId,
    from: (f32, f32),
    to: (f32, f32),
    thickness: f32,
    dash_len: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
) {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let dist = dx.hypot(dy);
    if dist < 1.0 {
        return;
    }
    let step = (dash_len * 2.0).max(4.0);
    let mut d = 0.0;
    while d < dist {
        let d_end = (d + dash_len).min(dist);
        let t0 = d / dist;
        let t1 = d_end / dist;
        let ax = from.0 + dx * t0;
        let ay = from.1 + dy * t0;
        let bx = from.0 + dx * t1;
        let by = from.1 + dy * t1;
        let min_x = ax.min(bx);
        let min_y = ay.min(by);
        let w = (ax - bx).abs().max(thickness);
        let h = (ay - by).abs().max(thickness);
        push_solid_rect(screen, white, (min_x, min_y), (w, h), color, scissor, None);
        d += step;
    }
}

fn load_best_font(
    ui: &Ui,
    candidates: &[&str],
    sink: &mut impl TextureSink,
) -> Option<(String, std::rc::Rc<LoadedFont>)> {
    for &name in candidates {
        if let Some(f) = ui.load_font_uploaded(name, sink) {
            return Some((name.to_string(), f));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn push_label_text(
    screen: &mut Screen,
    ui: &Ui,
    font_candidates: &[&str],
    text: &str,
    origin: (f32, f32),
    max_w: f32,
    max_h: f32,
    center: bool,
    tint: Option<[f32; 4]>,
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
) -> usize {
    if text.is_empty() || max_w <= 1.0 || max_h <= 1.0 {
        return 0;
    }
    let Some((font_name, loaded)) = load_best_font(ui, font_candidates, sink) else {
        return 0;
    };
    let font = &loaded.font;
    let palette = ui.fonts.palette_for(&font_name);
    let base = tint.unwrap_or([
        font.color[0] as f32 / 255.0,
        font.color[1] as f32 / 255.0,
        font.color[2] as f32 / 255.0,
        font.color[3] as f32 / 255.0,
    ]);
    let lh = font.line_height().max(1) as f32;
    let space_adv = font
        .sources
        .iter()
        .find_map(|s| s.glyph(' ' as u32).map(|g| g.xadvance as f32))
        .unwrap_or((lh / 3.0).max(2.0));

    // Simple word-wrap across §-runs.
    let mut lines: Vec<Vec<(char, [f32; 4])>> = vec![Vec::new()];
    let mut cur_w = 0.0f32;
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
        for word in run.text.split_inclusive(' ') {
            let ww: f32 = word
                .chars()
                .map(|c| {
                    font.sources
                        .iter()
                        .find_map(|s| s.glyph(c as u32).map(|g| g.xadvance as f32))
                        .unwrap_or(space_adv)
                })
                .sum();
            if cur_w > 0.0 && cur_w + ww > max_w {
                lines.push(Vec::new());
                cur_w = 0.0;
            }
            for ch in word.chars() {
                if ch == '\n' {
                    lines.push(Vec::new());
                    cur_w = 0.0;
                    continue;
                }
                let adv = font
                    .sources
                    .iter()
                    .find_map(|s| s.glyph(ch as u32).map(|g| g.xadvance as f32))
                    .unwrap_or(space_adv);
                if cur_w + adv > max_w && !lines.last().unwrap().is_empty() {
                    continue;
                }
                lines.last_mut().unwrap().push((ch, col));
                cur_w += adv;
            }
        }
    }

    let max_lines = ((max_h / lh).floor() as usize).max(1);
    lines.truncate(max_lines);

    let mut added = 0usize;
    for (li, line) in lines.iter().enumerate() {
        let lw: f32 = line
            .iter()
            .map(|(ch, _)| {
                font.sources
                    .iter()
                    .find_map(|s| s.glyph(*ch as u32).map(|g| g.xadvance as f32))
                    .unwrap_or(space_adv)
            })
            .sum();
        let mut pen = if center {
            origin.0 + (max_w - lw).max(0.0) * 0.5
        } else {
            origin.0
        };
        let line_y = origin.1 + li as f32 * lh;

        for &(ch, col) in line {
            let found = font
                .sources
                .iter()
                .enumerate()
                .find_map(|(si, s)| s.glyph(ch as u32).map(|g| (si, g)));
            let Some((si, g)) = found else {
                pen += space_adv;
                continue;
            };
            if g.w > 0 && g.h > 0 {
                if let Some(&(tex_id, pw_u, ph_u)) = loaded
                    .page_tex
                    .get(si)
                    .and_then(|sp| sp.get(g.page as usize))
                {
                    let (pw, ph) = (pw_u as f32, ph_u as f32);
                    if pw > 0.0 && ph > 0.0 {
                        added += 1;
                        screen.quads.push(ScreenQuad {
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
        }
    }
    screen.text_quads += added;
    added
}

fn rect_intersects(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.0 + b.2 && a.0 + a.2 > b.0 && a.1 < b.1 + b.3 && a.1 + a.3 > b.1
}

fn clamp_rect_to(
    r: (f32, f32, f32, f32),
    bounds: (f32, f32, f32, f32),
) -> (f32, f32, f32, f32) {
    let x0 = r.0.max(bounds.0);
    let y0 = r.1.max(bounds.1);
    let x1 = (r.0 + r.2).min(bounds.0 + bounds.2);
    let y1 = (r.1 + r.3).min(bounds.1 + bounds.3);
    (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

fn make_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32)) -> [u32; 4] {
    let vw = viewport.0.max(0.0).floor() as u32;
    let vh = viewport.1.max(0.0).floor() as u32;
    let x0 = rect.0.floor().clamp(0.0, vw as f32) as u32;
    let y0 = rect.1.floor().clamp(0.0, vh as f32) as u32;
    let x1 = (rect.0 + rect.2.max(0.0)).ceil().clamp(0.0, vw as f32) as u32;
    let y1 = (rect.1 + rect.3.max(0.0)).ceil().clamp(0.0, vh as f32) as u32;
    [x0.min(vw), y0.min(vh), x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

/// Build the interactive National Focus Tree [`Screen`] for `tag`.
pub fn build_focus_screen(
    ui: &Ui,
    world: &World,
    tag: &str,
    panel: &FocusPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };

    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let white = white_tex(sink);

    // Panel geometry: leave room for topbar (~56px) and subtle margins.
    let margin_x = (vw * 0.04).clamp(16.0, 48.0);
    let px = margin_x;
    let py = 56.0_f32.min(vh * 0.12);
    let pw = (vw - 2.0 * margin_x).max(280.0);
    let ph = (vh - py - 24.0).max(200.0);
    let header_h = 46.0;

    // 1. Window frame background (`GFX_tiled_plain_bg` or tinted fallback).
    let mut bg_quads = Vec::new();
    if let Some((tid, tw, th, def)) = resolve_gfx_sprite(ui, "GFX_tiled_plain_bg", sink) {
        push_sprite_fitted(
            &mut screen,
            (px, py),
            (pw, ph),
            (tid, tw, th),
            def,
            [1.0, 1.0, 1.0, 0.97],
            0.0,
            None,
            Some(&mut bg_quads),
        );
    } else {
        push_solid_rect(
            &mut screen,
            white,
            (px, py),
            (pw, ph),
            [0.10, 0.12, 0.14, 0.96],
            None,
            Some(&mut bg_quads),
        );
    }
    push_rect_border(&mut screen, white, (px, py, pw, ph), 2.0, [0.42, 0.39, 0.31, 0.95], None);

    // Panel backdrop widget so map clicks don't fall through.
    screen.widgets.push(ScreenWidget {
        name: "focus_tree_panel_bg".to_string(),
        kind: "windowType",
        rect: (px, py, pw, ph),
        quads: bg_quads,
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: false,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // 2. Header bar + title + optional cancel active focus button + close button.
    push_solid_rect(
        &mut screen,
        white,
        (px + 2.0, py + 2.0),
        (pw - 4.0, header_h - 2.0),
        [0.14, 0.17, 0.20, 0.98],
        None,
        None,
    );
    push_solid_rect(
        &mut screen,
        white,
        (px + 2.0, py + header_h),
        (pw - 4.0, 2.0),
        [0.52, 0.45, 0.28, 0.95],
        None,
        None,
    );

    let country_name = world
        .countries
        .get(tag)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(tag);
    let tree_label = pick_focus_tree(&world.focus_db, tag)
        .map(|t| prettify_id(&t.id))
        .unwrap_or_else(|| "National Focus".to_string());
    let header_title = format!("{country_name} — {tree_label}");
    push_label_text(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20bs", "hoi_18mbs", "hoi_16mbs"],
        &header_title,
        (px + 16.0, py + 11.0),
        (pw - 220.0).max(80.0),
        28.0,
        false,
        Some([0.94, 0.90, 0.76, 1.0]),
        None,
        sink,
    );

    // Active focus indicator + cancel button in header when researching a focus.
    let close_size = 30.0;
    let close_rect = (px + pw - close_size - 10.0, py + 8.0, close_size, close_size);

    let nodes = layout_focus_tree(world, tag, &ui.loc);
    if let Some(active) = nodes
        .iter()
        .find(|n| matches!(n.status, FocusStatus::InProgress(_)))
    {
        let cancel_w = 110.0;
        let cancel_h = 26.0;
        let cancel_rect = (close_rect.0 - cancel_w - 12.0, py + 10.0, cancel_w, cancel_h);
        let mut cancel_quads = Vec::new();
        push_solid_rect(
            &mut screen,
            white,
            (cancel_rect.0, cancel_rect.1),
            (cancel_rect.2, cancel_rect.3),
            [0.48, 0.17, 0.17, 0.95],
            None,
            Some(&mut cancel_quads),
        );
        push_rect_border(&mut screen, white, cancel_rect, 1.0, [0.85, 0.45, 0.40, 0.95], None);
        push_label_text(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            "Cancel Focus",
            (cancel_rect.0 + 4.0, cancel_rect.1 + 5.0),
            cancel_rect.2 - 8.0,
            18.0,
            true,
            Some([1.0, 0.92, 0.90, 1.0]),
            None,
            sink,
        );
        screen.widgets.push(ScreenWidget {
            name: "focus_cancel_button".to_string(),
            kind: "buttonType",
            rect: cancel_rect,
            quads: cancel_quads,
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
        });

        let active_label = match active.status {
            FocusStatus::InProgress(frac) => format!("Active: {} ({:.0}%)", active.name, frac * 100.0),
            _ => active.name.clone(),
        };
        let label_x = (cancel_rect.0 - 220.0).max(px + 260.0);
        let label_w = (cancel_rect.0 - label_x - 8.0).max(0.0);
        if label_w > 40.0 {
            push_label_text(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                &active_label,
                (label_x, py + 15.0),
                label_w,
                20.0,
                false,
                Some([0.96, 0.84, 0.38, 1.0]),
                None,
                sink,
            );
        }
    }

    // Close button (`close_button`).
    let mut close_quads = Vec::new();
    if let Some((tid, tw, th, def)) =
        resolve_first_sprite(ui, &["GFX_closebutton", "GFX_NV_btn_close"], sink)
    {
        push_sprite_fitted(
            &mut screen,
            (close_rect.0, close_rect.1),
            (close_rect.2, close_rect.3),
            (tid, tw, th),
            def,
            [1.0; 4],
            0.0,
            None,
            Some(&mut close_quads),
        );
    } else {
        push_solid_rect(
            &mut screen,
            white,
            (close_rect.0, close_rect.1),
            (close_rect.2, close_rect.3),
            [0.52, 0.18, 0.18, 0.95],
            None,
            Some(&mut close_quads),
        );
        push_rect_border(&mut screen, white, close_rect, 1.0, [0.85, 0.55, 0.45, 0.95], None);
        push_label_text(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "X",
            (close_rect.0, close_rect.1 + 5.0),
            close_rect.2,
            20.0,
            true,
            Some([1.0, 0.95, 0.90, 1.0]),
            None,
            sink,
        );
    }
    screen.widgets.push(ScreenWidget {
        name: "close_button".to_string(),
        kind: "buttonType",
        rect: close_rect,
        quads: close_quads,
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
    });

    // 3. Clipped tree canvas area.
    let content_rect = (
        px + 10.0,
        py + header_h + 6.0,
        (pw - 20.0).max(1.0),
        (ph - header_h - 16.0).max(1.0),
    );
    let scissor = Some(make_scissor(content_rect, (vw, vh)));
    push_solid_rect(
        &mut screen,
        white,
        (content_rect.0, content_rect.1),
        (content_rect.2, content_rect.3),
        [0.08, 0.10, 0.12, 0.82],
        scissor,
        None,
    );

    if nodes.is_empty() {
        push_label_text(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "No national focus tree loaded.",
            (content_rect.0 + 24.0, content_rect.1 + 24.0),
            content_rect.2 - 48.0,
            28.0,
            false,
            Some([0.75, 0.76, 0.78, 1.0]),
            scissor,
            sink,
        );
        return screen;
    }

    let zoom = panel.zoom.clamp(0.35, 2.5);
    let cell_w = 96.0 * zoom;
    let cell_h = 130.0 * zoom;
    let node_w = 88.0 * zoom;
    let node_h = 104.0 * zoom;

    let min_gx = nodes.iter().map(|n| n.grid_x).fold(f32::INFINITY, f32::min);
    let min_gy = nodes.iter().map(|n| n.grid_y).fold(f32::INFINITY, f32::min);
    let origin_x = content_rect.0 + 36.0 - min_gx.min(0.0) * cell_w;
    let origin_y = content_rect.1 + 28.0 - min_gy.min(0.0) * cell_h;

    let mut pos_by_id: HashMap<String, (f32, f32, FocusStatus)> = HashMap::with_capacity(nodes.len());
    for n in &nodes {
        let nx = origin_x + n.grid_x * cell_w + panel.pan.0;
        let ny = origin_y + n.grid_y * cell_h + panel.pan.1;
        pos_by_id.insert(n.id.to_ascii_lowercase(), (nx, ny, n.status));
    }

    // 4. Orthogonal prerequisite connectors (clipped + culled).
    let line_thick = (2.2 * zoom).clamp(1.5, 4.0);
    for n in &nodes {
        let Some(&(cx, cy, child_st)) = pos_by_id.get(&n.id.to_ascii_lowercase()) else {
            continue;
        };
        let to = (cx + node_w * 0.5, cy);
        for group in &n.prerequisites {
            for req in group {
                let Some(&(px0, py0, parent_st)) = pos_by_id.get(&req.to_ascii_lowercase()) else {
                    continue;
                };
                let from = (px0 + node_w * 0.5, py0 + node_h);
                let bbox = (
                    from.0.min(to.0) - line_thick,
                    from.1.min(to.1) - line_thick,
                    (from.0 - to.0).abs() + line_thick * 2.0,
                    (from.1 - to.1).abs() + line_thick * 2.0,
                );
                if !rect_intersects(bbox, content_rect) {
                    continue;
                }
                let color = match (parent_st, child_st) {
                    (FocusStatus::Completed, FocusStatus::Completed) => [0.32, 0.82, 0.38, 0.95],
                    (FocusStatus::Completed, FocusStatus::InProgress(_))
                    | (FocusStatus::Completed, FocusStatus::Available) => [0.94, 0.78, 0.24, 0.95],
                    (_, FocusStatus::MutuallyExclusiveLocked) => [0.58, 0.24, 0.24, 0.65],
                    _ => [0.46, 0.49, 0.54, 0.72],
                };
                push_ortho_connector(&mut screen, white, from, to, line_thick, color, scissor);
            }
        }
    }

    // 5. Mutually-exclusive dashed red links (deduplicated).
    let mut drawn_mx: HashSet<(String, String)> = HashSet::new();
    for n in &nodes {
        let a_lc = n.id.to_ascii_lowercase();
        let Some(&(ax, ay, a_st)) = pos_by_id.get(&a_lc) else {
            continue;
        };
        for peer in &n.mutually_exclusive {
            let b_lc = peer.to_ascii_lowercase();
            let pair = if a_lc <= b_lc {
                (a_lc.clone(), b_lc.clone())
            } else {
                (b_lc.clone(), a_lc.clone())
            };
            if !drawn_mx.insert(pair) {
                continue;
            }
            let Some(&(bx, by, b_st)) = pos_by_id.get(&b_lc) else {
                continue;
            };
            let from = (ax + node_w * 0.5, ay + node_h * 0.42);
            let to = (bx + node_w * 0.5, by + node_h * 0.42);
            let bbox = (
                from.0.min(to.0) - 4.0,
                from.1.min(to.1) - 4.0,
                (from.0 - to.0).abs() + 8.0,
                (from.1 - to.1).abs() + 8.0,
            );
            if !rect_intersects(bbox, content_rect) {
                continue;
            }
            let mx_color = if a_st == FocusStatus::MutuallyExclusiveLocked
                || b_st == FocusStatus::MutuallyExclusiveLocked
            {
                [0.88, 0.25, 0.22, 0.95]
            } else {
                [0.86, 0.42, 0.24, 0.85]
            };
            push_dashed_link(
                &mut screen,
                white,
                from,
                to,
                line_thick,
                (6.0 * zoom).max(3.0),
                mx_color,
                scissor,
            );
        }
    }

    // 6. Focus node cards (frustum-culled to content_rect).
    for n in &nodes {
        let nx = origin_x + n.grid_x * cell_w + panel.pan.0;
        let ny = origin_y + n.grid_y * cell_h + panel.pan.1;
        let card_rect = (nx, ny, node_w, node_h);
        if !rect_intersects(card_rect, content_rect) {
            continue;
        }

        let (frame_sprites, bg_tint, border_tint, desat): (&[&str], [f32; 4], [f32; 4], f32) =
            match n.status {
                FocusStatus::Completed => (
                    &["GFX_focus_completed", "GFX_focus_completed_bg"],
                    [0.16, 0.34, 0.20, 0.95],
                    [0.36, 0.84, 0.42, 1.0],
                    0.0,
                ),
                FocusStatus::InProgress(_) => (
                    &["GFX_focus_current", "GFX_focus_current_bg"],
                    [0.38, 0.31, 0.12, 0.96],
                    [0.98, 0.82, 0.26, 1.0],
                    0.0,
                ),
                FocusStatus::Available => (
                    &["GFX_focus_can_start", "GFX_focus_can_start_bg"],
                    [0.18, 0.25, 0.35, 0.95],
                    [0.58, 0.76, 0.96, 1.0],
                    0.0,
                ),
                FocusStatus::Unavailable => (
                    &["GFX_focus_unavailable", "GFX_focus_unavailable_bg"],
                    [0.15, 0.16, 0.18, 0.90],
                    [0.34, 0.36, 0.40, 0.90],
                    1.0,
                ),
                FocusStatus::MutuallyExclusiveLocked => (
                    &["GFX_focus_unavailable", "GFX_focus_unavailable_bg"],
                    [0.22, 0.13, 0.13, 0.90],
                    [0.62, 0.26, 0.26, 0.90],
                    1.0,
                ),
            };

        let mut node_quads = Vec::new();
        if let Some((tid, tw, th, def)) = resolve_first_sprite(ui, frame_sprites, sink) {
            push_sprite_fitted(
                &mut screen,
                (nx, ny),
                (node_w, node_h),
                (tid, tw, th),
                def,
                [1.0; 4],
                desat * 0.5,
                scissor,
                Some(&mut node_quads),
            );
        } else {
            push_solid_rect(
                &mut screen,
                white,
                (nx, ny),
                (node_w, node_h),
                bg_tint,
                scissor,
                Some(&mut node_quads),
            );
            push_rect_border(&mut screen, white, card_rect, 1.5, border_tint, scissor);
        }

        // Hover / selection highlight ring.
        let is_hovered = panel
            .hovered_focus
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&n.id));
        let is_selected = panel
            .selected_focus
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&n.id));
        if is_hovered || is_selected {
            let hl = if is_selected {
                [1.0, 0.90, 0.35, 1.0]
            } else {
                [0.95, 0.97, 1.0, 0.92]
            };
            push_rect_border(&mut screen, white, card_rect, 2.5, hl, scissor);
        }

        // Focus icon (`node.icon_sprite` -> `GFX_goal_unknown` -> placeholder badge).
        let icon_s = (52.0 * zoom).min(node_w - 10.0);
        let icon_x = nx + (node_w - icon_s) * 0.5;
        let icon_y = ny + 6.0 * zoom;
        if let Some((tid, tw, th, def)) =
            resolve_first_sprite(ui, &[n.icon_sprite.as_str(), "GFX_goal_unknown"], sink)
        {
            push_sprite_fitted(
                &mut screen,
                (icon_x, icon_y),
                (icon_s, icon_s),
                (tid, tw, th),
                def,
                [1.0; 4],
                desat,
                scissor,
                Some(&mut node_quads),
            );
        } else {
            push_solid_rect(
                &mut screen,
                white,
                (icon_x, icon_y),
                (icon_s, icon_s),
                [
                    border_tint[0] * 0.6,
                    border_tint[1] * 0.6,
                    border_tint[2] * 0.6,
                    0.85,
                ],
                scissor,
                Some(&mut node_quads),
            );
        }

        // Progress bar when InProgress(frac).
        if let FocusStatus::InProgress(frac) = n.status {
            let bar_x = nx + 6.0 * zoom;
            let bar_y = icon_y + icon_s + 2.0 * zoom;
            let bar_w = (node_w - 12.0 * zoom).max(4.0);
            let bar_h = (6.0 * zoom).max(3.0);
            push_solid_rect(
                &mut screen,
                white,
                (bar_x, bar_y),
                (bar_w, bar_h),
                [0.08, 0.08, 0.08, 0.95],
                scissor,
                None,
            );
            push_solid_rect(
                &mut screen,
                white,
                (bar_x, bar_y),
                (bar_w * frac.clamp(0.0, 1.0), bar_h),
                [0.95, 0.78, 0.20, 1.0],
                scissor,
                None,
            );
        }

        // Localized focus name underneath in BMFont (`hoi_16mbs`).
        let text_y = ny + node_h - 34.0 * zoom;
        let text_color = match n.status {
            FocusStatus::Unavailable | FocusStatus::MutuallyExclusiveLocked => {
                [0.64, 0.66, 0.68, 0.92]
            }
            FocusStatus::Completed => [0.85, 0.98, 0.85, 1.0],
            FocusStatus::InProgress(_) => [1.0, 0.94, 0.65, 1.0],
            FocusStatus::Available => [0.94, 0.95, 0.97, 1.0],
        };
        push_label_text(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &n.name,
            (nx + 4.0 * zoom, text_y),
            (node_w - 8.0 * zoom).max(8.0),
            (32.0 * zoom).max(12.0),
            true,
            Some(text_color),
            scissor,
            sink,
        );

        let hit_rect = clamp_rect_to(card_rect, content_rect);
        screen.widgets.push(ScreenWidget {
            name: format!("focus_node:{}", n.id),
            kind: "buttonType",
            rect: hit_rect,
            quads: node_quads,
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
        });
    }

    screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_world::{Country, CountryState, Focus, FocusTree};

    struct TestSink {
        map: HashMap<TexKey, (TexId, u32, u32)>,
        next: usize,
    }

    impl TestSink {
        fn new() -> Self {
            Self {
                map: HashMap::new(),
                next: 1,
            }
        }
    }

    impl TextureSink for TestSink {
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

    fn mk_focus(id: &str, x: f64, y: f64) -> Focus {
        Focus {
            id: id.to_string(),
            icon: Some(format!("GFX_goal_{id}")),
            x: Some(x),
            y: Some(y),
            cost: Some(10),
            ..Default::default()
        }
    }

    fn sample_world() -> World {
        let mut root = mk_focus("ger_rhineland", 4.0, 0.0);
        root.cost = Some(5); // 35 days

        let mut left = mk_focus("ger_anschluss", -2.0, 1.0);
        left.relative_position_id = Some("ger_rhineland".into());
        left.prerequisites = vec![vec!["ger_rhineland".into()]];
        left.mutually_exclusive = vec!["ger_oppose_hitler".into()];

        let mut right = mk_focus("ger_oppose_hitler", 2.0, 1.0);
        right.relative_position_id = Some("ger_rhineland".into());
        right.prerequisites = vec![vec!["ger_rhineland".into()]];
        right.mutually_exclusive = vec!["ger_anschluss".into()];

        let mut leaf = mk_focus("ger_sudetenland", 0.0, 1.0);
        leaf.relative_position_id = Some("ger_anschluss".into());
        leaf.prerequisites = vec![vec!["ger_anschluss".into(), "ger_oppose_hitler".into()]];

        let tree = FocusTree {
            id: "german_focus".into(),
            countries: vec!["GER".into()],
            focuses: vec![root, left, right, leaf],
            ..Default::default()
        };

        let generic = FocusTree {
            id: "generic_focus".into(),
            focuses: vec![mk_focus("army_effort", 0.0, 0.0)],
            ..Default::default()
        };

        let mut w = World::default();
        w.focus_db.trees.push(tree);
        w.focus_db.trees.push(generic);

        let st = CountryState {
            tag: "GER".into(),
            completed_focuses: vec!["ger_rhineland".into()],
            focus: Some("ger_anschluss".into()),
            focus_progress: 35.0, // 35 / 70 = 0.5
            ..Default::default()
        };
        w.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(st),
                ..Default::default()
            },
        );
        w
    }

    #[test]
    fn resolves_relative_position_chains_and_generic_fallback() {
        let w = sample_world();
        let loc = LocDb::default();

        let nodes = layout_focus_tree(&w, "GER", &loc);
        assert_eq!(nodes.len(), 4);

        let by_id: HashMap<&str, &FocusNodeView> =
            nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        assert_eq!((by_id["ger_rhineland"].grid_x, by_id["ger_rhineland"].grid_y), (4.0, 0.0));
        assert_eq!((by_id["ger_anschluss"].grid_x, by_id["ger_anschluss"].grid_y), (2.0, 1.0));
        assert_eq!((by_id["ger_oppose_hitler"].grid_x, by_id["ger_oppose_hitler"].grid_y), (6.0, 1.0));
        // 2-hop chain: sudetenland -> anschluss -> rhineland
        assert_eq!((by_id["ger_sudetenland"].grid_x, by_id["ger_sudetenland"].grid_y), (2.0, 2.0));

        // Unknown tag falls back to generic_focus
        let gen_nodes = layout_focus_tree(&w, "MIN", &loc);
        assert_eq!(gen_nodes.len(), 1);
        assert_eq!(gen_nodes[0].id, "army_effort");
        assert_eq!(gen_nodes[0].status, FocusStatus::Available);
    }

    #[test]
    fn relative_position_cycles_are_safe() {
        let mut a = mk_focus("cycle_a", 1.0, 2.0);
        a.relative_position_id = Some("cycle_b".into());
        let mut b = mk_focus("cycle_b", 3.0, 4.0);
        b.relative_position_id = Some("cycle_a".into());
        let mut c = mk_focus("self_c", 5.0, 6.0);
        c.relative_position_id = Some("self_c".into());

        let mut w = World::default();
        w.focus_db.trees.push(FocusTree {
            id: "cyclic_tree".into(),
            countries: vec!["TST".into()],
            focuses: vec![a, b, c],
            ..Default::default()
        });

        let nodes = layout_focus_tree(&w, "TST", &LocDb::default());
        assert_eq!(nodes.len(), 3);
        for n in &nodes {
            assert!(n.grid_x.is_finite() && n.grid_y.is_finite());
        }
        let self_c = nodes.iter().find(|n| n.id == "self_c").unwrap();
        assert_eq!((self_c.grid_x, self_c.grid_y), (5.0, 6.0));
    }

    #[test]
    fn focus_status_transitions_and_click_routing() {
        let mut w = sample_world();
        let loc = LocDb::default();
        let nodes = layout_focus_tree(&w, "GER", &loc);
        let st_of = |id: &str| nodes.iter().find(|n| n.id == id).unwrap().status;

        assert_eq!(st_of("ger_rhineland"), FocusStatus::Completed);
        assert_eq!(st_of("ger_anschluss"), FocusStatus::InProgress(0.5));
        // Mutually exclusive with active focus -> locked
        assert_eq!(st_of("ger_oppose_hitler"), FocusStatus::MutuallyExclusiveLocked);
        // Prerequisite neither completed yet -> unavailable
        assert_eq!(st_of("ger_sudetenland"), FocusStatus::Unavailable);

        // Click routing
        assert_eq!(handle_focus_click("close_button", &w, "GER"), FocusPanelAction::Close);
        assert_eq!(
            handle_focus_click("focus_cancel_button", &w, "GER"),
            FocusPanelAction::CancelFocus
        );
        assert_eq!(
            handle_focus_click("focus_node:ger_rhineland", &w, "GER"),
            FocusPanelAction::None
        );
        assert_eq!(
            handle_focus_click("focus_node:ger_oppose_hitler", &w, "GER"),
            FocusPanelAction::None
        );
        assert_eq!(
            handle_focus_click("focus_node:ger_sudetenland", &w, "GER"),
            FocusPanelAction::None
        );

        // Complete anschluss -> sudetenland becomes Available (OR prerequisite met)
        let st = w.countries.get_mut("GER").unwrap().state.as_mut().unwrap();
        st.focus = None;
        st.focus_progress = 0.0;
        st.completed_focuses.push("ger_anschluss".into());

        let nodes2 = layout_focus_tree(&w, "GER", &loc);
        let sud = nodes2.iter().find(|n| n.id == "ger_sudetenland").unwrap();
        assert_eq!(sud.status, FocusStatus::Available);
        assert_eq!(
            handle_focus_click("focus_node:ger_sudetenland", &w, "GER"),
            FocusPanelAction::SelectFocus("ger_sudetenland".into())
        );
    }

    #[test]
    fn tooltip_and_screen_build_with_culling() {
        let w = sample_world();
        let mut loc = LocDb::default();
        loc.entries.insert("ger_rhineland".into(), "Rhineland".into());
        loc.entries.insert("ger_anschluss".into(), "Anschluss".into());

        let (title, lines) = focus_tooltip_lines(&w, "GER", "ger_anschluss", &loc);
        assert_eq!(title, "Anschluss");
        assert!(lines.iter().any(|l| l.contains("70 days")));
        assert!(lines.iter().any(|l| l.contains("50%")));
        assert!(lines.iter().any(|l| l.contains("Rhineland")));

        let tmp = std::env::temp_dir().join(format!("cw_panel_focus_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(tmp.join("interface"));
        let _ = std::fs::create_dir_all(tmp.join("localisation/english"));
        let mut ui = Ui::load(&tmp).expect("empty ui dir loads");
        ui.loc = loc;
        let mut sink = TestSink::new();
        let panel = FocusPanelState::default();
        let screen = build_focus_screen(&ui, &w, "GER", &panel, (1280.0, 720.0), &mut sink);
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(sink.get(&TexKey::Sprite("__white_1x1__".into())).is_some());
        assert!(screen.widgets.iter().any(|w| w.name == "close_button" && w.is_button));
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.name == "focus_cancel_button" && w.is_button));
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.name == "focus_node:ger_rhineland" && w.is_button));
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.name == "focus_node:ger_anschluss" && w.is_button));

        // Panning far away frustum-culls all focus_node widgets
        let mut far = FocusPanelState::default();
        far.pan = (-20_000.0, -20_000.0);
        let culled = build_focus_screen(&ui, &w, "GER", &far, (1280.0, 720.0), &mut sink);
        assert!(!culled
            .widgets
            .iter()
            .any(|w| w.name.starts_with("focus_node:")));
    }
}
