//! Live game-state bindings for Clausewitz `.gui` windows:
//! widget visibility rules, dynamic text/frame/progress overrides,
//! texture path resolution, composite country flags, and ideology pie charts.

use crate::screens::{GridEntrySpec, GuiBindings};
use cw_ui::loc::{LocContext, LocDb};
use cw_ui::Rgba;
use cw_world::{Country, World};
use std::collections::HashSet;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

/// [`LocContext`] backed by the live [`UiViewState`].
///
/// Resolves the localisation commands and runtime `$VAR$` parameters that the
/// shipped `.gui` text and tooltips actually use against the current view
/// state: `[Root.GetName]`, `[Root.GetLeader]`, `[Root.GetRulingIdeology]`,
/// `[GetDateText]`, `[GetYear]`, `$COUNTRY$`, `$DATE$`, `$MANPOWER$`, …
/// Unknown commands/vars return `None`, so the loc layer preserves them
/// verbatim instead of inventing text.
pub struct UiLocContext<'a> {
    pub state: &'a UiViewState,
}

impl<'a> UiLocContext<'a> {
    pub fn new(state: &'a UiViewState) -> Self {
        Self { state }
    }

    fn country(&self) -> &str {
        if !self.state.country_name.is_empty() {
            &self.state.country_name
        } else {
            &self.state.player_tag
        }
    }

    fn date_part(&self, idx: usize) -> Option<String> {
        let parts: Vec<&str> = self
            .state
            .date_text
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .collect();
        parts.get(idx).map(|s| s.to_string())
    }
}

impl<'a> LocContext for UiLocContext<'a> {
    fn resolve_command(&self, cmd: &str) -> Option<String> {
        // Strip a leading `?` (variable form) and any trailing format spec
        // is already split off by the loc layer.
        let cmd = cmd.trim();
        if let Some(var) = cmd.strip_prefix('?') {
            return self.resolve_var(var);
        }
        // Scope prefixes: Root./This./From./Prev. all resolve to the player
        // country in this single-country view model.
        let leaf = cmd
            .rsplit_once('.')
            .map(|(_, leaf)| leaf)
            .unwrap_or(cmd);
        if leaf.eq_ignore_ascii_case("GetName")
            || leaf.eq_ignore_ascii_case("GetNameDef")
            || leaf.eq_ignore_ascii_case("GetNameDefCap")
            || leaf.eq_ignore_ascii_case("GetCountryName")
        {
            return Some(self.country().to_string());
        }
        if leaf.eq_ignore_ascii_case("GetLeader") {
            return (!self.state.leader_name.is_empty())
                .then(|| self.state.leader_name.clone());
        }
        if leaf.eq_ignore_ascii_case("GetRulingIdeology") {
            return (!self.state.ruling_ideology.is_empty())
                .then(|| self.state.ruling_ideology.clone());
        }
        if leaf.eq_ignore_ascii_case("GetAdjective") {
            return (!self.state.country_name.is_empty())
                .then(|| self.state.country_name.clone());
        }
        if leaf.eq_ignore_ascii_case("GetDateText") {
            return (!self.state.date_text.is_empty()).then(|| self.state.date_text.clone());
        }
        if leaf.eq_ignore_ascii_case("GetYear") {
            return self.date_part(0);
        }
        if leaf.eq_ignore_ascii_case("GetMonth") {
            return self.date_part(1);
        }
        if leaf.eq_ignore_ascii_case("GetDay") {
            return self.date_part(2);
        }
        if leaf.eq_ignore_ascii_case("GetFactionName") {
            return self.state.faction_name.clone();
        }
        if leaf.eq_ignore_ascii_case("GetStateName") {
            return (!self.state.selected_state_name.is_empty())
                .then(|| self.state.selected_state_name.clone());
        }
        None
    }

    fn resolve_var(&self, name: &str) -> Option<String> {
        let n = name.trim();
        let eq = |k: &str| n.eq_ignore_ascii_case(k);
        if eq("COUNTRY") || eq("COUNTRY_NAME") || eq("PLAYER") || eq("ROOT") {
            return Some(self.country().to_string());
        }
        if eq("TAG") {
            return (!self.state.player_tag.is_empty()).then(|| self.state.player_tag.clone());
        }
        if eq("DATE") || eq("DATE_TEXT") {
            return (!self.state.date_text.is_empty()).then(|| self.state.date_text.clone());
        }
        if eq("LEADER") || eq("LEADER_NAME") {
            return (!self.state.leader_name.is_empty()).then(|| self.state.leader_name.clone());
        }
        if eq("IDEOLOGY") || eq("RULING_IDEOLOGY") {
            return (!self.state.ruling_ideology.is_empty())
                .then(|| self.state.ruling_ideology.clone());
        }
        if eq("FACTION") || eq("FACTION_NAME") {
            return self.state.faction_name.clone();
        }
        if eq("MANPOWER") {
            return Some(format_manpower(self.state.manpower));
        }
        if eq("POL_POWER") || eq("POLITICAL_POWER") {
            return Some(format!("{:.0}", self.state.political_power));
        }
        if eq("STABILITY") {
            return Some(format!("{:.0}%", self.state.stability));
        }
        if eq("WAR_SUPPORT") {
            return Some(format!("{:.0}%", self.state.war_support));
        }
        if eq("STATE") || eq("STATE_NAME") {
            return (!self.state.selected_state_name.is_empty())
                .then(|| self.state.selected_state_name.clone());
        }
        if eq("OWNER") || eq("STATE_OWNER") {
            return (!self.state.selected_state_owner.is_empty())
                .then(|| self.state.selected_state_owner.clone());
        }
        None
    }
}

/// Expand `$VAR$` / `[Scripted.Command]` tokens in `text` against `state`.
pub fn expand_loc(text: &str, loc: &LocDb, state: &UiViewState) -> String {
    if !text.contains('$') && !text.contains('[') {
        return text.to_string();
    }
    loc.expand_text(text, &UiLocContext::new(state))
}

/// Snapshot of live game/UI state consumed when binding `.gui` widgets.
#[derive(Clone, Debug, Default)]
pub struct UiViewState {
    pub player_tag: String,
    pub country_name: String,
    pub ruling_ideology: String,
    pub popularities: Vec<(String, f32)>,
    pub leader_name: String,
    pub elections_text: String,
    pub faction_name: Option<String>,
    pub overlord: Option<String>,
    pub political_power: f32,
    pub stability: f32,
    pub war_support: f32,
    pub manpower: i64,
    pub civ_factories: u32,
    pub mil_factories: u32,
    pub dockyards: u32,
    pub fuel_ratio: f32,
    pub convoys: i32,
    pub command_power: f32,
    pub world_tension: f32,
    pub date_text: String,
    pub paused: bool,
    pub speed: u8,
    pub music_open: bool,
    pub map_mode: u32,
    pub army_tab: u8,
    pub selected_state_name: String,
    pub selected_state_owner: String,
    pub selected_state_manpower: i64,
    pub selected_state_vp: u32,
    pub selected_state_infra: u8,
    pub selected_state_civ: u8,
    pub selected_state_mil: u8,
}

