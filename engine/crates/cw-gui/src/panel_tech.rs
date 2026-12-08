//! Interactive Research & Technology Tree panel (`panel_tech`).
//!
//! Renders a country's active research slots, technology folder tabs, and the
//! selected folder's technology tree grid into a [`Screen`] draw list with
//! prerequisite connectors, progress bars, hit-testable slot/folder/tech
//! widgets, and tooltip descriptions.

use crate::screens::{
    ConnectorLine, GridEntrySpec, GuiBindings, Screen, ScreenWidget, TextureSink, Ui, UiViewState,
};
use cw_ui::loc::LocDb;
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
    #[allow(dead_code)]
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
    /// Cancel the research the player sees in `slot`. `tech` is the stable
    /// identity captured when the row was drawn; the caller resolves it to the
    /// current positional slot index so a completed/removed entry can never
    /// make the cancel button hit a different technology.
    CancelResearch { slot: usize, tech: String },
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
        // `research_cancel:<index>` (legacy) or `research_cancel:<index>:<tech_id>`.
        let (idx_s, tech) = match slot_s.split_once(':') {
            Some((i, t)) => (i, Some(t.to_string())),
            None => (slot_s, None),
        };
        if let Ok(slot) = idx_s.parse::<usize>() {
            panel.active_slot = Some(slot);
            return TechPanelAction::CancelResearch {
                slot,
                tech: tech.filter(|t| !t.is_empty()).unwrap_or_default(),
            };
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
// Shipped `.gui` view builders (`countrytechnologyview` & `countrytechtreeview`)
// ---------------------------------------------------------------------------

const ALL_TECHTREE_FOLDERS: &[&str] = &[
    "infantry_folder",
    "support_folder",
    "armour_folder",
    "nsb_armour_folder",
    "artillery_folder",
    "naval_folder",
    "mtgnavalfolder",
    "mtgnavalsupportfolder",
    "air_techs_folder",
    "bba_air_techs_folder",
    "industry_folder",
    "electronics_folder",
];

const FOLDER_TAB_BINDINGS: &[(&str, &str)] = &[
    ("infantry_folder_tab", "infantry_folder"),
    ("support_folder_tab", "support_folder"),
    ("armour_folder_tab", "armour_folder"),
    ("artillery_folder_tab", "artillery_folder"),
    ("naval_folder_tab", "naval_folder"),
    ("air_techs_folder_tab", "air_techs_folder"),
    ("electronics_folder_tab", "electronics_folder"),
    ("industry_folder_tab", "industry_folder"),
];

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

fn tech_icon_sprite(ui: &Ui, tag: &str, tech_id: &str) -> Option<String> {
    let tagged = format!("GFX_{tag}_{tech_id}_medium");
    if ui.gfx.sprites.contains_key(&tagged) {
        return Some(tagged);
    }
    let generic = format!("GFX_{tech_id}_medium");
    if ui.gfx.sprites.contains_key(&generic) {
        return Some(generic);
    }
    None
}

fn tech_bg_sprite(ui: &Ui, folder: &str, status: TechStatus) -> String {
    let state_key = match status {
        TechStatus::Completed => "researched",
        TechStatus::Researching(_) => "currently_researching",
        TechStatus::Available => "available",
        TechStatus::Locked => "unavailable",
    };
    let folder_specific = format!("GFX_technology_{folder}_{state_key}_item_bg");
    if ui.gfx.sprites.contains_key(&folder_specific) {
        return folder_specific;
    }
    format!("GFX_technology_{state_key}_item_bg")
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

fn research_speed_text(world: &World, tag: &str) -> String {
    let st = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let avg_factor = st
        .and_then(|s| {
            let mut sum = 0.0f64;
            let mut count = 0usize;
            for slot in s.research_slots_in_progress.values() {
                if slot.points_factor > 0.0 {
                    sum += slot.points_factor;
                    count += 1;
                }
            }
            (count > 0).then(|| sum / count as f64)
        })
        .unwrap_or(1.0);
    let pct = (avg_factor - 1.0) * 100.0;
    format!("{pct:+.1}%")
}

fn build_research_slots_gui(
    ui: &Ui,
    world: &World,
    techs: &TechDb,
    tag: &str,
    panel: &TechPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(360.0), viewport.1.max(300.0));
    let mut bindings = GuiBindings::default();

    for hidden in [
        "facilities",
        "highlight_research_slots",
        "highlight_facilities",
    ] {
        bindings.hidden.insert(hidden.into());
    }
    bindings
        .texts
        .insert("research_speed_value".into(), research_speed_text(world, tag));
    bindings
        .texts
        .insert("limited_research_bonus_value".into(), "0".into());
    bindings
        .scroll_offsets
        .insert("research_slots_grid".into(), (0.0, panel.scroll_y));

    let slots = research_slot_views(world, techs, tag, &ui.loc);
    let mut entries: Vec<GridEntrySpec> = Vec::with_capacity(slots.len());
    for slot in &slots {
        let mut ib = GuiBindings::default();
        ib.click_ids
            .insert("Background".into(), format!("research_slot:{}", slot.index));

        if let Some(ref tech_id) = slot.tech_id {
            let title = slot
                .tech_name
                .clone()
                .unwrap_or_else(|| localized_tech_name(tech_id, &ui.loc));
            ib.texts.insert("title".into(), title);
            let year_str = techs
                .get(tech_id)
                .and_then(|t| t.start_year)
                .map(|y| y.to_string())
                .unwrap_or_default();
            ib.texts.insert("year".into(), year_str);
            ib.texts
                .insert("eta".into(), format!("{} days", slot.days_remaining));
            ib.fills
                .insert("research_progressbar".into(), slot.progress.clamp(0.0, 1.0));
            ib.tooltips.insert(
                "Background".into(),
                tech_tooltip_lines_with_db(world, techs, tag, tech_id, &ui.loc),
            );

            if let Some(sprite) = tech_icon_sprite(ui, tag, tech_id) {
                ib.sprites.insert("technology".into(), sprite);
            } else {
                ib.hidden.insert("technology".into());
            }
            for hidden in [
                "empty_research_slot_glow",
                "designer",
                "equipment",
                "carrier_fighter",
            ] {
                ib.hidden.insert(hidden.into());
            }
        } else {
            ib.texts.insert("title".into(), "Select Research".into());
            ib.texts.insert("year".into(), String::new());
            ib.texts.insert("eta".into(), String::new());
            ib.tooltips.insert(
                "Background".into(),
                (
                    "Select Research".into(),
                    vec!["Click to open the Technology Tree for this research slot.".into()],
                ),
            );
            for hidden in [
                "research_progressbar",
                "research_progressbar_frame_icon",
                "technology",
                "designer",
                "equipment",
                "carrier_fighter",
            ] {
                ib.hidden.insert(hidden.into());
            }
        }

        entries.push(GridEntrySpec {
            template: "research_slot_entry".into(),
            pos_override: None,
            bindings: ib,
        });
    }
    bindings
        .grid_items
        .insert("research_slots_grid".into(), entries);

    let view_state = view_state_for(world, tag);
    Screen::load_with_bindings(
        ui,
        "countrytechnologyview",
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
    })
}

