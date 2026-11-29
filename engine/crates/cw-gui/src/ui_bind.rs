//! Live game-state bindings for Clausewitz `.gui` windows:
//! widget visibility rules, dynamic text/frame/progress overrides,
//! texture path resolution, composite country flags, and ideology pie charts.

use cw_ui::loc::LocDb;
use cw_ui::Rgba;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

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
            "pause_button_date" => state.paused,
            "pause_button_date_paused" => !state.paused,
            "toggle_music_commands_win" => !state.music_open,
            _ => false,
        },
        "countrypoliticsview" => match name {
            "original_in_faction"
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
            "army_header" => state.army_tab != 0,
            "navy_header" => state.army_tab != 1,
            "air_header" => state.army_tab != 2,
            _ => false,
        },
        "MapmodesInterface_Ingame" => {
            if name.ends_with("_s_bg") {
                return true;
            }
            match name {
                "4_button_mapmode"
                | "mapmode_button_4"
                | "mapmode_button_4_s"
                | "mapmode_button_4_s_bg"
                | "tutorial_highlight_default_mapmode"
                | "logistics_tutorial_glow_1"
                | "logistics_tutorial_glow_2"
                | "logistics_tutorial_glow"
                | "mapmode_day_night_toggle_bg"
                | "mapmode_player_counters_toggle_bg"
                | "mapmode_button_counters_color_mode_bg"
                | "mapmode_button_allied_plans_bg"
                | "mapmode_button_fog_bg"
                | "mapmode_button_radar_bg" => true,
                "mapmode_button_1_s" => state.map_mode != 0,
                "mapmode_button_2_s" => state.map_mode != 1,
                "mapmode_button_3_s" => state.map_mode != 2,
                _ => name.starts_with("mapmode_button_") && name.ends_with("_s"),
            }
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
                    Some(state.leader_name.clone())
                } else {
                    None
                }
            }
            "faction_name" => state.faction_name.clone(),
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
        _ => None,
    }
}

/// Return a 0-based sprite frame override for widget `name` in `window`.
pub fn frame_override(window: &str, name: &str, state: &UiViewState) -> Option<u32> {
    match window {
        "topbar" => {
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
    if window == "topbar" && name == "fuel_ratio_bar" {
        Some(state.fuel_ratio.clamp(0.0, 1.0))
    } else {
        None
    }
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
}
