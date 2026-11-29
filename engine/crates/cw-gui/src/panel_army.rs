//! Interactive Army, Generals & Battleplans (`countryarmyview` + `armyview_army_entry`
//! + `battleplantools_window`) panel rendered exclusively from shipped HOI4 `.gui`
//! windows and entry templates via [`Screen::load_with_bindings`] and
//! [`Screen::stamp_template`].

use crate::screens::{
    GridEntrySpec, GuiBindings, Screen, ScreenWidget, TextureSink, Ui, UiViewState,
};
use cw_world::fronts::{
    Army, BattleplanMode, FrontManager, GeneralStats, CORPS_COMMANDER_DIVISIONS_CAP, MAX_PLANNING,
};
use cw_world::units::{Division, UnitManager};
use cw_world::World;
use std::collections::HashMap;

/// Transient UI state for the interactive Army / Battleplan panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArmyPanelState {
    pub selected_army: Option<u32>,
    pub scroll_y: f32,
}

/// Action emitted by clicking a widget inside the Army / Battleplan panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArmyPanelAction {
    None,
    SelectArmy(u32),
    CreateFrontline(u32),
    ToggleExecute(u32),
    CycleMode(u32),
    Close,
}

/// Route a clicked widget's `action_key()` inside `countryarmyview` / `battleplantools_window`
/// to an [`ArmyPanelAction`], updating `panel.selected_army` when an army action is triggered.
pub fn handle_army_click(widget_name: &str, panel: &mut ArmyPanelState) -> ArmyPanelAction {
    if let Some(rest) = widget_name.strip_prefix("army_sel:") {
        if let Ok(id) = rest.parse::<u32>() {
            panel.selected_army = Some(id);
            return ArmyPanelAction::SelectArmy(id);
        }
        return ArmyPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_front:") {
        if let Ok(id) = rest.parse::<u32>() {
            panel.selected_army = Some(id);
            return ArmyPanelAction::CreateFrontline(id);
        }
        return ArmyPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_exec:") {
        if let Ok(id) = rest.parse::<u32>() {
            panel.selected_army = Some(id);
            return ArmyPanelAction::ToggleExecute(id);
        }
        return ArmyPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_mode:") {
        if let Ok(id) = rest.parse::<u32>() {
            panel.selected_army = Some(id);
            return ArmyPanelAction::CycleMode(id);
        }
        return ArmyPanelAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        return ArmyPanelAction::Close;
    }
    ArmyPanelAction::None
}