/// Format a manpower count in HOI4 compact notation (`1.23M`, `250K`, `42.5K`, `850`).
pub fn format_manpower(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 100_000 {
        format!("{}K", n / 1_000)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Return `true` when widget `name` inside `window` should be hidden for `state`.
pub fn is_widget_hidden(window: &str, name: &str, state: &UiViewState) -> bool {
    match window {
        "topbar" => match name {
            "reopen_ingame_lobby"
            | "reopen_ingame_lobby_label"
            | "observer_flag_overlay"
            | "threat_icon_glow"
            | "decision_view_alert_glow"
            | "production_button_glow"
            | "initiative_text"
            | "decisionview_amount_timeout_bg"
            | "decisionview_amount_timeout_items"
            | "decisionview_amount_to_take_bg"
            | "decisionview_amount_to_take_items"
            | "intelview_ops_prepared_or_completed_bg"
            | "intelview_ops_prepared_or_completed_items"
            | "intelview_ops_available_bg"
            | "intelview_ops_available_items"
            | "prototype_rewards_aquired_bg"
            | "prototype_rewards_aquired"
            | "non_delivering_contracts"
            | "non_delivering_contract_amount_bg"
            | "non_delivering_contract_amount"
            | "delivering_contracts"
            | "ongoing_contract_amount_bg"
            | "ongoing_contract_amount" => true,
            "faction_icon" => state.faction_name.is_none(),
            "pause_button_date" => state.paused,
            "pause_button_date_paused" => !state.paused,
            "toggle_music_commands_win" => !state.music_open,
            _ => false,
        },
        "countrypoliticsview" => match name {
            "original_in_faction"
            | "faction_icon"
            | "power_balance_button"
            | "nat_spirit_glow_overlay"
            | "continuous_glow"
            | "continuous_small_glow"
            | "drop_continuous_focus_button"
            | "drop_focus_button"
            | "ongoing_focus_goal_polview"
            | "tutorial_glow" => true,
            "no_faction" => state.faction_name.is_some(),
            "in_faction" => state.faction_name.is_none(),
            "autonomy_progress_view" => state.overlord.is_none(),
            _ => false,
        },
        "countryarmyview" => match name {
            "army_header" | "army_units" => state.army_tab != 0,
            "navy_header" | "navy_units" => state.army_tab != 1,
            "air_header" | "air_units" => state.army_tab != 2,
            _ => false,
        },
        "MapmodesInterface_Ingame" => {
            if name.ends_with("_s_bg") {
                return true;
            }
            match name {
                "4_button_mapmode"
                | "mapmode_button_4"
                | "mapmode_button_4_bg"
                | "mapmode_button_4_s"
                | "mapmode_button_4_s_bg"
                | "mapmode_button_12"
                | "tutorial_highlight_default_mapmode"
                | "logistics_tutorial_glow_1"
                | "logistics_tutorial_glow_2"
                | "logistics_tutorial_glow"
                | "mapmode_day_night_toggle_bg"
                | "mapmode_player_counters_toggle_bg"
                | "mapmode_button_counters_color_mode_bg"
                | "mapmode_button_allied_plans_bg"
                | "mapmode_button_fog_bg"
                | "mapmode_button_radar_bg"
                | "new_message"
                | "new_friend" => true,
                "mapmode_button_1" => state.map_mode == 0,
                "mapmode_button_2" => state.map_mode == 1,
                "mapmode_button_3" => state.map_mode == 2,
                "mapmode_button_1_s" => state.map_mode != 0,
                "mapmode_button_2_s" => state.map_mode != 1,
                "mapmode_button_3_s" => state.map_mode != 2,
                _ => name.starts_with("mapmode_button_") && name.ends_with("_s"),
            }
        }
        "countrydiplomacyview" => matches!(name, "country_info" | "intel_ledger_container"),
        "countryfactionview" => matches!(
            name,
            "rules_section"
                | "research_section"
                | "army_section"
                | "intelligence_section"
                | "tab_section_view_full_overlay_container"
                | "opacity_window"
        ),
        "countryintelligenceagencyview" => matches!(
            name,
            "agency_crypto" | "name_logo" | "no_operations_container"
        ),
        "countrylogisticsview" => matches!(name, "viewing_flag" | "viewing_flag_border"),
        "countryofficercorpview" => name == "prefered_tactics",
        "countrystateview" => matches!(name, "resistance_container" | "custom_icon_container"),
        "countryconstructionsview" => matches!(name, "tutorial_glow" | "temp"),
        "countryproductionlineview" => matches!(
            name,
            "infantry_button_glow"
                | "tank_button_glow"
                | "aircraft_button_glow"
                | "naval_button_glow"
                | "naval_repair_button_glow"
                | "tutorial_glow"
                | "tutorial_glow_2"
        ),
        "countrytechnologyview" | "countrytechtreeview" => {
            name == "facilities" || name.starts_with("highlight_")
        }
        _ => false,
    }
}

/// Return dynamic text overriding the static `.gui` text of widget `name` in `window`.
pub fn text_override(
    window: &str,
    name: &str,
    state: &UiViewState,
    loc: &LocDb,
) -> Option<String> {
    match window {
        "topbar" => match name {
            "pol_power" => Some(format!("{:.0}", state.political_power)),
            "stability" => Some(format!("{:.0}%", state.stability)),
            "war_support" => Some(format!("{:.0}%", state.war_support)),
            "manpower" => Some(format_manpower(state.manpower)),
            "industrial_capacity" => Some(format!(
                "{}/{}/{}",
                state.civ_factories, state.mil_factories, state.dockyards
            )),
            "fuel_value" => Some(format!("{:.0}%", state.fuel_ratio * 100.0)),
            "supply_value" => Some("100%".into()),
            "convoys_count" => Some(state.convoys.to_string()),
            "command_power_value" => Some(format!("{:.0}", state.command_power)),
            "experience_value"
            | "navy_experience_value"
            | "air_experience_value"
            | "nukes_value" => Some("0".into()),
            "DateText" => {
                if !state.date_text.is_empty() {
                    Some(state.date_text.clone())
                } else {
                    None
                }
            }
            "threat_value" => Some(format!("{:.0}%", state.world_tension)),
            _ => None,
        },
        "countrypoliticsview" => match name {
            "ideology" => {
                if state.ruling_ideology.is_empty() {
                    None
                } else {
                    Some(
                        loc.get(&state.ruling_ideology)
                            .map(str::to_string)
                            .unwrap_or_else(|| capitalize_first(&state.ruling_ideology)),
                    )
                }
            }
            "elections" => {
                if !state.elections_text.is_empty() {
                    Some(state.elections_text.clone())
                } else {
                    None
                }
            }
            "leader_name" => {
                if !state.leader_name.is_empty() {
                    Some(
                        loc.get(&state.leader_name)
                            .map(str::to_string)
                            .unwrap_or_else(|| state.leader_name.clone()),
                    )
                } else {
                    None
                }
            }
            "faction_name" => state.faction_name.as_ref().map(|f| {
                loc.get(f)
                    .map(str::to_string)
                    .unwrap_or_else(|| f.clone())
            }),
            _ => None,
        },
        "countrystateview" => match name {
            "state_name" => {
                if !state.selected_state_name.is_empty() {
                    Some(state.selected_state_name.clone())
                } else {
                    None
                }
            }
            "owner" => {
                if !state.selected_state_owner.is_empty() {
                    Some(state.selected_state_owner.clone())
                } else {
                    None
                }
            }
            "manpower" => Some(format_manpower(state.selected_state_manpower)),
            "victory_points" => Some(state.selected_state_vp.to_string()),
            "shared_slot_count" => Some(format!(
                "{}/{}",
                u16::from(state.selected_state_civ) + u16::from(state.selected_state_mil),
                state.selected_state_infra
            )),
            _ => None,
        },
        "countryarmyview" => match name {
            "army_title" => {
                let (key, fallback) = match state.army_tab {
                    1 => ("ARMY_NAVY_LABEL", "Navy"),
                    2 => ("ARMY_AIR_LABEL", "Air"),
                    _ => ("ARMY_ARMY_LABEL", "Army"),
                };
                Some(loc.get(key).unwrap_or(fallback).to_string())
            }
            _ => None,
        },
        _ => None,
    }
}

/// Return a 0-based sprite frame override for widget `name` in `window`.
pub fn frame_override(window: &str, name: &str, state: &UiViewState) -> Option<u32> {
    match window {
        "topbar" => {
            if name == "threat_button" {
                let pct = state.world_tension.clamp(0.0, 100.0);
                return Some(((pct / 100.0) * 9.0).floor() as u32);
            }
            let suffix = name.strip_prefix("button_speedstep")?;
            let step: u8 = suffix.parse().ok()?;
            if (1..=5).contains(&step) {
                if step <= state.speed {
                    Some(if state.paused { 2 } else { 1 })
                } else {
                    Some(0)
                }
            } else {
                None
            }
        }
        "MapmodesInterface_Ingame" => match name {
            "mapmode_button_1" | "mapmode_button_1_s" => Some(0),
            "mapmode_button_2" | "mapmode_button_2_s" => Some(1),
            "mapmode_button_3" | "mapmode_button_3_s" => Some(2),
            _ => None,
        },
        "countryarmyview" if name == "army_overview_top" => Some(u32::from(state.army_tab.min(2))),
        "countrypoliticsview" if name == "pol_faction_icon" => {
            match state.ruling_ideology.as_str() {
                "democratic" => Some(0),
                "communism" => Some(1),
                "fascism" => Some(2),
                "neutrality" => Some(3),
                _ => Some(3),
            }
        }
        _ => None,
    }
}

/// Return a normalized `[0.0, 1.0]` fill ratio override for progress-bar widgets.
pub fn fill_override(window: &str, name: &str, state: &UiViewState) -> Option<f32> {
    if window == "topbar" {
        match name {
            "fuel_ratio_bar" => Some(state.fuel_ratio.clamp(0.0, 1.0)),
            "supply_ratio_bar" => Some(1.0),
            "industrial_ratio_bar" => Some(
                if state.civ_factories + state.mil_factories + state.dockyards > 0 {
                    1.0
                } else {
                    0.0
                },
            ),
            "convoys_ratio_bar" => Some(if state.convoys > 0 { 1.0 } else { 0.0 }),
            _ => None,
        }
    } else {
        None
    }
}

/// Build live [`GuiBindings`] for the shipped `countrystateview` `.gui` window,
/// binding state header fields and stamping real `state_building_entry` and
/// `state_shared_slot_building_entry` templates.
pub fn build_state_view_bindings(state: &UiViewState) -> GuiBindings {
    let mut b = GuiBindings::default();
    b.hidden.insert("resistance_container".into());
    b.hidden.insert("custom_icon_container".into());

    if !state.selected_state_name.is_empty() {
        b.texts
            .insert("state_name".into(), state.selected_state_name.clone());
    }
    if !state.selected_state_owner.is_empty() {
        b.texts
            .insert("owner".into(), state.selected_state_owner.clone());
    }
    b.texts.insert(
        "manpower".into(),
        format_manpower(state.selected_state_manpower),
    );
    b.texts
        .insert("victory_points".into(), state.selected_state_vp.to_string());

    let used_shared = u16::from(state.selected_state_civ) + u16::from(state.selected_state_mil);
    b.texts.insert(
        "shared_slot_count".into(),
        format!("{used_shared}/{}", state.selected_state_infra),
    );

    // 0-based `GFX_buildings_strip` frames verified from `common/buildings/00_buildings.txt`
    // (`icon_frame - 1`): industrial_complex=0, arms_factory=1, infrastructure=2, dockyard=3.
    let state_buildings: [(&str, &str, u32, u8); 4] = [
        ("infrastructure", "Infrastructure", 2, state.selected_state_infra),
        ("industrial_complex", "Civilian Factory", 0, state.selected_state_civ),
        ("arms_factory", "Military Factory", 1, state.selected_state_mil),
        ("dockyard", "Naval Dockyard", 3, 0),
    ];

    let mut building_entries = Vec::with_capacity(state_buildings.len());
    for (id, label, frame, level) in state_buildings {
        let mut eb = GuiBindings::default();
        eb.texts.insert("level".into(), level.to_string());
        eb.frames.insert("building_picture".into(), frame);
        eb.hidden.insert("damage_bar".into());
        eb.click_ids
            .insert("building_picture".into(), format!("state_building:{id}"));
        eb.tooltips.insert(
            "building_picture".into(),
            (label.to_string(), vec![format!("Level: {level}")]),
        );
        building_entries.push(GridEntrySpec {
            template: "state_building_entry".into(),
            pos_override: None,
            bindings: eb,
        });
    }
    b.grid_items
        .insert("state_building_entries".into(), building_entries);

    // Stamp real `state_shared_slot_building_entry` tiles inside the 5×5 shared slot grid.
    const MAX_SHARED_SLOTS: usize = 25;
    let mut shared_entries = Vec::new();
    for i in 0..usize::from(state.selected_state_civ) {
        if shared_entries.len() >= MAX_SHARED_SLOTS {
            break;
        }
        shared_entries.push(make_shared_slot_entry(
            "industrial_complex",
            "Civilian Factory",
            0,
            i,
        ));
    }
    for i in 0..usize::from(state.selected_state_mil) {
        if shared_entries.len() >= MAX_SHARED_SLOTS {
            break;
        }
        shared_entries.push(make_shared_slot_entry(
            "arms_factory",
            "Military Factory",
            1,
            i,
        ));
    }
    if !shared_entries.is_empty() {
        b.grid_items
            .insert("state_shared_slot_building_entries".into(), shared_entries);
    }

    b
}

fn make_shared_slot_entry(id: &str, label: &str, frame: u32, idx: usize) -> GridEntrySpec {
    let mut eb = GuiBindings::default();
    eb.frames.insert("building_picture".into(), frame);
    eb.hidden.insert("building_status_overlay".into());
    eb.hidden.insert("remove".into());
    eb.hidden.insert("damage_bar".into());
    eb.click_ids.insert(
        "building_picture".into(),
        format!("state_shared_slot:{id}:{idx}"),
    );
    eb.tooltips.insert(
        "building_picture".into(),
        (label.to_string(), vec!["Shared building slot".into()]),
    );
    GridEntrySpec {
        template: "state_shared_slot_building_entry".into(),
        pos_override: None,
        bindings: eb,
    }
}

/// Build live [`GuiBindings`] for `countrydiplomacyview`, hiding the overlapping
/// detail panels by default and populating `countries_grid` with real
/// `diplomacy_country_list_country_entry` templates (flags, localized names, ideology).
#[allow(dead_code)]
pub fn build_diplomacy_bindings(world: &World, loc: &LocDb, player_tag: &str) -> GuiBindings {
    let mut b = GuiBindings::default();
    b.hidden.insert("country_info".into());
    b.hidden.insert("intel_ledger_container".into());

    let player_ideol = world
        .countries
        .get(player_tag)
        .map(country_ideology)
        .unwrap_or("neutrality");
    if !player_tag.is_empty() {
        b.flags.insert(
            "opinion_flag1".into(),
            (player_tag.to_string(), player_ideol.to_string()),
        );
        b.flags.insert(
            "opinion_flag2".into(),
            (player_tag.to_string(), player_ideol.to_string()),
        );
    }

    let owned_tags: HashSet<&str> = world
        .states
        .values()
        .filter_map(|s| s.owner.as_deref())
        .collect();

    let mut rows: Vec<(String, String, String, String)> = Vec::new();
    for (tag, country) in &world.countries {
        if tag == player_tag {
            continue;
        }
        if !owned_tags.is_empty() && !owned_tags.contains(tag.as_str()) {
            continue;
        }
        let ideology = country_ideology(country);
        let display_name = localized_country_name(loc, tag, ideology, &country.name);
        let ideology_label = localized_ideology(loc, ideology);
        rows.push((display_name, tag.clone(), ideology.to_string(), ideology_label));
    }
    rows.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.1.cmp(&b.1))
    });

    let entries: Vec<GridEntrySpec> = rows
        .into_iter()
        .map(|(display_name, tag, ideology, ideology_label)| {
            let mut eb = GuiBindings::default();
            eb.flags
                .insert("diplolist_country_flag".into(), (tag.clone(), ideology));
            eb.texts.insert("name".into(), display_name.clone());
            eb.texts.insert("our_opinion".into(), "0".into());
            eb.texts.insert("their_opinion".into(), "0".into());
            eb.click_ids
                .insert("Background".into(), format!("diplo_country:{tag}"));
            eb.tooltips.insert(
                "Background".into(),
                (
                    display_name,
                    vec![format!("Tag: {tag}"), format!("Ideology: {ideology_label}")],
                ),
            );
            GridEntrySpec {
                template: "diplomacy_country_list_country_entry".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect();

    b.grid_items.insert("countries_grid".into(), entries);
    b
}

#[allow(dead_code)]
fn country_ideology(country: &Country) -> &str {
    country
        .state
        .as_ref()
        .and_then(|s| s.politics.as_ref())
        .map(|p| p.ruling_party.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("neutrality")
}

#[allow(dead_code)]
fn localized_country_name(loc: &LocDb, tag: &str, ideology: &str, fallback_name: &str) -> String {
    if !ideology.is_empty() {
        let key = format!("{tag}_{ideology}");
        if let Some(s) = loc.get(&key) {
            return s.to_string();
        }
    }
    if let Some(s) = loc.get(tag) {
        return s.to_string();
    }
    if !fallback_name.is_empty() {
        return fallback_name.to_string();
    }
    tag.to_string()
}

#[allow(dead_code)]
fn localized_ideology(loc: &LocDb, ideology: &str) -> String {
    if ideology.is_empty() {
        return "Non-Aligned".to_string();
    }
    loc.get(ideology)
        .map(str::to_string)
        .unwrap_or_else(|| capitalize_first(ideology))
}

/// Normalize a `.gfx` relative texture path against `game_dir`, falling back between
/// `.tga` and `.dds` extensions when the literal path is absent on disk.
pub fn normalize_tex_path(game_dir: &Path, tex_rel: &str) -> Option<PathBuf> {
    let mut norm = String::with_capacity(tex_rel.len());
    let mut prev_slash = false;
    for ch in tex_rel.chars() {
        let c = if ch == '\\' { '/' } else { ch };
        if c == '/' {
            if !prev_slash && !norm.is_empty() {
                norm.push('/');
            }
            prev_slash = true;
        } else {
            norm.push(c);
            prev_slash = false;
        }
    }
    if norm.is_empty() {
        return None;
    }

    let direct = game_dir.join(&norm);
    if direct.is_file() {
        return Some(direct);
    }

    let lower = norm.to_ascii_lowercase();
    let alt_rel = if lower.ends_with(".tga") {
        Some(format!("{}.dds", &norm[..norm.len() - 4]))
    } else if lower.ends_with(".dds") {
        Some(format!("{}.tga", &norm[..norm.len() - 4]))
    } else {
        None
    }?;

    let alt = game_dir.join(alt_rel);
    if alt.is_file() {
        Some(alt)
    } else {
        None
    }
}

/// Decode a `.dds` or `.tga` image file on disk into an RGBA8 buffer.
pub fn decode_image_file(path: &Path) -> Option<Rgba> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let bytes = std::fs::read(path).ok()?;
    match ext.as_str() {
        "dds" => cw_ui::dds::dds_rgba(&bytes).ok(),
        "tga" => cw_ui::tga_rgba(&bytes).ok(),
        _ => None,
    }
}

/// Composite a country flag texture with its optional mask and frame overlay.
pub fn build_flag_rgba(
    game_dir: &Path,
    overlay_rel: &str,
    mask_rel: &str,
    tag: &str,
    ideology: &str,
) -> Option<Rgba> {
    let overlay_path = normalize_tex_path(game_dir, overlay_rel)?;
    let overlay = decode_image_file(&overlay_path)?;
    let ow = overlay.width;
    let oh = overlay.height;
    if ow == 0 || oh == 0 {
        return None;
    }

    let mask = if !mask_rel.is_empty() {
        normalize_tex_path(game_dir, mask_rel).and_then(|p| decode_image_file(&p))
    } else {
        None
    };

    let subdir = if ow >= 60 {
        ""
    } else if ow >= 25 {
        "medium/"
    } else {
        "small/"
    };

    let mut candidates: Vec<String> = Vec::with_capacity(6);
    if !tag.is_empty() && !ideology.is_empty() {
        candidates.push(format!("gfx/flags/{subdir}{tag}_{ideology}.tga"));
    }
    if !tag.is_empty() {
        candidates.push(format!("gfx/flags/{subdir}{tag}.tga"));
    }
    if !subdir.is_empty() {
        if !tag.is_empty() && !ideology.is_empty() {
            candidates.push(format!("gfx/flags/{tag}_{ideology}.tga"));
        }
        if !tag.is_empty() {
            candidates.push(format!("gfx/flags/{tag}.tga"));
        }
    }
    candidates.push(format!("gfx/flags/{subdir}REB.tga"));
    if !subdir.is_empty() {
        candidates.push("gfx/flags/REB.tga".to_string());
    }

    let flag = candidates
        .iter()
        .find_map(|rel| normalize_tex_path(game_dir, rel).and_then(|p| decode_image_file(&p)))?;
    if flag.width == 0 || flag.height == 0 {
        return None;
    }

    let mut data = vec![0u8; (ow as usize) * (oh as usize) * 4];
    for y in 0..oh {
        let v = (y as f32 + 0.5) / oh as f32;
        for x in 0..ow {
            let u = (x as f32 + 0.5) / ow as f32;
            let fl = sample_bilinear(&flag, u, v);
            let mask_a = match &mask {
                Some(m) if m.width > 0 && m.height > 0 => {
                    if m.width == ow && m.height == oh {
                        let mi = ((y * ow + x) as usize) * 4;
                        m.data[mi + 3] as f32 / 255.0
                    } else {
                        sample_bilinear(m, u, v)[3]
                    }
                }
                _ => 1.0,
            };

            let dst_a = fl[3] * mask_a;
            let oi = ((y * ow + x) as usize) * 4;
            let ov_r = overlay.data[oi] as f32 / 255.0;
            let ov_g = overlay.data[oi + 1] as f32 / 255.0;
            let ov_b = overlay.data[oi + 2] as f32 / 255.0;
            let ov_a = overlay.data[oi + 3] as f32 / 255.0;

            // Standard Porter-Duff source-over: overlay over masked flag.
            let inv_ov = 1.0 - ov_a;
            let out_a = ov_a + dst_a * inv_ov;
            let (out_r, out_g, out_b) = if out_a > 1e-6 {
                (
                    (ov_r * ov_a + fl[0] * dst_a * inv_ov) / out_a,
                    (ov_g * ov_a + fl[1] * dst_a * inv_ov) / out_a,
                    (ov_b * ov_a + fl[2] * dst_a * inv_ov) / out_a,
                )
            } else {
                (0.0, 0.0, 0.0)
            };

            data[oi] = to_u8(out_r);
            data[oi + 1] = to_u8(out_g);
            data[oi + 2] = to_u8(out_b);
            data[oi + 3] = to_u8(out_a);
        }
    }

    Some(Rgba {
        width: ow,
        height: oh,
        data,
    })
}

/// Composite a `maskedSpriteType` / `maskingTextureType`: multiply the base
/// image's alpha by the mask's **alpha** channel. The mask is sampled at the
/// base image's resolution (bilinear).
///
/// This is the engine's own rule, verbatim from the shipped
/// `gfx/FX/buttonstate.shader` (the generic UI sprite shader), in every
/// pixel-shader variant:
/// `float4 MaskColor = tex2D( MaskingTexture, v.vTexCoord );`
/// `OutColor.a *= MaskColor.a;`
/// `gfx/FX/maskedflag.shader` does the same (`OutColor.a = MaskColor.a`).
/// Luminance is never consulted, so an opaque mask leaves the sprite fully
/// opaque regardless of its RGB.
pub fn apply_mask(base: &Rgba, mask: Option<&Rgba>) -> Rgba {
    let Some(m) = mask else {
        return base.clone();
    };
    if m.width == 0 || m.height == 0 {
        return base.clone();
    }
    let mut data = Vec::with_capacity(base.data.len());
    for y in 0..base.height {
        let v = (y as f32 + 0.5) / base.height as f32;
        for x in 0..base.width {
            let u = (x as f32 + 0.5) / base.width as f32;
            let i = ((y * base.width + x) as usize) * 4;
            let sample = if m.width == base.width && m.height == base.height {
                let mi = i;
                [
                    m.data[mi] as f32 / 255.0,
                    m.data[mi + 1] as f32 / 255.0,
                    m.data[mi + 2] as f32 / 255.0,
                    m.data[mi + 3] as f32 / 255.0,
                ]
            } else {
                sample_bilinear(m, u, v)
            };
            let factor = sample[3].clamp(0.0, 1.0);
            data.push(base.data[i]);
            data.push(base.data[i + 1]);
            data.push(base.data[i + 2]);
            data.push(to_u8((base.data[i + 3] as f32 / 255.0) * factor));
        }
    }
    Rgba {
        width: base.width,
        height: base.height,
        data,
    }
}

/// Rasterize an antialiased ideology popularity pie chart into a `(2r × 2r)` RGBA8 image.
pub fn build_pie_chart_rgba(radius: u32, popularities: &[(String, f32)]) -> Rgba {
    let r = radius.max(4);
    let size = r * 2;
    let rf = r as f32;

    let mut total = 0.0f32;
    for (_, v) in popularities {
        if v.is_finite() && *v > 0.0 {
            total += *v;
        }
    }

    let mut wedges: Vec<(f32, [u8; 3])> = Vec::new();
    if total > 0.0 {
        let mut accum = 0.0f32;
        for (ideology, v) in popularities {
            if v.is_finite() && *v > 0.0 {
                accum += *v / total;
                wedges.push((accum, ideology_color(ideology)));
            }
        }
        if let Some(last) = wedges.last_mut() {
            last.0 = 1.0;
        }
    } else {
        wedges.push((1.0, [135, 135, 135]));
    }

    let mut data = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let dy = y as f32 + 0.5 - rf;
        for x in 0..size {
            let dx = x as f32 + 0.5 - rf;
            let dist = dx.hypot(dy);
            let alpha = ((rf - dist).clamp(0.0, 1.0) * 255.0) as u8;
            if alpha == 0 {
                continue;
            }
            let mut angle = dx.atan2(-dy);
            if angle < 0.0 {
                angle += TAU;
            }
            let frac = angle / TAU;
            let color = wedges
                .iter()
                .find(|(end, _)| frac <= *end)
                .map(|(_, c)| *c)
                .unwrap_or_else(|| wedges.last().unwrap().1);

            let idx = ((y * size + x) as usize) * 4;
            data[idx] = color[0];
            data[idx + 1] = color[1];
            data[idx + 2] = color[2];
            data[idx + 3] = alpha;
        }
    }

    Rgba {
        width: size,
        height: size,
        data,
    }
}

fn ideology_color(ideology: &str) -> [u8; 3] {
    match ideology {
        "democratic" => [50, 100, 220],
        "fascism" => [185, 110, 40],
        "communism" => [200, 45, 45],
        "neutrality" => [135, 135, 135],
        _ => [110, 110, 110],
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn sample_bilinear(img: &Rgba, u: f32, v: f32) -> [f32; 4] {
    let w = img.width as f32;
    let h = img.height as f32;
    let fx = (u * w - 0.5).clamp(0.0, (w - 1.0).max(0.0));
    let fy = (v * h - 0.5).clamp(0.0, (h - 1.0).max(0.0));

    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(img.width - 1);
    let y1 = (y0 + 1).min(img.height - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let p00 = pixel_f32(img, x0, y0);
    let p10 = pixel_f32(img, x1, y0);
    let p01 = pixel_f32(img, x0, y1);
    let p11 = pixel_f32(img, x1, y1);

    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * tx;
        let bot = p01[c] + (p11[c] - p01[c]) * tx;
        out[c] = top + (bot - top) * ty;
    }
    out
}

#[inline]
fn pixel_f32(img: &Rgba, x: u32, y: u32) -> [f32; 4] {
    let i = ((y * img.width + x) as usize) * 4;
    [
        img.data[i] as f32 / 255.0,
        img.data[i + 1] as f32 / 255.0,
        img.data[i + 2] as f32 / 255.0,
        img.data[i + 3] as f32 / 255.0,
    ]
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_manpower() {
        assert_eq!(format_manpower(0), "0");
        assert_eq!(format_manpower(999), "999");
        assert_eq!(format_manpower(1_000), "1.0K");
        assert_eq!(format_manpower(45_670), "45.7K");
        assert_eq!(format_manpower(100_000), "100K");
        assert_eq!(format_manpower(254_999), "254K");
        assert_eq!(format_manpower(1_000_000), "1.00M");
        assert_eq!(format_manpower(2_345_678), "2.35M");
    }

    #[test]
    fn test_is_widget_hidden() {
        let mut st = UiViewState::default();
        st.paused = true;
        st.music_open = false;
        st.map_mode = 1;
        st.army_tab = 2;

        // topbar
        assert!(is_widget_hidden("topbar", "reopen_ingame_lobby", &st));
        assert!(is_widget_hidden("topbar", "ongoing_contract_amount", &st));
        assert!(is_widget_hidden("topbar", "pause_button_date", &st));
        assert!(!is_widget_hidden("topbar", "pause_button_date_paused", &st));
        assert!(is_widget_hidden("topbar", "toggle_music_commands_win", &st));
        st.paused = false;
        st.music_open = true;
        assert!(!is_widget_hidden("topbar", "pause_button_date", &st));
        assert!(is_widget_hidden("topbar", "pause_button_date_paused", &st));
        assert!(!is_widget_hidden("topbar", "toggle_music_commands_win", &st));

        // countrypoliticsview
        assert!(is_widget_hidden("countrypoliticsview", "tutorial_glow", &st));
        assert!(!is_widget_hidden("countrypoliticsview", "no_faction", &st));
        assert!(is_widget_hidden("countrypoliticsview", "in_faction", &st));
        assert!(is_widget_hidden("countrypoliticsview", "autonomy_progress_view", &st));
        st.faction_name = Some("Axis".into());
        st.overlord = Some("GER".into());
        assert!(is_widget_hidden("countrypoliticsview", "no_faction", &st));
        assert!(!is_widget_hidden("countrypoliticsview", "in_faction", &st));
        assert!(!is_widget_hidden("countrypoliticsview", "autonomy_progress_view", &st));

        // countryarmyview
        assert!(is_widget_hidden("countryarmyview", "army_header", &st));
        assert!(is_widget_hidden("countryarmyview", "navy_header", &st));
        assert!(!is_widget_hidden("countryarmyview", "air_header", &st));

        // MapmodesInterface_Ingame
        assert!(is_widget_hidden("MapmodesInterface_Ingame", "mapmode_button_4", &st));
        assert!(is_widget_hidden("MapmodesInterface_Ingame", "mapmode_button_1_s", &st));
        assert!(!is_widget_hidden("MapmodesInterface_Ingame", "mapmode_button_2_s", &st));
        assert!(is_widget_hidden("MapmodesInterface_Ingame", "mapmode_button_3_s", &st));
        assert!(is_widget_hidden("MapmodesInterface_Ingame", "mapmode_button_9_s", &st));
        assert!(is_widget_hidden("MapmodesInterface_Ingame", "anything_s_bg", &st));

        // unknown window
        assert!(!is_widget_hidden("other_window", "anything", &st));
    }

    #[test]
    fn test_text_override() {
        let mut loc = LocDb::default();
        loc.entries.insert("fascism".into(), "Fascist".into());

        let st = UiViewState {
            ruling_ideology: "fascism".into(),
            leader_name: "Test Leader".into(),
            elections_text: "No elections".into(),
            faction_name: Some("Allies".into()),
            political_power: 123.4,
            stability: 78.6,
            war_support: 55.2,
            manpower: 1_500_000,
            civ_factories: 20,
            mil_factories: 15,
            dockyards: 5,
            fuel_ratio: 0.75,
            convoys: 120,
            command_power: 42.1,
            world_tension: 12.8,
            date_text: "1936.01.01".into(),
            selected_state_name: "Brandenburg".into(),
            selected_state_owner: "Germany".into(),
            selected_state_manpower: 420_000,
            selected_state_vp: 50,
            selected_state_infra: 8,
            selected_state_civ: 6,
            selected_state_mil: 4,
            ..Default::default()
        };

        assert_eq!(text_override("topbar", "pol_power", &st, &loc).as_deref(), Some("123"));
        assert_eq!(text_override("topbar", "stability", &st, &loc).as_deref(), Some("79%"));
        assert_eq!(text_override("topbar", "war_support", &st, &loc).as_deref(), Some("55%"));
        assert_eq!(text_override("topbar", "manpower", &st, &loc).as_deref(), Some("1.50M"));
        assert_eq!(
            text_override("topbar", "industrial_capacity", &st, &loc).as_deref(),
            Some("20/15/5")
        );
        assert_eq!(text_override("topbar", "fuel_value", &st, &loc).as_deref(), Some("75%"));
        assert_eq!(text_override("topbar", "supply_value", &st, &loc).as_deref(), Some("100%"));
        assert_eq!(text_override("topbar", "convoys_count", &st, &loc).as_deref(), Some("120"));
        assert_eq!(
            text_override("topbar", "command_power_value", &st, &loc).as_deref(),
            Some("42")
        );
        assert_eq!(text_override("topbar", "experience_value", &st, &loc).as_deref(), Some("0"));
        assert_eq!(text_override("topbar", "DateText", &st, &loc).as_deref(), Some("1936.01.01"));
        assert_eq!(text_override("topbar", "threat_value", &st, &loc).as_deref(), Some("13%"));

        assert_eq!(
            text_override("countrypoliticsview", "ideology", &st, &loc).as_deref(),
            Some("Fascist")
        );
        assert_eq!(
            text_override("countrypoliticsview", "leader_name", &st, &loc).as_deref(),
            Some("Test Leader")
        );
        assert_eq!(
            text_override("countrypoliticsview", "elections", &st, &loc).as_deref(),
            Some("No elections")
        );
        assert_eq!(
            text_override("countrypoliticsview", "faction_name", &st, &loc).as_deref(),
            Some("Allies")
        );

        let fallback_st = UiViewState {
            ruling_ideology: "democratic".into(),
            ..Default::default()
        };
        assert_eq!(
            text_override("countrypoliticsview", "ideology", &fallback_st, &loc).as_deref(),
            Some("Democratic")
        );
        assert_eq!(text_override("topbar", "DateText", &fallback_st, &loc), None);

        assert_eq!(
            text_override("countrystateview", "state_name", &st, &loc).as_deref(),
            Some("Brandenburg")
        );
        assert_eq!(
            text_override("countrystateview", "owner", &st, &loc).as_deref(),
            Some("Germany")
        );
        assert_eq!(
            text_override("countrystateview", "manpower", &st, &loc).as_deref(),
            Some("420K")
        );
        assert_eq!(
            text_override("countrystateview", "victory_points", &st, &loc).as_deref(),
            Some("50")
        );
        assert_eq!(
            text_override("countrystateview", "shared_slot_count", &st, &loc).as_deref(),
            Some("10/8")
        );
    }

    #[test]
    fn test_frame_override() {
        let mut st = UiViewState {
            speed: 3,
            paused: false,
            ruling_ideology: "communism".into(),
            ..Default::default()
        };
        assert_eq!(frame_override("topbar", "button_speedstep1", &st), Some(1));
        assert_eq!(frame_override("topbar", "button_speedstep3", &st), Some(1));
        assert_eq!(frame_override("topbar", "button_speedstep4", &st), Some(0));
        assert_eq!(frame_override("topbar", "button_speedstep6", &st), None);

        st.paused = true;
        assert_eq!(frame_override("topbar", "button_speedstep2", &st), Some(2));
        assert_eq!(frame_override("topbar", "button_speedstep5", &st), Some(0));

        assert_eq!(frame_override("countrypoliticsview", "pol_faction_icon", &st), Some(1));
        st.ruling_ideology = "democratic".into();
        assert_eq!(frame_override("countrypoliticsview", "pol_faction_icon", &st), Some(0));
        st.ruling_ideology = "fascism".into();
        assert_eq!(frame_override("countrypoliticsview", "pol_faction_icon", &st), Some(2));
        st.ruling_ideology = "neutrality".into();
        assert_eq!(frame_override("countrypoliticsview", "pol_faction_icon", &st), Some(3));
        st.ruling_ideology = "other".into();
        assert_eq!(frame_override("countrypoliticsview", "pol_faction_icon", &st), Some(3));
    }

    #[test]
    fn test_build_pie_chart_rgba() {
        // Radius clamps to >= 4.
        let small = build_pie_chart_rgba(2, &[]);
        assert_eq!(small.width, 8);
        assert_eq!(small.height, 8);
        assert_eq!(small.data.len(), 8 * 8 * 4);
        // Center pixel should be opaque neutrality grey.
        let center = ((4 * 8 + 4) as usize) * 4;
        assert_eq!(&small.data[center..center + 4], &[135, 135, 135, 255]);
        // Corner pixel should be fully transparent.
        assert_eq!(small.data[3], 0);

        // Two equal halves: right half democratic, left half communism.
        let half = build_pie_chart_rgba(
            16,
            &[("democratic".into(), 50.0), ("communism".into(), 50.0)],
        );
        assert_eq!(half.width, 32);
        assert_eq!(half.height, 32);
        // Right side (3 o'clock: x=24, y=16) -> democratic
        let right = ((16 * 32 + 24) as usize) * 4;
        assert_eq!(&half.data[right..right + 4], &[50, 100, 220, 255]);
        // Left side (9 o'clock: x=8, y=16) -> communism
        let left = ((16 * 32 + 8) as usize) * 4;
        assert_eq!(&half.data[left..left + 4], &[200, 45, 45, 255]);
    }

    #[test]
    fn apply_mask_uses_mask_alpha_only() {
        let base = Rgba {
            width: 2,
            height: 1,
            data: vec![255, 0, 0, 255, 0, 255, 0, 200],
        };
        // Alpha mask: second pixel fully transparent.
        let alpha_mask = Rgba {
            width: 2,
            height: 1,
            data: vec![255, 255, 255, 255, 255, 255, 255, 0],
        };
        let out = apply_mask(&base, Some(&alpha_mask));
        assert_eq!(out.data[3], 255);
        assert_eq!(out.data[7], 0);

        // Opaque black mask -> alpha is 1, so nothing is cut out
        // (buttonstate.shader only reads MaskColor.a).
        let opaque_black_mask = Rgba {
            width: 2,
            height: 1,
            data: vec![0, 0, 0, 255, 0, 0, 0, 255],
        };
        let out = apply_mask(&base, Some(&opaque_black_mask));
        assert_eq!(out.data[3], 255);
        assert_eq!(out.data[7], 200);

        // Half-transparent mask -> base alpha is multiplied.
        let half_mask = Rgba {
            width: 2,
            height: 1,
            data: vec![0, 0, 0, 128, 0, 0, 0, 64],
        };
        let out = apply_mask(&base, Some(&half_mask));
        assert_eq!(out.data[3], 128);
        assert_eq!(out.data[7], 50);

        // No mask is a straight copy.
        let out = apply_mask(&base, None);
        assert_eq!(out.data, base.data);
    }

    #[test]
    fn test_normalize_tex_path() {
        let base = std::env::temp_dir().join(format!("cw_ui_bind_test_{}", std::process::id()));
        let sub = base.join("gfx/interface");
        std::fs::create_dir_all(&sub).unwrap();
        let dds_file = sub.join("topbar.dds");
        let tga_file = sub.join("flag.tga");
        std::fs::write(&dds_file, b"dummy").unwrap();
        std::fs::write(&tga_file, b"dummy").unwrap();

        // Direct path with backslashes, double slashes, leading slash
        assert_eq!(
            normalize_tex_path(&base, r"\\gfx\\interface//topbar.dds"),
            Some(dds_file.clone())
        );
        // Extension fallback .tga -> .dds
        assert_eq!(
            normalize_tex_path(&base, "gfx/interface/topbar.TGA"),
            Some(dds_file.clone())
        );
        // Extension fallback .dds -> .tga
        assert_eq!(
            normalize_tex_path(&base, "/gfx/interface/flag.DDS"),
            Some(tga_file.clone())
        );
        // Missing file and empty path
        assert_eq!(normalize_tex_path(&base, "gfx/interface/missing.dds"), None);
        assert_eq!(normalize_tex_path(&base, "///"), None);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_army_view_headers_and_units_toggle() {
        let mut st = UiViewState::default();

        // Tab 0: Army
        st.army_tab = 0;
        assert!(!is_widget_hidden("countryarmyview", "army_header", &st));
        assert!(!is_widget_hidden("countryarmyview", "army_units", &st));
        assert!(is_widget_hidden("countryarmyview", "navy_header", &st));
        assert!(is_widget_hidden("countryarmyview", "navy_units", &st));
        assert!(is_widget_hidden("countryarmyview", "air_header", &st));
        assert!(is_widget_hidden("countryarmyview", "air_units", &st));
        assert_eq!(frame_override("countryarmyview", "army_overview_top", &st), Some(0));

        // Tab 1: Navy
        st.army_tab = 1;
        assert!(is_widget_hidden("countryarmyview", "army_header", &st));
        assert!(is_widget_hidden("countryarmyview", "army_units", &st));
        assert!(!is_widget_hidden("countryarmyview", "navy_header", &st));
        assert!(!is_widget_hidden("countryarmyview", "navy_units", &st));
        assert!(is_widget_hidden("countryarmyview", "air_header", &st));
        assert!(is_widget_hidden("countryarmyview", "air_units", &st));
        assert_eq!(frame_override("countryarmyview", "army_overview_top", &st), Some(1));

        // Tab 2: Air
        st.army_tab = 2;
        assert!(is_widget_hidden("countryarmyview", "army_header", &st));
        assert!(is_widget_hidden("countryarmyview", "army_units", &st));
        assert!(is_widget_hidden("countryarmyview", "navy_header", &st));
        assert!(is_widget_hidden("countryarmyview", "navy_units", &st));
        assert!(!is_widget_hidden("countryarmyview", "air_header", &st));
        assert!(!is_widget_hidden("countryarmyview", "air_units", &st));
        assert_eq!(frame_override("countryarmyview", "army_overview_top", &st), Some(2));
    }

    #[test]
    fn test_mapmodes_no_overlap_and_frames() {
        let mut st = UiViewState::default();
        for mode in 0..3 {
            st.map_mode = mode;
            for btn in 0..3 {
                let desel = format!("mapmode_button_{}", btn + 1);
                let sel = format!("mapmode_button_{}_s", btn + 1);
                // Selected and deselected variants are strictly mutually exclusive.
                assert_ne!(
                    is_widget_hidden("MapmodesInterface_Ingame", &desel, &st),
                    is_widget_hidden("MapmodesInterface_Ingame", &sel, &st),
                );
                assert_eq!(
                    is_widget_hidden("MapmodesInterface_Ingame", &sel, &st),
                    btn != mode
                );
                assert_eq!(frame_override("MapmodesInterface_Ingame", &desel, &st), Some(btn));
                assert_eq!(frame_override("MapmodesInterface_Ingame", &sel, &st), Some(btn));
            }
        }
        for w in [
            "4_button_mapmode",
            "mapmode_button_4",
            "mapmode_button_4_bg",
            "mapmode_button_4_s",
            "mapmode_button_4_s_bg",
            "mapmode_button_12",
            "mapmode_button_5_s",
            "mapmode_button_5_s_bg",
            "tutorial_highlight_default_mapmode",
            "logistics_tutorial_glow_1",
            "logistics_tutorial_glow_2",
            "logistics_tutorial_glow",
            "mapmode_day_night_toggle_bg",
            "mapmode_player_counters_toggle_bg",
            "mapmode_button_counters_color_mode_bg",
            "mapmode_button_allied_plans_bg",
            "mapmode_button_fog_bg",
            "mapmode_button_radar_bg",
            "new_message",
            "new_friend",
        ] {
            assert!(
                is_widget_hidden("MapmodesInterface_Ingame", w, &st),
                "expected MapmodesInterface_Ingame/{w} hidden"
            );
        }
    }

    #[test]
    fn test_toolbar_windows_default_visibility() {
        let st = UiViewState::default();

        // topbar alert badges, glows, faction_icon when factionless
        assert!(is_widget_hidden("topbar", "faction_icon", &st));
        assert!(is_widget_hidden("topbar", "decisionview_amount_timeout_bg", &st));
        assert!(is_widget_hidden("topbar", "intelview_ops_available_items", &st));
        assert!(is_widget_hidden("topbar", "prototype_rewards_aquired", &st));
        assert!(is_widget_hidden("topbar", "non_delivering_contracts", &st));
        assert!(is_widget_hidden("topbar", "delivering_contracts", &st));

        // countrydiplomacyview
        assert!(is_widget_hidden("countrydiplomacyview", "country_info", &st));
        assert!(is_widget_hidden("countrydiplomacyview", "intel_ledger_container", &st));
        assert!(!is_widget_hidden("countrydiplomacyview", "country_list", &st));

        // countryfactionview
        assert!(!is_widget_hidden("countryfactionview", "goals_section", &st));
        for w in [
            "rules_section",
            "research_section",
            "army_section",
            "intelligence_section",
            "tab_section_view_full_overlay_container",
            "opacity_window",
        ] {
            assert!(is_widget_hidden("countryfactionview", w, &st));
        }

        // countryintelligenceagencyview
        for w in ["agency_crypto", "name_logo", "no_operations_container"] {
            assert!(is_widget_hidden("countryintelligenceagencyview", w, &st));
        }
        assert!(!is_widget_hidden("countryintelligenceagencyview", "before_creation_panel", &st));
        assert!(!is_widget_hidden("countryintelligenceagencyview", "agency_operations", &st));

        // countrylogisticsview
        assert!(is_widget_hidden("countrylogisticsview", "viewing_flag", &st));
        assert!(is_widget_hidden("countrylogisticsview", "viewing_flag_border", &st));

        // countryofficercorpview
        assert!(is_widget_hidden("countryofficercorpview", "prefered_tactics", &st));

        // countrystateview
        assert!(is_widget_hidden("countrystateview", "resistance_container", &st));
        assert!(is_widget_hidden("countrystateview", "custom_icon_container", &st));

        // countryconstructionsview
        assert!(is_widget_hidden("countryconstructionsview", "tutorial_glow", &st));
        assert!(is_widget_hidden("countryconstructionsview", "temp", &st));

        // countryproductionlineview
        for w in [
            "infantry_button_glow",
            "tank_button_glow",
            "aircraft_button_glow",
            "naval_button_glow",
            "naval_repair_button_glow",
            "tutorial_glow",
            "tutorial_glow_2",
        ] {
            assert!(is_widget_hidden("countryproductionlineview", w, &st));
        }

        // countrytechnologyview
        assert!(is_widget_hidden("countrytechnologyview", "facilities", &st));
        assert!(is_widget_hidden("countrytechnologyview", "highlight_infantry_1", &st));
        assert!(!is_widget_hidden("countrytechnologyview", "research_slots", &st));
    }

    #[test]
    fn test_build_state_view_bindings() {
        let st = UiViewState {
            selected_state_name: "Brandenburg".into(),
            selected_state_owner: "German Reich".into(),
            selected_state_manpower: 4_250_000,
            selected_state_vp: 50,
            selected_state_infra: 5,
            selected_state_civ: 4,
            selected_state_mil: 3,
            ..Default::default()
        };

        let b = build_state_view_bindings(&st);
        assert!(b.hidden.contains("resistance_container"));
        assert!(b.hidden.contains("custom_icon_container"));
        assert_eq!(b.texts.get("state_name").map(String::as_str), Some("Brandenburg"));
        assert_eq!(b.texts.get("owner").map(String::as_str), Some("German Reich"));
        assert_eq!(b.texts.get("manpower").map(String::as_str), Some("4.25M"));
        assert_eq!(b.texts.get("victory_points").map(String::as_str), Some("50"));
        assert_eq!(b.texts.get("shared_slot_count").map(String::as_str), Some("7/5"));

        let buildings = b
            .grid_items
            .get("state_building_entries")
            .expect("state_building_entries");
        assert_eq!(buildings.len(), 4);
        assert!(buildings.iter().all(|e| e.template == "state_building_entry"));
        assert_eq!(buildings[0].bindings.frames.get("building_picture"), Some(&2)); // infra
        assert_eq!(buildings[0].bindings.texts.get("level").map(String::as_str), Some("5"));
        assert_eq!(buildings[1].bindings.frames.get("building_picture"), Some(&0)); // civ
        assert_eq!(buildings[1].bindings.texts.get("level").map(String::as_str), Some("4"));
        assert_eq!(buildings[2].bindings.frames.get("building_picture"), Some(&1)); // mil
        assert_eq!(buildings[2].bindings.texts.get("level").map(String::as_str), Some("3"));
        assert_eq!(buildings[3].bindings.frames.get("building_picture"), Some(&3)); // dockyard
        assert_eq!(buildings[3].bindings.texts.get("level").map(String::as_str), Some("0"));
        assert!(buildings.iter().all(|e| e.bindings.hidden.contains("damage_bar")));

        let shared = b
            .grid_items
            .get("state_shared_slot_building_entries")
            .expect("state_shared_slot_building_entries");
        assert_eq!(shared.len(), 7);
        assert!(shared
            .iter()
            .all(|e| e.template == "state_shared_slot_building_entry"));
        assert_eq!(
            shared
                .iter()
                .filter(|e| e.bindings.frames.get("building_picture") == Some(&0))
                .count(),
            4
        );
        assert_eq!(
            shared
                .iter()
                .filter(|e| e.bindings.frames.get("building_picture") == Some(&1))
                .count(),
            3
        );
    }

    #[test]
    fn test_build_diplomacy_bindings() {
        use cw_world::{CountryState, PoliticsState, State};

        let mut world = World::default();
        let make_country = |tag: &str, name: &str, party: &str| Country {
            tag: tag.into(),
            name: name.into(),
            state: Some(CountryState {
                politics: Some(PoliticsState {
                    ruling_party: party.into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        world.countries.insert("GER".into(), make_country("GER", "Germany", "fascism"));
        world.countries.insert("ENG".into(), make_country("ENG", "United Kingdom", "democratic"));
        world.countries.insert("SOV".into(), make_country("SOV", "Soviet Union", "communism"));
        world.countries.insert("SCO".into(), make_country("SCO", "Scotland", "democratic"));

        // Only GER, ENG, SOV own states on the map (SCO is an unowned releasable).
        world.states.insert(64, State { id: 64, owner: Some("GER".into()), ..Default::default() });
        world.states.insert(126, State { id: 126, owner: Some("ENG".into()), ..Default::default() });
        world.states.insert(219, State { id: 219, owner: Some("SOV".into()), ..Default::default() });

        let mut loc = LocDb::default();
        loc.entries.insert("ENG_democratic".into(), "United Kingdom".into());
        loc.entries.insert("SOV_communism".into(), "Soviet Union".into());
        loc.entries.insert("democratic".into(), "Democratic".into());
        loc.entries.insert("communism".into(), "Communist".into());

        let b = build_diplomacy_bindings(&world, &loc, "GER");
        assert!(b.hidden.contains("country_info"));
        assert!(b.hidden.contains("intel_ledger_container"));
        assert_eq!(
            b.flags.get("opinion_flag1"),
            Some(&("GER".to_string(), "fascism".to_string()))
        );

        let entries = b.grid_items.get("countries_grid").expect("countries_grid");
        // Excludes player (GER) and unowned releasable (SCO); sorted alphabetically: SOV, ENG.
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].template, "diplomacy_country_list_country_entry");
        assert_eq!(entries[0].bindings.texts.get("name").map(String::as_str), Some("Soviet Union"));
        assert_eq!(
            entries[0].bindings.flags.get("diplolist_country_flag"),
            Some(&("SOV".to_string(), "communism".to_string()))
        );
        assert_eq!(entries[0].bindings.texts.get("our_opinion").map(String::as_str), Some("0"));
        assert_eq!(
            entries[0].bindings.click_ids.get("Background").map(String::as_str),
            Some("diplo_country:SOV")
        );

        assert_eq!(entries[1].bindings.texts.get("name").map(String::as_str), Some("United Kingdom"));
        assert_eq!(
            entries[1].bindings.flags.get("diplolist_country_flag"),
            Some(&("ENG".to_string(), "democratic".to_string()))
        );
    }

    #[test]
    fn ui_loc_context_expands_commands_and_vars() {
        let mut loc = LocDb::default();
        loc.entries.insert(
            "hello".into(),
            "Welcome to [Root.GetName], $DATE$!".into(),
        );
        let st = UiViewState {
            country_name: "German Reich".into(),
            player_tag: "GER".into(),
            date_text: "1936.03.14".into(),
            leader_name: "Adolf Hitler".into(),
            ruling_ideology: "fascism".into(),
            manpower: 1_500_000,
            ..Default::default()
        };
        let ctx = UiLocContext::new(&st);
        assert_eq!(
            loc.format("HELLO", &ctx),
            "Welcome to German Reich, 1936.03.14!"
        );
        assert_eq!(loc.expand_text("[Root.GetLeader] / [GetYear] / [GetMonth] / [GetDay]", &ctx),
            "Adolf Hitler / 1936 / 03 / 14");
        assert_eq!(loc.expand_text("[Root.GetRulingIdeology] $MANPOWER$ $STABILITY$", &ctx),
            "fascism 1.50M 0%");
        // Unknown commands are preserved verbatim.
        assert_eq!(loc.expand_text("[Root.GetCapitalName]", &ctx), "[Root.GetCapitalName]");
        assert_eq!(expand_loc("plain", &loc, &st), "plain");
    }
}
