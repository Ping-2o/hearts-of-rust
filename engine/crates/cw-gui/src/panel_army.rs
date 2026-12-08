//! Interactive Army, Generals & Battleplans (`countryarmyview` + `armyview_army_entry`
//! + `battleplantools_window`) panel rendered exclusively from shipped HOI4 `.gui`
//! windows and entry templates via [`Screen::load_with_bindings`] and
//! [`Screen::stamp_template`].

use crate::screens::{
    GridEntrySpec, GuiBindings, Screen, ScreenWidget, TextureSink, Ui, UiViewState,
};
use cw_world::fronts::{
    Army, BattleplanMode, FrontManager, GeneralStats, OrderTool, CORPS_COMMANDER_DIVISIONS_CAP,
    MAX_PLANNING, SPECIAL_FORCES_BATTALION_CAP,
};
use cw_world::units::{Division, UnitManager};
use cw_world::{DivisionTemplate, World};
use std::collections::HashMap;

/// Transient UI state for the interactive Army / Battleplan panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArmyPanelState {
    pub selected_army: Option<u32>,
    /// Division selected inside [`ArmyPanelState::selected_army`].
    pub selected_division: Option<u32>,
    /// Battleplan order tool chosen in the toolbar.
    pub order_tool: OrderTool,
    /// Whether the per-division details view is expanded.
    pub show_details: bool,
    /// Buffer used by the rename action (set by the host text input).
    pub rename_buffer: String,
    /// Command captured from the last click, ready for [`apply_pending_army_command`].
    pub pending: Option<ArmyCommand>,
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

/// Mutating army/division command emitted by the management widgets.
///
/// Kept separate from [`ArmyPanelAction`] so the existing click router keeps
/// compiling; [`handle_army_click`] stores the command in
/// [`ArmyPanelState::pending`] and [`apply_pending_army_command`] executes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArmyCommand {
    #[allow(dead_code)]
    None,
    CreateArmy(u32),
    SplitArmy(u32),
    MergeArmy(u32),
    DisbandArmy(u32),
    TransferDivision { div_id: u32, from: u32, to: u32 },
    DisbandDivision { army_id: u32, div_id: u32 },
    ReinforceDivision { army_id: u32, div_id: u32 },
    RenameArmy { army_id: u32, name: String },
    AssignNextGeneral(u32),
    SetOrderTool { army_id: u32, tool: OrderTool },
    SetReinforcePriority { army_id: u32, priority: u8 },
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
    if let Some(rest) = widget_name.strip_prefix("army_details:") {
        if let Ok(id) = rest.parse::<u32>() {
            panel.selected_army = Some(id);
            panel.show_details = !panel.show_details;
            return ArmyPanelAction::SelectArmy(id);
        }
        return ArmyPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_div_sel:") {
        if let Some((army, div)) = rest.split_once(':') {
            if let (Ok(army_id), Ok(div_id)) = (army.parse::<u32>(), div.parse::<u32>()) {
                panel.selected_army = Some(army_id);
                panel.selected_division = Some(div_id);
                return ArmyPanelAction::SelectArmy(army_id);
            }
        }
        return ArmyPanelAction::None;
    }
    if let Some((army_id, cmd)) = parse_management_click(widget_name, panel) {
        panel.selected_army = Some(army_id);
        panel.pending = Some(cmd);
        return ArmyPanelAction::SelectArmy(army_id);
    }
    if contains_ascii_ci(widget_name, b"close") {
        return ArmyPanelAction::Close;
    }
    ArmyPanelAction::None
}

