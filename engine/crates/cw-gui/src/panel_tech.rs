//! Interactive Research & Technology Tree panel (`panel_tech`).
//!
//! Renders a country's active research slots, technology folder tabs, and the
//! selected folder's technology tree grid into a [`Screen`] draw list with
//! prerequisite connectors, progress bars, hit-testable slot/folder/tech
//! widgets, and tooltip descriptions.

use crate::screens::{LoadedFont, Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::loc::{styled_runs, LocDb};
use cw_ui::{Rgba, SpriteDef, SpriteKind};
use cw_world::runtime::BASE_TECH_COST;
use cw_world::typed::{load_technologies, TechDb, Technology};
use cw_world::World;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Canonical HOI4 technology folders shown in the tab bar `(folder_id, display_label)`.
pub const TECH_FOLDERS: &[(&str, &str)] = &[
    ("infantry_folder", "Infantry"),
    ("support_folder", "Support"),
    ("armour_folder", "Armor"),
    ("artillery_folder", "Artillery"),
    ("naval_folder", "Naval"),
    ("air_techs_folder", "Air"),
    ("electronics_folder", "Engineering"),
    ("industry_folder", "Industry"),
];

/// Persistent UI interaction state for the Research & Tech Tree panel.
#[derive(Clone, Debug)]
pub struct TechPanelState {
    pub active_slot: Option<usize>,
    pub active_folder: String,
    pub scroll_y: f32,
    pub hovered_tech: Option<String>,
}

impl Default for TechPanelState {
    fn default() -> Self {
        Self {
            active_slot: None,
            active_folder: "infantry_folder".to_string(),
            scroll_y: 0.0,
            hovered_tech: None,
        }
    }
}

impl TechPanelState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn scroll_by(&mut self, dy: f32) {
        self.scroll_y = (self.scroll_y + dy).max(0.0);
    }
}

/// High-level action produced by interacting with the tech panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TechPanelAction {
    None,
    PickSlot(usize),
    SelectFolder(String),
    StartResearch { slot: usize, tech: String },
    CancelResearch(usize),
    Close,
}

/// Research status of a single technology node for a country.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TechStatus {
    Completed,
    Researching(f32),
    Available,
    Locked,
}

/// Summary view for one country research slot.
#[derive(Clone, Debug)]
pub struct ResearchSlotView {
    pub index: usize,
    pub tech_id: Option<String>,
    pub tech_name: Option<String>,
    pub progress: f32,
    pub days_remaining: i64,
}

/// Laid-out view model for one technology node in the active folder.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct TechNodeView {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub grid_x: f32,
    pub grid_y: f32,
    pub start_year: i64,
    pub cost_days: f32,
    pub status: TechStatus,
    pub prerequisites: Vec<String>,
    pub leads_to: Vec<String>,
    pub categories: Vec<String>,
}

/// Lazily load and cache `common/technologies` per `game_dir`.
fn cached_tech_db(game_dir: &Path) -> Arc<TechDb> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<TechDb>>>> = OnceLock::new();
    if game_dir.as_os_str().is_empty() {
        return Arc::new(TechDb::new());
    }
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = map.lock() {
        if let Some(hit) = guard.get(game_dir) {
            return hit.clone();
        }
    }
    let loaded = load_technologies(&game_dir.join("common/technologies")).unwrap_or_default();
    let arc = Arc::new(loaded);
    if let Ok(mut guard) = map.lock() {
        guard.insert(game_dir.to_path_buf(), arc.clone());
    }
    arc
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

fn localized_tech_name(id: &str, loc: &LocDb) -> String {
    loc.get(id)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| prettify_id(id))
}

fn folder_aliases(folder: &str) -> &'static [&'static str] {
    match folder {
        "armour_folder" => &["armour_folder", "nsb_armour_folder", "armor_folder"],
        "naval_folder" => &["naval_folder", "mtgnavalfolder"],
        "air_techs_folder" => &["air_techs_folder", "bba_air_techs_folder"],
        _ => &[],
    }
}

fn tech_base_cost(tech: &Technology) -> f64 {
    BASE_TECH_COST * tech.research_cost.unwrap_or(1.0).max(0.05)
}

