#![allow(dead_code)]
//! Authentic land combat inspector modal rendered from HOI4's shipped
//! `interface/landcombat.gui` window (`landcombatview`) and division row
//! templates (`division_combat_attacker_entry`, `division_combat_defender_entry`,
//! `reserve_combat_entry`) via [`Screen::load_with_bindings`] and
//! [`Screen::stamp_template`].
//!
//! A lightweight synthetic fallback is used ONLY when `ui.gui.windows` does not
//! contain `"landcombatview"` (e.g. headless unit tests with an empty [`Ui`]).

use crate::screens::{
    GuiBindings, Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui, UiViewState,
};
use cw_ui::Rgba;

const SOLID_WHITE_KEY: &str = "__cw_solid_white__";

/// Shipped HOI4 `.gui` window and template names from `interface/landcombat.gui`.
pub const LAND_COMBAT_WINDOW: &str = "landcombatview";
pub const ATTACKER_ENTRY_TEMPLATE: &str = "division_combat_attacker_entry";
pub const DEFENDER_ENTRY_TEMPLATE: &str = "division_combat_defender_entry";
pub const RESERVE_ENTRY_TEMPLATE: &str = "reserve_combat_entry";

/// Display snapshot of a single attacking or defending division in a land battle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CombatSideUnitDisplay {
    pub div_id: u32,
    pub name: String,
    pub owner: String,
    pub org_ratio: f32,
    pub strength_ratio: f32,
    pub soft_attack: f32,
    pub defense: f32,
    pub breakthrough: f32,
    pub in_frontline: bool,
}

/// Complete display snapshot for the land combat inspector panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CombatInspectorData {
    pub battle_id: u32,
    pub province_name: String,
    pub terrain: String,
    pub attacker_tag: String,
    pub defender_tag: String,
    pub attacker_ideology: String,
    pub defender_ideology: String,
    pub combat_width: f32,
    pub progress: f32,
    pub attackers: Vec<CombatSideUnitDisplay>,
    pub defenders: Vec<CombatSideUnitDisplay>,
}

/// Build the land combat inspector [`Screen`] for `data`.
///
/// Loads the real shipped `"landcombatview"` from `interface/landcombat.gui` via
/// [`Screen::load_with_bindings`] and stamps `"division_combat_attacker_entry"`,
/// `"division_combat_defender_entry"`, and `"reserve_combat_entry"` rows into
/// the real `.gui` attacker/defender committed and reserve windows. Falls back
/// to a compact synthetic layout ONLY when `ui.gui.windows` has no `"landcombatview"`.
pub fn build_combat_inspector_screen(
    ui: &Ui,
    data: &CombatInspectorData,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    if ui.gui.windows.contains_key(LAND_COMBAT_WINDOW) {
        if let Ok(screen) = build_combat_inspector_gui(ui, data, viewport, sink) {
            return screen;
        }
    }
    build_combat_inspector_fallback(data, viewport, sink)
}

fn normalize_progress_ratio(progress: f32) -> f32 {
    if !progress.is_finite() {
        return 0.5;
    }
    if progress > 1.0 {
        (progress / 100.0).clamp(0.0, 1.0)
    } else {
        progress.clamp(0.0, 1.0)
    }
}

