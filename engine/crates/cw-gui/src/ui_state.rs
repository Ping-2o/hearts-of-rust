//! UI state assembly, startup debug flags, and button/keyboard action routing.

use crate::mapview::MapView;
use crate::screens::UiViewState;
use winit::keyboard::KeyCode;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Startup debug/override flags parsed once from `CWGUI_*` environment variables.
#[derive(Clone, Debug, Default)]
pub struct DebugFlags {
    pub shot: Option<String>,
    pub window: Option<String>,
    pub mode: Option<u32>,
    pub hour: Option<i64>,
    pub no_water: bool,
    pub no_screen: bool,
    pub ui_only: bool,
    pub dump: bool,
    pub lobby: bool,
}

impl DebugFlags {
    pub fn from_env() -> Self {
        Self {
            shot: std::env::var("CWGUI_SHOT").ok().filter(|s| !s.is_empty()),
            window: std::env::var("CWGUI_WINDOW").ok().filter(|s| !s.is_empty()),
            mode: std::env::var("CWGUI_MODE").ok().and_then(|s| s.parse().ok()),
            hour: std::env::var("CWGUI_HOUR").ok().and_then(|s| s.parse().ok()),
            no_water: env_flag("CWGUI_NOWATER"),
            no_screen: env_flag("CWGUI_NOSCREEN"),
            ui_only: env_flag("CWGUI_UIONLY"),
            dump: env_flag("CWGUI_DUMP"),
            lobby: env_flag("CWGUI_LOBBY"),
        }
    }
}

fn env_flag(key: &str) -> bool {
    match std::env::var(key) {
        Ok(v) => !matches!(v.as_str(), "" | "0" | "false" | "FALSE"),
        Err(_) => false,
    }
}

/// High-level UI action produced by widget clicks or keyboard shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    TogglePanel(&'static str),
    ToggleArmyTab(u8),
    ToggleModal(&'static str),
    OpenSaveMenu,
    OpenLoadMenu,
    OpenLobby,
    ToggleMusic,
    MusicTogglePlay,
    MusicNextTrack,
    TogglePause,
    SpeedDelta(i8),
    SetSpeed(u8),
    SetMapMode(u32),
    CloseTop,
    Quit,
    None,
}

/// Route a clicked `.gui` button name to a [`UiAction`].
pub fn route_button_click(name: &str) -> UiAction {
    match name {
        "player_flag" => UiAction::TogglePanel("countrypoliticsview"),
        "faction_button" => UiAction::TogglePanel("countryfactionview"),
        "decisionview_button" => UiAction::TogglePanel("countrydecisionview"),
        "intel_agency_button" => UiAction::TogglePanel("countryintelligenceagencyview"),
        "technology_button" => UiAction::TogglePanel("countrytechnologyview"),
        "diplomacy_button" => UiAction::TogglePanel("countrydiplomacyview"),
        "trade_button" => UiAction::TogglePanel("countrytradeview"),
        "construction_button" => UiAction::TogglePanel("countryconstructionsview"),
        "production_button" => UiAction::TogglePanel("countryproductionlineview"),
        "deployment_button" => UiAction::TogglePanel("countrydeploymentview"),
        "logistics_button" => UiAction::TogglePanel("countrylogisticsview"),
        "officer_corp_button" => UiAction::TogglePanel("countryofficercorpview"),
        "army_button" => UiAction::ToggleArmyTab(0),
        "navy_button" => UiAction::ToggleArmyTab(1),
        "air_button" => UiAction::ToggleArmyTab(2),
        "threat_button" | "threat_value_button" => UiAction::ToggleModal("world_tension_popup"),
        "menu_button" => UiAction::ToggleModal("ingamemenu"),
        "playlist_button" => UiAction::ToggleMusic,
        "music_pause_button" => UiAction::MusicTogglePlay,
        "music_next_button" => UiAction::MusicNextTrack,
        "musicplayer_button" => UiAction::TogglePanel("musicplayer_window"),
        "pause_button_date" | "pause_button_date_paused" => UiAction::TogglePause,
        "button_speeddown" => UiAction::SpeedDelta(-1),
        "button_speedup" => UiAction::SpeedDelta(1),
        "button_speedstep1" => UiAction::SetSpeed(1),
        "button_speedstep2" => UiAction::SetSpeed(2),
        "button_speedstep3" => UiAction::SetSpeed(3),
        "button_speedstep4" => UiAction::SetSpeed(4),
        "button_speedstep5" => UiAction::SetSpeed(5),
        "mapmode_button_1" | "mapmode_button_1_s" => UiAction::SetMapMode(0),
        "mapmode_button_2" | "mapmode_button_2_s" => UiAction::SetMapMode(1),
        "mapmode_button_3" | "mapmode_button_3_s" => UiAction::SetMapMode(2),
        "open_find_view_button" => UiAction::TogglePanel("find_view"),
        "menu_save_button" => UiAction::OpenSaveMenu,
        "menu_load_button" => UiAction::OpenLoadMenu,
        "menu_resign_button" => UiAction::OpenLobby,
        "menu_quit_button" => UiAction::Quit,
        other if contains_ascii_ci(other, b"close") => UiAction::CloseTop,
        _ => UiAction::None,
    }
}