/// Build the list of research slots (2–5 typically) for `tag`.
pub fn research_slot_views(
    world: &World,
    techs: &TechDb,
    tag: &str,
    loc: &LocDb,
) -> Vec<ResearchSlotView> {
    let st = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let total_slots = st
        .and_then(|s| s.research_slots)
        .unwrap_or(2)
        .clamp(1, 8) as usize;
    let active: Vec<(&String, &cw_world::ResearchSlot)> = st
        .map(|s| s.research_slots_in_progress.iter().collect())
        .unwrap_or_default();

    let mut out = Vec::with_capacity(total_slots);
    for i in 0..total_slots {
        if let Some((tech_id, slot)) = active.get(i) {
            let total_cost = techs
                .get(*tech_id)
                .map(tech_base_cost)
                .unwrap_or(BASE_TECH_COST);
            let frac = if total_cost > 0.0 {
                (slot.points / total_cost).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            let rate = slot.points_factor.max(cw_world::runtime::MIN_RESEARCH_SPEED);
            let days_rem = ((total_cost - slot.points).max(0.0) / rate).ceil() as i64;
            out.push(ResearchSlotView {
                index: i,
                tech_id: Some((*tech_id).clone()),
                tech_name: Some(localized_tech_name(tech_id, loc)),
                progress: frac,
                days_remaining: days_rem,
            });
        } else {
            out.push(ResearchSlotView {
                index: i,
                tech_id: None,
                tech_name: None,
                progress: 0.0,
                days_remaining: 0,
            });
        }
    }
    out
}

/// Lay out all technologies belonging to `folder` with either parsed folder
/// `(x, y)` coordinates or a clean `start_year` row fallback.
pub fn layout_tech_folder(
    world: &World,
    techs: &TechDb,
    tag: &str,
    folder: &str,
    loc: &LocDb,
) -> Vec<TechNodeView> {
    if techs.is_empty() {
        return Vec::new();
    }

    // Build reverse prerequisite graph (`tech_id -> parent tech ids`).
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    for (pid, tech) in techs {
        for path in &tech.paths {
            if !path.leads_to.is_empty() {
                parents
                    .entry(path.leads_to.as_str())
                    .or_default()
                    .push(pid.as_str());
            }
        }
    }

    // Filter technologies matching `folder` (exact first, then DLC alias fallback).
    let mut entries: Vec<(&Technology, i64, i64)> = techs
        .values()
        .filter_map(|t| {
            let (fname, px, py) = t.folder.as_ref()?;
            if fname.eq_ignore_ascii_case(folder) {
                Some((t, *px, *py))
            } else {
                None
            }
        })
        .collect();

    if entries.is_empty() {
        let aliases = folder_aliases(folder);
        if !aliases.is_empty() {
            entries = techs
                .values()
                .filter_map(|t| {
                    let (fname, px, py) = t.folder.as_ref()?;
                    if aliases.iter().any(|a| fname.eq_ignore_ascii_case(a)) {
                        Some((t, *px, *py))
                    } else {
                        None
                    }
                })
                .collect();
        }
    }

    if entries.is_empty() {
        return Vec::new();
    }

    entries.sort_by(|a, b| {
        a.0.start_year
            .unwrap_or(1936)
            .cmp(&b.0.start_year.unwrap_or(1936))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });

    // Detect whether parsed `(x, y)` coordinates are distinct/non-trivial.
    let distinct_pos: HashSet<(i64, i64)> = entries.iter().map(|&(_, x, y)| (x, y)).collect();
    let use_parsed_pos = distinct_pos.len() > 1 || (entries.len() == 1 && distinct_pos != HashSet::from([(0, 0)]));

    let coords: Vec<(f32, f32)> = if use_parsed_pos {
        let min_x = entries.iter().map(|e| e.1).min().unwrap_or(0) as f32;
        let min_y = entries.iter().map(|e| e.2).min().unwrap_or(0) as f32;
        entries
            .iter()
            .map(|&(_, x, y)| (x as f32 - min_x, y as f32 - min_y))
            .collect()
    } else {
        // Year-row fallback layout (max 5 columns per year row).
        const MAX_COLS: usize = 5;
        let mut by_year: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
        for (idx, &(t, _, _)) in entries.iter().enumerate() {
            by_year.entry(t.start_year.unwrap_or(1936)).or_default().push(idx);
        }
        let mut out_pos = vec![(0.0f32, 0.0f32); entries.len()];
        let mut row = 0usize;
        for (_year, indices) in by_year {
            let mut col = 0usize;
            for idx in indices {
                if col >= MAX_COLS {
                    col = 0;
                    row += 1;
                }
                out_pos[idx] = (col as f32, row as f32);
                col += 1;
            }
            row += 1;
        }
        out_pos
    };

    let st = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let mut out = Vec::with_capacity(entries.len());

    for (idx, &(t, _, _)) in entries.iter().enumerate() {
        let cost = tech_base_cost(t);
        let prereq_list: Vec<String> = parents
            .get(t.id.as_str())
            .map(|v| v.iter().map(|s| (*s).to_string()).collect())
            .unwrap_or_default();

        let status = if st.is_some_and(|s| s.technologies.get(&t.id).copied().unwrap_or(0) > 0) {
            TechStatus::Completed
        } else if let Some(slot) = st.and_then(|s| s.research_slots_in_progress.get(&t.id)) {
            let frac = if cost > 0.0 {
                (slot.points / cost).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            TechStatus::Researching(frac)
        } else if prereq_list.is_empty()
            || prereq_list.iter().any(|p| {
                st.is_some_and(|s| s.technologies.get(p).copied().unwrap_or(0) > 0)
            })
        {
            TechStatus::Available
        } else {
            TechStatus::Locked
        };

        out.push(TechNodeView {
            id: t.id.clone(),
            name: localized_tech_name(&t.id, loc),
            folder: t
                .folder
                .as_ref()
                .map(|f| f.0.clone())
                .unwrap_or_else(|| folder.to_string()),
            grid_x: coords[idx].0,
            grid_y: coords[idx].1,
            start_year: t.start_year.unwrap_or(1936),
            cost_days: cost as f32,
            status,
            prerequisites: prereq_list,
            leads_to: t.paths.iter().map(|p| p.leads_to.clone()).collect(),
            categories: t.categories.clone(),
        });
    }

    out
}

/// Route a widget click inside the research/tech panel to a [`TechPanelAction`].
pub fn handle_tech_click(widget_name: &str, panel: &mut TechPanelState) -> TechPanelAction {
    if widget_name == "close_button" {
        return TechPanelAction::Close;
    }
    if let Some(slot_s) = widget_name.strip_prefix("research_cancel:") {
        if let Ok(slot) = slot_s.parse::<usize>() {
            panel.active_slot = Some(slot);
            return TechPanelAction::CancelResearch(slot);
        }
    }
    if let Some(slot_s) = widget_name.strip_prefix("research_slot:") {
        if let Ok(slot) = slot_s.parse::<usize>() {
            panel.active_slot = Some(slot);
            return TechPanelAction::PickSlot(slot);
        }
    }
    if let Some(folder) = widget_name.strip_prefix("tech_folder:") {
        if !folder.is_empty() {
            panel.active_folder = folder.to_string();
            panel.scroll_y = 0.0;
            return TechPanelAction::SelectFolder(folder.to_string());
        }
    }
    if let Some(tech) = widget_name.strip_prefix("tech_node:") {
        if !tech.is_empty() {
            if let Some(slot) = panel.active_slot {
                return TechPanelAction::StartResearch {
                    slot,
                    tech: tech.to_string(),
                };
            }
        }
    }
    TechPanelAction::None
}

/// Build tooltip `(title, lines)` for `tech_id` using an explicit [`TechDb`].
pub fn tech_tooltip_lines_with_db(
    world: &World,
    techs: &TechDb,
    tag: &str,
    tech_id: &str,
    loc: &LocDb,
) -> (String, Vec<String>) {
    let title = localized_tech_name(tech_id, loc);
    let Some(t) = techs.get(tech_id) else {
        return (title, vec!["Technology definition not loaded".to_string()]);
    };

    let st = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let base_cost = tech_base_cost(t);
    let year = t.start_year.unwrap_or(1936);
    let mut lines = Vec::new();
    lines.push(format!("Year: {year}  |  Base cost: {:.0} days", base_cost));

    // Status line
    let parents: Vec<&str> = techs
        .iter()
        .filter_map(|(pid, pt)| {
            pt.paths
                .iter()
                .any(|p| p.leads_to == tech_id)
                .then_some(pid.as_str())
        })
        .collect();

    if st.is_some_and(|s| s.technologies.get(tech_id).copied().unwrap_or(0) > 0) {
        lines.push("Status: Researched".to_string());
    } else if let Some(slot) = st.and_then(|s| s.research_slots_in_progress.get(tech_id)) {
        let frac = (slot.points / base_cost).clamp(0.0, 1.0);
        let rate = slot.points_factor.max(cw_world::runtime::MIN_RESEARCH_SPEED);
        let rem = ((base_cost - slot.points).max(0.0) / rate).ceil() as i64;
        lines.push(format!(
            "Status: Researching ({:.0}%, {rem} days remaining)",
            frac * 100.0
        ));
    } else if parents.is_empty()
        || parents
            .iter()
            .any(|p| st.is_some_and(|s| s.technologies.get(*p).copied().unwrap_or(0) > 0))
    {
        lines.push("Status: Available to research".to_string());
    } else {
        lines.push("Status: Locked (Prerequisite required)".to_string());
    }

    if !t.categories.is_empty() {
        lines.push(format!("Categories: {}", t.categories.join(", ")));
    }
    if !parents.is_empty() {
        let reqs: Vec<String> = parents
            .iter()
            .map(|p| localized_tech_name(p, loc))
            .collect();
        lines.push(format!("Requires: {}", reqs.join(" OR ")));
    }
    if !t.paths.is_empty() {
        let nexts: Vec<String> = t
            .paths
            .iter()
            .map(|p| localized_tech_name(&p.leads_to, loc))
            .collect();
        lines.push(format!("Leads to: {}", nexts.join(", ")));
    }
    for (k, v) in t.modifiers.iter().take(4) {
        lines.push(format!("{}: {:+.2}", prettify_id(k), v));
    }

    (title, lines)
}

/// Build tooltip `(title, lines)` for `tech_id`, loading/caching technologies from `world.game_dir`.
pub fn tech_tooltip_lines(
    world: &World,
    tag: &str,
    tech_id: &str,
    loc: &LocDb,
) -> (String, Vec<String>) {
    let techs = cached_tech_db(&world.game_dir);
    tech_tooltip_lines_with_db(world, &techs, tag, tech_id, loc)
}

// ---------------------------------------------------------------------------
// Low-level Screen quad & BMFont helpers (self-contained for panel_tech)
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

/// Build the interactive Research & Technology Tree [`Screen`] using an explicit [`TechDb`].
pub fn build_tech_screen_with_db(
    ui: &Ui,
    world: &World,
    techs: &TechDb,
    tag: &str,
    panel: &TechPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };

    let (vw, vh) = (viewport.0.max(360.0), viewport.1.max(300.0));
    let white = white_tex(sink);

    let margin_x = (vw * 0.04).clamp(16.0, 48.0);
    let px = margin_x;
    let py = 56.0_f32.min(vh * 0.12);
    let pw = (vw - 2.0 * margin_x).max(320.0);
    let ph = (vh - py - 24.0).max(240.0);
    let header_h = 44.0;
    let slot_bar_h = 74.0;
    let tab_bar_h = 34.0;

    // 1. Panel frame background.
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
            [0.09, 0.11, 0.14, 0.96],
            None,
            Some(&mut bg_quads),
        );
    }
    push_rect_border(&mut screen, white, (px, py, pw, ph), 2.0, [0.40, 0.44, 0.50, 0.95], None);

    screen.widgets.push(ScreenWidget {
        name: "tech_panel_bg".to_string(),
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

    // 2. Header bar + title + close button.
    push_solid_rect(
        &mut screen,
        white,
        (px + 2.0, py + 2.0),
        (pw - 4.0, header_h - 2.0),
        [0.13, 0.16, 0.21, 0.98],
        None,
        None,
    );
    push_solid_rect(
        &mut screen,
        white,
        (px + 2.0, py + header_h),
        (pw - 4.0, 2.0),
        [0.44, 0.52, 0.62, 0.95],
        None,
        None,
    );

    let country_name = world
        .countries
        .get(tag)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(tag);
    let title = format!("{country_name} — Research & Technology");
    push_label_text(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20bs", "hoi_18mbs", "hoi_16mbs"],
        &title,
        (px + 16.0, py + 10.0),
        (pw - 80.0).max(80.0),
        26.0,
        false,
        Some([0.92, 0.94, 0.98, 1.0]),
        None,
        sink,
    );

    let close_size = 28.0;
    let close_rect = (px + pw - close_size - 10.0, py + 8.0, close_size, close_size);
    let mut close_quads = Vec::new();
    if let Some((tid, tw, th, def)) = resolve_gfx_sprite(ui, "GFX_closebutton", sink) {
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
            (close_rect.0, close_rect.1 + 4.0),
            close_rect.2,
            20.0,
            true,
            Some([1.0, 0.95, 0.92, 1.0]),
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

    // 3. Top Research Slot Bar.
    let slots = research_slot_views(world, techs, tag, &ui.loc);
    let slot_area_x = px + 10.0;
    let slot_area_y = py + header_h + 6.0;
    let slot_area_w = (pw - 20.0).max(100.0);
    let slot_gap = 8.0;
    let n_slots = slots.len().max(1);
    let slot_w = ((slot_area_w - slot_gap * (n_slots.saturating_sub(1) as f32)) / n_slots as f32)
        .max(60.0);
    let slot_h = slot_bar_h - 6.0;

    for slot in &slots {
        let sx = slot_area_x + slot.index as f32 * (slot_w + slot_gap);
        let sy = slot_area_y;
        let srect = (sx, sy, slot_w, slot_h);
        let is_selected = panel.active_slot == Some(slot.index);
        let (card_bg, card_border) = if is_selected {
            ([0.22, 0.28, 0.36, 0.96], [0.96, 0.82, 0.28, 1.0])
        } else if slot.tech_id.is_some() {
            ([0.16, 0.20, 0.25, 0.95], [0.46, 0.56, 0.68, 0.95])
        } else {
            ([0.13, 0.15, 0.18, 0.92], [0.36, 0.40, 0.46, 0.90])
        };

        let mut slot_quads = Vec::new();
        push_solid_rect(
            &mut screen,
            white,
            (sx, sy),
            (slot_w, slot_h),
            card_bg,
            None,
            Some(&mut slot_quads),
        );
        push_rect_border(
            &mut screen,
            white,
            srect,
            if is_selected { 2.0 } else { 1.0 },
            card_border,
            None,
        );

        if let Some(ref tname) = slot.tech_name {
            push_label_text(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                tname,
                (sx + 8.0, sy + 6.0),
                (slot_w - 34.0).max(20.0),
                20.0,
                false,
                Some([0.96, 0.92, 0.72, 1.0]),
                None,
                sink,
            );
            // Progress bar
            let bx = sx + 8.0;
            let by = sy + 30.0;
            let bw = (slot_w - 16.0).max(16.0);
            let bh = 10.0;
            push_solid_rect(&mut screen, white, (bx, by), (bw, bh), [0.06, 0.08, 0.10, 0.95], None, None);
            push_solid_rect(
                &mut screen,
                white,
                (bx, by),
                (bw * slot.progress.clamp(0.0, 1.0), bh),
                [0.92, 0.76, 0.22, 1.0],
                None,
                None,
            );
            let prog_txt = format!(
                "{:.0}%  ({}d left)",
                slot.progress * 100.0,
                slot.days_remaining
            );
            push_label_text(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                &prog_txt,
                (sx + 8.0, sy + 44.0),
                (slot_w - 16.0).max(20.0),
                18.0,
                false,
                Some([0.82, 0.86, 0.90, 1.0]),
                None,
                sink,
            );
        } else {
            push_label_text(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                "Empty Research Slot — Click to Research",
                (sx + 8.0, sy + 18.0),
                (slot_w - 16.0).max(20.0),
                36.0,
                true,
                Some([0.74, 0.82, 0.92, 0.95]),
                None,
                sink,
            );
        }

        screen.widgets.push(ScreenWidget {
            name: format!("research_slot:{}", slot.index),
            kind: "buttonType",
            rect: srect,
            quads: slot_quads,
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

        // Cancel button on top of active slot card (`research_cancel:{i}`).
        if slot.tech_id.is_some() {
            let cs = 18.0;
            let crect = (sx + slot_w - cs - 4.0, sy + 4.0, cs, cs);
            let mut cq = Vec::new();
            push_solid_rect(
                &mut screen,
                white,
                (crect.0, crect.1),
                (crect.2, crect.3),
                [0.55, 0.18, 0.18, 0.95],
                None,
                Some(&mut cq),
            );
            push_label_text(
                &mut screen,
                ui,
                &["hoi_16mbs"],
                "X",
                (crect.0, crect.1 + 1.0),
                crect.2,
                crect.3,
                true,
                Some([1.0, 0.92, 0.92, 1.0]),
                None,
                sink,
            );
            screen.widgets.push(ScreenWidget {
                name: format!("research_cancel:{}", slot.index),
                kind: "buttonType",
                rect: crect,
                quads: cq,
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
    }

    // 4. Folder Tab Bar.
    let tab_y = slot_area_y + slot_bar_h + 4.0;
    let tab_gap = 4.0;
    let n_tabs = TECH_FOLDERS.len();
    let tab_w = ((slot_area_w - tab_gap * (n_tabs.saturating_sub(1) as f32)) / n_tabs as f32)
        .max(36.0);

    for (ti, &(folder_id, label)) in TECH_FOLDERS.iter().enumerate() {
        let tx = slot_area_x + ti as f32 * (tab_w + tab_gap);
        let trect = (tx, tab_y, tab_w, tab_bar_h - 4.0);
        let active = panel.active_folder.eq_ignore_ascii_case(folder_id);
        let (tbg, tborder, tcol) = if active {
            (
                [0.24, 0.32, 0.42, 0.98],
                [0.92, 0.78, 0.28, 1.0],
                [1.0, 0.96, 0.80, 1.0],
            )
        } else {
            (
                [0.14, 0.17, 0.21, 0.94],
                [0.34, 0.38, 0.44, 0.90],
                [0.78, 0.82, 0.86, 0.95],
            )
        };
        let mut tq = Vec::new();
        push_solid_rect(
            &mut screen,
            white,
            (trect.0, trect.1),
            (trect.2, trect.3),
            tbg,
            None,
            Some(&mut tq),
        );
        push_rect_border(&mut screen, white, trect, 1.0, tborder, None);
        push_label_text(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            label,
            (trect.0 + 2.0, trect.1 + 6.0),
            (trect.2 - 4.0).max(8.0),
            20.0,
            true,
            Some(tcol),
            None,
            sink,
        );
        screen.widgets.push(ScreenWidget {
            name: format!("tech_folder:{folder_id}"),
            kind: "buttonType",
            rect: trect,
            quads: tq,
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

    // 5. Clipped Tech Tree Grid.
    let grid_y = tab_y + tab_bar_h + 4.0;
    let grid_rect = (
        slot_area_x,
        grid_y,
        slot_area_w,
        (py + ph - grid_y - 10.0).max(40.0),
    );
    let scissor = Some(make_scissor(grid_rect, (vw, vh)));
    push_solid_rect(
        &mut screen,
        white,
        (grid_rect.0, grid_rect.1),
        (grid_rect.2, grid_rect.3),
        [0.07, 0.09, 0.12, 0.88],
        scissor,
        None,
    );

    let nodes = layout_tech_folder(world, techs, tag, &panel.active_folder, &ui.loc);
    if nodes.is_empty() {
        push_label_text(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "No technologies in this folder.",
            (grid_rect.0 + 20.0, grid_rect.1 + 20.0),
            grid_rect.2 - 40.0,
            26.0,
            false,
            Some([0.74, 0.76, 0.80, 1.0]),
            scissor,
            sink,
        );
        return screen;
    }

    let col_step = 176.0f32;
    let row_step = 94.0f32;
    let card_w = 156.0f32;
    let card_h = 68.0f32;
    let origin_x = grid_rect.0 + 24.0;
    let origin_y = grid_rect.1 + 20.0 - panel.scroll_y;

    let mut pos_by_id: HashMap<&str, (f32, f32, TechStatus)> = HashMap::with_capacity(nodes.len());
    for n in &nodes {
        let nx = origin_x + n.grid_x * col_step;
        let ny = origin_y + n.grid_y * row_step;
        pos_by_id.insert(n.id.as_str(), (nx, ny, n.status));
    }

    // Prerequisite connector lines.
    for n in &nodes {
        let Some(&(cx, cy, child_st)) = pos_by_id.get(n.id.as_str()) else {
            continue;
        };
        let to = (cx + card_w * 0.5, cy);
        for parent_id in &n.prerequisites {
            let Some(&(px0, py0, parent_st)) = pos_by_id.get(parent_id.as_str()) else {
                continue;
            };
            let from = (px0 + card_w * 0.5, py0 + card_h);
            let bbox = (
                from.0.min(to.0) - 3.0,
                from.1.min(to.1) - 3.0,
                (from.0 - to.0).abs() + 6.0,
                (from.1 - to.1).abs() + 6.0,
            );
            if !rect_intersects(bbox, grid_rect) {
                continue;
            }
            let line_col = match (parent_st, child_st) {
                (TechStatus::Completed, TechStatus::Completed) => [0.32, 0.84, 0.42, 0.95],
                (TechStatus::Completed, TechStatus::Researching(_))
                | (TechStatus::Completed, TechStatus::Available) => [0.94, 0.78, 0.25, 0.95],
                _ => [0.44, 0.48, 0.54, 0.72],
            };
            push_ortho_connector(&mut screen, white, from, to, 2.0, line_col, scissor);
        }
    }

    // Tech node cards (frustum-culled to grid_rect).
    for n in &nodes {
        let nx = origin_x + n.grid_x * col_step;
        let ny = origin_y + n.grid_y * row_step;
        let card_rect = (nx, ny, card_w, card_h);
        if !rect_intersects(card_rect, grid_rect) {
            continue;
        }

        let (bg, border, title_col, desat) = match n.status {
            TechStatus::Completed => (
                [0.16, 0.36, 0.21, 0.95],
                [0.36, 0.86, 0.44, 1.0],
                [0.88, 0.99, 0.88, 1.0],
                0.0,
            ),
            TechStatus::Researching(_) => (
                [0.40, 0.33, 0.12, 0.96],
                [0.98, 0.82, 0.26, 1.0],
                [1.0, 0.95, 0.70, 1.0],
                0.0,
            ),
            TechStatus::Available => (
                [0.19, 0.27, 0.38, 0.96],
                [0.60, 0.78, 0.98, 1.0],
                [0.94, 0.96, 1.0, 1.0],
                0.0,
            ),
            TechStatus::Locked => (
                [0.14, 0.15, 0.17, 0.88],
                [0.32, 0.34, 0.38, 0.85],
                [0.60, 0.62, 0.66, 0.88],
                1.0,
            ),
        };

        let mut node_quads = Vec::new();
        push_solid_rect(
            &mut screen,
            white,
            (nx, ny),
            (card_w, card_h),
            bg,
            scissor,
            Some(&mut node_quads),
        );
        push_rect_border(&mut screen, white, card_rect, 1.5, border, scissor);

        if panel
            .hovered_tech
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&n.id))
        {
            push_rect_border(&mut screen, white, card_rect, 2.5, [0.98, 0.98, 1.0, 0.95], scissor);
        }

        // Optional tech sprite icon if defined in `.gfx`.
        let sprite_key = format!("GFX_{}_medium", n.id);
        let mut text_x = nx + 8.0;
        let mut text_w = card_w - 16.0;
        if let Some((tid, tw, th, def)) = resolve_gfx_sprite(ui, &sprite_key, sink) {
            let iw = 38.0;
            let ih = 32.0;
            push_sprite_fitted(
                &mut screen,
                (nx + 6.0, ny + (card_h - ih) * 0.5),
                (iw, ih),
                (tid, tw, th),
                def,
                [1.0; 4],
                desat,
                scissor,
                Some(&mut node_quads),
            );
            text_x = nx + 48.0;
            text_w = (card_w - 54.0).max(20.0);
        }

        push_label_text(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &n.name,
            (text_x, ny + 6.0),
            text_w,
            34.0,
            false,
            Some(title_col),
            scissor,
            sink,
        );

        let year_str = format!("{}", n.start_year);
        push_label_text(
            &mut screen,
            ui,
            &["hoi_16mbs"],
            &year_str,
            (text_x, ny + card_h - 22.0),
            text_w,
            18.0,
            false,
            Some([0.78, 0.80, 0.84, 0.92]),
            scissor,
            sink,
        );

        if let TechStatus::Researching(frac) = n.status {
            let bx = nx + 6.0;
            let by = ny + card_h - 8.0;
            let bw = card_w - 12.0;
            push_solid_rect(&mut screen, white, (bx, by), (bw, 4.0), [0.08, 0.08, 0.08, 0.95], scissor, None);
            push_solid_rect(
                &mut screen,
                white,
                (bx, by),
                (bw * frac.clamp(0.0, 1.0), 4.0),
                [0.98, 0.82, 0.24, 1.0],
                scissor,
                None,
            );
        }

        let hit_rect = clamp_rect_to(card_rect, grid_rect);
        screen.widgets.push(ScreenWidget {
            name: format!("tech_node:{}", n.id),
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

/// Build the interactive Research & Technology Tree [`Screen`], lazily loading
/// and caching `common/technologies` from `world.game_dir`.
pub fn build_tech_screen(
    ui: &Ui,
    world: &World,
    tag: &str,
    panel: &TechPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let techs = cached_tech_db(&world.game_dir);
    build_tech_screen_with_db(ui, world, &techs, tag, panel, viewport, sink)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_world::typed::{TechPath, Technology};
    use cw_world::{Country, CountryState, ResearchSlot};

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

    fn mk_tech(
        id: &str,
        folder: &str,
        pos: (i64, i64),
        year: i64,
        cost: f64,
        leads: &[&str],
    ) -> Technology {
        Technology {
            id: id.into(),
            research_cost: Some(cost),
            start_year: Some(year),
            folder: Some((folder.into(), pos.0, pos.1)),
            categories: vec!["infantry_weapons".into()],
            paths: leads
                .iter()
                .map(|l| TechPath {
                    leads_to: (*l).into(),
                    cost_coeff: 1.0,
                })
                .collect(),
            ..Default::default()
        }
    }

    fn sample_world_and_techs() -> (World, TechDb) {
        let mut techs = TechDb::new();
        techs.insert(
            "infantry_weapons".into(),
            mk_tech(
                "infantry_weapons",
                "infantry_folder",
                (0, 0),
                1918,
                1.0,
                &["infantry_weapons1", "support_weapons"],
            ),
        );
        techs.insert(
            "infantry_weapons1".into(),
            mk_tech(
                "infantry_weapons1",
                "infantry_folder",
                (0, 1),
                1936,
                1.0,
                &["improved_infantry_weapons"],
            ),
        );
        techs.insert(
            "support_weapons".into(),
            mk_tech(
                "support_weapons",
                "infantry_folder",
                (1, 1),
                1936,
                1.0,
                &[],
            ),
        );
        techs.insert(
            "improved_infantry_weapons".into(),
            mk_tech(
                "improved_infantry_weapons",
                "infantry_folder",
                (0, 2),
                1938,
                1.5,
                &[],
            ),
        );

        let mut st = CountryState {
            tag: "GER".into(),
            research_slots: Some(4),
            ..Default::default()
        };
        st.technologies.insert("infantry_weapons".into(), 1);
        st.research_slots_in_progress.insert(
            "infantry_weapons1".into(),
            ResearchSlot {
                points_factor: 1.0,
                used_saved_points: 0.0,
                points: 55.0, // 55 / 110 = 50%
            },
        );

        let mut w = World::default();
        w.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(st),
                ..Default::default()
            },
        );
        (w, techs)
    }

    #[test]
    fn tech_click_actions_and_state_updates() {
        let mut panel = TechPanelState::default();
        assert_eq!(panel.active_slot, None);
        assert_eq!(panel.active_folder, "infantry_folder");

        // Clicking a tech without picking a slot returns None
        assert_eq!(
            handle_tech_click("tech_node:support_weapons", &mut panel),
            TechPanelAction::None
        );

        // Pick slot 2
        assert_eq!(
            handle_tech_click("research_slot:2", &mut panel),
            TechPanelAction::PickSlot(2)
        );
        assert_eq!(panel.active_slot, Some(2));

        // Switch folder resets scroll
        panel.scroll_y = 120.0;
        assert_eq!(
            handle_tech_click("tech_folder:industry_folder", &mut panel),
            TechPanelAction::SelectFolder("industry_folder".into())
        );
        assert_eq!(panel.active_folder, "industry_folder");
        assert_eq!(panel.scroll_y, 0.0);

        // Clicking a tech with active_slot=Some(2) starts research in slot 2
        assert_eq!(
            handle_tech_click("tech_node:basic_machine_tools", &mut panel),
            TechPanelAction::StartResearch {
                slot: 2,
                tech: "basic_machine_tools".into(),
            }
        );

        // Cancel slot 0 & Close
        assert_eq!(
            handle_tech_click("research_cancel:0", &mut panel),
            TechPanelAction::CancelResearch(0)
        );
        assert_eq!(panel.active_slot, Some(0));
        assert_eq!(
            handle_tech_click("close_button", &mut panel),
            TechPanelAction::Close
        );
    }

    #[test]
    fn layout_statuses_slots_and_year_row_fallback() {
        let (w, techs) = sample_world_and_techs();
        let loc = LocDb::default();

        let slots = research_slot_views(&w, &techs, "GER", &loc);
        assert_eq!(slots.len(), 4);
        assert_eq!(slots[0].tech_id.as_deref(), Some("infantry_weapons1"));
        assert!((slots[0].progress - 0.5).abs() < 1e-4);
        assert_eq!(slots[0].days_remaining, 55);
        assert!(slots[1].tech_id.is_none());

        let nodes = layout_tech_folder(&w, &techs, "GER", "infantry_folder", &loc);
        assert_eq!(nodes.len(), 4);
        let st_of = |id: &str| nodes.iter().find(|n| n.id == id).unwrap().status;
        assert_eq!(st_of("infantry_weapons"), TechStatus::Completed);
        assert_eq!(st_of("infantry_weapons1"), TechStatus::Researching(0.5));
        assert_eq!(st_of("support_weapons"), TechStatus::Available);
        assert_eq!(st_of("improved_infantry_weapons"), TechStatus::Locked);

        // When all parsed folder coords are (0, 0), fallback lays out distinct rows by start_year
        let mut flat_techs = TechDb::new();
        flat_techs.insert(
            "t1936_a".into(),
            mk_tech("t1936_a", "industry_folder", (0, 0), 1936, 1.0, &[]),
        );
        flat_techs.insert(
            "t1936_b".into(),
            mk_tech("t1936_b", "industry_folder", (0, 0), 1936, 1.0, &[]),
        );
        flat_techs.insert(
            "t1938_a".into(),
            mk_tech("t1938_a", "industry_folder", (0, 0), 1938, 1.0, &[]),
        );
        let fallback = layout_tech_folder(&w, &flat_techs, "GER", "industry_folder", &loc);
        let a = fallback.iter().find(|n| n.id == "t1936_a").unwrap();
        let b = fallback.iter().find(|n| n.id == "t1936_b").unwrap();
        let c = fallback.iter().find(|n| n.id == "t1938_a").unwrap();
        assert_eq!(a.grid_y, b.grid_y);
        assert_ne!(a.grid_x, b.grid_x);
        assert!(c.grid_y > a.grid_y);
    }

    #[test]
    fn tooltip_and_screen_widgets() {
        let (w, techs) = sample_world_and_techs();
        let mut loc = LocDb::default();
        loc.entries
            .insert("infantry_weapons1".into(), "Infantry Equipment I".into());

        let (title, lines) = tech_tooltip_lines_with_db(&w, &techs, "GER", "infantry_weapons1", &loc);
        assert_eq!(title, "Infantry Equipment I");
        assert!(lines.iter().any(|l| l.contains("1936")));
        assert!(lines.iter().any(|l| l.contains("50%")));
        assert!(lines.iter().any(|l| l.contains("Infantry Weapons")));

        let tmp = std::env::temp_dir().join(format!("cw_panel_tech_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(tmp.join("interface"));
        let _ = std::fs::create_dir_all(tmp.join("localisation/english"));
        let mut ui = Ui::load(&tmp).expect("empty ui dir loads");
        ui.loc = loc;
        let _ = std::fs::remove_dir_all(&tmp);

        let mut sink = TestSink::new();
        let panel = TechPanelState {
            active_slot: Some(1),
            ..Default::default()
        };
        let screen =
            build_tech_screen_with_db(&ui, &w, &techs, "GER", &panel, (1280.0, 720.0), &mut sink);

        assert!(screen.widgets.iter().any(|w| w.name == "close_button" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "research_slot:0" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "research_slot:3" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "research_cancel:0" && w.is_button));
        assert!(!screen.widgets.iter().any(|w| w.name == "research_cancel:1"));
        assert_eq!(
            screen
                .widgets
                .iter()
                .filter(|w| w.name.starts_with("tech_folder:"))
                .count(),
            TECH_FOLDERS.len()
        );
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.name == "tech_node:infantry_weapons1" && w.is_button));
    }
}
