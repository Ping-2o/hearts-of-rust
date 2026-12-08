#![allow(dead_code)]
//! Authentic Strategic Air & Air Wings panel rendered exclusively from shipped
//! HOI4 `.gui` windows (`interface/strategicairview.gui` → `"strategicairview"`,
//! `"air_combat_damage_received"`; `interface/airselectionview.gui` →
//! `"air_selection_view"`, `"airwing_selection_item"`, `"air_mission_entry_0"`..`4`)
//! via [`Screen::load_with_bindings`] and [`Screen::stamp_template`].
//!
//! Zero homebrew UI boxes or custom vector art.

use crate::screens::{GridEntrySpec, GuiBindings, Screen, TextureSink, Ui, UiViewState};
use cw_world::air::{AirManager, AirMission, AirRegionStatus, AirWing, PlaneRole, WingId};
use cw_world::World;

/// Shipped `.gui` window & template names from `interface/strategicairview.gui`
/// and `interface/airselectionview.gui`.
pub const STRATEGIC_AIR_WINDOW: &str = "strategicairview";
pub const AIR_DAMAGE_ENTRY_TEMPLATE: &str = "air_combat_damage_received";
pub const AIR_SELECTION_WINDOW: &str = "air_selection_view";
pub const AIR_WING_ENTRY_TEMPLATE: &str = "airwing_selection_item";

/// Sort order for the `air_selection_view` wing list (`air_sort_*` buttons).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AirSortMode {
    #[default]
    Name,
    Type,
    Region,
    Base,
}

/// Transient UI state for the interactive Air Warfare panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AirPanelState {
    pub selected_region: Option<u32>,
    pub selected_wing: Option<WingId>,
    pub show_details: bool,
    pub sort_mode: AirSortMode,
    pub scroll_y: f32,
}

/// Semantic action emitted when clicking a widget inside the Air Warfare panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AirPanelAction {
    None,
    SelectRegion(u32),
    SelectWing(u32),
    SetSort(AirSortMode),
    AssignMission { wing_id: u32, mission: AirMission },
    Close,
}

/// Parse a mission token encoded in a widget `click_id` (e.g. `"AirSuperiority"`).
fn parse_mission_token(s: &str) -> Option<AirMission> {
    match s {
        "None" | "none" | "standby" => Some(AirMission::None),
        "AirSuperiority" | "air_superiority" => Some(AirMission::AirSuperiority),
        "Interception" | "interception" => Some(AirMission::Interception),
        "CloseAirSupport" | "cas" | "close_air_support" => Some(AirMission::CloseAirSupport),
        "StrategicBombing" | "strategic_bombing" => Some(AirMission::StrategicBombing),
        "NavalStrike" | "naval_strike" => Some(AirMission::NavalStrike),
        _ => None,
    }
}

fn mission_token(m: AirMission) -> &'static str {
    match m {
        AirMission::None => "None",
        AirMission::AirSuperiority => "AirSuperiority",
        AirMission::Interception => "Interception",
        AirMission::CloseAirSupport => "CloseAirSupport",
        AirMission::StrategicBombing => "StrategicBombing",
        AirMission::NavalStrike => "NavalStrike",
    }
}