/// Build the interactive Army & Battleplans [`Screen`] for `tag`.
///
/// Loads the real shipped `countryarmyview` window via [`Screen::load_with_bindings`],
/// populates `army_units/item_grid` with real `armyview_army_entry` templates for each
/// army belonging to `tag`, and stamps the shipped `battleplantools_window` toolbar at
/// the bottom when an army is selected.
#[allow(clippy::too_many_arguments)]
pub fn build_army_screen(
    ui: &Ui,
    world: &World,
    fronts: &FrontManager,
    units: &UnitManager,
    tag: &str,
    state: &UiViewState,
    panel: &ArmyPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vx, vy, vw_raw, vh_raw) = viewport;
    let vw = vw_raw.max(320.0);
    let vh = vh_raw.max(240.0);

    let armies = fronts.armies_of(tag);
    let div_by_id: HashMap<u32, &Division> = units.divisions.iter().map(|d| (d.id, d)).collect();

    if !ui.gui.windows.contains_key("countryarmyview") {
        return build_army_fallback(&armies, panel, (vx, vy, vw, vh));
    }

    // Ensure `countryarmyview` renders the Army tab (`army_tab = 0`).
    let mut army_view_state = state.clone();
    army_view_state.army_tab = 0;

    let selected = panel
        .selected_army
        .and_then(|id| armies.iter().copied().find(|a| a.id == id))
        .or_else(|| armies.first().copied());

    let total_divs: usize = armies.iter().map(|a| a.divisions.len()).sum();
    let active_fronts = armies.iter().filter(|a| a.frontline.is_some()).count();
    let executing_fronts = armies
        .iter()
        .filter(|a| a.frontline.as_ref().is_some_and(|f| f.executing))
        .count();

    let mut bindings = GuiBindings::default();
    // Show Army tab strictly; hide Navy & Air tabs so `item_grid` binds only `army_units/item_grid`.
    for shown in ["army_header", "army_units"] {
        bindings.shown.insert(shown.into());
    }
    for hidden in [
        "navy_header",
        "navy_units",
        "air_header",
        "air_units",
        "destroyed_ships_open",
    ] {
        bindings.hidden.insert(hidden.into());
    }

    let country_label = world
        .countries
        .get(tag)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(tag);
    let army_label = ui.loc.get("ARMY_ARMY_LABEL").unwrap_or("Army");

    bindings
        .frames
        .insert("army_overview_top".into(), 0);
    bindings
        .texts
        .insert("army_title".into(), format!("{army_label} — {country_label}"));
    bindings
        .texts
        .insert("unit_count".into(), format!("{total_divs} Divisions"));
    bindings
        .texts
        .insert("battalion_count".into(), format!("{} Armies", armies.len()));
    bindings
        .texts
        .insert("special_forces_cap".into(), active_fronts.to_string());
    bindings
        .click_ids
        .insert("close_button".into(), "close_button".into());

    // Bind `army_header` bar controls to the currently selected army.
    if let Some(sel) = selected {
        let mode_str = sel
            .frontline
            .as_ref()
            .map(|f| f.mode.label())
            .unwrap_or("Balanced");
        let exec_str = if sel.frontline.as_ref().is_some_and(|f| f.executing) {
            "§GHALT§!"
        } else {
            "§YEXEC§!"
        };
        bindings
            .texts
            .insert("army_sort_type".into(), "Frontline".into());
        bindings
            .click_ids
            .insert("army_sort_type".into(), format!("army_front:{}", sel.id));
        bindings
            .texts
            .insert("army_sort_name".into(), "Army / General".into());
        bindings
            .texts
            .insert("army_sort_theatre".into(), format!("Mode: {mode_str}"));
        bindings
            .click_ids
            .insert("army_sort_theatre".into(), format!("army_mode:{}", sel.id));
        bindings
            .texts
            .insert("army_sort_group".into(), exec_str.into());
        bindings
            .click_ids
            .insert("army_sort_group".into(), format!("army_exec:{}", sel.id));
    }

    // Bottom status bar (`theatres_count`).
    let footer = if let Some(sel) = selected {
        format_selected_footer(ui, sel, fronts)
    } else {
        format!(
            "{} Armies · {active_fronts} Fronts · {executing_fronts} Executing",
            armies.len()
        )
    };
    bindings.texts.insert("theatres_count".into(), footer);

    // Populate `army_units/item_grid` with authentic `armyview_army_entry` rows.
    let has_entry = ui.gui.windows.contains_key("armyview_army_entry");
    let mut entries = Vec::with_capacity(armies.len());
    if has_entry {
        for &army in &armies {
            let is_selected = panel.selected_army == Some(army.id);
            entries.push(build_army_entry(ui, army, fronts, &div_by_id, is_selected));
        }
    }
    bindings
        .scroll_offsets
        .insert("item_grid".into(), (0.0, panel.scroll_y.max(0.0)));
    bindings.grid_items.insert("item_grid".into(), entries);

    let mut screen = match Screen::load_with_bindings(
        ui,
        "countryarmyview",
        (vx, vy, vw, vh),
        &army_view_state,
        &bindings,
        sink,
    ) {
        Ok(s) => s,
        Err(_) => return build_army_fallback(&armies, panel, (vx, vy, vw, vh)),
    };

    // Stamp authentic `battleplantools_window` at the bottom when an army is selected.
    if let Some(sel) = selected {
        if ui.gui.windows.contains_key("battleplantools_window") {
            stamp_battleplan_toolbar(
                &mut screen,
                ui,
                sel,
                fronts,
                (vx, vy, vw, vh),
                &army_view_state,
                sink,
            );
        }
    }

    screen.dirty = true;
    screen
}

