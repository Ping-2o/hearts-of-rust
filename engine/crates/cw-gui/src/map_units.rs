#![allow(dead_code)]
//! Interactive 3D-map unit counters, selection marquee, directional move arrows,
//! and land battle progress bubbles projected from world space into a [`Screen`].
//!
//! Uses shipped HOI4 map sprites (`GFX_onmap_unit_counter`,
//! `GFX_onmap_unit_counter_selected`, `GFX_mapicon_unit_bar_org`,
//! `GFX_mapicon_unit_bar_str`, `GFX_mapicon_land_combat`,
//! `GFX_mapicon_land_combat_frame`, `GFX_flag_small2` / `GFX_mapicon_unit_flag`
//! via [`build_flag_rgba`]) whenever loaded in [`Ui`], with crisp tinted fallbacks
//! for headless unit tests without game assets.

use crate::screens::{Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui};
use crate::ui_bind::{build_flag_rgba, decode_image_file, normalize_tex_path};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef};
use std::collections::{BTreeMap, HashSet};

const SOLID_WHITE_KEY: &str = "__cw_solid_white__";

/// Counter frame dimensions matching `GFX_onmap_unit_counter` (198×27 / 3 frames = 66×27).
const COUNTER_W: f32 = 66.0;
const COUNTER_H: f32 = 27.0;
const STACK_OFFSET_Y: f32 = 29.0;

/// Battle bubble dimensions matching `GFX_mapicon_land_combat` (38×37).
const BATTLE_W: f32 = 38.0;
const BATTLE_H: f32 = 37.0;

/// Display-layer snapshot of a single land division on the 3D map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapDivisionDisplay {
    pub id: u32,
    pub owner: String,
    pub ideology: String,
    pub name: String,
    pub province: u32,
    pub world_pos: [f32; 3],
    pub org_ratio: f32,
    pub strength_ratio: f32,
    pub move_path_world: Vec<[f32; 3]>,
    pub is_friendly: bool,
    pub is_hostile: bool,
    pub in_combat: bool,
}

/// Display-layer snapshot of an active land battle indicator on the 3D map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapBattleDisplay {
    pub battle_id: u32,
    pub province: u32,
    pub world_pos: [f32; 3],
    pub attacker_tag: String,
    pub defender_tag: String,
    pub progress: f32,
    pub player_is_attacker: bool,
}

/// Active unit selection state and optional screen-space box-drag marquee.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitSelection {
    pub selected_ids: Vec<u32>,
    pub box_drag_start: Option<(f32, f32)>,
    pub box_drag_cur: Option<(f32, f32)>,
}

/// Outcome of clicking a map unit counter or battle bubble widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapUnitClickResult {
    None,
    SelectedDivisions(Vec<u32>),
    OpenBattle(u32),
}

/// Project a 3D world position using a column-major `view_proj` matrix
/// (`camera::Mat4::col_major()`) into screen pixel coordinates `(sx, sy)`.
///
/// Returns `None` if `sw <= 0`, `sh <= 0`, the point lies behind the camera
/// (`clip.w <= 0`), or the resulting NDC coordinate falls outside
/// `x, y in [-1, 1]` and `z in [0, 1]` (wgpu clip space).
pub fn project_world_to_screen(
    vp_col_major: [[f32; 4]; 4],
    world: [f32; 3],
    sw: f32,
    sh: f32,
) -> Option<(f32, f32)> {
    if sw <= 0.0 || sh <= 0.0 || !sw.is_finite() || !sh.is_finite() {
        return None;
    }
    let cx = vp_col_major[0][0] * world[0]
        + vp_col_major[1][0] * world[1]
        + vp_col_major[2][0] * world[2]
        + vp_col_major[3][0];
    let cy = vp_col_major[0][1] * world[0]
        + vp_col_major[1][1] * world[1]
        + vp_col_major[2][1] * world[2]
        + vp_col_major[3][1];
    let cz = vp_col_major[0][2] * world[0]
        + vp_col_major[1][2] * world[1]
        + vp_col_major[2][2] * world[2]
        + vp_col_major[3][2];
    let cw = vp_col_major[0][3] * world[0]
        + vp_col_major[1][3] * world[1]
        + vp_col_major[2][3] * world[2]
        + vp_col_major[3][3];

    if !cw.is_finite() || cw <= 1e-6 {
        return None;
    }
    let ndc_x = cx / cw;
    let ndc_y = cy / cw;
    let ndc_z = cz / cw;

    if !ndc_x.is_finite()
        || !ndc_y.is_finite()
        || !ndc_z.is_finite()
        || !(-1.0..=1.0).contains(&ndc_x)
        || !(-1.0..=1.0).contains(&ndc_y)
        || !(0.0..=1.0).contains(&ndc_z)
    {
        return None;
    }

    let sx = (ndc_x * 0.5 + 0.5) * sw;
    let sy = (0.5 - ndc_y * 0.5) * sh;
    Some((sx, sy))
}

