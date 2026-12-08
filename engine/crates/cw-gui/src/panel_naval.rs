#![allow(dead_code)]
//! Authentic Naval Combat (`navalcombatview`) and Navy Overview (`countryarmyview`
//! navy tab) panels rendered exclusively from HOI4's shipped `.gui` windows and
//! templates via [`Screen::load_with_bindings`] and [`Screen::stamp_template`]:
//!
//! * `interface/navalcombat.gui`:
//!   - Window: `"navalcombatview"`
//!   - Ship entry template: `"navalcombat_ship_entry"`
//!   - Columns: `"column_screen"`, `"column_battle"`, `"column_carrier"`, `"box_subs"`
//! * `interface/countryarmyview.gui`:
//!   - Window: `"countryarmyview"` (with `navy_header` + `navy_units` shown,
//!     and `army_header`/`army_units`/`air_header`/`air_units` hidden)
//!   - Ship summary template: `"navy_view_ship_entry"` (inside `"ships_count_grid"`)
//!   - Task force row template: `"armyview_navy_entry"` (inside `"item_grid"`)

use std::collections::HashMap;

use crate::screens::{GridEntrySpec, GuiBindings, Screen, TextureSink, Ui, UiViewState};
use cw_world::naval::{
    compute_carrier_screening, compute_screening_efficiency, NavalBattle, NavalManager,
    NavalMission, Ship, ShipClass, TaskForce, TaskForceId,
};
use cw_world::World;

/// Shipped HOI4 `.gui` window & template names for naval combat (`interface/navalcombat.gui`).
pub const NAVAL_COMBAT_WINDOW: &str = "navalcombatview";
pub const NAVAL_COMBAT_SHIP_TEMPLATE: &str = "navalcombat_ship_entry";

/// Shipped HOI4 `.gui` window & template names for the navy overview tab (`interface/countryarmyview.gui`).
pub const NAVY_OVERVIEW_WINDOW: &str = "countryarmyview";
pub const NAVY_SHIP_SUMMARY_TEMPLATE: &str = "navy_view_ship_entry";
pub const NAVY_TASK_FORCE_TEMPLATE: &str = "armyview_navy_entry";

/// Sorting mode for the `countryarmyview` navy task-force list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavySortMode {
    #[default]
    Name,
    Size,
    Region,
    Mission,
}

/// Transient UI state for the naval combat & navy overview panels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavalPanelState {
    pub selected_tf_id: Option<TaskForceId>,
    pub selected_battle_id: Option<u32>,
    pub selected_region_id: Option<u32>,
    pub filter_class: Option<ShipClass>,
    pub sort_mode: NavySortMode,
    pub scroll_y: f32,
}

/// Semantic action emitted when clicking a widget inside `navalcombatview` or
/// `countryarmyview` (navy tab).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavalPanelAction {
    None,
    SelectTaskForce(TaskForceId),
    AssignMission {
        tf_id: TaskForceId,
        mission: NavalMission,
    },
    SelectBattle(u32),
    DisengageBattle(u32),
    FilterClass(Option<ShipClass>),
    SetSort(NavySortMode),
    Close,
}

/// Map a [`ShipClass`] to its exact shipped sprite name in `interface/navalcombat.gfx`.
pub fn ship_icon_sprite(class: ShipClass) -> String {
    format!("GFX_navalcombat_ship_icon_{}", class.sprite_suffix())
}

/// Map a [`NavalMission`] to a 0-based frame index in `GFX_NV_all_missions` (`noOfFrames = 10`).
pub fn mission_icon_frame(mission: NavalMission) -> u32 {
    match mission {
        NavalMission::Hold => 0,
        NavalMission::Patrol => 1,
        NavalMission::StrikeForce => 2,
        NavalMission::ConvoyRaiding => 3,
        NavalMission::ConvoyEscort => 4,
        NavalMission::NavalInvasionSupport => 5,
    }
}

/// Parse a mission token from a click ID (`naval_mission:<tf_id>:<mission>`).
fn parse_mission_key(s: &str) -> Option<NavalMission> {
    match s {
        "hold" => Some(NavalMission::Hold),
        "patrol" => Some(NavalMission::Patrol),
        "strike_force" => Some(NavalMission::StrikeForce),
        "convoy_raiding" => Some(NavalMission::ConvoyRaiding),
        "convoy_escort" => Some(NavalMission::ConvoyEscort),
        "naval_invasion_support" => Some(NavalMission::NavalInvasionSupport),
        _ => None,
    }
}