fn build_army_entry(
    ui: &Ui,
    army: &Army,
    fronts: &FrontManager,
    div_by_id: &HashMap<u32, &Division>,
    is_selected: bool,
) -> GridEntrySpec {
    let mut eb = GuiBindings::default();

    let (avg_org, avg_str, any_combat) = army_readiness(army, div_by_id);
    let avg_plan = army_avg_planning(army, fronts);
    let plan_pct = (avg_plan * 100.0).round() as u32;

    let sel_prefix = if is_selected { "§Y> §!" } else { "" };
    eb.texts.insert(
        "name".into(),
        format!(
            "{sel_prefix}{} ({}/{})",
            army.name,
            army.divisions.len(),
            CORPS_COMMANDER_DIVISIONS_CAP
        ),
    );

    let general_label = match &army.general {
        Some(g) => format!(
            "{} ({}/{}/{}/{})",
            localize_general_name(ui, g),
            g.attack,
            g.defense,
            g.planning,
            g.logistics
        ),
        None => "No General".to_string(),
    };
    eb.texts.insert("theatre".into(), general_label.clone());

    let (plan_label, is_executing) = match &army.frontline {
        Some(f) => {
            let state_tag = if f.executing { "§GEXEC§!" } else { "§YHOLD§!" };
            (
                format!(
                    "{state_tag} vs {} · {} {plan_pct}%",
                    f.target_tag,
                    f.mode.label()
                ),
                f.executing,
            )
        }
        None => ("No Frontline".to_string(), false),
    };
    eb.texts.insert("group".into(), plan_label);

    if let Some(g) = &army.general {
        if !g.portrait.is_empty() && ui.gfx.sprites.contains_key(&g.portrait) {
            eb.sprites.insert("icon".into(), g.portrait.clone());
        }
        let avg_skill = (u32::from(g.attack) + u32::from(g.defense)) / 2;
        eb.frames.insert("level".into(), avg_skill.min(4));
    } else {
        eb.hidden.insert("level".into());
    }

    eb.fills.insert("organization_progressbar".into(), avg_org);
    eb.fills.insert("strength_progressbar".into(), avg_str);

    if !is_executing && !any_combat {
        eb.hidden.insert("battle_icon".into());
    }
    for hidden in [
        "expeditionary_flag",
        "colonial_force_flag_frame",
        "exile_force_flag_frame",
        "foreign_template_flag",
        "obsolete_template_warning",
    ] {
        eb.hidden.insert(hidden.into());
    }

    // Wire real `.gui` buttons inside `armyview_army_entry`.
    eb.click_ids
        .insert("btn_bg".into(), format!("army_sel:{}", army.id));
    eb.click_ids
        .insert("unit_details_button".into(), format!("army_front:{}", army.id));
    eb.click_ids
        .insert("group_marker".into(), format!("army_exec:{}", army.id));

    let tip_lines = build_army_tooltip_lines(ui, army, avg_org, avg_str, avg_plan);
    eb.tooltips
        .insert("btn_bg".into(), (army.name.clone(), tip_lines.clone()));
    eb.tooltips.insert(
        "unit_details_button".into(),
        (
            format!("Frontline — {}", army.name),
            vec!["Click to assign/refresh frontline against neighbor".into()],
        ),
    );
    eb.tooltips.insert(
        "group_marker".into(),
        (
            format!(
                "{} Battleplan — {}",
                if is_executing { "Halt" } else { "Execute" },
                army.name
            ),
            tip_lines,
        ),
    );

    GridEntrySpec {
        template: "armyview_army_entry".into(),
        pos_override: None,
        bindings: eb,
    }
}