/// Route a clicked widget's `action_key()` inside the Air Warfare panel to an
/// [`AirPanelAction`], updating `panel` selection state as needed.
pub fn handle_air_click(widget_name: &str, panel: &mut AirPanelState) -> AirPanelAction {
    if let Some(rest) = widget_name.strip_prefix("air_region:") {
        if let Ok(region_id) = rest.parse::<u32>() {
            panel.selected_region = Some(region_id);
            return AirPanelAction::SelectRegion(region_id);
        }
        return AirPanelAction::None;
    }

    if let Some(rest) = widget_name.strip_prefix("air_wing_sel:") {
        if let Ok(wing_id) = rest.parse::<u32>() {
            panel.selected_wing = Some(wing_id);
            // Selecting a wing must rebuild the panel so the mission buttons
            // target the newly selected wing.
            return AirPanelAction::SelectWing(wing_id);
        }
        return AirPanelAction::None;
    }

    if let Some(rest) = widget_name.strip_prefix("air_mission:") {
        if let Some((id_str, mission_str)) = rest.split_once(':') {
            if let (Ok(wing_id), Some(mission)) =
                (id_str.parse::<u32>(), parse_mission_token(mission_str))
            {
                panel.selected_wing = Some(wing_id);
                return AirPanelAction::AssignMission { wing_id, mission };
            }
        }
        return AirPanelAction::None;
    }

    if widget_name == "details_open" {
        panel.show_details = !panel.show_details;
        return AirPanelAction::None;
    }

    match widget_name {
        "air_sort_name" => {
            panel.sort_mode = AirSortMode::Name;
            return AirPanelAction::SetSort(AirSortMode::Name);
        }
        "air_sort_type" => {
            panel.sort_mode = AirSortMode::Type;
            return AirPanelAction::SetSort(AirSortMode::Type);
        }
        "air_sort_region" => {
            panel.sort_mode = AirSortMode::Region;
            return AirPanelAction::SetSort(AirSortMode::Region);
        }
        "air_sort_base" => {
            panel.sort_mode = AirSortMode::Base;
            return AirPanelAction::SetSort(AirSortMode::Base);
        }
        _ => {}
    }

    if let Some(wing_id) = panel.selected_wing {
        match widget_name {
            "mission_btn_1" => {
                return AirPanelAction::AssignMission {
                    wing_id,
                    mission: AirMission::AirSuperiority,
                };
            }
            "mission_btn_2" => {
                return AirPanelAction::AssignMission {
                    wing_id,
                    mission: AirMission::CloseAirSupport,
                };
            }
            "mission_btn_3" => {
                return AirPanelAction::AssignMission {
                    wing_id,
                    mission: AirMission::StrategicBombing,
                };
            }
            _ => {}
        }
    }

    if contains_ascii_ci(widget_name, b"close") {
        return AirPanelAction::Close;
    }

    AirPanelAction::None
}

/// Build the authentic Air Warfare [`Screen`] from HOI4's shipped
/// `strategicairview` (`interface/strategicairview.gui`) and
/// `air_selection_view` (`interface/airselectionview.gui`).
#[allow(clippy::too_many_arguments)]
pub fn build_air_screen(
    ui: &Ui,
    world: &World,
    air: &AirManager,
    player_tag: &str,
    state: &UiViewState,
    panel: &AirPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut player_wings = air.wings_for_country(player_tag);
    player_wings.sort_by(|a, b| match panel.sort_mode {
        AirSortMode::Name => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
        AirSortMode::Type => format!("{:?}", a.role)
            .cmp(&format!("{:?}", b.role))
            .then_with(|| a.name.cmp(&b.name)),
        AirSortMode::Region => a
            .target_region
            .unwrap_or(0)
            .cmp(&b.target_region.unwrap_or(0)),
        AirSortMode::Base => a.base_state_id.cmp(&b.base_state_id),
    });
    let candidate_regions = collect_candidate_regions(world, air, &player_wings);
    let active_region_id = panel
        .selected_region
        .or_else(|| {
            panel
                .selected_wing
                .and_then(|wid| player_wings.iter().find(|w| w.id == wid))
                .and_then(|w| w.target_region.or_else(|| air.region_for_state(world, w.base_state_id)))
        })
        .or_else(|| candidate_regions.first().copied())
        .unwrap_or(1);

    let selected_wing_id = panel
        .selected_wing
        .filter(|wid| player_wings.iter().any(|w| w.id == *wid))
        .or_else(|| player_wings.first().map(|w| w.id));

    let bindings = build_strategic_air_bindings(
        ui,
        world,
        air,
        player_tag,
        active_region_id,
        selected_wing_id,
        &candidate_regions,
        panel,
    );

    let mut screen = Screen::load_with_bindings(
        ui,
        STRATEGIC_AIR_WINDOW,
        viewport,
        state,
        &bindings,
        sink,
    )
    .unwrap_or(Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    });

    // Stamp shipped `air_selection_view` wing list & mission toolbar on the left side.
    if ui.gui.windows.contains_key(AIR_SELECTION_WINDOW) {
        let sel_bindings =
            build_air_selection_bindings(ui, &player_wings, selected_wing_id, panel);
        let (vx, vy, _vw, vh) = viewport;
        let sel_rect = (vx + 8.0, vy + 82.0, 560.0, (vh - 100.0).max(260.0));
        screen.stamp_template(
            ui,
            AIR_SELECTION_WINDOW,
            sel_rect,
            None,
            state,
            &sel_bindings,
            sink,
        );
    }

    screen.dirty = true;
    screen
}