fn build_tech_tree_gui(
    ui: &Ui,
    world: &World,
    techs: &TechDb,
    tag: &str,
    panel: &TechPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(360.0), viewport.1.max(300.0));
    let mut bindings = GuiBindings::default();

    let active_folder: &str = ALL_TECHTREE_FOLDERS
        .iter()
        .copied()
        .find(|f| f.eq_ignore_ascii_case(&panel.active_folder))
        .unwrap_or("infantry_folder");

    for &folder in ALL_TECHTREE_FOLDERS {
        if !folder.eq_ignore_ascii_case(active_folder) {
            bindings.hidden.insert(folder.into());
        }
    }

    // Hide DLC-duplicate folder tabs and tutorial highlight glows.
    for hidden in [
        "nsb_armour_folder_tab",
        "mtgnavalfolder_tab",
        "mtgnavalsupportfolder_tab",
        "bba_air_techs_folder_tab",
        "highlight_infantry_1",
        "highlight_industry_1",
        "highlight_industry_2",
        "highlight_engineering_1",
        "highlight_infantry_folder",
        "highlight_engineering_folder",
        "highlight_industry_folder",
    ] {
        bindings.hidden.insert(hidden.into());
    }

    // Bind the 8 canonical folder tabs with click IDs + selected frame highlight.
    for &(tab_name, folder_id) in FOLDER_TAB_BINDINGS {
        bindings
            .click_ids
            .insert(tab_name.into(), format!("tech_folder:{folder_id}"));
        let frame = if active_folder.eq_ignore_ascii_case(folder_id) {
            1
        } else {
            0
        };
        bindings.frames.insert(tab_name.into(), frame);
    }

    bindings
        .scroll_offsets
        .insert(active_folder.into(), (0.0, panel.scroll_y));

    let preferred_tmpl = format!("techtree_{active_folder}_item");
    let template_name = if ui.gui.windows.contains_key(&preferred_tmpl) {
        preferred_tmpl
    } else {
        "techtree_infantry_folder_item".to_string()
    };
    let (card_w, card_h, tx_off, ty_off) = ui
        .gui
        .windows
        .get(&template_name)
        .map(|tmpl| {
            let (w, h) = tmpl.size().unwrap_or((183.0, 84.0));
            let (ox, oy) = tmpl.anchored_pos((0.0, 0.0, w, h), (w, h));
            (w.max(72.0), h.max(64.0), ox, oy)
        })
        .unwrap_or((183.0, 84.0, 0.0, 0.0));

    let nodes = layout_tech_folder(world, techs, tag, active_folder, &ui.loc);
    let col_step = (card_w + 26.0).max(204.0);
    let row_step = (card_h + 22.0).max(96.0);
    let origin_x = 40.0f32;
    let origin_y = 86.0f32;

    let mut pos_by_id: HashMap<&str, (f32, f32, TechStatus)> = HashMap::with_capacity(nodes.len());
    for n in &nodes {
        let px = origin_x + n.grid_x * col_step;
        let py = origin_y + n.grid_y * row_step;
        pos_by_id.insert(n.id.as_str(), (px, py, n.status));
    }

    let mut lines: Vec<ConnectorLine> = Vec::new();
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
            let color = match (parent_st, child_st) {
                (TechStatus::Completed, TechStatus::Completed) => [0.32, 0.84, 0.42, 0.95],
                (TechStatus::Completed, TechStatus::Researching(_))
                | (TechStatus::Completed, TechStatus::Available) => [0.94, 0.78, 0.25, 0.95],
                _ => [0.44, 0.48, 0.54, 0.76],
            };
            push_ortho_lines(&mut lines, from, to, 2.2, color);
        }
    }
    if !lines.is_empty() {
        bindings.pre_lines.insert(active_folder.into(), lines);
    }

    let mut entries: Vec<GridEntrySpec> = Vec::with_capacity(nodes.len());
    for n in &nodes {
        let &(px, py, _) = pos_by_id.get(n.id.as_str()).unwrap();
        let mut ib = GuiBindings::default();

        let bg_sprite = tech_bg_sprite(ui, active_folder, n.status);
        ib.sprites.insert("Background".into(), bg_sprite.clone());
        ib.sprites.insert("bg".into(), bg_sprite);

        let icon_sprite =
            tech_icon_sprite(ui, tag, &n.id).unwrap_or_else(|| "GFX_technology_medium".to_string());
        ib.sprites.insert("Icon".into(), icon_sprite);
        ib.texts.insert("Name".into(), n.name.clone());

        let cid = format!("tech_node:{}", n.id);
        ib.click_ids.insert("Background".into(), cid.clone());
        ib.click_ids.insert("bg".into(), cid);

        let tip = tech_tooltip_lines_with_db(world, techs, tag, &n.id, &ui.loc);
        ib.tooltips.insert("Background".into(), tip.clone());
        ib.tooltips.insert("bg".into(), tip);

        for hidden in [
            "bonus_icon",
            "bonus",
            "sub_technology_slot_0",
            "sub_technology_slot_1",
            "sub_technology_slot_2",
            "sub_technology_slot_3",
            "can_assign_design_team_icon",
            "special_project_specialization_list",
        ] {
            ib.hidden.insert(hidden.into());
        }

        entries.push(GridEntrySpec {
            template: template_name.clone(),
            pos_override: Some((px - tx_off, py - ty_off)),
            bindings: ib,
        });
    }
    bindings.grid_items.insert(active_folder.into(), entries);

    let view_state = view_state_for(world, tag);
    Screen::load_with_bindings(
        ui,
        "countrytechtreeview",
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
    })
}