#[allow(clippy::too_many_arguments)]
fn stamp_battleplan_toolbar(
    screen: &mut Screen,
    ui: &Ui,
    army: &Army,
    fronts: &FrontManager,
    viewport: (f32, f32, f32, f32),
    view_state: &UiViewState,
    sink: &mut impl TextureSink,
) {
    let (vx, vy, vw, vh) = viewport;
    let mut tb = GuiBindings::default();

    for hidden in [
        "battleplantools_area_defense_config_window",
        "draw_defence_tutorial_glow",
        "draw_offense_tutorial_glow",
        "btn_exercise_anim",
        "icn_exercise_stop_at_max",
        "operation_name",
    ] {
        tb.hidden.insert(hidden.into());
    }

    let (mode, exec, front_summary) = match &army.frontline {
        Some(f) => {
            let status = if f.executing { "EXECUTING" } else { "READY" };
            (
                f.mode,
                f.executing,
                format!(
                    "Front vs {} ({}p) · {} · {status}",
                    f.target_tag,
                    f.friendly_provinces.len(),
                    f.mode.label()
                ),
            )
        }
        None => (BattleplanMode::Balanced, false, "No Active Frontline".into()),
    };

    let avg_plan_pct = (army_avg_planning(army, fronts) * 100.0).round() as u32;
    tb.texts.insert(
        "title".into(),
        format!("{} — {front_summary} ({avg_plan_pct}% plan)", army.name),
    );

    let mode_frame = match mode {
        BattleplanMode::Cautious => 0,
        BattleplanMode::Balanced => 1,
        BattleplanMode::Aggressive => 2,
    };
    tb.frames.insert("btn_priority".into(), mode_frame);
    tb.frames
        .insert("icon_execute_type".into(), if exec { 1 } else { 2 });

    tb.click_ids
        .insert("btn_order_draw_defence".into(), format!("army_front:{}", army.id));
    tb.click_ids
        .insert("btn_order_draw_offence".into(), format!("army_exec:{}", army.id));
    tb.click_ids
        .insert("btn_priority".into(), format!("army_mode:{}", army.id));

    tb.tooltips.insert(
        "btn_order_draw_defence".into(),
        (
            "Create Frontline".into(),
            vec![format!("Extract contiguous border frontline for {}", army.name)],
        ),
    );
    tb.tooltips.insert(
        "btn_order_draw_offence".into(),
        (
            if exec {
                "Halt Battleplan".into()
            } else {
                "Execute Battleplan".into()
            },
            vec![format!("Mode: {} | Avg Planning: {avg_plan_pct}%", mode.label())],
        ),
    );
    tb.tooltips.insert(
        "btn_priority".into(),
        (
            format!("Execution Posture: {}", mode.label()),
            vec![
                "Click to cycle: Cautious -> Balanced -> Aggressive".into(),
                format!(
                    "Min ratio: {:.2}x | Min org: {:.0}%",
                    mode.min_strength_ratio(),
                    mode.min_org_ratio() * 100.0
                ),
            ],
        ),
    );

    let bar_w = 505.0f32.min(vw);
    let bar_h = 68.0f32;
    let bar_x = vx + ((vw - bar_w) * 0.5).max(0.0);
    let bar_y = (vy + vh - bar_h - 12.0).max(vy);
    screen.stamp_template(
        ui,
        "battleplantools_window",
        (bar_x, bar_y, bar_w, bar_h),
        None,
        view_state,
        &tb,
        sink,
    );
}

fn army_readiness(army: &Army, div_by_id: &HashMap<u32, &Division>) -> (f32, f32, bool) {
    let mut org_sum = 0.0f32;
    let mut str_sum = 0.0f32;
    let mut count = 0u32;
    let mut any_combat = false;
    for &id in &army.divisions {
        if let Some(div) = div_by_id.get(&id) {
            org_sum += (div.org / div.max_org.max(1.0)).clamp(0.0, 1.0);
            str_sum += div.strength.clamp(0.0, 1.0);
            any_combat |= div.in_combat.is_some();
            count += 1;
        }
    }
    if count == 0 {
        (1.0, 1.0, false)
    } else {
        (org_sum / count as f32, str_sum / count as f32, any_combat)
    }
}