/// Return IDs of all friendly divisions whose projected screen coordinates fall
/// inside the axis-aligned box spanning `p0` and `p1`.
pub fn select_units_in_box(
    divs: &[MapDivisionDisplay],
    vp_col_major: [[f32; 4]; 4],
    sw: f32,
    sh: f32,
    p0: (f32, f32),
    p1: (f32, f32),
) -> Vec<u32> {
    let min_x = p0.0.min(p1.0);
    let max_x = p0.0.max(p1.0);
    let min_y = p0.1.min(p1.1);
    let max_y = p0.1.max(p1.1);

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for d in divs {
        if !d.is_friendly {
            continue;
        }
        if let Some((sx, sy)) = project_world_to_screen(vp_col_major, d.world_pos, sw, sh) {
            if sx >= min_x && sx <= max_x && sy >= min_y && sy <= max_y && seen.insert(d.id) {
                out.push(d.id);
            }
        }
    }
    out
}

/// Handle a click on a map unit stack (`map_unit_stack:{owner}:{province}`) or
/// a battle bubble (`map_battle:{battle_id}`), updating `sel` accordingly.
pub fn handle_map_unit_click(
    action_key: &str,
    divs: &[MapDivisionDisplay],
    sel: &mut UnitSelection,
    shift: bool,
) -> MapUnitClickResult {
    if let Some(id_str) = action_key.strip_prefix("map_battle:") {
        if let Ok(battle_id) = id_str.parse::<u32>() {
            return MapUnitClickResult::OpenBattle(battle_id);
        }
        return MapUnitClickResult::None;
    }

    if let Some(rest) = action_key.strip_prefix("map_unit_stack:") {
        let Some((owner, prov_str)) = rest.rsplit_once(':') else {
            return MapUnitClickResult::None;
        };
        let Ok(province) = prov_str.parse::<u32>() else {
            return MapUnitClickResult::None;
        };
        let mut stack_ids: Vec<u32> = Vec::new();
        for d in divs {
            if d.is_friendly && d.owner == owner && d.province == province && !stack_ids.contains(&d.id) {
                stack_ids.push(d.id);
            }
        }
        if stack_ids.is_empty() {
            return MapUnitClickResult::None;
        }

        if shift {
            let all_present = stack_ids.iter().all(|id| sel.selected_ids.contains(id));
            if all_present {
                sel.selected_ids.retain(|id| !stack_ids.contains(id));
            } else {
                for id in stack_ids {
                    if !sel.selected_ids.contains(&id) {
                        sel.selected_ids.push(id);
                    }
                }
            }
        } else {
            sel.selected_ids = stack_ids;
        }
        return MapUnitClickResult::SelectedDivisions(sel.selected_ids.clone());
    }

    MapUnitClickResult::None
}

/// Build the projected screen-space HUD overlay [`Screen`] for all visible unit
/// counter stacks, selected-unit move arrows, land battle bubbles, and the
/// active box-drag selection marquee.
pub fn build_map_units_screen(
    ui: &Ui,
    divs: &[MapDivisionDisplay],
    battles: &[MapBattleDisplay],
    sel: &UnitSelection,
    vp_col_major: [[f32; 4]; 4],
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    let (vw, vh) = viewport;
    if vw <= 0.0 || vh <= 0.0 {
        return screen;
    }

    let solid = solid_tex(sink);
    let sel_set: HashSet<u32> = sel.selected_ids.iter().copied().collect();

    // 1. Directional move arrows for selected divisions (drawn beneath counters).
    draw_move_arrows(&mut screen, divs, &sel_set, vp_col_major, vw, vh, solid);

    // 2. Group divisions deterministically by `(province, owner)` into stacked counters.
    let mut stacks: BTreeMap<(u32, String), Vec<&MapDivisionDisplay>> = BTreeMap::new();
    for d in divs {
        stacks.entry((d.province, d.owner.clone())).or_default().push(d);
    }

    // Track how many owner stacks already occupy each province so co-located armies
    // offset cleanly without overlapping.
    let mut prov_stack_counts: BTreeMap<u32, usize> = BTreeMap::new();
    for ((province, owner), group) in &stacks {
        if group.is_empty() {
            continue;
        }
        let world_pos = average_world_pos(group);
        let Some((sx, sy)) = project_world_to_screen(vp_col_major, world_pos, vw, vh) else {
            continue;
        };
        let slot = prov_stack_counts.entry(*province).or_insert(0);
        let offset_y = (*slot as f32) * STACK_OFFSET_Y;
        *slot += 1;

        draw_unit_counter_stack(
            &mut screen,
            ui,
            *province,
            owner,
            group,
            (sx, sy + offset_y),
            &sel_set,
            sink,
            solid,
        );
    }

    // 3. Active land battle bubbles (drawn above counters so they remain clickable).
    for b in battles {
        let Some((sx, sy)) = project_world_to_screen(vp_col_major, b.world_pos, vw, vh) else {
            continue;
        };
        draw_battle_bubble(&mut screen, ui, b, (sx, sy), sink, solid);
    }

    // 4. Translucent green box-drag selection marquee (topmost, non-blocking).
    if let (Some(p0), Some(p1)) = (sel.box_drag_start, sel.box_drag_cur) {
        draw_selection_marquee(&mut screen, p0, p1, solid);
    }

    screen
}

fn average_world_pos(group: &[&MapDivisionDisplay]) -> [f32; 3] {
    let n = group.len().max(1) as f32;
    let mut acc = [0.0f32; 3];
    for d in group {
        acc[0] += d.world_pos[0];
        acc[1] += d.world_pos[1];
        acc[2] += d.world_pos[2];
    }
    [acc[0] / n, acc[1] / n, acc[2] / n]
}

