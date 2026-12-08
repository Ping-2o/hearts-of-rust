//! Interactive National Focus Tree panel (`panel_focus`).
//!
//! Renders a country's national focus tree from `cw_world::World::focus_db`
//! into a [`Screen`] draw list with orthogonal prerequisite connectors,
//! mutually-exclusive links, pan/zoom frustum culling, sprite/icon resolution,
//! progress bars, BMFont labels, hit-testable node widgets, and tooltips.

use crate::screens::{
    ConnectorLine, GridEntrySpec, GuiBindings, Screen, ScreenQuad, ScreenWidget, TexId, TexKey,
    TextureSink, Ui, UiViewState,
};
use cw_ui::loc::LocDb;
use cw_ui::Rgba;
use cw_world::runtime::focus_cost_days;
use cw_world::{eval_trigger_public, CountryState, Focus, FocusDb, FocusTree, World};
use std::collections::{HashMap, HashSet};

/// Persistent UI interaction state for the National Focus Tree panel.
#[derive(Clone, Debug)]
pub struct FocusPanelState {
    pub pan: (f32, f32),
    pub zoom: f32,
    #[allow(dead_code)]
    pub hovered_focus: Option<String>,
    #[allow(dead_code)]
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
    /// First failing top-level gate member when status is
    /// `Unavailable` because of `available` (the explicit
    /// "blocked: <trigger>" reason).
    pub blocked_reason: Option<String>,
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

    // The gate environment: the SAME trigger evaluator (and day
    // snapshot) the runtime uses. Only built when this tree actually
    // has gate scripts and the documents are loaded.
    let needs_gates = !world.focus_db.docs.is_empty()
        && focuses
            .iter()
            .any(|f| f.available_idx.is_some() || f.visible_idx.is_some());
    let gate_cfg = needs_gates.then(|| world.focus_gate_cfg(None));
    let mut gate_st: CountryState = country_state.cloned().unwrap_or_default();

    let mut memo: HashMap<&str, (f32, f32)> = HashMap::with_capacity(focuses.len());
    let mut visiting: HashSet<&str> = HashSet::new();
    let mut out = Vec::with_capacity(focuses.len());