fn army_avg_planning(army: &Army, fronts: &FrontManager) -> f32 {
    if army.divisions.is_empty() {
        return 0.0;
    }
    let sum: f32 = army
        .divisions
        .iter()
        .map(|&id| fronts.raw_planning_for(id))
        .sum();
    (sum / army.divisions.len() as f32).clamp(0.0, MAX_PLANNING)
}

fn localize_general_name(ui: &Ui, gen: &GeneralStats) -> String {
    if let Some(loc) = ui.loc.get(&gen.name) {
        if !loc.is_empty() {
            return loc.to_string();
        }
    }
    if let Some(loc) = ui.loc.get(&gen.character_id) {
        if !loc.is_empty() {
            return loc.to_string();
        }
    }
    humanize_char_id(&gen.name)
}

fn humanize_char_id(raw: &str) -> String {
    let stripped = match raw.split_once('_') {
        Some((prefix, rest))
            if prefix.len() == 3 && prefix.bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            rest
        }
        _ => raw,
    };
    stripped
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_selected_footer(ui: &Ui, army: &Army, fronts: &FrontManager) -> String {
    let gen_str = match &army.general {
        Some(g) => format!(
            "{} (ATK+{}% DEF+{}%)",
            localize_general_name(ui, g),
            (g.attack_bonus() * 100.0).round() as u32,
            (g.defense_bonus() * 100.0).round() as u32
        ),
        None => "Unassigned".to_string(),
    };
    let plan_pct = (army_avg_planning(army, fronts) * 100.0).round() as u32;
    format!("{} · {gen_str} · Plan {plan_pct}%", army.name)
}

fn build_army_tooltip_lines(
    ui: &Ui,
    army: &Army,
    avg_org: f32,
    avg_str: f32,
    avg_plan: f32,
) -> Vec<String> {
    let mut lines = vec![format!(
        "Divisions: {}/{} | Avg Org: {:.0}% | Avg Str: {:.0}%",
        army.divisions.len(),
        CORPS_COMMANDER_DIVISIONS_CAP,
        avg_org * 100.0,
        avg_str * 100.0
    )];
    if let Some(g) = &army.general {
        lines.push(format!(
            "General: {} (ATK {} / DEF {} / PLN {} / LOG {})",
            localize_general_name(ui, g),
            g.attack,
            g.defense,
            g.planning,
            g.logistics
        ));
        lines.push(format!(
            "Leader Modifiers: +{:.1}% Attack, +{:.1}% Defense",
            g.attack_bonus() * 100.0,
            g.defense_bonus() * 100.0
        ));
    }
    if let Some(f) = &army.frontline {
        lines.push(format!(
            "Frontline vs {}: {} friendly / {} enemy border tiles",
            f.target_tag,
            f.friendly_provinces.len(),
            f.enemy_border_provinces.len()
        ));
        lines.push(format!(
            "Battleplan: {} ({}) | Avg Planning: {:.0}% / {:.0}%",
            if f.executing { "EXECUTING" } else { "HOLDING" },
            f.mode.label(),
            avg_plan * 100.0,
            MAX_PLANNING * 100.0
        ));
    } else {
        lines.push("No frontline assigned".into());
    }
    lines
}

fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    let hb = haystack.as_bytes();
    if needle_lower.is_empty() || hb.len() < needle_lower.len() {
        return false;
    }
    hb.windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