/// Parse a mutating management click ID into `(army_id, ArmyCommand)`.
fn parse_management_click(widget_name: &str, panel: &ArmyPanelState) -> Option<(u32, ArmyCommand)> {
    let nums = |rest: &str| -> Option<Vec<u32>> {
        rest.split(':')
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()
    };
    if let Some(rest) = widget_name.strip_prefix("army_create:") {
        let id = rest.parse().ok()?;
        return Some((id, ArmyCommand::CreateArmy(id)));
    }
    if let Some(rest) = widget_name.strip_prefix("army_split:") {
        let id = rest.parse().ok()?;
        return Some((id, ArmyCommand::SplitArmy(id)));
    }
    if let Some(rest) = widget_name.strip_prefix("army_merge:") {
        let id = rest.parse().ok()?;
        return Some((id, ArmyCommand::MergeArmy(id)));
    }
    if let Some(rest) = widget_name.strip_prefix("army_disband:") {
        let id = rest.parse().ok()?;
        return Some((id, ArmyCommand::DisbandArmy(id)));
    }
    if let Some(rest) = widget_name.strip_prefix("army_transfer:") {
        let v = nums(rest)?;
        if let [div_id, from, to] = v.as_slice() {
            return Some((
                *from,
                ArmyCommand::TransferDivision {
                    div_id: *div_id,
                    from: *from,
                    to: *to,
                },
            ));
        }
        return None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_div_disband:") {
        let v = nums(rest)?;
        if let [army_id, div_id] = v.as_slice() {
            return Some((
                *army_id,
                ArmyCommand::DisbandDivision {
                    army_id: *army_id,
                    div_id: *div_id,
                },
            ));
        }
        return None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_reinforce:") {
        let v = nums(rest)?;
        if let [army_id, div_id] = v.as_slice() {
            return Some((
                *army_id,
                ArmyCommand::ReinforceDivision {
                    army_id: *army_id,
                    div_id: *div_id,
                },
            ));
        }
        return None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_rename:") {
        let id = rest.parse().ok()?;
        return Some((
            id,
            ArmyCommand::RenameArmy {
                army_id: id,
                name: panel.rename_buffer.clone(),
            },
        ));
    }
    if let Some(rest) = widget_name.strip_prefix("army_general_next:") {
        let id = rest.parse().ok()?;
        return Some((id, ArmyCommand::AssignNextGeneral(id)));
    }
    if let Some(rest) = widget_name.strip_prefix("army_order:") {
        if let Some((key, army)) = rest.split_once(':') {
            if let (Some(tool), Ok(army_id)) = (OrderTool::from_key(key), army.parse::<u32>()) {
                return Some((army_id, ArmyCommand::SetOrderTool { army_id, tool }));
            }
        }
        return None;
    }
    if let Some(rest) = widget_name.strip_prefix("army_priority:") {
        let v = nums(rest)?;
        if let [army_id, priority] = v.as_slice() {
            return Some((
                *army_id,
                ArmyCommand::SetReinforcePriority {
                    army_id: *army_id,
                    priority: *priority as u8,
                },
            ));
        }
    }
    None
}

/// Execute the command captured by the last management click.
///
/// Returns `true` when the command changed world state (and the panel should rebuild).
pub fn apply_pending_army_command(
    panel: &mut ArmyPanelState,
    fronts: &mut FrontManager,
    units: &mut UnitManager,
    world: &World,
) -> bool {
    let Some(cmd) = panel.pending.take() else {
        return false;
    };
    apply_army_command(cmd, panel, fronts, units, world)
}