fn mission_key(mission: NavalMission) -> &'static str {
    match mission {
        NavalMission::Hold => "hold",
        NavalMission::Patrol => "patrol",
        NavalMission::StrikeForce => "strike_force",
        NavalMission::ConvoyRaiding => "convoy_raiding",
        NavalMission::ConvoyEscort => "convoy_escort",
        NavalMission::NavalInvasionSupport => "naval_invasion_support",
    }
}

/// Cycle to the next mission when clicking a task force's mission icon.
pub fn next_mission(mission: NavalMission) -> NavalMission {
    match mission {
        NavalMission::Hold => NavalMission::Patrol,
        NavalMission::Patrol => NavalMission::StrikeForce,
        NavalMission::StrikeForce => NavalMission::ConvoyRaiding,
        NavalMission::ConvoyRaiding => NavalMission::ConvoyEscort,
        NavalMission::ConvoyEscort => NavalMission::NavalInvasionSupport,
        NavalMission::NavalInvasionSupport => NavalMission::Hold,
    }
}

/// Route a clicked widget's `action_key()` inside `navalcombatview` or the
/// `countryarmyview` navy tab into a [`NavalPanelAction`], updating `panel`.
pub fn handle_naval_click(
    widget_name: &str,
    panel: &mut NavalPanelState,
) -> NavalPanelAction {
    if widget_name == "close" || widget_name == "close_button" || widget_name == "naval_close" {
        return NavalPanelAction::Close;
    }
    if widget_name == "disengage" {
        if let Some(bid) = panel.selected_battle_id {
            return NavalPanelAction::DisengageBattle(bid);
        }
        return NavalPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("naval_disengage:") {
        if let Ok(bid) = rest.parse::<u32>() {
            return NavalPanelAction::DisengageBattle(bid);
        }
        return NavalPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("naval_select_tf:") {
        if let Ok(tf_id) = rest.parse::<TaskForceId>() {
            panel.selected_tf_id = Some(tf_id);
            return NavalPanelAction::SelectTaskForce(tf_id);
        }
        return NavalPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("naval_mission:") {
        if let Some((id_str, m_str)) = rest.split_once(':') {
            if let (Ok(tf_id), Some(mission)) =
                (id_str.parse::<TaskForceId>(), parse_mission_key(m_str))
            {
                panel.selected_tf_id = Some(tf_id);
                return NavalPanelAction::AssignMission { tf_id, mission };
            }
        }
        return NavalPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("naval_battle:") {
        if let Ok(bid) = rest.parse::<u32>() {
            panel.selected_battle_id = Some(bid);
            return NavalPanelAction::SelectBattle(bid);
        }
        return NavalPanelAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("naval_filter:") {
        let next = if rest == "all" {
            None
        } else {
            let cls = ShipClass::from_definition(rest);
            if panel.filter_class == Some(cls) {
                None
            } else {
                Some(cls)
            }
        };
        panel.filter_class = next;
        panel.scroll_y = 0.0;
        return NavalPanelAction::FilterClass(next);
    }
    match widget_name {
        "navy_sort_name" => {
            panel.sort_mode = NavySortMode::Name;
            NavalPanelAction::SetSort(NavySortMode::Name)
        }
        "navy_sort_size" => {
            panel.sort_mode = NavySortMode::Size;
            NavalPanelAction::SetSort(NavySortMode::Size)
        }
        "navy_sort_region" => {
            panel.sort_mode = NavySortMode::Region;
            NavalPanelAction::SetSort(NavySortMode::Region)
        }
        "navy_sort_type" => {
            panel.sort_mode = NavySortMode::Mission;
            NavalPanelAction::SetSort(NavySortMode::Mission)
        }
        _ => NavalPanelAction::None,
    }
}

fn empty_screen() -> Screen {
    Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    }
}

fn rect_to_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32, f32, f32)) -> [u32; 4] {
    let x0 = rect.0.max(viewport.0).max(0.0);
    let y0 = rect.1.max(viewport.1).max(0.0);
    let x1 = (rect.0 + rect.2).min(viewport.0 + viewport.2).max(x0);
    let y1 = (rect.1 + rect.3).min(viewport.1 + viewport.3).max(y0);
    [
        x0.floor() as u32,
        y0.floor() as u32,
        (x1 - x0).ceil() as u32,
        (y1 - y0).ceil() as u32,
    ]
}

fn country_ideology(world: &World, tag: &str) -> String {
    world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.politics.as_ref())
        .map(|p| p.ruling_party.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "neutrality".to_string())
}

/// Build the authentic HOI4 naval combat inspector [`Screen`] from the real
/// shipped `"navalcombatview"` window (`interface/navalcombat.gui`) via
/// [`Screen::load_with_bindings`] and [`Screen::stamp_template`].
#[allow(clippy::too_many_arguments)]
pub fn build_naval_combat_screen(
    ui: &Ui,
    world: &World,
    battle: &NavalBattle,
    state: &UiViewState,
    _panel: &NavalPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    if !ui.gui.windows.contains_key(NAVAL_COMBAT_WINDOW) {
        return empty_screen();
    }

    let mut b = GuiBindings::default();

    // Title & duration.
    b.texts.insert(
        "naval_battle_title".into(),
        format!(
            "Naval Battle — Sea Zone {} ({}h)",
            battle.sea_province, battle.hours_elapsed
        ),
    );

    // Flags for attacker & defender.
    if !battle.attacker_tag.is_empty() {
        b.flags.insert(
            "flag_attacker".into(),
            (
                battle.attacker_tag.clone(),
                country_ideology(world, &battle.attacker_tag),
            ),
        );
    }
    if !battle.defender_tag.is_empty() {
        b.flags.insert(
            "flag_defender".into(),
            (
                battle.defender_tag.clone(),
                country_ideology(world, &battle.defender_tag),
            ),
        );
    }

    // Commander / fleet headers & ship counts.
    b.texts.insert(
        "leader_attacker_name".into(),
        battle.attacker_tag.clone(),
    );
    b.texts.insert(
        "leader_defender_name".into(),
        battle.defender_tag.clone(),
    );
    b.texts.insert(
        "leader_attacker_ships_count".into(),
        format!("{}", battle.attacker_ships.len()),
    );
    b.texts.insert(
        "leader_defender_ships_count".into(),
        format!("{}", battle.defender_ships.len()),
    );

    // Screening efficiency readouts (capital 3:1 & carrier 1:1).
    let atk_cap_scr = compute_screening_efficiency(&battle.attacker_ships);
    let atk_cv_scr = compute_carrier_screening(&battle.attacker_ships);
    let def_cap_scr = compute_screening_efficiency(&battle.defender_ships);
    let def_cv_scr = compute_carrier_screening(&battle.defender_ships);

    b.texts.insert(
        "left_wnd_capital_screening_efficiency".into(),
        format!("{:.0}%", atk_cap_scr * 100.0),
    );
    b.texts.insert(
        "left_wnd_carrier_screening_efficiency".into(),
        format!("{:.0}%", atk_cv_scr * 100.0),
    );
    b.texts.insert(
        "right_wnd_capital_screening_efficiency".into(),
        format!("{:.0}%", def_cap_scr * 100.0),
    );
    b.texts.insert(
        "right_wnd_carrier_screening_efficiency".into(),
        format!("{:.0}%", def_cv_scr * 100.0),
    );

    // Battle progress bar (attacker vs total remaining HP).
    let atk_hp: f32 = battle.attacker_ships.iter().map(|s| s.hp.max(0.0)).sum();
    let def_hp: f32 = battle.defender_ships.iter().map(|s| s.hp.max(0.0)).sum();
    let progress = if atk_hp + def_hp > 0.0 {
        (atk_hp / (atk_hp + def_hp)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    b.fills.insert("progress_attacker".into(), progress);
    b.hidden.insert("progress_defender".into());

    // Hide carrier penalty badges unless >4 carriers are present.
    let atk_cv_count = battle.attacker_ships.iter().filter(|s| s.class.is_carrier()).count();
    let def_cv_count = battle.defender_ships.iter().filter(|s| s.class.is_carrier()).count();
    if atk_cv_count <= 4 {
        b.hidden.insert("carrier_penalty_attacker".into());
    }
    if def_cv_count <= 4 {
        b.hidden.insert("carrier_penalty_defender".into());
    }

    // Aggregate firepower summaries (shared stat widget names).
    let total_heavy: f32 = battle.attacker_ships.iter().map(|s| s.heavy_attack).sum();
    let total_light: f32 = battle.attacker_ships.iter().map(|s| s.light_attack).sum();
    let total_torp: f32 = battle.attacker_ships.iter().map(|s| s.torpedo).sum();
    let total_dc: f32 = battle.attacker_ships.iter().map(|s| s.sub_attack).sum();
    b.texts.insert("stat_heavy_gun".into(), format!("{total_heavy:.0}"));
    b.texts.insert("stat_light_gun".into(), format!("{total_light:.0}"));
    b.texts.insert("stat_torpedo".into(), format!("{total_torp:.0}"));
    b.texts.insert("stat_depth_charges".into(), format!("{total_dc:.0}"));
    b.texts.insert("stat_anti_air".into(), "0".into());
    b.texts.insert("stat_positioning".into(), format!("{:.0}%", atk_cap_scr * 100.0));

    // Action routing for close & disengage buttons.
    b.click_ids.insert("close".into(), "naval_close".into());
    b.click_ids
        .insert("disengage".into(), format!("naval_disengage:{}", battle.id));
    b.tooltips.insert(
        "disengage".into(),
        (
            "Disengage Fleet".into(),
            vec![format!(
                "Order {} task forces to break off naval battle #{}",
                battle.attacker_tag, battle.id
            )],
        ),
    );

    let mut screen = match Screen::load_with_bindings(
        ui,
        NAVAL_COMBAT_WINDOW,
        viewport,
        state,
        &b,
        sink,
    ) {
        Ok(s) => s,
        Err(_) => return empty_screen(),
    };

    // Locate the real shipped `.gui` battleline column rects (first = attacker, second = defender).
    let find_pair = |name: &str| -> (Option<(f32, f32, f32, f32)>, Option<(f32, f32, f32, f32)>) {
        let mut it = screen
            .widgets
            .iter()
            .filter(|w| w.name == name)
            .map(|w| w.rect);
        (it.next(), it.next())
    };
    let (atk_scr_rect, def_scr_rect) = find_pair("column_screen");
    let (atk_cap_rect, def_cap_rect) = find_pair("column_battle");
    let (atk_cv_rect, def_cv_rect) = find_pair("column_carrier");
    let (atk_sub_rect, def_sub_rect) = find_pair("box_subs");

    fn split_lines(ships: &[Ship]) -> (Vec<&Ship>, Vec<&Ship>, Vec<&Ship>, Vec<&Ship>) {
        let screens: Vec<&Ship> = ships.iter().filter(|s| s.class.is_screen()).collect();
        let capitals: Vec<&Ship> = ships
            .iter()
            .filter(|s| s.class.is_battleline_capital())
            .collect();
        let carriers: Vec<&Ship> = ships.iter().filter(|s| s.class.is_carrier()).collect();
        let subs: Vec<&Ship> = ships.iter().filter(|s| s.class.is_submarine()).collect();
        (screens, capitals, carriers, subs)
    }

    let (a_scr, a_cap, a_cv, a_sub) = split_lines(&battle.attacker_ships);
    let (d_scr, d_cap, d_cv, d_sub) = split_lines(&battle.defender_ships);

    if let Some(r) = atk_scr_rect {
        stamp_naval_combat_column(&mut screen, ui, &a_scr, true, r, viewport, state, sink);
    }
    if let Some(r) = atk_cap_rect {
        stamp_naval_combat_column(&mut screen, ui, &a_cap, true, r, viewport, state, sink);
    }
    if let Some(r) = atk_cv_rect {
        stamp_naval_combat_column(&mut screen, ui, &a_cv, true, r, viewport, state, sink);
    }
    if let Some(r) = atk_sub_rect {
        stamp_naval_combat_column(&mut screen, ui, &a_sub, true, r, viewport, state, sink);
    }
    if let Some(r) = def_scr_rect {
        stamp_naval_combat_column(&mut screen, ui, &d_scr, false, r, viewport, state, sink);
    }
    if let Some(r) = def_cap_rect {
        stamp_naval_combat_column(&mut screen, ui, &d_cap, false, r, viewport, state, sink);
    }
    if let Some(r) = def_cv_rect {
        stamp_naval_combat_column(&mut screen, ui, &d_cv, false, r, viewport, state, sink);
    }
    if let Some(r) = def_sub_rect {
        stamp_naval_combat_column(&mut screen, ui, &d_sub, false, r, viewport, state, sink);
    }

    screen.dirty = true;
    screen
}

#[allow(clippy::too_many_arguments)]
fn stamp_naval_combat_column(
    screen: &mut Screen,
    ui: &Ui,
    ships: &[&Ship],
    is_left: bool,
    column_rect: (f32, f32, f32, f32),
    viewport: (f32, f32, f32, f32),
    state: &UiViewState,
    sink: &mut impl TextureSink,
) {
    if ships.is_empty() || !ui.gui.windows.contains_key(NAVAL_COMBAT_SHIP_TEMPLATE) {
        return;
    }
    let scissor = rect_to_scissor(column_rect, viewport);
    if scissor[2] == 0 || scissor[3] == 0 {
        return;
    }
    let (cx, cy, cw, _) = column_rect;
    let row_h = 28.0;

    for (idx, ship) in ships.iter().take(8).enumerate() {
        let mut eb = GuiBindings::default();
        let sprite = ship_icon_sprite(ship.class);
        if ui.gfx.sprites.contains_key(&sprite) {
            eb.sprites.insert("icon".into(), sprite);
        }
        eb.fills.insert("bar_str".into(), ship.hp_ratio());
        eb.fills.insert("bar_org".into(), ship.org_ratio());
        if is_left {
            eb.texts.insert("desc_left".into(), ship.name.clone());
            eb.hidden.insert("desc_right".into());
        } else {
            eb.texts.insert("desc_right".into(), ship.name.clone());
            eb.hidden.insert("desc_left".into());
        }
        for hide_key in [
            "icon_hidden",
            "escape_progress",
            "escape_icon_left",
            "escape_icon_right",
            "pride",
        ] {
            eb.hidden.insert(hide_key.into());
        }
        eb.tooltips.insert(
            "icon".into(),
            (
                format!("{} ({})", ship.name, ship.class.display_name()),
                vec![
                    format!("HP: {:.0}/{:.0}", ship.hp, ship.max_hp),
                    format!("Org: {:.0}/{:.0}", ship.org, ship.class.max_org()),
                    format!(
                        "Heavy: {:.0} | Light: {:.0} | Torp: {:.0} | ASW: {:.0}",
                        ship.heavy_attack, ship.light_attack, ship.torpedo, ship.sub_attack
                    ),
                ],
            ),
        );

        let slot_rect = (cx + 8.0, cy + 12.0 + idx as f32 * row_h, cw.max(96.0), row_h);
        screen.stamp_template(
            ui,
            NAVAL_COMBAT_SHIP_TEMPLATE,
            slot_rect,
            Some(scissor),
            state,
            &eb,
            sink,
        );
    }
}

/// Build the authentic HOI4 Navy Overview [`Screen`] from the real shipped
/// `"countryarmyview"` window's navy tab (`interface/countryarmyview.gui`) via
/// [`Screen::load_with_bindings`].
#[allow(clippy::too_many_arguments)]
pub fn build_navy_overview_screen(
    ui: &Ui,
    world: &World,
    naval: &NavalManager,
    player_tag: &str,
    state: &UiViewState,
    panel: &NavalPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    if !ui.gui.windows.contains_key(NAVY_OVERVIEW_WINDOW) {
        return empty_screen();
    }

    let mut b = GuiBindings::default();

    // Activate ONLY the navy tab inside `countryarmyview` (hide army & air tabs).
    for hidden in [
        "army_header",
        "army_units",
        "air_header",
        "air_units",
        "special_forces_icon",
        "special_forces_cap",
    ] {
        b.hidden.insert(hidden.into());
    }
    b.shown.insert("navy_header".into());
    b.shown.insert("navy_units".into());

    // Gather player task forces & ship class totals.
    let mut tfs: Vec<&TaskForce> = naval
        .task_forces
        .iter()
        .filter(|tf| tf.owner == player_tag && !tf.ships.is_empty())
        .collect();

    let mut class_counts: HashMap<ShipClass, usize> = HashMap::new();
    let mut total_ships = 0usize;
    for tf in &tfs {
        for ship in &tf.ships {
            if ship.is_alive() {
                *class_counts.entry(ship.class).or_insert(0) += 1;
                total_ships += 1;
            }
        }
    }

    // Apply optional ship-class filter to displayed task forces.
    if let Some(cls) = panel.filter_class {
        tfs.retain(|tf| tf.ships.iter().any(|s| s.is_alive() && s.class == cls));
    }

    // Apply requested sort order.
    match panel.sort_mode {
        NavySortMode::Name => {
            tfs.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NavySortMode::Size => {
            tfs.sort_by(|a, b| b.ships.len().cmp(&a.ships.len()).then_with(|| a.id.cmp(&b.id)));
        }
        NavySortMode::Region => {
            tfs.sort_by(|a, b| {
                a.assigned_regions
                    .first()
                    .copied()
                    .unwrap_or(a.location_prov)
                    .cmp(&b.assigned_regions.first().copied().unwrap_or(b.location_prov))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NavySortMode::Mission => {
            tfs.sort_by(|a, b| {
                a.mission
                    .display_name()
                    .cmp(b.mission.display_name())
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }

    // Header counters & footer summary.
    let active_battles = naval
        .battles
        .iter()
        .filter(|bt| bt.attacker_tag == player_tag || bt.defender_tag == player_tag)
        .count();
    let active_invasions = naval
        .invasions
        .iter()
        .filter(|inv| inv.owner == player_tag)
        .count();
    let convoys = world
        .countries
        .get(player_tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.convoys)
        .unwrap_or(0);

    b.texts.insert("army_title".into(), "Navy Overview".into());
    b.texts.insert("unit_count".into(), format!("{} Task Forces", tfs.len()));
    b.texts.insert("battalion_count".into(), format!("{total_ships} Ships"));
    b.texts.insert(
        "theatres_count".into(),
        format!(
            "Convoys: {convoys} | Battles: {active_battles} | Invasions: {active_invasions}"
        ),
    );
    b.click_ids.insert("close_button".into(), "naval_close".into());

    if panel.scroll_y > 0.0 {
        b.scroll_offsets.insert("navy_units".into(), (0.0, panel.scroll_y));
    }

    // Populate `ships_count_grid` with real `navy_view_ship_entry` templates.
    let mut summary_entries: Vec<GridEntrySpec> = Vec::new();
    for class in ShipClass::ALL {
        let count = class_counts.get(&class).copied().unwrap_or(0);
        let mut eb = GuiBindings::default();
        eb.texts.insert("ships_count".into(), count.to_string());
        let sprite = ship_icon_sprite(class);
        if ui.gfx.sprites.contains_key(&sprite) {
            eb.sprites.insert("ship_icon".into(), sprite);
        }
        if panel.filter_class != Some(class) {
            eb.hidden.insert("highlight".into());
        }
        eb.click_ids.insert(
            "background".into(),
            format!("naval_filter:{}", class.sprite_suffix()),
        );
        eb.tooltips.insert(
            "background".into(),
            (
                format!("{}s: {count}", class.display_name()),
                vec!["Click to filter task forces by ship class.".into()],
            ),
        );
        summary_entries.push(GridEntrySpec {
            template: NAVY_SHIP_SUMMARY_TEMPLATE.into(),
            pos_override: None,
            bindings: eb,
        });
    }
    b.grid_items.insert("ships_count_grid".into(), summary_entries);

    // Populate `navy_units -> item_grid` with real `armyview_navy_entry` templates.
    let mut tf_entries: Vec<GridEntrySpec> = Vec::with_capacity(tfs.len());
    for tf in &tfs {
        let mut eb = GuiBindings::default();
        let region_label = if let Some(&reg) = tf.assigned_regions.first() {
            format!("Zone {reg} ({})", tf.mission.display_name())
        } else {
            format!("Port {} ({})", tf.location_prov, tf.mission.display_name())
        };
        eb.texts.insert("unit_name".into(), tf.name.clone());
        eb.texts.insert("region".into(), region_label);
        eb.texts.insert(
            "unit_count".into(),
            tf.ships.iter().filter(|s| s.is_alive()).count().to_string(),
        );

        // Representative ship class icon (largest ship in the task force).
        let flagship_class = tf
            .ships
            .iter()
            .map(|s| s.class)
            .max()
            .unwrap_or(ShipClass::Destroyer);
        let icon_sprite = ship_icon_sprite(flagship_class);
        if ui.gfx.sprites.contains_key(&icon_sprite) {
            eb.sprites.insert("icon".into(), icon_sprite);
        }

        // Mission icon frame (`GFX_NV_all_missions`) & click-to-cycle mission action.
        eb.frames
            .insert("mission_icon".into(), mission_icon_frame(tf.mission));
        let next_m = next_mission(tf.mission);
        eb.click_ids.insert(
            "mission_icon".into(),
            format!("naval_mission:{}:{}", tf.id, mission_key(next_m)),
        );

        // Progress bars for average strength & org.
        eb.fills
            .insert("strength_progressbar".into(), tf.avg_hp_ratio());
        eb.fills
            .insert("organization_progressbar".into(), tf.avg_org_ratio());

        // Battle badge if any ship in this task force is actively fighting.
        let in_battle = naval.battles.iter().find(|bt| {
            bt.attacker_ships
                .iter()
                .chain(bt.defender_ships.iter())
                .any(|bs| tf.ships.iter().any(|s| s.id == bs.id))
        });
        if let Some(bt) = in_battle {
            eb.click_ids
                .insert("battle_icon".into(), format!("naval_battle:{}", bt.id));
        } else {
            eb.hidden.insert("battle_icon".into());
        }
        eb.hidden.insert("pride".into());

        // Row click selects task force; tooltip shows screening & composition.
        eb.click_ids
            .insert("btn_bg".into(), format!("naval_select_tf:{}", tf.id));
        let scr_pct = tf.screening_efficiency() * 100.0;
        eb.tooltips.insert(
            "btn_bg".into(),
            (
                tf.name.clone(),
                vec![
                    format!("Mission: {}", tf.mission.display_name()),
                    format!("Ships: {} | Manpower: {}", tf.ships.len(), tf.total_manpower()),
                    format!("Capital Screening: {scr_pct:.0}%"),
                ],
            ),
        );

        tf_entries.push(GridEntrySpec {
            template: NAVY_TASK_FORCE_TEMPLATE.into(),
            pos_override: None,
            bindings: eb,
        });
    }
    b.grid_items.insert("item_grid".into(), tf_entries);

    let mut screen = match Screen::load_with_bindings(
        ui,
        NAVY_OVERVIEW_WINDOW,
        viewport,
        state,
        &b,
        sink,
    ) {
        Ok(s) => s,
        Err(_) => return empty_screen(),
    };
    screen.dirty = true;
    screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{TexId, TexKey};
    use cw_ui::Rgba;

    #[derive(Default)]
    struct DummySink {
        next: usize,
        map: HashMap<TexKey, (TexId, u32, u32)>,
    }

    impl TextureSink for DummySink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }

        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            let id = TexId(self.next);
            self.next += 1;
            let entry = (id, rgba.width, rgba.height);
            self.map.insert(key, entry);
            entry
        }
    }

    #[test]
    fn naval_click_routing_and_state_updates() {
        let mut st = NavalPanelState::default();

        assert_eq!(
            handle_naval_click("naval_select_tf:7", &mut st),
            NavalPanelAction::SelectTaskForce(7)
        );
        assert_eq!(st.selected_tf_id, Some(7));

        assert_eq!(
            handle_naval_click("naval_mission:7:convoy_raiding", &mut st),
            NavalPanelAction::AssignMission {
                tf_id: 7,
                mission: NavalMission::ConvoyRaiding,
            }
        );

        assert_eq!(
            handle_naval_click("naval_filter:battleship", &mut st),
            NavalPanelAction::FilterClass(Some(ShipClass::Battleship))
        );
        assert_eq!(st.filter_class, Some(ShipClass::Battleship));
        // Clicking the active filter toggles it off.
        assert_eq!(
            handle_naval_click("naval_filter:battleship", &mut st),
            NavalPanelAction::FilterClass(None)
        );
        assert_eq!(st.filter_class, None);

        assert_eq!(
            handle_naval_click("navy_sort_size", &mut st),
            NavalPanelAction::SetSort(NavySortMode::Size)
        );
        assert_eq!(st.sort_mode, NavySortMode::Size);

        assert_eq!(
            handle_naval_click("naval_battle:3", &mut st),
            NavalPanelAction::SelectBattle(3)
        );
        assert_eq!(st.selected_battle_id, Some(3));
        assert_eq!(
            handle_naval_click("disengage", &mut st),
            NavalPanelAction::DisengageBattle(3)
        );
        assert_eq!(
            handle_naval_click("naval_disengage:9", &mut st),
            NavalPanelAction::DisengageBattle(9)
        );
        assert_eq!(handle_naval_click("close_button", &mut st), NavalPanelAction::Close);
    }

    #[test]
    fn ship_sprites_and_mission_cycle() {
        assert_eq!(
            ship_icon_sprite(ShipClass::Battleship),
            "GFX_navalcombat_ship_icon_battleship"
        );
        assert_eq!(
            ship_icon_sprite(ShipClass::Battlecruiser),
            "GFX_navalcombat_ship_icon_battle_cruiser"
        );
        assert_eq!(
            ship_icon_sprite(ShipClass::Submarine),
            "GFX_navalcombat_ship_icon_submarine"
        );
        let mut m = NavalMission::Hold;
        for _ in 0..6 {
            m = next_mission(m);
        }
        assert_eq!(m, NavalMission::Hold);
    }

    #[test]
    fn real_shipped_navalcombatview_and_navy_overview_render_from_hoi4_dir() {
        let Some(dir) = std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()) else {
            return;
        };
        let path = std::path::Path::new(&dir);
        let ui = Ui::load(path).expect("load HOI4 UI");
        assert!(ui.gui.windows.contains_key(NAVAL_COMBAT_WINDOW));
        assert!(ui.gui.windows.contains_key(NAVY_OVERVIEW_WINDOW));

        let world = World::load(path).expect("load HOI4 world");
        let naval = NavalManager::spawn_from_world(&world);
        let state = UiViewState {
            player_tag: "ENG".into(),
            ruling_ideology: "democratic".into(),
            ..UiViewState::default()
        };
        let panel = NavalPanelState::default();
        let viewport = (0.0, 0.0, 1920.0, 1080.0);
        let mut sink = DummySink::default();

        // 1. Navy Overview (`countryarmyview` navy tab)
        let overview =
            build_navy_overview_screen(&ui, &world, &naval, "ENG", &state, &panel, viewport, &mut sink);
        assert!(
            !overview.quads.is_empty() && !overview.widgets.is_empty(),
            "navy overview must render real shipped countryarmyview widgets"
        );
        assert!(
            overview
                .widgets
                .iter()
                .any(|w| w.action_key().starts_with("naval_select_tf:")),
            "navy overview must stamp clickable task force rows"
        );

        // 2. Naval Combat (`navalcombatview`)
        let battle = NavalBattle {
            id: 1,
            sea_province: 18,
            attacker_tag: "ENG".into(),
            defender_tag: "GER".into(),
            attacker_ships: vec![
                Ship::new(1, "HMS Hood", ShipClass::Battlecruiser),
                Ship::new(2, "HMS Cossack", ShipClass::Destroyer),
                Ship::new(3, "HMS Kelly", ShipClass::Destroyer),
                Ship::new(4, "HMS Ark Royal", ShipClass::Carrier),
            ],
            defender_ships: vec![
                Ship::new(10, "Admiral Scheer", ShipClass::HeavyCruiser),
                Ship::new(11, "U-47", ShipClass::Submarine),
            ],
            attacker_screening: 0.33,
            defender_screening: 0.0,
            sunk_attacker: Vec::new(),
            sunk_defender: Vec::new(),
            hours_elapsed: 5,
        };
        let combat =
            build_naval_combat_screen(&ui, &world, &battle, &state, &panel, viewport, &mut sink);
        assert!(
            !combat.quads.is_empty() && !combat.widgets.is_empty(),
            "naval combat screen must render real shipped navalcombatview widgets"
        );
        assert!(
            combat
                .widgets
                .iter()
                .any(|w| w.action_key() == "naval_disengage:1"),
            "naval combat screen must bind disengage button"
        );
    }
}