/// Route a keyboard shortcut to an optional [`UiAction`].
pub fn route_key_shortcut(key: KeyCode, shift: bool, ctrl: bool) -> Option<UiAction> {
    let action = match key {
        KeyCode::KeyQ => {
            if ctrl {
                UiAction::TogglePanel("countryfactionview")
            } else if shift {
                UiAction::TogglePanel("countrydecisionview")
            } else {
                UiAction::TogglePanel("countrypoliticsview")
            }
        }
        KeyCode::KeyW => {
            if shift {
                UiAction::TogglePanel("countryintelligenceagencyview")
            } else {
                UiAction::TogglePanel("countrytechnologyview")
            }
        }
        KeyCode::KeyE => {
            if shift {
                UiAction::TogglePanel("countryofficercorpview")
            } else {
                UiAction::TogglePanel("countrydiplomacyview")
            }
        }
        KeyCode::KeyR => UiAction::TogglePanel("countrytradeview"),
        KeyCode::KeyT => UiAction::TogglePanel("countryconstructionsview"),
        KeyCode::KeyY => UiAction::TogglePanel("countryproductionlineview"),
        KeyCode::KeyU => UiAction::TogglePanel("countrydeploymentview"),
        KeyCode::KeyI => UiAction::TogglePanel("countrylogisticsview"),
        KeyCode::KeyO => UiAction::ToggleArmyTab(0),
        KeyCode::KeyP => UiAction::ToggleArmyTab(1),
        KeyCode::KeyL => UiAction::ToggleArmyTab(2),
        KeyCode::KeyM => UiAction::MusicTogglePlay,
        KeyCode::KeyF => UiAction::TogglePanel("find_view"),
        KeyCode::F1 => UiAction::SetMapMode(0),
        KeyCode::F2 => UiAction::SetMapMode(1),
        KeyCode::F3 => UiAction::SetMapMode(2),
        KeyCode::F9 => UiAction::OpenLobby,
        KeyCode::Space => UiAction::TogglePause,
        KeyCode::Equal | KeyCode::NumpadAdd => UiAction::SpeedDelta(1),
        KeyCode::Minus | KeyCode::NumpadSubtract => UiAction::SpeedDelta(-1),
        KeyCode::Escape => UiAction::CloseTop,
        _ => return None,
    };
    Some(action)
}