fn collect_candidate_regions(
    world: &World,
    air: &AirManager,
    player_wings: &[&AirWing],
) -> Vec<u32> {
    let mut regions: Vec<u32> = Vec::new();
    for &rid in air.region_status.keys() {
        if rid > 0 && !regions.contains(&rid) {
            regions.push(rid);
        }
    }
    for w in player_wings {
        if let Some(rid) = w.target_region {
            if rid > 0 && !regions.contains(&rid) {
                regions.push(rid);
            }
        }
        if let Some(rid) = air.region_for_state(world, w.base_state_id) {
            if rid > 0 && !regions.contains(&rid) {
                regions.push(rid);
            }
        }
    }
    if regions.is_empty() {
        for &rid in world.strategic_regions.keys().take(16) {
            if rid > 0 {
                let id = rid as u32;
                if !regions.contains(&id) {
                    regions.push(id);
                }
            }
        }
    }
    regions.sort_unstable();
    regions
}

fn region_display_name(ui: &Ui, world: &World, region_id: u32) -> String {
    if let Some(reg) = world.strategic_regions.get(&(region_id as i64)) {
        if !reg.name.is_empty() {
            if let Some(loc) = ui.loc.get(&reg.name) {
                return format!("{loc} (#{region_id})");
            }
            return format!("{} (#{region_id})", reg.name);
        }
    }
    format!("Air Region #{region_id}")
}

fn tally_role_counts(wings: &[&AirWing]) -> (u32, u32, u32, u32) {
    let mut fighters = 0u32;
    let mut cas = 0u32;
    let mut bombers = 0u32;
    let mut naval = 0u32;
    for w in wings {
        match w.role {
            PlaneRole::Fighter | PlaneRole::HeavyFighter => fighters += w.count,
            PlaneRole::Cas => cas += w.count,
            PlaneRole::TacticalBomber | PlaneRole::StrategicBomber => bombers += w.count,
            PlaneRole::NavalBomber => naval += w.count,
        }
    }
    (fighters, cas, bombers, naval)
}