/// Apply one [`ArmyCommand`] to the live front/unit managers.
pub fn apply_army_command(
    cmd: ArmyCommand,
    panel: &mut ArmyPanelState,
    fronts: &mut FrontManager,
    units: &mut UnitManager,
    world: &World,
) -> bool {
    match cmd {
        ArmyCommand::None => false,
        ArmyCommand::CreateArmy(army_id) => {
            let Some(army) = fronts.army_by_id(army_id) else {
                return false;
            };
            let div = panel
                .selected_division
                .filter(|d| army.divisions.contains(d))
                .or_else(|| army.divisions.first().copied());
            let Some(div) = div else {
                return false;
            };
            let owner = army.owner.clone();
            let name = format!("{} Detachment", army.name);
            let new_id = fronts.create_army(&owner, name, vec![div]);
            panel.selected_army = Some(new_id);
            panel.selected_division = None;
            true
        }
        ArmyCommand::SplitArmy(army_id) => {
            let Some(len) = fronts.army_by_id(army_id).map(|a| a.divisions.len()) else {
                return false;
            };
            if len < 2 {
                return false;
            }
            let keep = panel
                .selected_division
                .and_then(|d| {
                    fronts
                        .army_by_id(army_id)?
                        .divisions
                        .iter()
                        .position(|&x| x == d)
                        .map(|p| p.clamp(1, len - 1))
                })
                .unwrap_or(len / 2);
            let new_id = fronts.split_army(army_id, keep);
            if let Some(new_id) = new_id {
                panel.selected_army = Some(new_id);
                panel.selected_division = None;
            }
            new_id.is_some()
        }
        ArmyCommand::MergeArmy(army_id) => {
            let Some(owner) = fronts.army_by_id(army_id).map(|a| a.owner.clone()) else {
                return false;
            };
            let Some(target) = fronts
                .armies_of(&owner)
                .into_iter()
                .map(|a| a.id)
                .find(|&id| id != army_id)
            else {
                return false;
            };
            if fronts.merge_armies(army_id, target) {
                panel.selected_army = Some(target);
                panel.selected_division = None;
                true
            } else {
                false
            }
        }
        ArmyCommand::DisbandArmy(army_id) => {
            let ok = fronts.disband_army(army_id);
            if ok {
                panel.selected_army = None;
                panel.selected_division = None;
            }
            ok
        }
        ArmyCommand::TransferDivision { div_id, from, to } => {
            let ok = fronts.transfer_division(div_id, from, to);
            if ok {
                panel.selected_army = Some(to);
            }
            ok
        }
        ArmyCommand::DisbandDivision { army_id, div_id } => {
            let removed = fronts.remove_division(army_id, div_id);
            if removed {
                units.divisions.retain(|d| d.id != div_id);
                if panel.selected_division == Some(div_id) {
                    panel.selected_division = None;
                }
            }
            removed
        }
        ArmyCommand::ReinforceDivision { army_id, div_id } => {
            fronts.set_reinforce_priority(army_id, 2) && fronts.prioritize_division(army_id, div_id)
        }
        ArmyCommand::RenameArmy { army_id, name } => fronts.rename_army(army_id, &name),
        ArmyCommand::AssignNextGeneral(army_id) => {
            fronts.assign_next_general(world, army_id).is_some()
        }
        ArmyCommand::SetOrderTool { army_id, tool } => {
            panel.order_tool = tool;
            fronts.set_order_tool(army_id, tool) > 0
        }
        ArmyCommand::SetReinforcePriority { army_id, priority } => {
            fronts.set_reinforce_priority(army_id, priority)
        }
    }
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
    // Single source of truth for header + row highlight so they never disagree.
    let selected_id = selected.map(|a| a.id);

    let total_divs: usize = armies.iter().map(|a| a.divisions.len()).sum();
    let active_fronts = armies.iter().filter(|a| a.frontline.is_some()).count();
    let executing_fronts = armies
        .iter()
        .filter(|a| a.frontline.as_ref().is_some_and(|f| f.executing))
        .count();
    let (battalions, special_battalions) = army_battalion_totals(world, &armies, &div_by_id);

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

    bindings.frames.insert("army_overview_top".into(), 0);
    bindings.texts.insert(
        "army_title".into(),
        format!("{army_label} — {country_label}"),
    );
    bindings
        .texts
        .insert("unit_count".into(), format!("{total_divs} Divisions"));
    bindings
        .texts
        .insert("battalion_count".into(), format!("{battalions} Battalions"));
    bindings.texts.insert(
        "special_forces_cap".into(),
        format!("{special_battalions}/{SPECIAL_FORCES_BATTALION_CAP}"),
    );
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
        let tool_str = sel
            .frontline
            .as_ref()
            .map(|f| f.order_tool.label())
            .unwrap_or(panel.order_tool.label());
        let exec_str = if sel.frontline.as_ref().is_some_and(|f| f.executing) {
            "§GHALT§!"
        } else {
            "§YEXEC§!"
        };
        bindings
            .texts
            .insert("army_sort_type".into(), format!("Front: {tool_str}"));
        bindings
            .click_ids
            .insert("army_sort_type".into(), format!("army_front:{}", sel.id));
        let general_str = sel
            .general
            .as_ref()
            .map(|g| localize_general_name(ui, g))
            .unwrap_or_else(|| "Assign General".to_string());
        bindings.texts.insert("army_sort_name".into(), general_str);
        bindings.click_ids.insert(
            "army_sort_name".into(),
            format!("army_general_next:{}", sel.id),
        );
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

    // Populate `sub_units_grid` with the selected army's divisions and
    // `modifiers_grid` with its live readiness/leader modifiers.
    let mut subunit_entries = Vec::new();
    let mut modifier_entries = Vec::new();
    if let Some(sel) = selected {
        if ui.gui.windows.contains_key("army_view_subunit_entry") {
            let transfer_to = armies.iter().map(|a| a.id).find(|&id| id != sel.id);
            for (idx, &div_id) in sel.divisions.iter().enumerate() {
                if let Some(div) = div_by_id.get(&div_id) {
                    subunit_entries.push(build_subunit_entry(
                        ui,
                        world,
                        sel,
                        div,
                        idx,
                        transfer_to,
                        panel,
                    ));
                }
            }
        }
        if ui.gui.windows.contains_key("modifier_entry") {
            modifier_entries = build_modifier_entries(ui, world, sel, fronts, &div_by_id);
        }
    }
    bindings
        .grid_items
        .insert("sub_units_grid".into(), subunit_entries);
    bindings
        .grid_items
        .insert("modifiers_grid".into(), modifier_entries);

    // Populate `army_units/item_grid` with authentic `armyview_army_entry` rows.
    let has_entry = ui.gui.windows.contains_key("armyview_army_entry");
    let mut entries = Vec::with_capacity(armies.len());
    if has_entry {
        for &army in &armies {
            let is_selected = selected_id == Some(army.id);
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
                panel,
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
            let state_tag = if f.executing {
                "§GEXEC§!"
            } else {
                "§YHOLD§!"
            };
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
    eb.click_ids.insert(
        "unit_details_button".into(),
        format!("army_details:{}", army.id),
    );
    eb.click_ids
        .insert("group_marker".into(), format!("army_exec:{}", army.id));

    let tip_lines = build_army_tooltip_lines(ui, army, avg_org, avg_str, avg_plan);
    eb.tooltips
        .insert("btn_bg".into(), (army.name.clone(), tip_lines.clone()));
    eb.tooltips.insert(
        "unit_details_button".into(),
        (
            format!("Division details — {}", army.name),
            vec![
                "Click to expand per-division org / strength / equipment".into(),
                "and reinforce / disband controls".into(),
            ],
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
fn build_subunit_entry(
    ui: &Ui,
    world: &World,
    army: &Army,
    div: &Division,
    idx: usize,
    transfer_to: Option<u32>,
    panel: &ArmyPanelState,
) -> GridEntrySpec {
    let mut eb = GuiBindings::default();
    let org_pct = ((div.org / div.max_org.max(1.0)).clamp(0.0, 1.0) * 100.0).round() as u32;
    let str_pct = (div.strength.clamp(0.0, 1.0) * 100.0).round() as u32;
    let eq_pct = (div.equipment_fill.clamp(0.0, 1.0) * 100.0).round() as u32;

    eb.texts
        .insert("sub_units_count".into(), format!("{}", idx + 1));
    eb.sprites
        .insert("sub_unit_icon".into(), division_icon_sprite(ui, world, div));
    eb.click_ids.insert(
        "filter_button".into(),
        format!("army_div_sel:{}:{}", army.id, div.id),
    );
    if panel.selected_division != Some(div.id) {
        eb.hidden.insert("highlight".into());
    }
    let mut tip = vec![
        format!("{} · Province #{}", div.name, div.province),
        format!("Org {org_pct}% · Strength {str_pct}% · Equipment {eq_pct}%"),
        format!("Manpower {}/{}", div.manpower, div.max_manpower),
    ];
    if let Some(to) = transfer_to {
        tip.push(format!("Click to select · transfer target: army {to}"));
    }
    eb.tooltips
        .insert("filter_button".into(), (div.name.clone(), tip));
    GridEntrySpec {
        template: "army_view_subunit_entry".into(),
        pos_override: None,
        bindings: eb,
    }
}

fn build_modifier_entries(
    _ui: &Ui,
    _world: &World,
    army: &Army,
    fronts: &FrontManager,
    div_by_id: &HashMap<u32, &Division>,
) -> Vec<GridEntrySpec> {
    let (avg_org, avg_str, _) = army_readiness(army, div_by_id);
    let plan = army_avg_planning(army, fronts);
    let (atk, def) = army
        .general
        .as_ref()
        .map(|g| (g.attack_bonus(), g.defense_bonus()))
        .unwrap_or((0.0, 0.0));
    let eq_avg = if army.divisions.is_empty() {
        0.0
    } else {
        army.divisions
            .iter()
            .filter_map(|id| div_by_id.get(id))
            .map(|d| d.equipment_fill.clamp(0.0, 1.0))
            .sum::<f32>()
            / army.divisions.len() as f32
    };
    let prio = match army.reinforce_priority {
        0 => "LOW",
        2 => "HIGH",
        _ => "MED",
    };
    let tool = army
        .frontline
        .as_ref()
        .map(|f| f.order_tool.label())
        .unwrap_or("None");

    let values = [
        format!("{:.0}%", avg_org * 100.0),
        format!("{:.0}%", avg_str * 100.0),
        format!("{:.0}%", eq_avg * 100.0),
        format!("{:.0}%", plan * 100.0),
        format!("+{:.1}%", atk * 100.0),
        format!("+{:.1}%", def * 100.0),
        prio.to_string(),
        tool.to_string(),
    ];

    values
        .into_iter()
        .map(|value| {
            let mut eb = GuiBindings::default();
            eb.texts.insert("modifier_value".into(), value);
            GridEntrySpec {
                template: "modifier_entry".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect()
}

fn template_for<'a>(world: &'a World, name: &str) -> Option<&'a DivisionTemplate> {
    world
        .oobs
        .values()
        .flat_map(|o| o.templates.iter())
        .find(|t| t.name == name)
}

fn is_special_forces_unit(unit_type: &str) -> bool {
    unit_type.contains("marine")
        || unit_type.contains("paratrooper")
        || unit_type.contains("mountaineer")
}

/// `(total battalions, special-forces battalions)` across `armies`.
fn army_battalion_totals(
    world: &World,
    armies: &[&Army],
    div_by_id: &HashMap<u32, &Division>,
) -> (u32, u32) {
    let mut total = 0u32;
    let mut special = 0u32;
    for army in armies {
        for id in &army.divisions {
            let Some(div) = div_by_id.get(id) else {
                continue;
            };
            match template_for(world, &div.template) {
                Some(t) => {
                    total += (t.regiments.len() + t.support.len()) as u32;
                    special += t
                        .regiments
                        .iter()
                        .filter(|s| is_special_forces_unit(&s.unit_type))
                        .count() as u32;
                }
                None => total += 1,
            }
        }
    }
    (total, special)
}

fn division_icon_sprite(ui: &Ui, world: &World, div: &Division) -> String {
    let priority = |u: &str| -> u8 {
        if u.contains("armor") {
            5
        } else if u.contains("mechanized") {
            4
        } else if u.contains("motorized") {
            3
        } else if is_special_forces_unit(u) {
            2
        } else if u.contains("cavalry") {
            1
        } else {
            0
        }
    };
    if let Some(t) = template_for(world, &div.template) {
        if let Some(best) = t.regiments.iter().max_by_key(|s| priority(&s.unit_type)) {
            let candidate = format!("GFX_unit_{}_icon_medium", best.unit_type);
            if ui.gfx.sprites.contains_key(candidate.as_str()) {
                return candidate;
            }
        }
    }
    for fallback in ["GFX_unit_infantry_icon_medium", "GFX_technology_medium"] {
        if ui.gfx.sprites.contains_key(fallback) {
            return fallback.to_string();
        }
    }
    "GFX_unit_infantry_icon_medium".to_string()
}

#[allow(clippy::too_many_arguments)]
fn stamp_battleplan_toolbar(
    screen: &mut Screen,
    ui: &Ui,
    army: &Army,
    fronts: &FrontManager,
    panel: &ArmyPanelState,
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
        None => (
            BattleplanMode::Balanced,
            false,
            "No Active Frontline".into(),
        ),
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

    let selected_div = panel
        .selected_division
        .filter(|d| army.divisions.contains(d))
        .or_else(|| army.divisions.first().copied());
    let other_army = fronts
        .armies_of(&army.owner)
        .into_iter()
        .map(|a| a.id)
        .find(|&id| id != army.id);

    // Front / order tools: each button maps to its own battleplan order tool.
    tb.click_ids.insert(
        "btn_order_draw_defence".into(),
        format!("army_front:{}", army.id),
    );
    for (widget, tool) in [
        ("btn_order_draw_offence", OrderTool::OffensiveLine),
        ("btn_order_draw_blitz", OrderTool::Spearhead),
        ("btn_order_draw_fallback", OrderTool::FallbackLine),
        ("btn_area_defense", OrderTool::GarrisonArea),
    ] {
        tb.click_ids.insert(
            widget.into(),
            format!("army_order:{}:{}", tool.key(), army.id),
        );
        tb.tooltips.insert(
            widget.into(),
            (
                tool.label().to_string(),
                vec![
                    format!("Apply the {} order to {}", tool.label(), army.name),
                    "Targets are derived through FrontManager::set_offensive_line".into(),
                ],
            ),
        );
    }
    // Army management tools.
    tb.click_ids
        .insert("btn_priority".into(), format!("army_mode:{}", army.id));
    tb.click_ids
        .insert("btn_cohesion".into(), format!("army_merge:{}", army.id));
    tb.click_ids.insert(
        "btn_leader_proximity".into(),
        format!("army_rename:{}", army.id),
    );
    tb.click_ids
        .insert("btn_exercise".into(), format!("army_create:{}", army.id));
    tb.click_ids.insert(
        "btn_order_reshape".into(),
        format!("army_split:{}", army.id),
    );
    tb.click_ids.insert(
        "btn_order_delete".into(),
        format!("army_disband:{}", army.id),
    );
    if let Some(div) = selected_div {
        tb.click_ids.insert(
            "btn_unassign_units".into(),
            format!("army_div_disband:{}:{}", army.id, div),
        );
        if let Some(to) = other_army {
            tb.click_ids.insert(
                "btn_assign_units".into(),
                format!("army_transfer:{div}:{}:{to}", army.id),
            );
        }
    }

    tb.tooltips.insert(
        "btn_order_draw_defence".into(),
        (
            "Create Frontline".into(),
            vec![format!(
                "Extract contiguous border frontline for {}",
                army.name
            )],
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
    tb.tooltips.insert(
        "btn_cohesion".into(),
        (
            "Merge Army".into(),
            vec![format!("Merge {} into the next army", army.name)],
        ),
    );
    tb.tooltips.insert(
        "btn_leader_proximity".into(),
        (
            "Rename Army".into(),
            vec!["Apply the panel rename buffer".into()],
        ),
    );
    tb.tooltips.insert(
        "btn_exercise".into(),
        (
            "New Army".into(),
            vec!["Detach the selected division into a new army".into()],
        ),
    );
    tb.tooltips.insert(
        "btn_order_reshape".into(),
        ("Split Army".into(), vec!["Split this army in two".into()]),
    );
    tb.tooltips.insert(
        "btn_order_delete".into(),
        (
            "Disband Army".into(),
            vec!["Remove the army (divisions stay)".into()],
        ),
    );
    tb.tooltips.insert(
        "btn_unassign_units".into(),
        (
            "Disband Division".into(),
            vec![format!("Remove division {:?} from the army", selected_div)],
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
    hb.windows(needle_lower.len()).any(|w| {
        w.iter()
            .zip(needle_lower)
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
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

    push_btn(
        &mut widgets,
        "close_button",
        "close_button".into(),
        (vx + 507.0, vy + 88.0, 32.0, 32.0),
    );

    let active_id = panel.selected_army.or_else(|| armies.first().map(|a| a.id));
    if let Some(id) = active_id {
        push_btn(
            &mut widgets,
            "army_sort_type",
            format!("army_front:{id}"),
            (vx + 10.0, vy + 225.0, 120.0, 23.0),
        );
        push_btn(
            &mut widgets,
            "army_sort_theatre",
            format!("army_mode:{id}"),
            (vx + 302.0, vy + 225.0, 140.0, 23.0),
        );
        push_btn(
            &mut widgets,
            "army_sort_group",
            format!("army_exec:{id}"),
            (vx + 447.0, vy + 225.0, 64.0, 23.0),
        );
    }

    for (i, army) in armies.iter().enumerate() {
        let y = vy + 275.0 + i as f32 * 36.0 - panel.scroll_y.max(0.0);
        push_btn(
            &mut widgets,
            "btn_bg",
            format!("army_sel:{}", army.id),
            (vx + 13.0, y, 440.0, 35.0),
        );
        push_btn(
            &mut widgets,
            "unit_details_button",
            format!("army_details:{}", army.id),
            (vx + 14.0, y + 2.0, 32.0, 30.0),
        );
        push_btn(
            &mut widgets,
            "group_marker",
            format!("army_exec:{}", army.id),
            (vx + 474.0, y + 2.0, 32.0, 30.0),
        );
    }

    // Division list + management controls for the selected army.
    if let Some(sel) = armies.iter().find(|a| Some(a.id) == active_id) {
        let base_y = vy + 275.0 + armies.len() as f32 * 36.0 - panel.scroll_y.max(0.0);
        let other = armies.iter().map(|a| a.id).find(|&id| id != sel.id);
        for (i, &div) in sel.divisions.iter().enumerate() {
            let y = base_y + i as f32 * 24.0;
            push_btn(
                &mut widgets,
                "filter_button",
                format!("army_div_sel:{}:{div}", sel.id),
                (vx + 13.0, y, 120.0, 22.0),
            );
            push_btn(
                &mut widgets,
                "army_reinforce_button",
                format!("army_reinforce:{}:{div}", sel.id),
                (vx + 140.0, y, 70.0, 22.0),
            );
            push_btn(
                &mut widgets,
                "army_div_disband_button",
                format!("army_div_disband:{}:{div}", sel.id),
                (vx + 215.0, y, 70.0, 22.0),
            );
            if let Some(to) = other {
                push_btn(
                    &mut widgets,
                    "army_transfer_button",
                    format!("army_transfer:{div}:{}:{to}", sel.id),
                    (vx + 290.0, y, 70.0, 22.0),
                );
            }
        }
        let my = base_y + sel.divisions.len() as f32 * 24.0 + 4.0;
        let mut mx = vx + 13.0;
        for (name, id) in [
            ("army_create_button", format!("army_create:{}", sel.id)),
            ("army_split_button", format!("army_split:{}", sel.id)),
            ("army_merge_button", format!("army_merge:{}", sel.id)),
            ("army_disband_button", format!("army_disband:{}", sel.id)),
            ("army_rename_button", format!("army_rename:{}", sel.id)),
            (
                "army_general_button",
                format!("army_general_next:{}", sel.id),
            ),
            (
                "army_priority_button",
                format!("army_priority:{}:2", sel.id),
            ),
        ] {
            push_btn(&mut widgets, name, id, (mx, my, 62.0, 22.0));
            mx += 66.0;
        }
        for (i, tool) in OrderTool::all().into_iter().enumerate() {
            push_btn(
                &mut widgets,
                "army_order_button",
                format!("army_order:{}:{}", tool.key(), sel.id),
                (vx + 13.0 + i as f32 * 80.0, my + 26.0, 76.0, 22.0),
            );
        }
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
        fronts
            .create_frontline(army_id, "POL", &adj, &controllers)
            .unwrap();
        fronts.armies[0].division_planning.insert(1, 0.20);
        (world, fronts, units, army_id)
    }

    #[test]
    fn army_click_routing_covers_all_actions() {
        let mut panel = ArmyPanelState::default();
        assert_eq!(
            handle_army_click("army_sel:7", &mut panel),
            ArmyPanelAction::SelectArmy(7)
        );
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
        assert_eq!(
            handle_army_click("close_button", &mut panel),
            ArmyPanelAction::Close
        );
        assert_eq!(
            handle_army_click("unrelated_widget", &mut panel),
            ArmyPanelAction::None
        );
        assert_eq!(
            handle_army_click("army_sel:notanint", &mut panel),
            ArmyPanelAction::None
        );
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
            ..Default::default()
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
    fn army_management_clicks_capture_and_apply_commands() {
        let (world, mut fronts, mut units, army_id) = sample_army_fixture();
        // Second division so split/transfer are meaningful.
        units.divisions.push(Division {
            id: 2,
            owner: "GER".into(),
            name: "2. Infanterie-Division".into(),
            template: "Infanterie-Division".into(),
            province: 1,
            org: 60.0,
            max_org: 60.0,
            strength: 1.0,
            manpower: 9_000,
            max_manpower: 9_000,
            equipment_fill: 1.0,
            speed_kmh: 4.0,
            experience: 0.0,
            path: Vec::new(),
            move_progress_hours: 0.0,
            move_required_hours: 0.0,
            in_combat: None,
            retreating: false,
        });
        fronts.armies[0].divisions.push(2);

        let mut panel = ArmyPanelState {
            selected_army: Some(army_id),
            selected_division: Some(2),
            ..Default::default()
        };

        // Order tool no longer routes to the execute toggle.
        let act = handle_army_click(&format!("army_order:blitz:{army_id}"), &mut panel);
        assert_eq!(act, ArmyPanelAction::SelectArmy(army_id));
        assert!(matches!(
            panel.pending,
            Some(ArmyCommand::SetOrderTool {
                tool: OrderTool::Spearhead,
                ..
            })
        ));
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert_eq!(
            fronts
                .army_by_id(army_id)
                .unwrap()
                .frontline
                .as_ref()
                .unwrap()
                .order_tool,
            OrderTool::Spearhead
        );

        // Split at the selected division.
        handle_army_click(&format!("army_split:{army_id}"), &mut panel);
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        let split_id = panel.selected_army.expect("split selects the new army");
        assert_ne!(split_id, army_id);
        assert_eq!(fronts.armies.len(), 2);

        // Rename via the buffer.
        panel.rename_buffer = "Korps A".into();
        handle_army_click(&format!("army_rename:{split_id}"), &mut panel);
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert_eq!(fronts.army_by_id(split_id).unwrap().name, "Korps A");

        // Transfer a division back, then disband the split army.
        let div = fronts.army_by_id(split_id).unwrap().divisions[0];
        handle_army_click(
            &format!("army_transfer:{div}:{split_id}:{army_id}"),
            &mut panel,
        );
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert!(fronts.army_by_id(army_id).unwrap().divisions.contains(&div));

        handle_army_click(&format!("army_disband:{split_id}"), &mut panel);
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert!(fronts.army_by_id(split_id).is_none());
    }

    #[test]
    fn division_selection_details_and_reinforce_widgets() {
        let (world, mut fronts, mut units, army_id) = sample_army_fixture();
        let mut panel = ArmyPanelState::default();

        assert_eq!(
            handle_army_click(&format!("army_div_sel:{army_id}:1"), &mut panel),
            ArmyPanelAction::SelectArmy(army_id)
        );
        assert_eq!(panel.selected_division, Some(1));

        // unit_details_button now toggles details instead of creating a frontline.
        assert_eq!(
            handle_army_click(&format!("army_details:{army_id}"), &mut panel),
            ArmyPanelAction::SelectArmy(army_id)
        );
        assert!(panel.show_details);

        handle_army_click(&format!("army_reinforce:{army_id}:1"), &mut panel);
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert_eq!(fronts.army_by_id(army_id).unwrap().reinforce_priority, 2);
        assert_eq!(fronts.army_by_id(army_id).unwrap().divisions[0], 1);

        handle_army_click(&format!("army_priority:{army_id}:0"), &mut panel);
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert_eq!(fronts.army_by_id(army_id).unwrap().reinforce_priority, 0);

        // Disband division removes it from both the army and the unit manager.
        handle_army_click(&format!("army_div_disband:{army_id}:1"), &mut panel);
        assert!(apply_pending_army_command(
            &mut panel,
            &mut fronts,
            &mut units,
            &world
        ));
        assert!(units.division(1).is_none());
        assert!(fronts.army_by_id(army_id).unwrap().divisions.is_empty());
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
            ..Default::default()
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

        for tmpl in [
            "countryarmyview",
            "armyview_army_entry",
            "battleplantools_window",
        ] {
            assert!(
                screen.widgets.iter().any(|w| w.name == tmpl),
                "missing real shipped template widget {tmpl}"
            );
        }

        // Selected army's divisions populate the real `sub_units_grid`, and
        // `modifiers_grid` carries live readiness/leader modifiers.
        assert!(
            screen
                .widgets
                .iter()
                .any(|w| w.name == "army_view_subunit_entry"),
            "sub_units_grid should contain the selected army's division entries"
        );
        assert!(
            screen.widgets.iter().any(|w| w.name == "modifier_entry"),
            "modifiers_grid should contain army modifier entries"
        );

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