/// Lightweight synthetic fallback used only when shipped `.gui` windows are not loaded
/// (e.g. headless unit tests running without `HOI4_DIR`).
fn build_tech_screen_synthetic(
    ui: &Ui,
    world: &World,
    techs: &TechDb,
    tag: &str,
    panel: &TechPanelState,
    viewport: (f32, f32),
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    let (vw, vh) = (viewport.0.max(360.0), viewport.1.max(300.0));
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

    screen
        .widgets
        .push(mk_btn("close_button".into(), (vw - 44.0, 64.0, 28.0, 28.0), None));

    let slots = research_slot_views(world, techs, tag, &ui.loc);
    for slot in &slots {
        let sx = 24.0 + slot.index as f32 * 200.0;
        screen.widgets.push(mk_btn(
            format!("research_slot:{}", slot.index),
            (sx, 106.0, 190.0, 68.0),
            None,
        ));
        if let Some(ref tech_id) = slot.tech_id {
            screen.widgets.push(mk_btn(
                format!("research_cancel:{}:{tech_id}", slot.index),
                (sx + 168.0, 110.0, 18.0, 18.0),
                None,
            ));
        }
    }

    for (ti, &(folder_id, _)) in TECH_FOLDERS.iter().enumerate() {
        screen.widgets.push(mk_btn(
            format!("tech_folder:{folder_id}"),
            (24.0 + ti as f32 * 110.0, 184.0, 104.0, 30.0),
            None,
        ));
    }

    let nodes = layout_tech_folder(world, techs, tag, &panel.active_folder, &ui.loc);
    for n in &nodes {
        let nx = 40.0 + n.grid_x * 176.0;
        let ny = 230.0 + n.grid_y * 94.0 - panel.scroll_y;
        if ny + 68.0 > 220.0 && ny < vh {
            let tip = tech_tooltip_lines_with_db(world, techs, tag, &n.id, &ui.loc);
            screen.widgets.push(mk_btn(
                format!("tech_node:{}", n.id),
                (nx, ny, 156.0, 68.0),
                Some(tip),
            ));
        }
    }
    screen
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
    if panel.active_slot.is_none() {
        if ui.gui.windows.contains_key("countrytechnologyview") {
            return build_research_slots_gui(ui, world, techs, tag, panel, viewport, sink);
        }
    } else if ui.gui.windows.contains_key("countrytechtreeview") {
        return build_tech_tree_gui(ui, world, techs, tag, panel, viewport, sink);
    }
    build_tech_screen_synthetic(ui, world, techs, tag, panel, viewport)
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
    use crate::screens::{TexId, TexKey};
    use cw_ui::Rgba;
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
            handle_tech_click("research_cancel:0:infantry_weapons1", &mut panel),
            TechPanelAction::CancelResearch {
                slot: 0,
                tech: "infantry_weapons1".into()
            }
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
        assert!(screen
            .widgets
            .iter()
            .any(|w| w.name == "research_cancel:0:infantry_weapons1" && w.is_button));
        assert!(!screen.widgets.iter().any(|w| w.name.starts_with("research_cancel:1")));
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

    #[test]
    fn real_gui_technology_and_techtree_views_load() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let path = std::path::PathBuf::from(game_dir);
        if !path.join("interface/countrytechnologyview.gui").exists()
            || !path.join("interface/countrytechtreeview.gui").exists()
        {
            return;
        }
        let ui = Ui::load(&path).expect("real HOI4 Ui loads");
        let (w, techs) = sample_world_and_techs();
        let mut sink = TestSink::new();

        // 1. Research slots overview (`active_slot: None`) -> real `countrytechnologyview`
        let slots_panel = TechPanelState::default();
        let slots_screen = build_tech_screen_with_db(
            &ui,
            &w,
            &techs,
            "GER",
            &slots_panel,
            (1280.0, 720.0),
            &mut sink,
        );
        assert!(slots_screen.widgets.iter().any(|w| w.name == "countrytechnologyview"));
        assert!(slots_screen.widgets.iter().any(|w| w.name == "close_button" && w.is_button));
        assert!(slots_screen.widgets.iter().any(|w| w.name == "research_speed_value"));
        assert!(!slots_screen.widgets.iter().any(|w| w.name == "facilities"));
        assert!(slots_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "research_slot:0" && w.is_button && w.tooltip.is_some()));
        assert!(slots_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "research_slot:3" && w.is_button));
        assert!(slots_screen.quads.len() > 20);

        // 2. Tech tree view (`active_slot: Some(1)`) -> real `countrytechtreeview`
        let tree_panel = TechPanelState {
            active_slot: Some(1),
            active_folder: "infantry_folder".into(),
            ..Default::default()
        };
        let tree_screen = build_tech_screen_with_db(
            &ui,
            &w,
            &techs,
            "GER",
            &tree_panel,
            (1280.0, 720.0),
            &mut sink,
        );
        assert!(tree_screen.widgets.iter().any(|w| w.name == "countrytechtreeview"));
        assert!(tree_screen.widgets.iter().any(|w| w.name == "infantry_folder"));
        assert!(!tree_screen.widgets.iter().any(|w| w.name == "armour_folder"));
        assert!(!tree_screen.widgets.iter().any(|w| w.name == "industry_folder"));
        assert!(!tree_screen.widgets.iter().any(|w| w.name == "nsb_armour_folder_tab"));
        assert!(!tree_screen.widgets.iter().any(|w| w.name == "highlight_infantry_1"));
        assert!(!tree_screen.widgets.iter().any(|w| w.name == "bonus"));
        assert_eq!(
            tree_screen
                .widgets
                .iter()
                .filter(|w| w.action_key().starts_with("tech_folder:"))
                .count(),
            TECH_FOLDERS.len()
        );
        assert!(tree_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "tech_node:infantry_weapons1" && w.is_button && w.tooltip.is_some()));
        assert!(tree_screen.quads.len() > 20);
    }
}