fn resolve_terrain_sprite(ui: &Ui, terrain: &str) -> Option<String> {
    if terrain.is_empty() {
        return None;
    }
    let clean = terrain.trim().to_ascii_lowercase().replace(' ', "_");
    let candidate = if clean.starts_with("gfx_terrain_") {
        format!("GFX_terrain_{}", &clean["gfx_terrain_".len()..])
    } else {
        format!("GFX_terrain_{clean}")
    };
    if ui.gfx.sprites.contains_key(&candidate) {
        Some(candidate)
    } else if ui.gfx.sprites.contains_key("GFX_terrain_default") {
        Some("GFX_terrain_default".to_string())
    } else {
        None
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn build_combat_inspector_gui(
    ui: &Ui,
    data: &CombatInspectorData,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Result<Screen, String> {
    let progress = normalize_progress_ratio(data.progress);
    let atk_front: Vec<&CombatSideUnitDisplay> =
        data.attackers.iter().filter(|u| u.in_frontline).collect();
    let atk_res: Vec<&CombatSideUnitDisplay> =
        data.attackers.iter().filter(|u| !u.in_frontline).collect();
    let def_front: Vec<&CombatSideUnitDisplay> =
        data.defenders.iter().filter(|u| u.in_frontline).collect();
    let def_res: Vec<&CombatSideUnitDisplay> =
        data.defenders.iter().filter(|u| !u.in_frontline).collect();

    let mut b = GuiBindings::default();

    // Title: province name + terrain label.
    let prov_label = if data.province_name.is_empty() {
        format!("Battle #{}", data.battle_id)
    } else {
        data.province_name.clone()
    };
    let title = if data.terrain.is_empty() {
        prov_label
    } else {
        format!("{prov_label} ({})", capitalize_first(&data.terrain))
    };
    b.texts.insert("window_title".to_string(), title);

    // Terrain banner sprite (`GFX_terrain_<type>`).
    if let Some(sprite) = resolve_terrain_sprite(ui, &data.terrain) {
        b.sprites.insert("terrain_picture".to_string(), sprite);
    }

    // Attacker & defender flags (`GFX_flag_small2` MaskedShield).
    if !data.attacker_tag.is_empty() {
        b.flags.insert(
            "attacker_flag".to_string(),
            (data.attacker_tag.clone(), data.attacker_ideology.clone()),
        );
    }
    if !data.defender_tag.is_empty() {
        b.flags.insert(
            "defender_flag".to_string(),
            (data.defender_tag.clone(), data.defender_ideology.clone()),
        );
    }

    // Battle progress bar fill (`GFX_landcombat_progress`) + heading arrow (5 frames).
    b.fills.insert("combat_progress".to_string(), progress);
    let heading_frame = ((progress * 4.99).floor() as u32).min(4);
    b.frames
        .insert("combat_heading".to_string(), heading_frame);

    // Combat width & side headers.
    b.texts.insert(
        "combat_width".to_string(),
        format!("{:.0}", data.combat_width.max(0.0)),
    );
    b.texts.insert(
        "attacker_army_width".to_string(),
        format!("{} div", atk_front.len()),
    );
    b.texts.insert(
        "defender_army_width".to_string(),
        format!("{} div", def_front.len()),
    );
    b.texts.insert(
        "attacker_committed_label".to_string(),
        format!("{} Divisions", atk_front.len()),
    );
    b.texts.insert(
        "attacker_reserves_label".to_string(),
        format!("{} Reserves", atk_res.len()),
    );
    b.texts.insert(
        "defender_committed_label".to_string(),
        format!("{} Divisions", def_front.len()),
    );
    b.texts.insert(
        "defender_reserves_label".to_string(),
        format!("{} Reserves", def_res.len()),
    );

    b.texts.insert(
        "attacker_leader_name".to_string(),
        if data.attacker_tag.is_empty() {
            "No leader".to_string()
        } else {
            data.attacker_tag.clone()
        },
    );
    b.texts.insert(
        "defender_leader_name".to_string(),
        if data.defender_tag.is_empty() {
            "No leader".to_string()
        } else {
            data.defender_tag.clone()
        },
    );
    b.texts
        .insert("attacker_leader_skill".to_string(), "-".to_string());
    b.texts
        .insert("defender_leader_skill".to_string(), "-".to_string());

    // Hide unused animated/air/countered overlays so the inspector stays crisp.
    for hidden in [
        "attacker_leader_initiative_overlay_glow",
        "defender_leader_initiative_overlay_glow",
        "attacker_countered_tactic_overlay",
        "defender_countered_tactic_overlay",
        "attacker_air_icon",
        "attacker_air_count",
        "attacker_air_text",
        "defender_air_icon",
        "defender_air_count",
        "defender_air_text",
    ] {
        b.hidden.insert(hidden.to_string());
    }

    let state = UiViewState {
        player_tag: data.attacker_tag.clone(),
        ruling_ideology: data.attacker_ideology.clone(),
        ..UiViewState::default()
    };

    let mut screen =
        Screen::load_with_bindings(ui, LAND_COMBAT_WINDOW, viewport, &state, &b, sink)?;

    // Stamp real division templates into `attacker_window` and `defender_window`'s
    // `committed_window` and `reserves_window` containers using their exact `.gui` rects.
    let committed_rects: Vec<(f32, f32, f32, f32)> = screen
        .widgets
        .iter()
        .filter(|w| w.name == "committed_window")
        .map(|w| w.rect)
        .collect();
    let reserves_rects: Vec<(f32, f32, f32, f32)> = screen
        .widgets
        .iter()
        .filter(|w| w.name == "reserves_window")
        .map(|w| w.rect)
        .collect();

    if let Some(&atk_comm) = committed_rects.first() {
        stamp_committed_units(
            &mut screen,
            ui,
            ATTACKER_ENTRY_TEMPLATE,
            true,
            &atk_front,
            atk_comm,
            31.0,
            viewport,
            &state,
            sink,
        );
    }
    if let Some(&def_comm) = committed_rects.get(1) {
        stamp_committed_units(
            &mut screen,
            ui,
            DEFENDER_ENTRY_TEMPLATE,
            false,
            &def_front,
            def_comm,
            10.0,
            viewport,
            &state,
            sink,
        );
    }
    if let Some(&atk_r) = reserves_rects.first() {
        stamp_reserve_units(&mut screen, ui, &atk_res, atk_r, viewport, &state, sink);
    }
    if let Some(&def_r) = reserves_rects.get(1) {
        stamp_reserve_units(&mut screen, ui, &def_res, def_r, viewport, &state, sink);
    }

    Ok(screen)
}

#[allow(clippy::too_many_arguments)]
fn stamp_committed_units(
    screen: &mut Screen,
    ui: &Ui,
    template: &str,
    is_attacker: bool,
    units: &[&CombatSideUnitDisplay],
    container_rect: (f32, f32, f32, f32),
    list_offset_x: f32,
    viewport: (f32, f32, f32, f32),
    state: &UiViewState,
    sink: &mut impl TextureSink,
) {
    if units.is_empty() || !ui.gui.windows.contains_key(template) {
        return;
    }
    let scissor = rect_to_scissor(container_rect, viewport);
    if scissor[2] == 0 || scissor[3] == 0 {
        return;
    }
    let (cx, cy, _, _) = container_rect;
    // Matches `committed_window` `margin = { top = 10 }` + `list` `slotsize = { width=244 height=40 }`.
    let start_y = cy + 10.0;
    let slot_w = 244.0;
    let slot_h = 43.0;
    let step_y = 40.0;

    for (idx, unit) in units.iter().enumerate() {
        let mut eb = GuiBindings::default();
        eb.texts.insert("name".to_string(), unit.name.clone());
        eb.texts.insert(
            "soft_attack".to_string(),
            format!("{:.0}", unit.soft_attack.max(0.0)),
        );
        eb.texts.insert("hard_attack".to_string(), "0".to_string());
        // Vanilla `division_combat_attacker_entry` displays breakthrough in its `"defense"` slot.
        let def_val = if is_attacker {
            unit.breakthrough
        } else {
            unit.defense
        };
        eb.texts
            .insert("defense".to_string(), format!("{:.0}", def_val.max(0.0)));
        eb.fills
            .insert("org_bar".to_string(), unit.org_ratio.clamp(0.0, 1.0));
        eb.fills
            .insert("str_bar".to_string(), unit.strength_ratio.clamp(0.0, 1.0));
        eb.hidden.insert("unit_icon".to_string());
        eb.click_ids
            .insert("unit_button".to_string(), format!("combat_unit:{}", unit.div_id));
        eb.tooltips
            .insert("unit_button".to_string(), make_unit_tooltip(unit));

        let slot_rect = (cx + list_offset_x, start_y + idx as f32 * step_y, slot_w, slot_h);
        screen.stamp_template(ui, template, slot_rect, Some(scissor), state, &eb, sink);
    }
}

fn stamp_reserve_units(
    screen: &mut Screen,
    ui: &Ui,
    units: &[&CombatSideUnitDisplay],
    container_rect: (f32, f32, f32, f32),
    viewport: (f32, f32, f32, f32),
    state: &UiViewState,
    sink: &mut impl TextureSink,
) {
    if units.is_empty() || !ui.gui.windows.contains_key(RESERVE_ENTRY_TEMPLATE) {
        return;
    }
    let scissor = rect_to_scissor(container_rect, viewport);
    if scissor[2] == 0 || scissor[3] == 0 {
        return;
    }
    let (cx, cy, _, _) = container_rect;
    // Matches `reserves_window` `list` `slotsize = { width=119 height=26 }`, `max_slots_horizontal = 2`.
    let slot_w = 119.0;
    let slot_h = 29.0;
    let step_x = 122.0;
    let step_y = 28.0;

    for (idx, unit) in units.iter().enumerate() {
        let col = (idx % 2) as f32;
        let row = (idx / 2) as f32;
        let mut eb = GuiBindings::default();
        eb.texts.insert("name".to_string(), unit.name.clone());
        eb.fills
            .insert("org_bar".to_string(), unit.org_ratio.clamp(0.0, 1.0));
        eb.fills
            .insert("str_bar".to_string(), unit.strength_ratio.clamp(0.0, 1.0));
        eb.hidden.insert("unit_icon".to_string());
        eb.click_ids
            .insert("unit_button".to_string(), format!("combat_unit:{}", unit.div_id));
        eb.tooltips
            .insert("unit_button".to_string(), make_unit_tooltip(unit));

        let slot_rect = (cx + 8.0 + col * step_x, cy + 2.0 + row * step_y, slot_w, slot_h);
        screen.stamp_template(
            ui,
            RESERVE_ENTRY_TEMPLATE,
            slot_rect,
            Some(scissor),
            state,
            &eb,
            sink,
        );
    }
}

fn make_unit_tooltip(unit: &CombatSideUnitDisplay) -> (String, Vec<String>) {
    let org_pct = (unit.org_ratio.clamp(0.0, 1.0) * 100.0).round() as u32;
    let str_pct = (unit.strength_ratio.clamp(0.0, 1.0) * 100.0).round() as u32;
    let status = if unit.in_frontline {
        "Frontline"
    } else {
        "Reserve"
    };
    let title = if unit.name.is_empty() {
        format!("Division #{} ({})", unit.div_id, unit.owner)
    } else {
        format!("{} ({})", unit.name, unit.owner)
    };
    let lines = vec![
        format!("Status: {status}"),
        format!("Org: {org_pct}% | Strength: {str_pct}%"),
        format!(
            "Soft Attack: {:.1} | Defense: {:.1} | Breakthrough: {:.1}",
            unit.soft_attack, unit.defense, unit.breakthrough
        ),
    ];
    (title, lines)
}

fn rect_to_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32, f32, f32)) -> [u32; 4] {
    let vx0 = viewport.0;
    let vy0 = viewport.1;
    let vx1 = viewport.0 + viewport.2.max(0.0);
    let vy1 = viewport.1 + viewport.3.max(0.0);

    let x0 = rect.0.clamp(vx0, vx1);
    let y0 = rect.1.clamp(vy0, vy1);
    let x1 = (rect.0 + rect.2.max(0.0)).clamp(x0, vx1);
    let y1 = (rect.1 + rect.3.max(0.0)).clamp(y0, vy1);
    [
        x0.floor().max(0.0) as u32,
        y0.floor().max(0.0) as u32,
        (x1 - x0).ceil().max(0.0) as u32,
        (y1 - y0).ceil().max(0.0) as u32,
    ]
}

/// Minimal synthetic fallback used ONLY when `ui.gui.windows` does not contain
/// `"landcombatview"` (e.g. headless unit tests running without game assets).
fn build_combat_inspector_fallback(
    data: &CombatInspectorData,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    let solid = solid_tex(sink);
    let (vx, vy, vw, vh) = viewport;
    let panel_w = 567.0_f32.min((vw - 16.0).max(260.0));
    let panel_h = 617.0_f32.min((vh - 16.0).max(240.0));
    let px = vx + ((vw - panel_w) * 0.5).max(0.0);
    let py = vy + ((vh - panel_h) * 0.5).max(0.0);

    let bg_q = push_rect(&mut screen, (px, py), (panel_w, panel_h), [0.12, 0.13, 0.15, 0.96], solid);
    screen.widgets.push(ScreenWidget {
        name: LAND_COMBAT_WINDOW.to_string(),
        kind: "containerWindowType",
        rect: (px, py, panel_w, panel_h),
        quads: vec![bg_q],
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

    // Close button matching `landcombatview`'s `"close"` widget.
    let close_rect = (px + panel_w - 34.0, py + 5.0, 28.0, 28.0);
    let close_q = push_rect(
        &mut screen,
        (close_rect.0, close_rect.1),
        (close_rect.2, close_rect.3),
        [0.55, 0.18, 0.18, 0.96],
        solid,
    );
    screen.widgets.push(ScreenWidget {
        name: "close".to_string(),
        kind: "buttonType",
        rect: close_rect,
        quads: vec![close_q],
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

    // Attacker & defender flags + progress bar.
    let atk_flag_rect = (px + 20.0, py + 48.0, 41.0, 26.0);
    let atk_fq = push_rect(&mut screen, (atk_flag_rect.0, atk_flag_rect.1), (41.0, 26.0), [0.22, 0.52, 0.30, 1.0], solid);
    screen.widgets.push(ScreenWidget {
        name: "attacker_flag".to_string(),
        kind: "buttonType",
        rect: atk_flag_rect,
        quads: vec![atk_fq],
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: None,
        tooltip: Some((data.attacker_tag.clone(), vec!["Attacker".to_string()])),
    });

    let def_flag_rect = (px + panel_w - 61.0, py + 48.0, 41.0, 26.0);
    let def_fq = push_rect(&mut screen, (def_flag_rect.0, def_flag_rect.1), (41.0, 26.0), [0.64, 0.22, 0.20, 1.0], solid);
    screen.widgets.push(ScreenWidget {
        name: "defender_flag".to_string(),
        kind: "buttonType",
        rect: def_flag_rect,
        quads: vec![def_fq],
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: None,
        tooltip: Some((data.defender_tag.clone(), vec!["Defender".to_string()])),
    });

    let progress = normalize_progress_ratio(data.progress);
    let bar_w = (panel_w - 160.0).max(80.0);
    let bar_x = px + (panel_w - bar_w) * 0.5;
    let bar_y = py + 54.0;
    let bar_bg_q = push_rect(&mut screen, (bar_x, bar_y), (bar_w, 14.0), [0.72, 0.20, 0.18, 1.0], solid);
    let bar_fg_q = push_rect(&mut screen, (bar_x, bar_y), (bar_w * progress, 14.0), [0.22, 0.72, 0.30, 1.0], solid);
    screen.widgets.push(ScreenWidget {
        name: "combat_progress".to_string(),
        kind: "iconType",
        rect: (bar_x, bar_y, bar_w, 14.0),
        quads: vec![bar_bg_q, bar_fg_q],
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: true,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // Side unit rows.
    let col_w = ((panel_w - 36.0) * 0.5).max(100.0);
    for (side_idx, side_units) in [&data.attackers, &data.defenders].iter().enumerate() {
        let sx = px + 12.0 + side_idx as f32 * (col_w + 12.0);
        for (i, u) in side_units.iter().enumerate() {
            let ry = py + 96.0 + i as f32 * 44.0;
            if ry + 40.0 > py + panel_h - 8.0 {
                break;
            }
            let rq = push_rect(&mut screen, (sx, ry), (col_w, 40.0), [0.18, 0.20, 0.24, 0.94], solid);
            let org_q = push_rect(&mut screen, (sx + 6.0, ry + 26.0), ((col_w - 12.0) * u.org_ratio.clamp(0.0, 1.0), 4.0), [0.22, 0.82, 0.30, 1.0], solid);
            let str_q = push_rect(&mut screen, (sx + 6.0, ry + 32.0), ((col_w - 12.0) * u.strength_ratio.clamp(0.0, 1.0), 4.0), [0.94, 0.60, 0.16, 1.0], solid);
            screen.widgets.push(ScreenWidget {
                name: format!("unit_button_{}", u.div_id),
                kind: "buttonType",
                rect: (sx, ry, col_w, 40.0),
                quads: vec![rq, org_q, str_q],
                frames: 1,
                frame: 0,
                frame_dir_y: false,
                state: 0,
                is_button: true,
                always_transparent: false,
                no_down_effect: false,
                only_disable: false,
                click_id: Some(format!("combat_unit:{}", u.div_id)),
                tooltip: Some(make_unit_tooltip(u)),
            });
        }
    }

    screen
}

fn solid_tex(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite(SOLID_WHITE_KEY.to_string());
    if let Some((id, _, _)) = sink.get(&key) {
        return id;
    }
    let white = Rgba {
        width: 1,
        height: 1,
        data: vec![255, 255, 255, 255],
    };
    sink.upload(key, &white).0
}

fn push_rect(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    tex: TexId,
) -> usize {
    let idx = screen.quads.len();
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: tex,
        uv: (0.0, 0.0, 1.0, 1.0),
        color,
        desat: 0.0,
        scissor: None,
    });
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    #[derive(Default)]
    struct MockSink {
        map: HashMap<TexKey, (TexId, u32, u32)>,
        next_id: usize,
    }

    impl TextureSink for MockSink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }
        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            if let Some(&hit) = self.map.get(&key) {
                return hit;
            }
            let entry = (TexId(self.next_id), rgba.width, rgba.height);
            self.next_id += 1;
            self.map.insert(key, entry);
            entry
        }
    }

    fn empty_ui() -> Ui {
        Ui::load(Path::new("/nonexistent_cw_gui_test_dir")).expect("empty Ui::load")
    }

    fn sample_combat_data() -> CombatInspectorData {
        CombatInspectorData {
            battle_id: 101,
            province_name: "Warsaw".into(),
            terrain: "urban".into(),
            attacker_tag: "GER".into(),
            defender_tag: "POL".into(),
            attacker_ideology: "fascism".into(),
            defender_ideology: "neutrality".into(),
            combat_width: 80.0,
            progress: 0.64,
            attackers: vec![
                CombatSideUnitDisplay {
                    div_id: 1,
                    name: "1. Panzer-Division".into(),
                    owner: "GER".into(),
                    org_ratio: 0.82,
                    strength_ratio: 0.94,
                    soft_attack: 142.0,
                    defense: 60.0,
                    breakthrough: 215.0,
                    in_frontline: true,
                },
                CombatSideUnitDisplay {
                    div_id: 2,
                    name: "2. Infanterie-Division".into(),
                    owner: "GER".into(),
                    org_ratio: 0.91,
                    strength_ratio: 0.98,
                    soft_attack: 74.0,
                    defense: 110.0,
                    breakthrough: 35.0,
                    in_frontline: false,
                },
            ],
            defenders: vec![
                CombatSideUnitDisplay {
                    div_id: 11,
                    name: "1. Dywizja Piechoty".into(),
                    owner: "POL".into(),
                    org_ratio: 0.54,
                    strength_ratio: 0.88,
                    soft_attack: 68.0,
                    defense: 145.0,
                    breakthrough: 24.0,
                    in_frontline: true,
                },
                CombatSideUnitDisplay {
                    div_id: 12,
                    name: "2. Dywizja Piechoty".into(),
                    owner: "POL".into(),
                    org_ratio: 0.77,
                    strength_ratio: 0.91,
                    soft_attack: 62.0,
                    defense: 132.0,
                    breakthrough: 20.0,
                    in_frontline: false,
                },
            ],
        }
    }

    #[test]
    fn fallback_combat_inspector_builds_bounded_widgets_and_unit_rows() {
        let ui = empty_ui();
        let mut sink = MockSink::default();
        let data = sample_combat_data();
        let screen = build_combat_inspector_screen(&ui, &data, (0.0, 0.0, 1280.0, 720.0), &mut sink);
        assert!(screen.dirty);
        assert!(screen.quads.len() >= 10);

        let root = screen
            .widgets
            .iter()
            .find(|w| w.name == LAND_COMBAT_WINDOW)
            .expect("root combat window");
        assert!(root.rect.0 >= 0.0 && root.rect.0 + root.rect.2 <= 1280.0);
        assert!(root.rect.1 >= 0.0 && root.rect.1 + root.rect.3 <= 720.0);

        let close = screen
            .widgets
            .iter()
            .find(|w| w.name == "close")
            .expect("close button");
        assert!(close.is_button);

        assert!(screen.widgets.iter().any(|w| w.name == "attacker_flag"));
        assert!(screen.widgets.iter().any(|w| w.name == "defender_flag"));
        assert!(screen.widgets.iter().any(|w| w.name == "combat_progress"));
        assert!(screen.widgets.iter().any(|w| w.action_key() == "combat_unit:1"));
        assert!(screen.widgets.iter().any(|w| w.action_key() == "combat_unit:11"));
    }

    #[test]
    fn real_gui_landcombatview_loads_shipped_window_flags_and_unit_templates() {
        let Some(dir) = std::env::var_os("HOI4_DIR")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            return;
        };
        let ui = Ui::load(&dir).expect("Ui::load");
        assert!(ui.gui.windows.contains_key(LAND_COMBAT_WINDOW));
        assert!(ui.gui.windows.contains_key(ATTACKER_ENTRY_TEMPLATE));
        assert!(ui.gui.windows.contains_key(DEFENDER_ENTRY_TEMPLATE));
        assert!(ui.gui.windows.contains_key(RESERVE_ENTRY_TEMPLATE));

        let mut sink = MockSink::default();
        let data = sample_combat_data();
        let screen = build_combat_inspector_screen(&ui, &data, (0.0, 0.0, 1280.0, 720.0), &mut sink);

        assert!(screen.text_quads > 0, "expected real BMFont glyphs in landcombatview");
        assert!(screen.widgets.iter().any(|w| w.name == LAND_COMBAT_WINDOW));
        assert!(screen.widgets.iter().any(|w| w.name == "close" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "combat_progress"));

        // Verify both attacker (GER) and defender (POL) flags uploaded via MaskedShield.
        assert!(
            sink.map
                .keys()
                .any(|k| matches!(k, TexKey::Flag(s, tag) if s == "GFX_flag_small2" && tag.starts_with("GER_"))),
            "expected attacker GER GFX_flag_small2 upload"
        );
        assert!(
            sink.map
                .keys()
                .any(|k| matches!(k, TexKey::Flag(s, tag) if s == "GFX_flag_small2" && tag.starts_with("POL_"))),
            "expected defender POL GFX_flag_small2 upload"
        );

        // Verify real shipped terrain banner sprite uploaded (`terrain_urban`).
        assert!(
            sink.map
                .keys()
                .any(|k| matches!(k, TexKey::Sprite(p) if p.contains("terrain_urban"))),
            "expected GFX_terrain_urban sprite upload"
        );

        // Verify frontline & reserve division templates stamped with clickable unit buttons & tooltips.
        for expected_id in ["combat_unit:1", "combat_unit:2", "combat_unit:11", "combat_unit:12"] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == expected_id)
                .unwrap_or_else(|| panic!("missing stamped division widget {expected_id}"));
            assert!(w.is_button);
            assert!(w.tooltip.is_some());
        }
    }
}