#[allow(clippy::too_many_arguments)]
fn build_strategic_air_bindings(
    ui: &Ui,
    world: &World,
    air: &AirManager,
    player_tag: &str,
    region_id: u32,
    selected_wing_id: Option<WingId>,
    candidate_regions: &[u32],
    panel: &AirPanelState,
) -> GuiBindings {
    let mut b = GuiBindings::default();

    // Show clear-day weather banner and hide inactive weather/crypto overlays.
    b.shown.insert("weather_none".into());
    for hide_name in [
        "weather_light_rain",
        "weather_heavy_rain",
        "weather_light_snow",
        "weather_heavy_snow",
        "weather_none_night",
        "weather_light_rain_night",
        "weather_heavy_rain_night",
        "weather_light_snow_night",
        "weather_heavy_snow_night",
        "crypto_broken_icon",
    ] {
        b.hidden.insert(hide_name.into());
    }
    b.click_ids.insert("details_open".into(), "details_open".into());
    if !panel.show_details {
        b.hidden.insert("details_wnd".into());
    }

    b.texts
        .insert("region_name".into(), region_display_name(ui, world, region_id));

    let in_region = air.wings_in_region(region_id);
    let friendly_wings: Vec<&AirWing> = in_region
        .iter()
        .copied()
        .filter(|w| w.owner == player_tag)
        .collect();
    let enemy_wings: Vec<&AirWing> = in_region
        .iter()
        .copied()
        .filter(|w| w.owner != player_tag)
        .collect();

    let (ff, fc, fb, fnv) = tally_role_counts(&friendly_wings);
    let (ef, ec, eb, env) = tally_role_counts(&enemy_wings);
    let friendly_total = ff + fc + fb + fnv;
    let enemy_total = ef + ec + eb + env;

    let status: Option<&AirRegionStatus> = air.region_status.get(&region_id);
    let sup_ratio = if friendly_total + enemy_total > 0 {
        status.map(|s| s.superiority_ratio).unwrap_or_else(|| {
            friendly_total as f32 / (friendly_total + enemy_total) as f32
        })
    } else {
        0.5
    };

    if friendly_total + enemy_total > 0 {
        b.hidden.insert("progress_disabled".into());
        b.shown.insert("progress".into());
        b.fills.insert("progress".into(), sup_ratio.clamp(0.0, 1.0));
    } else {
        b.shown.insert("progress_disabled".into());
        b.hidden.insert("progress".into());
    }

    // Left (our) & right (enemy) category counts.
    b.texts.insert("wing_type_left_text_1".into(), ff.to_string());
    b.texts.insert("wing_type_left_text_2".into(), fc.to_string());
    b.texts.insert("wing_type_left_text_3".into(), fb.to_string());
    b.texts.insert("wing_type_left_text_4".into(), fnv.to_string());

    b.texts.insert("wing_type_right_text_1".into(), ef.to_string());
    b.texts.insert("wing_type_right_text_2".into(), ec.to_string());
    b.texts.insert("wing_type_right_text_3".into(), eb.to_string());
    b.texts.insert("wing_type_right_text_4".into(), env.to_string());

    b.texts.insert("detection_left_text".into(), "100%".into());
    b.texts.insert("effeciency_left_text".into(), "100%".into());
    b.texts.insert("detection_right_text".into(), "100%".into());
    b.texts.insert("effeciency_right_text".into(), "100%".into());

    // Air combat summary counts inside `air_combat_wnd`.
    b.texts
        .insert("our_fighters_count".into(), format!("{ff} Fighters"));
    b.texts
        .insert("enemy_fighters_count".into(), format!("{ef} Fighters"));
    b.texts.insert(
        "our_bombers_count".into(),
        format!("{} Support/Bomb", fc + fb + fnv),
    );
    b.texts.insert(
        "enemy_bombers_count".into(),
        format!("{} Support/Bomb", ec + eb + env),
    );

    // Stamp real `air_combat_damage_received` entries for losses & CAS/bombing damage.
    if ui.gui.windows.contains_key(AIR_DAMAGE_ENTRY_TEMPLATE) {
        let fl = status.map(|s| s.friendly_losses).unwrap_or(0);
        let el = status.map(|s| s.enemy_losses).unwrap_or(0);
        let cas = status.map(|s| s.cas_damage_pool).unwrap_or(0.0);
        let strat = status.map(|s| s.strat_bombing_damage).unwrap_or(0.0);

        b.grid_items.insert(
            "our_fighters_damage_list".into(),
            vec![damage_entry(&format!("-{fl}"))],
        );
        b.grid_items.insert(
            "enemy_fighters_damage_list".into(),
            vec![damage_entry(&format!("-{el}"))],
        );
        b.grid_items.insert(
            "our_bombers_damage_list".into(),
            vec![damage_entry(&format!("CAS {:.1}", cas))],
        );
        b.grid_items.insert(
            "enemy_bombers_damage_list".into(),
            vec![damage_entry(&format!("BMB {:.1}", strat))],
        );
    }

    // Wire `our_missions_btn` / `enemy_missions` as Previous / Next strategic region buttons.
    if candidate_regions.len() >= 2 {
        let cur_pos = candidate_regions
            .iter()
            .position(|&r| r == region_id)
            .unwrap_or(0);
        let prev_id =
            candidate_regions[(cur_pos + candidate_regions.len() - 1) % candidate_regions.len()];
        let next_id = candidate_regions[(cur_pos + 1) % candidate_regions.len()];
        b.texts.insert("our_missions_btn".into(), format!("< Region #{prev_id}"));
        b.click_ids
            .insert("our_missions_btn".into(), format!("air_region:{prev_id}"));
        b.texts.insert("enemy_missions".into(), format!("Region #{next_id} >"));
        b.click_ids
            .insert("enemy_missions".into(), format!("air_region:{next_id}"));
    }

    // Wire `mission_btn_1..3` inside `mission_btn_win` to assign missions to the selected wing.
    if let Some(wid) = selected_wing_id {
        b.click_ids.insert(
            "mission_btn_1".into(),
            format!("air_mission:{wid}:AirSuperiority"),
        );
        b.click_ids.insert(
            "mission_btn_2".into(),
            format!("air_mission:{wid}:CloseAirSupport"),
        );
        b.click_ids.insert(
            "mission_btn_3".into(),
            format!("air_mission:{wid}:StrategicBombing"),
        );
    }

    b
}