fn draw_move_arrows(
    screen: &mut Screen,
    divs: &[MapDivisionDisplay],
    sel_set: &HashSet<u32>,
    vp_col_major: [[f32; 4]; 4],
    vw: f32,
    vh: f32,
    solid: TexId,
) {
    for d in divs {
        if !sel_set.contains(&d.id) || d.move_path_world.is_empty() {
            continue;
        }
        let color = if d.in_combat {
            [0.95, 0.34, 0.24, 0.92]
        } else {
            [0.24, 0.90, 0.44, 0.92]
        };

        let mut pts: Vec<(f32, f32)> = Vec::with_capacity(d.move_path_world.len() + 1);
        if let Some(p) = project_world_to_screen(vp_col_major, d.world_pos, vw, vh) {
            pts.push(p);
        }
        for &wp in &d.move_path_world {
            if let Some(p) = project_world_to_screen(vp_col_major, wp, vw, vh) {
                if pts
                    .last()
                    .is_none_or(|prev| (prev.0 - p.0).hypot(prev.1 - p.1) > 1.0)
                {
                    pts.push(p);
                }
            }
        }
        if pts.len() < 2 {
            continue;
        }

        let start_q = screen.quads.len();
        for seg in pts.windows(2) {
            push_line_segment(screen, seg[0], seg[1], 3.0, color, solid);
        }
        // Directional chevron arrowhead at the final destination point.
        let p_prev = pts[pts.len() - 2];
        let p_tip = pts[pts.len() - 1];
        let dx = p_tip.0 - p_prev.0;
        let dy = p_tip.1 - p_prev.1;
        let len = dx.hypot(dy);
        if len > 2.0 {
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;
            let head_len = 10.0;
            let head_half = 5.5;
            let base_x = p_tip.0 - ux * head_len;
            let base_y = p_tip.1 - uy * head_len;
            let left_wing = (base_x + px * head_half, base_y + py * head_half);
            let right_wing = (base_x - px * head_half, base_y - py * head_half);
            push_line_segment(screen, left_wing, p_tip, 2.5, color, solid);
            push_line_segment(screen, right_wing, p_tip, 2.5, color, solid);
        }

        let end_q = screen.quads.len();
        if end_q > start_q {
            screen.widgets.push(ScreenWidget {
                name: format!("move_arrow_{}", d.id),
                kind: "iconType",
                rect: (p_tip.0 - 6.0, p_tip.1 - 6.0, 12.0, 12.0),
                quads: (start_q..end_q).collect(),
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
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_unit_counter_stack(
    screen: &mut Screen,
    ui: &Ui,
    province: u32,
    owner: &str,
    group: &[&MapDivisionDisplay],
    center: (f32, f32),
    sel_set: &HashSet<u32>,
    sink: &mut impl TextureSink,
    solid: TexId,
) {
    let cx = center.0 - COUNTER_W * 0.5;
    let cy = center.1 - COUNTER_H * 0.5;
    let count = group.len();
    let avg_org = (group.iter().map(|d| d.org_ratio.clamp(0.0, 1.0)).sum::<f32>() / count as f32)
        .clamp(0.0, 1.0);
    let avg_str =
        (group.iter().map(|d| d.strength_ratio.clamp(0.0, 1.0)).sum::<f32>() / count as f32)
            .clamp(0.0, 1.0);
    let any_selected = group.iter().any(|d| sel_set.contains(&d.id));
    let is_friendly = group.iter().any(|d| d.is_friendly);
    let is_hostile = group.iter().any(|d| d.is_hostile);
    let ideology = group[0].ideology.as_str();

    // Frame 0 = friendly, 1 = neutral/allied, 2 = hostile (`GFX_onmap_unit_counter`, 3 frames).
    let frame = if is_hostile {
        2
    } else if is_friendly {
        0
    } else {
        1
    };
    let fallback_bg = if is_hostile {
        [0.46, 0.14, 0.14, 0.94]
    } else if is_friendly {
        [0.15, 0.28, 0.20, 0.94]
    } else {
        [0.20, 0.24, 0.30, 0.94]
    };

    let (mut widget_quads, frames, frame_dir_y) = push_sprite_frame_or_fill(
        screen,
        ui,
        "GFX_onmap_unit_counter",
        frame,
        (cx, cy),
        (COUNTER_W, COUNTER_H),
        fallback_bg,
        [1.0; 4],
        sink,
        solid,
    );

    // Subtle dark frame border for legibility when using synthetic fallback.
    if frames == 1 && !ui.gfx.sprites.contains_key("GFX_onmap_unit_counter") {
        push_border(
            screen,
            (cx, cy),
            (COUNTER_W, COUNTER_H),
            1.0,
            [0.08, 0.10, 0.12, 0.95],
            solid,
        );
    }

    // Small country flag (`GFX_flag_small2` / `GFX_mapicon_unit_flag` via `build_flag_rgba`).
    let flag_rect = (cx + 4.0, cy + 6.0, 20.0, 14.0);
    if let Some((flag_tex, _, _)) = resolve_unit_flag(ui, owner, ideology, sink) {
        screen.quads.push(ScreenQuad {
            pos: (flag_rect.0, flag_rect.1),
            size: (flag_rect.2, flag_rect.3),
            texture: flag_tex,
            uv: (0.0, 0.0, 1.0, 1.0),
            color: [1.0; 4],
            desat: 0.0,
            scissor: None,
        });
    } else {
        let flag_fallback = if is_hostile {
            [0.72, 0.20, 0.18, 1.0]
        } else if is_friendly {
            [0.26, 0.56, 0.36, 1.0]
        } else {
            [0.44, 0.50, 0.62, 1.0]
        };
        push_rect(
            screen,
            (flag_rect.0, flag_rect.1),
            (flag_rect.2, flag_rect.3),
            flag_fallback,
            solid,
        );
    }

    // Vertical organization (green) and strength (orange) bars matching `mapicons.gui`.
    draw_vertical_stat_bar(
        screen,
        ui,
        "GFX_mapicon_unit_bar_org",
        (cx + 26.0, cy + 5.0, 3.0, 17.0),
        avg_org,
        [0.22, 0.84, 0.30, 1.0],
        sink,
        solid,
    );
    draw_vertical_stat_bar(
        screen,
        ui,
        "GFX_mapicon_unit_bar_str",
        (cx + 30.0, cy + 5.0, 3.0, 17.0),
        avg_str,
        [0.94, 0.60, 0.16, 1.0],
        sink,
        solid,
    );

    // Division stack count badge (`"1"`, `"3"`, etc.).
    let count_str = count.to_string();
    push_text_bmfont(
        screen,
        ui,
        &["Main_14", "hoi_16mbs", "hoi_18mbs"],
        &count_str,
        (cx + 34.0, cy + 5.0),
        (28.0, 17.0),
        "center",
        "center",
        [0.96, 0.96, 0.92, 1.0],
        sink,
    );

    // Golden highlight border + shipped selection overlay when any division in stack is selected.
    if any_selected {
        if let Some(((sel_tex, _, _), _)) = resolve_sprite(ui, "GFX_onmap_unit_counter_selected", sink)
        {
            widget_quads.push(screen.quads.len());
            screen.quads.push(ScreenQuad {
                pos: (cx - 1.0, cy - 0.5),
                size: (COUNTER_W + 2.0, COUNTER_H + 1.0),
                texture: sel_tex,
                uv: (0.0, 0.0, 1.0, 1.0),
                color: [1.0, 0.92, 0.45, 1.0],
                desat: 0.0,
                scissor: None,
            });
        }
        push_border(
            screen,
            (cx - 1.5, cy - 1.5),
            (COUNTER_W + 3.0, COUNTER_H + 3.0),
            2.0,
            [0.98, 0.82, 0.22, 0.98],
            solid,
        );
    }

    let tooltip = build_stack_tooltip(owner, group);
    screen.widgets.push(ScreenWidget {
        name: format!("unit_stack_{owner}_{province}"),
        kind: "buttonType",
        rect: (cx, cy, COUNTER_W, COUNTER_H),
        quads: widget_quads,
        frames,
        frame,
        frame_dir_y,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: Some(format!("map_unit_stack:{owner}:{province}")),
        tooltip: Some(tooltip),
    });
}

fn build_stack_tooltip(owner: &str, group: &[&MapDivisionDisplay]) -> (String, Vec<String>) {
    let title = if group.len() == 1 {
        let d = group[0];
        if d.name.is_empty() {
            format!("{owner} — 1 Division")
        } else {
            format!("{} ({owner})", d.name)
        }
    } else {
        format!("{owner} — {} Divisions", group.len())
    };
    const MAX_ROWS: usize = 12;
    let mut lines = Vec::with_capacity(group.len().min(MAX_ROWS) + 1);
    for d in group.iter().take(MAX_ROWS) {
        let org_pct = (d.org_ratio.clamp(0.0, 1.0) * 100.0).round() as u32;
        let str_pct = (d.strength_ratio.clamp(0.0, 1.0) * 100.0).round() as u32;
        let label = if d.name.is_empty() {
            format!("Division #{}", d.id)
        } else {
            d.name.clone()
        };
        let suffix = if d.in_combat { " [Combat]" } else { "" };
        lines.push(format!("{label} — Org {org_pct}% | Str {str_pct}%{suffix}"));
    }
    if group.len() > MAX_ROWS {
        lines.push(format!("... and {} more", group.len() - MAX_ROWS));
    }
    (title, lines)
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

fn battle_bubble_color(player_ratio: f32) -> [f32; 4] {
    if player_ratio > 0.55 {
        [0.20, 0.78, 0.28, 0.96] // winning (>55%): green
    } else if player_ratio >= 0.45 {
        [0.92, 0.78, 0.18, 0.96] // contested (45-55%): yellow
    } else {
        [0.86, 0.22, 0.20, 0.96] // losing (<45%): red
    }
}

fn draw_battle_bubble(
    screen: &mut Screen,
    ui: &Ui,
    battle: &MapBattleDisplay,
    center: (f32, f32),
    sink: &mut impl TextureSink,
    solid: TexId,
) {
    let raw_ratio = normalize_progress_ratio(battle.progress);
    let player_ratio = if battle.player_is_attacker {
        raw_ratio
    } else {
        1.0 - raw_ratio
    };
    let pct_int = (player_ratio * 100.0).round().clamp(0.0, 100.0) as u32;
    let tint = battle_bubble_color(player_ratio);

    let bx = center.0 - BATTLE_W * 0.5;
    let by = center.1 - BATTLE_H - 6.0;

    let (mut quads, frames, frame_dir_y) = push_sprite_frame_or_fill(
        screen,
        ui,
        "GFX_mapicon_land_combat",
        0,
        (bx, by),
        (BATTLE_W, BATTLE_H),
        tint,
        tint,
        sink,
        solid,
    );

    if let Some(((frame_tex, _, _), def)) = resolve_sprite(ui, "GFX_mapicon_land_combat_frame", sink)
    {
        let fcount = def.no_of_frames().max(1);
        let dir_y = def.frame_dir_y();
        let uv = frame_uv(0, fcount, dir_y);
        quads.push(screen.quads.len());
        screen.quads.push(ScreenQuad {
            pos: (bx, by),
            size: (BATTLE_W, BATTLE_H),
            texture: frame_tex,
            uv,
            color: [1.0; 4],
            desat: 0.0,
            scissor: None,
        });
    } else {
        push_border(
            screen,
            (bx, by),
            (BATTLE_W, BATTLE_H),
            1.5,
            [0.08, 0.09, 0.10, 0.96],
            solid,
        );
    }

    let pct_text = format!("{pct_int}%");
    push_text_bmfont(
        screen,
        ui,
        &["hoi_16mbs", "Main_14", "hoi_18mbs"],
        &pct_text,
        (bx + 2.0, by + 13.0),
        (BATTLE_W - 4.0, 20.0),
        "center",
        "center",
        [0.98, 0.98, 0.96, 1.0],
        sink,
    );

    let role = if battle.player_is_attacker {
        "Attacking"
    } else {
        "Defending"
    };
    let tooltip = (
        format!("Battle: {} vs {}", battle.attacker_tag, battle.defender_tag),
        vec![
            format!("Province #{} ({role})", battle.province),
            format!("Progress: {pct_int}%"),
            "Click to inspect combat".to_string(),
        ],
    );

    screen.widgets.push(ScreenWidget {
        name: format!("battle_bubble_{}", battle.battle_id),
        kind: "buttonType",
        rect: (bx, by, BATTLE_W, BATTLE_H),
        quads,
        frames,
        frame: 0,
        frame_dir_y,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: Some(format!("map_battle:{}", battle.battle_id)),
        tooltip: Some(tooltip),
    });
}

fn draw_selection_marquee(screen: &mut Screen, p0: (f32, f32), p1: (f32, f32), solid: TexId) {
    let x = p0.0.min(p1.0);
    let y = p0.1.min(p1.1);
    let w = (p0.0 - p1.0).abs();
    let h = (p0.1 - p1.1).abs();
    if w < 1.0 || h < 1.0 {
        return;
    }
    let start_q = screen.quads.len();
    push_rect(screen, (x, y), (w, h), [0.22, 0.85, 0.36, 0.18], solid);
    push_border(screen, (x, y), (w, h), 2.0, [0.30, 0.95, 0.45, 0.92], solid);
    let end_q = screen.quads.len();
    screen.widgets.push(ScreenWidget {
        name: "unit_selection_marquee".to_string(),
        kind: "containerWindowType",
        rect: (x, y, w, h),
        quads: (start_q..end_q).collect(),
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

fn push_border(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    t: f32,
    color: [f32; 4],
    tex: TexId,
) {
    let (x, y) = pos;
    let (w, h) = size;
    push_rect(screen, (x, y), (w, t), color, tex);
    push_rect(screen, (x, y + h - t), (w, t), color, tex);
    push_rect(screen, (x, y + t), (t, (h - 2.0 * t).max(0.0)), color, tex);
    push_rect(
        screen,
        (x + w - t, y + t),
        (t, (h - 2.0 * t).max(0.0)),
        color,
        tex,
    );
}

fn push_line_segment(
    screen: &mut Screen,
    p0: (f32, f32),
    p1: (f32, f32),
    thickness: f32,
    color: [f32; 4],
    tex: TexId,
) {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let dist = dx.hypot(dy);
    if dist < 0.5 {
        return;
    }
    let t = thickness.max(1.0);
    let steps = ((dist / (t * 0.65).max(1.5)).ceil() as usize).clamp(1, 256);
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let px = p0.0 + dx * frac - t * 0.5;
        let py = p0.1 + dy * frac - t * 0.5;
        push_rect(screen, (px, py), (t, t), color, tex);
    }
}

fn frame_uv(frame: u32, frames: u32, dir_y: bool) -> (f32, f32, f32, f32) {
    if frames <= 1 {
        return (0.0, 0.0, 1.0, 1.0);
    }
    let f = frame.min(frames - 1) as f32;
    let step = 1.0 / frames as f32;
    if dir_y {
        (0.0, f * step, 1.0, (f + 1.0) * step)
    } else {
        (f * step, 0.0, (f + 1.0) * step, 1.0)
    }
}

fn resolve_sprite<'a>(
    ui: &'a Ui,
    sprite_name: &str,
    sink: &mut impl TextureSink,
) -> Option<((TexId, u32, u32), &'a SpriteDef)> {
    let def = ui.gfx.sprites.get(sprite_name)?;
    let rel = def.texture().or_else(|| def.texture_file1())?;
    let path = normalize_tex_path(&ui.game_dir, rel)?;
    let key = TexKey::Sprite(path.to_string_lossy().into_owned());
    let tex = if let Some(hit) = sink.get(&key) {
        hit
    } else {
        let rgba = decode_image_file(&path)?;
        sink.upload(key, &rgba)
    };
    Some((tex, def))
}

fn resolve_unit_flag(
    ui: &Ui,
    owner: &str,
    ideology: &str,
    sink: &mut impl TextureSink,
) -> Option<(TexId, u32, u32)> {
    if owner.is_empty() {
        return None;
    }
    let key = TexKey::Flag(
        "map_unit_flag".to_string(),
        format!("{owner}_{ideology}"),
    );
    if let Some(hit) = sink.get(&key) {
        return Some(hit);
    }
    let candidates = [
        (
            "GFX_flag_small2",
            "gfx/interface/flag_overlay_small.dds",
            "gfx/interface/shield_small_mask.tga",
        ),
        (
            "GFX_mapicon_unit_flag",
            "gfx/interface/onmap_unit_flag_overlay.dds",
            "gfx/interface/onmap_unit_flag_mask.tga",
        ),
    ];
    for (sprite_name, default_ov, default_mask) in candidates {
        let (ov, mask) = match ui.gfx.sprites.get(sprite_name) {
            Some(def) => (
                def.texture_file1().unwrap_or(default_ov),
                def.texture_file2().unwrap_or(default_mask),
            ),
            None => (default_ov, default_mask),
        };
        if let Some(rgba) = build_flag_rgba(&ui.game_dir, ov, mask, owner, ideology) {
            return Some(sink.upload(key, &rgba));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn push_sprite_frame_or_fill(
    screen: &mut Screen,
    ui: &Ui,
    sprite_name: &str,
    frame: u32,
    pos: (f32, f32),
    size: (f32, f32),
    fallback_color: [f32; 4],
    sprite_tint: [f32; 4],
    sink: &mut impl TextureSink,
    solid: TexId,
) -> (Vec<usize>, u32, bool) {
    if let Some(((tex_id, _, _), def)) = resolve_sprite(ui, sprite_name, sink) {
        let frames = def.no_of_frames().max(1);
        let dir_y = def.frame_dir_y();
        let uv = frame_uv(frame, frames, dir_y);
        let qi = screen.quads.len();
        screen.quads.push(ScreenQuad {
            pos,
            size,
            texture: tex_id,
            uv,
            color: sprite_tint,
            desat: 0.0,
            scissor: None,
        });
        return (vec![qi], frames, dir_y);
    }
    let qi = push_rect(screen, pos, size, fallback_color, solid);
    (vec![qi], 1, false)
}

#[allow(clippy::too_many_arguments)]
fn draw_vertical_stat_bar(
    screen: &mut Screen,
    ui: &Ui,
    sprite_name: &str,
    rect: (f32, f32, f32, f32),
    ratio: f32,
    fallback_color: [f32; 4],
    sink: &mut impl TextureSink,
    solid: TexId,
) {
    let (x, y, w, h) = rect;
    push_rect(screen, (x, y), (w, h), [0.06, 0.07, 0.08, 0.90], solid);
    let fill = ratio.clamp(0.0, 1.0);
    if fill <= 0.0 {
        return;
    }
    let fill_h = (h * fill).max(1.0);
    let fy = y + (h - fill_h);
    if let Some(((tex_id, _, _), _)) = resolve_sprite(ui, sprite_name, sink) {
        screen.quads.push(ScreenQuad {
            pos: (x, fy),
            size: (w, fill_h),
            texture: tex_id,
            uv: (0.0, 1.0 - fill, 1.0, 1.0),
            color: [1.0; 4],
            desat: 0.0,
            scissor: None,
        });
    } else {
        push_rect(screen, (x, fy), (w, fill_h), fallback_color, solid);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_text_bmfont(
    screen: &mut Screen,
    ui: &Ui,
    font_candidates: &[&str],
    text: &str,
    pos: (f32, f32),
    size: (f32, f32),
    halign: &str,
    valign: &str,
    color: [f32; 4],
    sink: &mut impl TextureSink,
) {
    if text.is_empty() {
        return;
    }
    let Some((font_name, loaded)) = font_candidates
        .iter()
        .find_map(|&name| ui.load_font_uploaded(name, sink).map(|lf| (name, lf)))
    else {
        return;
    };
    let font = &loaded.font;
    let palette = ui.fonts.palette_for(font_name);
    let lh = font.line_height().max(1) as f32;
    let mut glyphs: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    for run in styled_runs(text) {
        let c = run
            .color
            .and_then(|k| palette.get(&k))
            .map(|rgb| {
                [
                    rgb[0] as f32 / 255.0,
                    rgb[1] as f32 / 255.0,
                    rgb[2] as f32 / 255.0,
                    color[3],
                ]
            })
            .unwrap_or(color);
        for ch in run.text.chars() {
            if let Some((si, g)) = font.glyph(ch) {
                glyphs.push((ch, c, si, g.xadvance as f32));
            }
        }
    }
    if glyphs.is_empty() {
        return;
    }
    let lw: f32 = glyphs.iter().map(|(_, _, _, a)| *a).sum();
    let mut pen = match halign {
        "center" => pos.0 + (size.0 - lw) * 0.5,
        "right" => pos.0 + (size.0 - lw),
        _ => pos.0,
    };
    let ly = match valign {
        "center" => pos.1 + (size.1 - lh) * 0.5,
        "bottom" => pos.1 + (size.1 - lh),
        _ => pos.1,
    };
    for (ch, col, si, adv) in glyphs {
        if let Some(g) = font.sources[si].glyph(ch as u32) {
            if g.w > 0 && g.h > 0 {
                if let Some(&(tex_id, pw_u, ph_u)) = loaded
                    .page_tex
                    .get(si)
                    .and_then(|sp| sp.get(g.page as usize))
                {
                    let (pw, ph) = (pw_u as f32, ph_u as f32);
                    screen.quads.push(ScreenQuad {
                        pos: (pen + g.xoffset as f32, ly + g.yoffset as f32),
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
                        scissor: None,
                    });
                    screen.text_quads += 1;
                }
            }
        }
        pen += adv;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Mat4};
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

    fn sample_div(id: u32, owner: &str, prov: u32, pos: [f32; 3], friendly: bool) -> MapDivisionDisplay {
        MapDivisionDisplay {
            id,
            owner: owner.to_string(),
            ideology: "fascism".to_string(),
            name: format!("{id}. Infanterie-Division"),
            province: prov,
            world_pos: pos,
            org_ratio: 0.85,
            strength_ratio: 0.92,
            move_path_world: Vec::new(),
            is_friendly: friendly,
            is_hostile: !friendly,
            in_combat: false,
        }
    }

    #[test]
    fn project_world_to_screen_front_behind_and_outside_ndc() {
        let cam = Camera::new(5632.0, 2048.0);
        let vp = cam.view_proj(16.0 / 9.0).col_major();
        let tgt = cam.ground_target();

        // Ground target projects right near screen center (640, 360).
        let (sx, sy) =
            project_world_to_screen(vp, tgt, 1280.0, 720.0).expect("ground target visible");
        assert!((sx - 640.0).abs() < 2.0, "expected ~640, got {sx}");
        assert!((sy - 360.0).abs() < 2.0, "expected ~360, got {sy}");

        // Point behind camera (+Z for yaw=0 looking -Z) returns None.
        let behind = [cam.pos[0], 0.0, cam.pos[2] + 600.0];
        assert_eq!(project_world_to_screen(vp, behind, 1280.0, 720.0), None);

        // Point well outside horizontal NDC returns None.
        let far_left = [tgt[0] - 10_000.0, 0.0, tgt[2]];
        assert_eq!(project_world_to_screen(vp, far_left, 1280.0, 720.0), None);
        let id_vp = Mat4::identity().col_major();
        assert_eq!(project_world_to_screen(id_vp, [1.05, 0.0, 0.5], 1280.0, 720.0), None);
        assert_eq!(project_world_to_screen(id_vp, [0.0, -1.05, 0.5], 1280.0, 720.0), None);
        assert_eq!(project_world_to_screen(id_vp, [0.0, 0.0, -0.1], 1280.0, 720.0), None);

        // Invalid viewport dimensions return None.
        assert_eq!(project_world_to_screen(vp, tgt, 0.0, 720.0), None);
    }

    #[test]
    fn stack_grouping_counters_tooltips_and_move_arrows() {
        let ui = empty_ui();
        let mut sink = MockSink::default();
        let id_vp = Mat4::identity().col_major();

        let mut d1 = sample_div(1, "GER", 6521, [0.0, 0.0, 0.5], true);
        d1.move_path_world = vec![[0.25, 0.1, 0.5], [0.5, 0.2, 0.5]];
        let d2 = sample_div(2, "GER", 6521, [0.0, 0.0, 0.5], true);
        let d3 = sample_div(3, "POL", 6521, [0.0, 0.0, 0.5], false);

        let sel = UnitSelection {
            selected_ids: vec![1],
            box_drag_start: Some((100.0, 120.0)),
            box_drag_cur: Some((260.0, 220.0)),
        };

        let screen = build_map_units_screen(
            &ui,
            &[d1, d2, d3],
            &[],
            &sel,
            id_vp,
            (1280.0, 720.0),
            &mut sink,
        );

        let ger = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "map_unit_stack:GER:6521")
            .expect("GER stack widget");
        let pol = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "map_unit_stack:POL:6521")
            .expect("POL stack widget");
        assert!(ger.is_button && pol.is_button);
        // Same province, two owners -> offset vertically so they don't overlap.
        assert!((pol.rect.1 - ger.rect.1).abs() >= STACK_OFFSET_Y - 0.5);

        let (title, lines) = ger.tooltip.as_ref().expect("GER tooltip");
        assert!(title.contains("2 Divisions"));
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("Org 85%") && lines[0].contains("Str 92%"));

        // Move arrow & selection marquee widgets emitted.
        assert!(screen.widgets.iter().any(|w| w.name == "move_arrow_1"));
        let marquee = screen
            .widgets
            .iter()
            .find(|w| w.name == "unit_selection_marquee")
            .expect("marquee widget");
        assert_eq!(marquee.rect, (100.0, 120.0, 160.0, 100.0));
        assert!(marquee.always_transparent);
    }

    #[test]
    fn select_units_in_box_filters_friendly_and_handles_reversed_corners() {
        let id_vp = Mat4::identity().col_major();
        // With identity VP on 1000x1000:
        // [0.0, 0.0, 0.5] -> (500, 500)
        // [0.2, 0.0, 0.5] -> (600, 500)
        // [-0.8, 0.0, 0.5] -> (100, 500)
        let divs = vec![
            sample_div(10, "GER", 1, [0.0, 0.0, 0.5], true),
            sample_div(11, "POL", 2, [0.0, 0.0, 0.5], false), // hostile -> ignored
            sample_div(12, "GER", 3, [0.2, 0.0, 0.5], true),
            sample_div(13, "GER", 4, [-0.8, 0.0, 0.5], true), // outside box
        ];
        // Dragging bottom-right to top-left must still work.
        let picked = select_units_in_box(
            &divs,
            id_vp,
            1000.0,
            1000.0,
            (650.0, 550.0),
            (450.0, 450.0),
        );
        assert_eq!(picked, vec![10, 12]);
    }

    #[test]
    fn handle_map_unit_click_selects_stacks_toggles_shift_and_opens_battles() {
        let divs = vec![
            sample_div(1, "GER", 100, [0.0, 0.0, 0.5], true),
            sample_div(2, "GER", 100, [0.0, 0.0, 0.5], true),
            sample_div(3, "GER", 200, [0.1, 0.0, 0.5], true),
            sample_div(4, "POL", 300, [0.2, 0.0, 0.5], false),
        ];
        let mut sel = UnitSelection::default();

        assert_eq!(
            handle_map_unit_click("map_unit_stack:GER:100", &divs, &mut sel, false),
            MapUnitClickResult::SelectedDivisions(vec![1, 2])
        );
        assert_eq!(
            handle_map_unit_click("map_unit_stack:GER:200", &divs, &mut sel, true),
            MapUnitClickResult::SelectedDivisions(vec![1, 2, 3])
        );
        // Shift-clicking already-selected stack removes it.
        assert_eq!(
            handle_map_unit_click("map_unit_stack:GER:100", &divs, &mut sel, true),
            MapUnitClickResult::SelectedDivisions(vec![3])
        );
        // Hostile stack is not selectable.
        assert_eq!(
            handle_map_unit_click("map_unit_stack:POL:300", &divs, &mut sel, false),
            MapUnitClickResult::None
        );
        // Battle bubble click opens battle inspector.
        assert_eq!(
            handle_map_unit_click("map_battle:42", &divs, &mut sel, false),
            MapUnitClickResult::OpenBattle(42)
        );
    }

    #[test]
    fn battle_bubble_emits_clickable_widget_and_color_buckets() {
        assert_eq!(battle_bubble_color(0.70)[1] > battle_bubble_color(0.70)[0], true); // green
        assert_eq!(battle_bubble_color(0.50)[0] > 0.8 && battle_bubble_color(0.50)[1] > 0.7, true); // yellow
        assert_eq!(battle_bubble_color(0.25)[0] > battle_bubble_color(0.25)[1], true); // red

        let ui = empty_ui();
        let mut sink = MockSink::default();
        let id_vp = Mat4::identity().col_major();
        let battles = vec![MapBattleDisplay {
            battle_id: 77,
            province: 6521,
            world_pos: [0.0, 0.0, 0.5],
            attacker_tag: "GER".into(),
            defender_tag: "POL".into(),
            progress: 0.68,
            player_is_attacker: true,
        }];
        let screen = build_map_units_screen(
            &ui,
            &[],
            &battles,
            &UnitSelection::default(),
            id_vp,
            (1280.0, 720.0),
            &mut sink,
        );
        let bw = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "map_battle:77")
            .expect("battle bubble widget");
        assert!(bw.is_button);
        let (title, lines) = bw.tooltip.as_ref().expect("battle tooltip");
        assert!(title.contains("GER") && title.contains("POL"));
        assert!(lines.iter().any(|l| l.contains("68%")));
    }

    #[test]
    fn real_hoi4_sprites_upload_for_map_counters_and_battles() {
        let Some(dir) = std::env::var_os("HOI4_DIR")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            return;
        };
        let ui = Ui::load(&dir).expect("Ui::load");
        let mut sink = MockSink::default();
        let id_vp = Mat4::identity().col_major();
        let divs = vec![sample_div(1, "GER", 6521, [0.0, 0.0, 0.5], true)];
        let battles = vec![MapBattleDisplay {
            battle_id: 9,
            province: 6521,
            world_pos: [0.1, 0.0, 0.5],
            attacker_tag: "GER".into(),
            defender_tag: "POL".into(),
            progress: 0.68,
            player_is_attacker: true,
        }];
        let sel = UnitSelection {
            selected_ids: vec![1],
            ..Default::default()
        };
        let screen =
            build_map_units_screen(&ui, &divs, &battles, &sel, id_vp, (1280.0, 720.0), &mut sink);
        assert!(screen.text_quads > 0, "expected real BMFont count + battle % glyphs");
        assert!(
            sink.map.keys().any(|k| matches!(k, TexKey::Flag(s, _) if s == "map_unit_flag")),
            "expected real build_flag_rgba country flag texture"
        );
        assert!(
            sink.map
                .keys()
                .any(|k| matches!(k, TexKey::Sprite(p) if p.contains("onmap_unit_counter"))),
            "expected shipped GFX_onmap_unit_counter sprite texture"
        );
        assert!(
            sink.map
                .keys()
                .any(|k| matches!(k, TexKey::Sprite(p) if p.contains("mapicon_land_combat"))),
            "expected shipped GFX_mapicon_land_combat sprite texture"
        );
    }
}