/// Test-only synthetic hit-rect fallback when shipped `.gui` files are not loaded.
fn build_army_fallback(
    armies: &[&Army],
    panel: &ArmyPanelState,
    viewport: (f32, f32, f32, f32),
) -> Screen {
    let (vx, vy, _vw, _vh) = viewport;
    let mut widgets = Vec::new();
    let push_btn = |widgets: &mut Vec<ScreenWidget>, name: &str, click_id: String, rect| {
        widgets.push(ScreenWidget {
            name: name.to_string(),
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
            click_id: Some(click_id),
            tooltip: None,
        });
    };

    push_btn(&mut widgets, "close_button", "close_button".into(), (vx + 507.0, vy + 88.0, 32.0, 32.0));

    let active_id = panel
        .selected_army
        .or_else(|| armies.first().map(|a| a.id));
    if let Some(id) = active_id {
        push_btn(&mut widgets, "army_sort_type", format!("army_front:{id}"), (vx + 10.0, vy + 225.0, 120.0, 23.0));
        push_btn(&mut widgets, "army_sort_theatre", format!("army_mode:{id}"), (vx + 302.0, vy + 225.0, 140.0, 23.0));
        push_btn(&mut widgets, "army_sort_group", format!("army_exec:{id}"), (vx + 447.0, vy + 225.0, 64.0, 23.0));
    }

    for (i, army) in armies.iter().enumerate() {
        let y = vy + 275.0 + i as f32 * 36.0 - panel.scroll_y.max(0.0);
        push_btn(&mut widgets, "btn_bg", format!("army_sel:{}", army.id), (vx + 13.0, y, 440.0, 35.0));
        push_btn(&mut widgets, "unit_details_button", format!("army_front:{}", army.id), (vx + 14.0, y + 2.0, 32.0, 30.0));
        push_btn(&mut widgets, "group_marker", format!("army_exec:{}", army.id), (vx + 474.0, y + 2.0, 32.0, 30.0));
    }

    Screen {
        quads: Vec::new(),
        widgets,
        text_quads: 0,
        dirty: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{TexId, TexKey};
    use cw_map::{Adjacency, EdgeKind};
    use cw_ui::Rgba;
    use cw_world::Country;
    use std::path::Path;

    #[derive(Default)]
    struct MockSink {
        entries: HashMap<TexKey, (TexId, u32, u32)>,
        next_id: usize,
    }

    impl TextureSink for MockSink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.entries.get(key).copied()
        }

        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            let id = TexId(self.next_id);
            self.next_id += 1;
            let entry = (id, rgba.width, rgba.height);
            self.entries.insert(key, entry);
            entry
        }
    }

    fn empty_ui() -> Ui {
        Ui::load(Path::new("/nonexistent_cw_gui_army_test_dir")).expect("empty Ui::load")
    }

    fn sample_army_fixture() -> (World, FrontManager, UnitManager, u32) {
        let mut world = World::default();
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                ..Default::default()
            },
        );

        let mut units = UnitManager::new();
        units.divisions.push(Division {
            id: 1,
            owner: "GER".into(),
            name: "1. Infanterie-Division".into(),
            template: "Infanterie-Division".into(),
            province: 1,
            org: 54.0,
            max_org: 60.0,
            strength: 0.95,
            manpower: 9_000,
            max_manpower: 9_000,
            equipment_fill: 1.0,
            speed_kmh: 4.0,
            experience: 0.2,
            path: Vec::new(),
            move_progress_hours: 0.0,
            move_required_hours: 0.0,
            in_combat: None,
            retreating: false,
        });

        let mut adj = Adjacency::new();
        adj.add_edge(1, 2, EdgeKind::Land);
        let mut controllers = HashMap::new();
        controllers.insert(1, "GER".into());
        controllers.insert(2, "POL".into());

        let mut fronts = FrontManager::new();
        let army_id = fronts.create_army("GER", "1st Army".into(), vec![1]);
        fronts.assign_general(
            army_id,
            GeneralStats {
                character_id: "GER_erwin_rommel".into(),
                name: "GER_erwin_rommel".into(),
                portrait: "GFX_portrait_GER_erwin_rommel".into(),
                attack: 4,
                defense: 4,
                planning: 4,
                logistics: 2,
                traits: vec!["trickster".into()],
            },
        );
        fronts.create_frontline(army_id, "POL", &adj, &controllers).unwrap();
        fronts.armies[0].division_planning.insert(1, 0.20);
        (world, fronts, units, army_id)
    }

    #[test]
    fn army_click_routing_covers_all_actions() {
        let mut panel = ArmyPanelState::default();
        assert_eq!(handle_army_click("army_sel:7", &mut panel), ArmyPanelAction::SelectArmy(7));
        assert_eq!(panel.selected_army, Some(7));

        assert_eq!(
            handle_army_click("army_front:7", &mut panel),
            ArmyPanelAction::CreateFrontline(7)
        );
        assert_eq!(
            handle_army_click("army_exec:7", &mut panel),
            ArmyPanelAction::ToggleExecute(7)
        );
        assert_eq!(
            handle_army_click("army_mode:7", &mut panel),
            ArmyPanelAction::CycleMode(7)
        );
        assert_eq!(handle_army_click("close_button", &mut panel), ArmyPanelAction::Close);
        assert_eq!(handle_army_click("unrelated_widget", &mut panel), ArmyPanelAction::None);
        assert_eq!(handle_army_click("army_sel:notanint", &mut panel), ArmyPanelAction::None);
    }

    #[test]
    fn army_fallback_screen_wires_expected_click_ids() {
        let ui = empty_ui();
        let (world, fronts, units, army_id) = sample_army_fixture();
        let mut sink = MockSink::default();
        let state = UiViewState::default();
        let panel = ArmyPanelState {
            selected_army: Some(army_id),
            scroll_y: 0.0,
        };

        let screen = build_army_screen(
            &ui,
            &world,
            &fronts,
            &units,
            "GER",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 720.0),
            &mut sink,
        );

        for expected in [
            format!("army_sel:{army_id}"),
            format!("army_front:{army_id}"),
            format!("army_exec:{army_id}"),
            format!("army_mode:{army_id}"),
            "close_button".to_string(),
        ] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == expected)
                .unwrap_or_else(|| panic!("missing widget {expected}"));
            assert!(w.is_button, "{expected} must be clickable");
        }
    }

    #[test]
    fn real_hoi4_army_panel_uses_authentic_gui_templates() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let root = Path::new(&game_dir);
        if !root.join("interface/countryarmyview.gui").is_file() {
            return;
        }

        let ui = Ui::load(root).expect("load real HOI4 UI");
        let (world, fronts, units, army_id) = sample_army_fixture();
        let mut sink = MockSink::default();
        let state = UiViewState::default();
        let panel = ArmyPanelState {
            selected_army: Some(army_id),
            scroll_y: 0.0,
        };

        let screen = build_army_screen(
            &ui,
            &world,
            &fronts,
            &units,
            "GER",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 720.0),
            &mut sink,
        );

        assert!(
            screen.quads.len() > 20,
            "expected real .gui quads, got {}",
            screen.quads.len()
        );
        assert!(
            screen.text_quads > 10,
            "expected real BMFont text quads, got {}",
            screen.text_quads
        );

        for tmpl in ["countryarmyview", "armyview_army_entry", "battleplantools_window"] {
            assert!(
                screen.widgets.iter().any(|w| w.name == tmpl),
                "missing real shipped template widget {tmpl}"
            );
        }

        for hidden in ["navy_header", "navy_units", "air_header", "air_units"] {
            assert!(
                !screen.widgets.iter().any(|w| w.name == hidden),
                "non-army tab widget {hidden} should be hidden"
            );
        }

        for expected in [
            format!("army_sel:{army_id}"),
            format!("army_front:{army_id}"),
            format!("army_exec:{army_id}"),
            format!("army_mode:{army_id}"),
            "close_button".to_string(),
        ] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == expected)
                .unwrap_or_else(|| panic!("missing wired action key {expected}"));
            assert!(w.is_button, "{expected} must be clickable");
        }
    }
}