/// Build a [`UiViewState`] snapshot from live [`MapView`] data and shell UI state.
pub fn build_ui_view_state(
    view: &MapView,
    hour_offset: i64,
    paused: bool,
    speed: u8,
    music_open: bool,
    map_mode: u32,
    army_tab: u8,
    selected_pid: u32,
) -> UiViewState {
    let hour = hour_offset.rem_euclid(24);
    let month = MONTHS
        .get(view.date.m.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("Jan");
    let date_text = format!("{hour:02}:00, {} {month}, {}", view.date.d, view.date.y);

    let mut state = UiViewState {
        player_tag: view.player_tag().to_string(),
        date_text,
        paused,
        speed,
        music_open,
        map_mode,
        army_tab,
        ..Default::default()
    };

    if let Some(m) = view.country_metrics(view.player_tag()) {
        state.player_tag = m.tag;
        state.country_name = m.name;
        state.ruling_ideology = m.ruling_party;
        state.popularities = m
            .popularities
            .into_iter()
            .map(|(k, v)| (k, v as f32))
            .collect();
        state.leader_name = m.leader_name.unwrap_or_default();
        state.elections_text = format_elections(
            m.elections_allowed,
            m.last_election.as_deref(),
            m.election_frequency,
        );
        state.faction_name = m.faction;
        state.overlord = m.overlord;
        state.political_power = m.political_power as f32;
        state.stability = (m.stability * 100.0) as f32;
        state.war_support = (m.war_support * 100.0) as f32;
        let econ = cw_world::economy::compute_country_economy(&view.world, &state.player_tag);
        state.manpower = econ.available_manpower;
        state.civ_factories = econ.total_civ;
        state.mil_factories = econ.total_mil;
        state.dockyards = econ.total_dock;
        state.fuel_ratio = m.fuel_ratio as f32;
        state.convoys = m.convoys.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        state.command_power = m.command_power as f32;
    }

    if selected_pid != 0 {
        if let Some(st) = view.state_info_for_province(selected_pid) {
            state.selected_state_name = st.name;
            state.selected_state_owner = st.owner_name.or(st.owner).unwrap_or_default();
            state.selected_state_manpower = st.manpower;
            state.selected_state_vp = st.victory_points.max(0) as u32;
            state.selected_state_infra = st.infrastructure.clamp(0, u8::MAX as i64) as u8;
            state.selected_state_civ = st.civilian_factories.clamp(0, u8::MAX as i64) as u8;
            state.selected_state_mil = st.military_factories.clamp(0, u8::MAX as i64) as u8;
        }
    }

    state
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn format_elections(
    allowed: Option<bool>,
    last_election: Option<&str>,
    frequency: Option<i64>,
) -> String {
    match allowed {
        Some(false) => "No elections".to_string(),
        Some(true) => {
            if let (Some(last), Some(freq)) = (last_election, frequency) {
                if freq > 0 {
                    let mut parts = last.split('.');
                    if let (Some(y), Some(m)) = (
                        parts.next().and_then(|s| s.parse::<i64>().ok()),
                        parts.next().and_then(|s| s.parse::<i64>().ok()),
                    ) {
                        if (1..=12).contains(&m) {
                            let total = (m - 1) + freq;
                            let next_y = y + total.div_euclid(12);
                            let next_m = MONTHS[total.rem_euclid(12) as usize];
                            return format!("Next election: {next_m} {next_y}");
                        }
                    }
                    return format!("Every {freq} months");
                }
            }
            if let Some(freq) = frequency.filter(|&f| f > 0) {
                format!("Every {freq} months")
            } else if let Some(last) = last_election.filter(|s| !s.is_empty()) {
                format!("Last election: {last}")
            } else {
                "Elections allowed".to_string()
            }
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_route_button_click() {
        let cases = [
            ("player_flag", UiAction::TogglePanel("countrypoliticsview")),
            ("faction_button", UiAction::TogglePanel("countryfactionview")),
            ("decisionview_button", UiAction::TogglePanel("countrydecisionview")),
            ("intel_agency_button", UiAction::TogglePanel("countryintelligenceagencyview")),
            ("technology_button", UiAction::TogglePanel("countrytechnologyview")),
            ("diplomacy_button", UiAction::TogglePanel("countrydiplomacyview")),
            ("trade_button", UiAction::TogglePanel("countrytradeview")),
            ("construction_button", UiAction::TogglePanel("countryconstructionsview")),
            ("production_button", UiAction::TogglePanel("countryproductionlineview")),
            ("deployment_button", UiAction::TogglePanel("countrydeploymentview")),
            ("logistics_button", UiAction::TogglePanel("countrylogisticsview")),
            ("officer_corp_button", UiAction::TogglePanel("countryofficercorpview")),
            ("army_button", UiAction::ToggleArmyTab(0)),
            ("navy_button", UiAction::ToggleArmyTab(1)),
            ("air_button", UiAction::ToggleArmyTab(2)),
            ("threat_button", UiAction::ToggleModal("world_tension_popup")),
            ("threat_value_button", UiAction::ToggleModal("world_tension_popup")),
            ("menu_button", UiAction::ToggleModal("ingamemenu")),
            ("playlist_button", UiAction::ToggleMusic),
            ("musicplayer_button", UiAction::TogglePanel("musicplayer_window")),
            ("pause_button_date", UiAction::TogglePause),
            ("pause_button_date_paused", UiAction::TogglePause),
            ("button_speeddown", UiAction::SpeedDelta(-1)),
            ("button_speedup", UiAction::SpeedDelta(1)),
            ("button_speedstep1", UiAction::SetSpeed(1)),
            ("button_speedstep5", UiAction::SetSpeed(5)),
            ("mapmode_button_1", UiAction::SetMapMode(0)),
            ("mapmode_button_2_s", UiAction::SetMapMode(1)),
            ("mapmode_button_3_s", UiAction::SetMapMode(2)),
            ("open_find_view_button", UiAction::TogglePanel("find_view")),
            ("menu_save_button", UiAction::OpenSaveMenu),
            ("menu_load_button", UiAction::OpenLoadMenu),
            ("menu_resign_button", UiAction::OpenLobby),
            ("menu_quit_button", UiAction::Quit),
            ("close_button", UiAction::CloseTop),
            ("Btn_CLOSE_Win", UiAction::CloseTop),
            ("unknown_widget", UiAction::None),
        ];
        for (name, expected) in cases {
            assert_eq!(route_button_click(name), expected, "button={name}");
        }
    }

    #[test]
    fn test_route_key_shortcut() {
        let cases = [
            (KeyCode::KeyQ, false, false, Some(UiAction::TogglePanel("countrypoliticsview"))),
            (KeyCode::KeyQ, true, false, Some(UiAction::TogglePanel("countrydecisionview"))),
            (KeyCode::KeyQ, false, true, Some(UiAction::TogglePanel("countryfactionview"))),
            (KeyCode::KeyW, false, false, Some(UiAction::TogglePanel("countrytechnologyview"))),
            (KeyCode::KeyW, true, false, Some(UiAction::TogglePanel("countryintelligenceagencyview"))),
            (KeyCode::KeyE, false, false, Some(UiAction::TogglePanel("countrydiplomacyview"))),
            (KeyCode::KeyE, true, false, Some(UiAction::TogglePanel("countryofficercorpview"))),
            (KeyCode::KeyR, false, false, Some(UiAction::TogglePanel("countrytradeview"))),
            (KeyCode::KeyT, false, false, Some(UiAction::TogglePanel("countryconstructionsview"))),
            (KeyCode::KeyY, false, false, Some(UiAction::TogglePanel("countryproductionlineview"))),
            (KeyCode::KeyU, false, false, Some(UiAction::TogglePanel("countrydeploymentview"))),
            (KeyCode::KeyI, false, false, Some(UiAction::TogglePanel("countrylogisticsview"))),
            (KeyCode::KeyO, false, false, Some(UiAction::ToggleArmyTab(0))),
            (KeyCode::KeyP, false, false, Some(UiAction::ToggleArmyTab(1))),
            (KeyCode::KeyL, false, false, Some(UiAction::ToggleArmyTab(2))),
            (KeyCode::KeyF, false, false, Some(UiAction::TogglePanel("find_view"))),
            (KeyCode::F1, false, false, Some(UiAction::SetMapMode(0))),
            (KeyCode::F2, false, false, Some(UiAction::SetMapMode(1))),
            (KeyCode::F3, false, false, Some(UiAction::SetMapMode(2))),
            (KeyCode::F9, false, false, Some(UiAction::OpenLobby)),
            (KeyCode::Space, false, false, Some(UiAction::TogglePause)),
            (KeyCode::Equal, false, false, Some(UiAction::SpeedDelta(1))),
            (KeyCode::NumpadAdd, false, false, Some(UiAction::SpeedDelta(1))),
            (KeyCode::Minus, false, false, Some(UiAction::SpeedDelta(-1))),
            (KeyCode::NumpadSubtract, false, false, Some(UiAction::SpeedDelta(-1))),
            (KeyCode::Escape, false, false, Some(UiAction::CloseTop)),
            (KeyCode::KeyZ, false, false, None),
        ];
        for (key, shift, ctrl, expected) in cases {
            assert_eq!(route_key_shortcut(key, shift, ctrl), expected, "key={key:?}");
        }
    }
}