fn damage_entry(label: &str) -> GridEntrySpec {
    let mut b = GuiBindings::default();
    b.texts.insert("count_txt".into(), label.to_string());
    GridEntrySpec {
        template: AIR_DAMAGE_ENTRY_TEMPLATE.into(),
        pos_override: None,
        bindings: b,
    }
}

fn build_air_selection_bindings(
    ui: &Ui,
    player_wings: &[&AirWing],
    selected_wing_id: Option<WingId>,
    panel: &AirPanelState,
) -> GuiBindings {
    let mut b = GuiBindings::default();
    b.hidden.insert("strategic_air_priorities_window".into());
    for dd in [
        "reinforcement_preference_expanded_window",
        "niche_selection_expanded_window",
        "aggressiveness_expanded_window",
        "day_night_expanded_window",
    ] {
        b.hidden.insert(dd.into());
    }

    b.texts
        .insert("wings_count".into(), format!("{} Air Wings", player_wings.len()));
    b.click_ids.insert("btn_close".into(), "close_button".into());

    if panel.scroll_y > 0.0 {
        b.scroll_offsets
            .insert("air_selection".into(), (0.0, panel.scroll_y));
    }

    // Populate `missions_grid` with shipped `air_mission_entry_0..4` templates.
    if let Some(wid) = selected_wing_id {
        let specs: [(&str, AirMission); 5] = [
            ("air_mission_entry_0", AirMission::AirSuperiority),
            ("air_mission_entry_1", AirMission::CloseAirSupport),
            ("air_mission_entry_2", AirMission::Interception),
            ("air_mission_entry_3", AirMission::StrategicBombing),
            ("air_mission_entry_4", AirMission::NavalStrike),
        ];
        let mut mission_entries = Vec::new();
        for (tmpl, mission) in specs {
            if !ui.gui.windows.contains_key(tmpl) {
                continue;
            }
            let mut mb = GuiBindings::default();
            mb.click_ids.insert(
                "btn".into(),
                format!("air_mission:{wid}:{}", mission_token(mission)),
            );
            mb.tooltips.insert(
                "btn".into(),
                (
                    mission.label().to_string(),
                    vec![format!("Assign Wing #{wid} to {}", mission.label())],
                ),
            );
            mission_entries.push(GridEntrySpec {
                template: tmpl.into(),
                pos_override: None,
                bindings: mb,
            });
        }
        if !mission_entries.is_empty() {
            b.grid_items.insert("missions_grid".into(), mission_entries);
        }
    }

    // Populate `air_selection` listbox with shipped `airwing_selection_item` rows.
    if ui.gui.windows.contains_key(AIR_WING_ENTRY_TEMPLATE) {
        let mut wing_entries = Vec::with_capacity(player_wings.len().min(32));
        for w in player_wings.iter().take(32) {
            let mut wb = GuiBindings::default();
            for clutter in [
                "exile_flag_frame",
                "exile_flag",
                "carrier_capable_icon",
                "ace_kia",
                "air_volunteer_icon",
                "army_attachment_button",
                "armies_count_box",
            ] {
                wb.hidden.insert(clutter.into());
            }
            let sel_prefix = if selected_wing_id == Some(w.id) { "* " } else { "" };
            wb.texts
                .insert("unit_name".into(), format!("{sel_prefix}{}", w.name));
            wb.texts
                .insert("count".into(), format!("{}/{}", w.count, w.max_count));
            let mission_text = match w.target_region {
                Some(r) if w.mission != AirMission::None => {
                    format!("{} (#{r})", w.mission.label())
                }
                _ => w.mission.label().to_string(),
            };
            wb.texts.insert("mission_state".into(), mission_text);
            wb.click_ids
                .insert("btn_bg".into(), format!("air_wing_sel:{}", w.id));
            wb.click_ids
                .insert("btn_close".into(), format!("air_mission:{}:None", w.id));
            wing_entries.push(GridEntrySpec {
                template: AIR_WING_ENTRY_TEMPLATE.into(),
                pos_override: None,
                bindings: wb,
            });
        }
        b.grid_items.insert("air_selection".into(), wing_entries);
    }

    b
}

fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle_lower.is_empty() || h.len() < needle_lower.len() {
        return false;
    }
    h.windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_air_click_routes_region_wing_mission_and_close() {
        let mut panel = AirPanelState::default();

        assert_eq!(
            handle_air_click("air_region:6", &mut panel),
            AirPanelAction::SelectRegion(6)
        );
        assert_eq!(panel.selected_region, Some(6));

        assert_eq!(
            handle_air_click("air_wing_sel:12", &mut panel),
            AirPanelAction::SelectWing(12)
        );
        assert_eq!(panel.selected_wing, Some(12));

        assert_eq!(
            handle_air_click("air_mission:12:CloseAirSupport", &mut panel),
            AirPanelAction::AssignMission {
                wing_id: 12,
                mission: AirMission::CloseAirSupport,
            }
        );

        assert_eq!(
            handle_air_click("mission_btn_1", &mut panel),
            AirPanelAction::AssignMission {
                wing_id: 12,
                mission: AirMission::AirSuperiority,
            }
        );

        assert_eq!(handle_air_click("details_open", &mut panel), AirPanelAction::None);
        assert!(panel.show_details);

        assert_eq!(handle_air_click("close_button", &mut panel), AirPanelAction::Close);
    }

    #[test]
    fn build_air_screen_loads_real_strategicairview_when_game_data_present() {
        let Ok(dir) = std::env::var("HOI4_DIR") else {
            eprintln!("skipping: set HOI4_DIR to run real strategicairview.gui test");
            return;
        };
        let ui = Ui::load(std::path::Path::new(&dir)).expect("Ui::load failed");
        assert!(
            ui.gui.windows.contains_key(STRATEGIC_AIR_WINDOW),
            "shipped interface/strategicairview.gui must define strategicairview"
        );

        struct DummySink(usize);
        impl TextureSink for DummySink {
            fn get(&self, _key: &crate::screens::TexKey) -> Option<(crate::screens::TexId, u32, u32)> {
                None
            }
            fn upload(&mut self, _key: crate::screens::TexKey, rgba: &cw_ui::Rgba) -> (crate::screens::TexId, u32, u32) {
                let id = self.0;
                self.0 += 1;
                (crate::screens::TexId(id), rgba.width, rgba.height)
            }
        }

        let world = World::default();
        let mut air = AirManager::new();
        air.wings.push(AirWing {
            id: 1,
            owner: "GER".into(),
            name: "Jagdgeschwader 132".into(),
            equipment: "fighter_equipment_0".into(),
            role: PlaneRole::Fighter,
            count: 80,
            max_count: 100,
            base_state_id: 64,
            target_region: Some(6),
            mission: AirMission::AirSuperiority,
            stats: cw_world::air::PlaneStats::for_role_1936(PlaneRole::Fighter),
            experience: 0.25,
        });
        let panel = AirPanelState {
            selected_region: Some(6),
            selected_wing: Some(1),
            show_details: false,
            sort_mode: AirSortMode::Name,
            scroll_y: 0.0,
        };
        let mut sink = DummySink(0);
        let screen = build_air_screen(
            &ui,
            &world,
            &air,
            "GER",
            &UiViewState::default(),
            &panel,
            (0.0, 0.0, 1280.0, 720.0),
            &mut sink,
        );

        assert!(!screen.quads.is_empty(), "strategicairview must render real shipped quads");
        assert!(
            screen.widgets.iter().any(|w| w.action_key() == "close_button"),
            "close_button widget must be present"
        );
        assert!(
            screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "air_mission:1:AirSuperiority"),
            "mission assignment button must be wired for selected wing"
        );
    }
}