    for &f in &focuses {
        let (grid_x, grid_y) = resolve_grid_pos(f.id.as_str(), &by_id, &mut memo, &mut visiting);
        let cost_days = focus_cost_days(country_state.unwrap_or(&gate_st), f.cost) as f32;
        let id_lc = f.id.to_ascii_lowercase();

        // Real gates (available/visible) with the runtime evaluator.
        // Tri-state: Some(false) hides/blocks; None (unmodelled) is
        // passed-with-ledger, exactly like the daily pass.
        let mut gate_ok = true;
        let mut visible = true;
        let mut blocked_reason = None;
        if let Some(cfg) = &gate_cfg {
            if let Some(doc) = world.focus_db.docs.get(f.doc_id) {
                if let Some(av) = f.available_idx {
                    if matches!(eval_trigger_public(&mut gate_st, doc, av, cfg), Some(false)) {
                        gate_ok = false;
                        blocked_reason = world.focus_gate_blocker(f.doc_id, &mut gate_st, av, cfg);
                    }
                }
                if let Some(vi) = f.visible_idx {
                    if matches!(eval_trigger_public(&mut gate_st, doc, vi, cfg), Some(false)) {
                        visible = false;
                    }
                }
            }
        }
        if !visible {
            continue;
        }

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
            } else if active_focus_lc.is_some() {
                // one focus at a time: selecting another requires a cancel
                FocusStatus::Unavailable
            } else {
                let prereqs_met = f.prerequisites.iter().all(|group| {
                    group.is_empty()
                        || group
                            .iter()
                            .any(|req| completed.contains(&req.to_ascii_lowercase()))
                });
                if prereqs_met && gate_ok {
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
            blocked_reason,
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

fn completed_focus_set(world: &World, tag: &str) -> HashSet<String> {
    world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .map(|st| {
            st.completed_focuses
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

/// The country's honesty ledger for effects the focus executor could
/// not run (rewards run against `CountryState` only): keyword → count,
/// with non-country scope blocks bucketed as `scope:<kind>`.
pub fn focus_skipped_effects(world: &World, tag: &str) -> Vec<(String, usize)> {
    let Some(st) = world.countries.get(tag).and_then(|c| c.state.as_ref()) else {
        return Vec::new();
    };
    let mut v: Vec<(String, usize)> = st
        .skipped_effects
        .iter()
        .map(|(k, n)| (k.clone(), *n))
        .collect();
    v.extend(
        st.scope_blocks
            .iter()
            .map(|(k, n)| (format!("scope:{k}"), *n)),
    );
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn focus_tooltip_for_node(
    node: &FocusNodeView,
    completed: &HashSet<String>,
    loc: &LocDb,
) -> (String, Vec<String>) {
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

    if let Some(reason) = &node.blocked_reason {
        lines.push(format!("Blocked by: {reason}"));
    }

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

    let completed = completed_focus_set(world, tag);
    focus_tooltip_for_node(node, &completed, loc)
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

fn view_state_for(world: &World, tag: &str) -> UiViewState {
    let ruling_ideology = world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.politics.as_ref())
        .map(|p| p.ruling_party.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "neutrality".to_string());
    UiViewState {
        player_tag: tag.to_string(),
        ruling_ideology,
        ..UiViewState::default()
    }
}

fn push_ortho_lines(
    out: &mut Vec<ConnectorLine>,
    from: (f32, f32),
    to: (f32, f32),
    thickness: f32,
    color: [f32; 4],
) {
    let mid_y = (from.1 + to.1) * 0.5;
    out.push(ConnectorLine {
        x0: from.0,
        y0: from.1,
        x1: from.0,
        y1: mid_y,
        thickness,
        color,
        dashed: false,
    });
    if (from.0 - to.0).abs() > 0.5 {
        out.push(ConnectorLine {
            x0: from.0,
            y0: mid_y,
            x1: to.0,
            y1: mid_y,
            thickness,
            color,
            dashed: false,
        });
    }
    out.push(ConnectorLine {
        x0: to.0,
        y0: mid_y,
        x1: to.0,
        y1: to.1,
        thickness,
        color,
        dashed: false,
    });
}

fn rect_intersects(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 < b.0 + b.2 && a.0 + a.2 > b.0 && a.1 < b.1 + b.3 && a.1 + a.3 > b.1
}

fn build_focus_screen_gui(
    ui: &Ui,
    world: &World,
    tag: &str,
    nodes: &[FocusNodeView],
    panel: &FocusPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let mut bindings = GuiBindings::default();

    let country_name = world
        .countries
        .get(tag)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(tag);
    let tree_label = pick_focus_tree(&world.focus_db, tag)
        .map(|t| prettify_id(&t.id))
        .unwrap_or_else(|| "National Focus".to_string());
    let skipped = focus_skipped_effects(world, tag);
    let mut title = format!("{country_name} — {tree_label}");
    if !skipped.is_empty() {
        let shown: Vec<String> = skipped
            .iter()
            .take(4)
            .map(|(k, n)| format!("{k}×{n}"))
            .collect();
        title.push_str(&format!(" · skipped: {}", shown.join(", ")));
    }
    bindings.texts.insert("national_focus_title".into(), title);

    for hidden in [
        "tutorial_glow_1",
        "tutorial_glow_2",
        "tutorial_glow_3",
        "tutorial_glow_4",
        "continuous_focus_window",
        "search_tooltip",
        "filter_grid_main_container",
    ] {
        bindings.hidden.insert(hidden.into());
    }

    bindings
        .scroll_offsets
        .insert("grid".into(), (-panel.pan.0, -panel.pan.1));

    let zoom = panel.zoom.clamp(0.35, 2.5);
    let min_gx = nodes
        .iter()
        .map(|n| n.grid_x)
        .fold(f32::INFINITY, f32::min)
        .min(0.0);
    let min_gy = nodes
        .iter()
        .map(|n| n.grid_y)
        .fold(f32::INFINITY, f32::min)
        .min(0.0);

    let mut pos_by_id: HashMap<String, (f32, f32, FocusStatus)> = HashMap::with_capacity(nodes.len());
    for n in nodes {
        let gx = n.grid_x - min_gx;
        let gy = n.grid_y - min_gy;
        let ox = gx * 96.0 * zoom + 40.0;
        let oy = gy * 130.0 * zoom + 20.0;
        pos_by_id.insert(n.id.to_ascii_lowercase(), (ox, oy, n.status));
    }

    // Prerequisite & mutually-exclusive connector lines inside `"grid"`.
    // `national_focus_item` is 165x128 (`bg` at y=40..104, `symbol` centered around x=82).
    let mut lines: Vec<ConnectorLine> = Vec::new();
    let line_thick = (2.4 * zoom).clamp(1.5, 4.0);
    for n in nodes {
        let Some(&(cx, cy, child_st)) = pos_by_id.get(&n.id.to_ascii_lowercase()) else {
            continue;
        };
        let to = (cx + 82.0, cy + 10.0);
        for group in &n.prerequisites {
            for req in group {
                let Some(&(px0, py0, parent_st)) = pos_by_id.get(&req.to_ascii_lowercase()) else {
                    continue;
                };
                let from = (px0 + 82.0, py0 + 104.0);
                let color = match (parent_st, child_st) {
                    (FocusStatus::Completed, FocusStatus::Completed) => [0.32, 0.82, 0.38, 0.95],
                    (FocusStatus::Completed, FocusStatus::InProgress(_))
                    | (FocusStatus::Completed, FocusStatus::Available) => [0.94, 0.78, 0.24, 0.95],
                    (_, FocusStatus::MutuallyExclusiveLocked) => [0.58, 0.24, 0.24, 0.65],
                    _ => [0.46, 0.49, 0.54, 0.78],
                };
                push_ortho_lines(&mut lines, from, to, line_thick, color);
            }
        }
    }

    let mut drawn_mx: HashSet<(String, String)> = HashSet::new();
    for n in nodes {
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
            let mx_color = if a_st == FocusStatus::MutuallyExclusiveLocked
                || b_st == FocusStatus::MutuallyExclusiveLocked
            {
                [0.88, 0.25, 0.22, 0.95]
            } else {
                [0.86, 0.42, 0.24, 0.85]
            };
            lines.push(ConnectorLine {
                x0: ax + 82.0,
                y0: ay + 64.0,
                x1: bx + 82.0,
                y1: by + 64.0,
                thickness: line_thick,
                color: mx_color,
                dashed: true,
            });
        }
    }
    if !lines.is_empty() {
        bindings.pre_lines.insert("grid".into(), lines);
    }

    let completed = completed_focus_set(world, tag);
    let mut entries: Vec<GridEntrySpec> = Vec::with_capacity(nodes.len());
    for n in nodes {
        let &(ox, oy, _) = pos_by_id.get(&n.id.to_ascii_lowercase()).unwrap();
        let mut ib = GuiBindings::default();
        let bg_sprite = match n.status {
            FocusStatus::Completed => "GFX_focus_completed",
            FocusStatus::InProgress(_) => "GFX_focus_current",
            FocusStatus::Available => "GFX_focus_can_start",
            FocusStatus::Unavailable | FocusStatus::MutuallyExclusiveLocked => "GFX_focus_unavailable",
        };
        ib.sprites.insert("bg".into(), bg_sprite.into());

        let sym_sprite = if ui.gfx.sprites.contains_key(&n.icon_sprite) {
            n.icon_sprite.clone()
        } else {
            "GFX_goal_unknown".to_string()
        };
        ib.sprites.insert("symbol".into(), sym_sprite);
        ib.texts.insert("name".into(), n.name.clone());

        let cid = format!("focus_node:{}", n.id);
        ib.click_ids.insert("bg".into(), cid.clone());
        ib.click_ids.insert("symbol".into(), cid);

        let tip = focus_tooltip_for_node(n, &completed, &ui.loc);
        ib.tooltips.insert("bg".into(), tip.clone());
        ib.tooltips.insert("symbol".into(), tip);

        if !matches!(n.status, FocusStatus::InProgress(_)) {
            ib.hidden.insert("continuous_glow".into());
        }
        for hidden in [
            "highlight_glow",
            "overlay",
            "historical",
            "viewing_flag",
            "viewing_flag_border",
        ] {
            ib.hidden.insert(hidden.into());
        }

        entries.push(GridEntrySpec {
            template: "national_focus_item".into(),
            pos_override: Some((ox, oy)),
            bindings: ib,
        });
    }
    bindings.grid_items.insert("grid".into(), entries);

    let view_state = view_state_for(world, tag);
    let mut screen = Screen::load_with_bindings(
        ui,
        "nationalfocusview",
        (0.0, 0.0, vw, vh),
        &view_state,
        &bindings,
        sink,
    )
    .unwrap_or_else(|_| Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    });

    // Real cancel affordance: the panel routes "focus_cancel_button"
    // to PlayerCommand::CancelFocus. The shipped GUI's progress window
    // is hidden in this view, so attach to it when visible and
    // otherwise stamp a small dedicated button into the screen.
    if nodes.iter().any(|n| matches!(n.status, FocusStatus::InProgress(_))) {
        let mut tip = vec!["Click to cancel the current focus".to_string()];
        if !skipped.is_empty() {
            let shown: Vec<String> = skipped
                .iter()
                .take(6)
                .map(|(k, n)| format!("{k}×{n}"))
                .collect();
            tip.push(format!("Skipped effects: {}", shown.join(", ")));
        }
        let tooltip = Some(("Cancel Focus".to_string(), tip));
        if let Some(w) = screen
            .widgets
            .iter_mut()
            .find(|w| w.name == "focus_progress_window" || w.name == "continuous_focus_progress")
        {
            w.click_id = Some("focus_cancel_button".into());
            w.is_button = true;
            w.tooltip = tooltip;
        } else {
            let rect = (16.0, 8.0, 110.0, 22.0);
            let tex = white_tex(sink);
            let qi = screen.quads.len();
            screen.quads.push(ScreenQuad {
                pos: (rect.0, rect.1),
                size: (rect.2, rect.3),
                texture: tex,
                uv: (0.0, 0.0, 1.0, 1.0),
                color: [0.55, 0.16, 0.16, 0.92],
                desat: 0.0,
                scissor: None,
            });
            screen.widgets.push(ScreenWidget {
                name: "focus_cancel_button".into(),
                kind: "buttonType",
                rect,
                quads: vec![qi],
                frames: 1,
                frame: 0,
                frame_dir_y: false,
                state: 0,
                is_button: true,
                always_transparent: false,
                no_down_effect: false,
                only_disable: false,
                click_id: None,
                tooltip,
            });
        }
    }
    screen
}

/// Lightweight synthetic fallback used only when `"nationalfocusview"` is not loaded
/// (e.g. headless unit tests running without `HOI4_DIR`).
fn build_focus_screen_synthetic(
    ui: &Ui,
    world: &World,
    tag: &str,
    nodes: &[FocusNodeView],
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
    let content_rect = (16.0, 108.0, (vw - 32.0).max(1.0), (vh - 132.0).max(1.0));

    let mk_btn = |name: String, rect: (f32, f32, f32, f32), tip: Option<(String, Vec<String>)>| ScreenWidget {
        name,
        kind: "buttonType",
        rect,
        quads: Vec::new(),
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: None,
        tooltip: tip,
    };

    if nodes.iter().any(|n| matches!(n.status, FocusStatus::InProgress(_))) {
        screen
            .widgets
            .push(mk_btn("focus_cancel_button".into(), (vw - 170.0, 64.0, 110.0, 26.0), None));
    }
    screen
        .widgets
        .push(mk_btn("close_button".into(), (vw - 48.0, 64.0, 30.0, 30.0), None));

    let zoom = panel.zoom.clamp(0.35, 2.5);
    let completed = completed_focus_set(world, tag);
    for n in nodes {
        let nx = content_rect.0 + n.grid_x * 96.0 * zoom + 40.0 + panel.pan.0;
        let ny = content_rect.1 + n.grid_y * 130.0 * zoom + 20.0 + panel.pan.1;
        let card = (nx, ny, 165.0 * zoom, 128.0 * zoom);
        if !rect_intersects(card, content_rect) {
            continue;
        }
        screen.quads.push(ScreenQuad {
            pos: (nx, ny),
            size: (card.2, card.3),
            texture: white,
            uv: (0.0, 0.0, 1.0, 1.0),
            color: [1.0; 4],
            desat: 0.0,
            scissor: None,
        });
        let tip = focus_tooltip_for_node(n, &completed, &ui.loc);
        screen
            .widgets
            .push(mk_btn(format!("focus_node:{}", n.id), card, Some(tip)));
    }
    screen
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
    let nodes = layout_focus_tree(world, tag, &ui.loc);
    if ui.gui.windows.contains_key("nationalfocusview") {
        build_focus_screen_gui(ui, world, tag, &nodes, panel, viewport, sink)
    } else {
        build_focus_screen_synthetic(ui, world, tag, &nodes, panel, viewport, sink)
    }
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

    fn doc_from(text: &str) -> cw_parser::model::Doc {
        let data = text.as_bytes().to_vec();
        let parsed = cw_parser::text::parse(&data, 0).expect("test doc parses");
        cw_parser::model::Doc {
            path: "<test>".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::model::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        }
    }

    fn member_idx(doc: &cw_parser::model::Doc, key: &str) -> u32 {
        doc.members_ro(doc.root())
            .find(|m| m.key == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .idx
    }

    fn gated_world(doc: cw_parser::model::Doc, focus: Focus) -> World {
        let mut w = World::default();
        w.focus_db.trees.push(FocusTree {
            id: "german_focus".into(),
            countries: vec!["GER".into()],
            focuses: vec![focus],
            ..Default::default()
        });
        w.focus_db.docs = std::sync::Arc::new(vec![doc]);
        w.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(CountryState {
                    tag: "GER".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        w
    }

    #[test]
    fn available_gate_false_blocks_and_reports_reason() {
        let doc = doc_from("available = { has_completed_focus = GER_missing }\n");
        let av = member_idx(&doc, "available");
        let mut f = mk_focus("ger_gated", 0.0, 0.0);
        f.available_idx = Some(av);
        let w = gated_world(doc, f);

        let nodes = layout_focus_tree(&w, "GER", &LocDb::default());
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].status, FocusStatus::Unavailable);
        assert_eq!(nodes[0].blocked_reason.as_deref(), Some("has_completed_focus"));
        // not clickable
        assert_eq!(
            handle_focus_click("focus_node:ger_gated", &w, "GER"),
            FocusPanelAction::None
        );
    }

    #[test]
    fn unknown_available_trigger_passes_with_ledger() {
        let doc = doc_from("available = { some_unmodelled_trigger = yes }\n");
        let av = member_idx(&doc, "available");
        let mut f = mk_focus("ger_unknown_gate", 0.0, 0.0);
        f.available_idx = Some(av);
        let w = gated_world(doc, f);

        let nodes = layout_focus_tree(&w, "GER", &LocDb::default());
        assert_eq!(nodes.len(), 1);
        // tri-state: None is passed-with-ledger, never a permanent block
        assert_eq!(nodes[0].status, FocusStatus::Available);
        assert_eq!(nodes[0].blocked_reason, None);
        assert_eq!(
            handle_focus_click("focus_node:ger_unknown_gate", &w, "GER"),
            FocusPanelAction::SelectFocus("ger_unknown_gate".into())
        );
    }

    #[test]
    fn invisible_focus_is_hidden() {
        let doc = doc_from("visible = { has_completed_focus = GER_missing }\n");
        let vi = member_idx(&doc, "visible");
        let mut f = mk_focus("ger_invisible", 0.0, 0.0);
        f.visible_idx = Some(vi);
        let w = gated_world(doc, f);

        assert!(layout_focus_tree(&w, "GER", &LocDb::default()).is_empty());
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

    #[test]
    fn real_gui_nationalfocusview_loads_and_culls() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let path = std::path::PathBuf::from(game_dir);
        if !path.join("interface/nationalfocusview.gui").exists() {
            return;
        }
        let ui = Ui::load(&path).expect("real HOI4 Ui loads");
        let w = sample_world();
        let mut sink = TestSink::new();
        let panel = FocusPanelState::default();
        let screen = build_focus_screen(&ui, &w, "GER", &panel, (1280.0, 720.0), &mut sink);

        assert!(screen.widgets.iter().any(|w| w.name == "nationalfocusview"));
        assert!(screen.widgets.iter().any(|w| w.name == "national_focus_title"));
        assert!(screen.widgets.iter().any(|w| w.name == "close_button" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "zoom_in" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "zoom_out" && w.is_button));
        // The active focus's progress window is the real cancel affordance.
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "focus_cancel_button" && w.is_button));

        // Hidden overlay/tutorial widgets must stay omitted
        for hidden in [
            "tutorial_glow_1",
            "continuous_focus_window",
            "search_tooltip",
            "highlight_glow",
            "historical",
            "viewing_flag",
            "viewing_flag_border",
        ] {
            assert!(!screen.widgets.iter().any(|w| w.name == hidden), "{hidden} should be hidden");
        }

        // Stamped `national_focus_item` entries with click_ids & tooltips
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "focus_node:ger_rhineland" && w.is_button && w.tooltip.is_some()));
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "focus_node:ger_anschluss" && w.is_button));
        // Only the InProgress node (`ger_anschluss`) shows `continuous_glow`
        assert_eq!(
            screen.widgets.iter().filter(|w| w.name == "continuous_glow").count(),
            1
        );
        assert!(screen.quads.len() > 20);

        // Far pan culls stamped focus items via scissor
        let mut far = FocusPanelState::default();
        far.pan = (-20_000.0, -20_000.0);
        let culled = build_focus_screen(&ui, &w, "GER", &far, (1280.0, 720.0), &mut sink);
        assert!(!culled
            .widgets
            .iter()
            .any(|w| w.action_key().starts_with("focus_node:")));
    }
}
