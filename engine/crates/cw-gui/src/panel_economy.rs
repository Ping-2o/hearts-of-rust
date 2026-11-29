//! Interactive Production (`countryproductionlineview`) and Construction
//! (`countryconstructionsview`) panels built directly on [`Screen`] with
//! HOI4 `.gfx` sprites, BMFont text, and clickable action widgets.

use crate::screens::{Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui, UiViewState};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef, SpriteKind};
use cw_world::runtime::BASE_FACTORY_SPEED_MIL;

const SOLID_TEX_KEY: &str = "__cw_solid_white__";

/// Catalog of producible military equipment `(id, fallback_label, required_tech)`.
const EQUIPMENT_CATALOG: &[(&str, &str, Option<&str>)] = &[
    ("infantry_equipment_1", "Infantry Equipment I", None),
    ("support_equipment_1", "Support Equipment", Some("tech_support")),
    ("artillery_equipment_1", "Towed Artillery", Some("gw_artillery")),
    ("motorized_equipment_1", "Motorized", Some("motorised_infantry")),
    ("light_tank_equipment_1", "Light Tank I", Some("gwtank")),
    ("medium_tank_equipment_1", "Medium Tank I", Some("basic_medium_tank")),
    ("fighter_equipment_1", "Fighter I", Some("fighter1")),
    ("CAS_equipment_1", "Close Air Support I", Some("CAS1")),
    ("tac_bomber_equipment_1", "Tactical Bomber I", Some("tactical_bomber1")),
    ("anti_tank_equipment_1", "Anti-Tank I", Some("interwar_antitank")),
    ("anti_air_equipment_1", "Anti-Air I", Some("interwar_antiair")),
];

/// Palette of constructible state buildings `(id, fallback_label)`.
const BUILDING_PALETTE: &[(&str, &str)] = &[
    ("industrial_complex", "Civilian Factory"),
    ("arms_factory", "Military Factory"),
    ("dockyard", "Naval Dockyard"),
    ("infrastructure", "Infrastructure"),
    ("air_base", "Air Base"),
    ("bunker", "Land Fort"),
    ("anti_air_building", "Anti-Air"),
];

// ---------------------------------------------------------------------------
// Production Panel
// ---------------------------------------------------------------------------

/// Transient UI state for the interactive Production panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProductionPanelState {
    pub scroll_y: f32,
    pub show_add_picker: bool,
}

/// Action emitted by clicking a widget in the Production panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProductionAction {
    None,
    ChangeFactories { line: usize, delta: i32 },
    RemoveLine(usize),
    ToggleAddPicker,
    AddLine(String),
    Close,
}

/// Route a widget click inside the Production panel to a [`ProductionAction`].
pub fn handle_production_click(
    widget_name: &str,
    panel: &mut ProductionPanelState,
) -> ProductionAction {
    if widget_name == "prod_add_toggle" {
        panel.show_add_picker = !panel.show_add_picker;
        return ProductionAction::ToggleAddPicker;
    }
    if let Some(rest) = widget_name.strip_prefix("prod_dec:") {
        if let Ok(line) = rest.parse::<usize>() {
            return ProductionAction::ChangeFactories { line, delta: -1 };
        }
        return ProductionAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("prod_inc:") {
        if let Ok(line) = rest.parse::<usize>() {
            return ProductionAction::ChangeFactories { line, delta: 1 };
        }
        return ProductionAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("prod_del:") {
        if let Ok(line) = rest.parse::<usize>() {
            return ProductionAction::RemoveLine(line);
        }
        return ProductionAction::None;
    }
    if let Some(eq_id) = widget_name.strip_prefix("prod_add:") {
        if !eq_id.is_empty() {
            panel.show_add_picker = false;
            return ProductionAction::AddLine(eq_id.to_string());
        }
        return ProductionAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        panel.show_add_picker = false;
        return ProductionAction::Close;
    }
    ProductionAction::None
}

/// Build the interactive Production panel [`Screen`] for `tag`.
pub fn build_production_screen(
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    panel: &ProductionPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let solid = solid_tex(sink);
    let (mut screen, bounds) = load_or_build_shell(
        ui,
        "countryproductionlineview",
        "PRODUCTION",
        (vw, vh),
        sink,
        solid,
    );

    let (px, py, pw, ph) = bounds;
    let pad = 14.0;
    let inner_x = px + pad;
    let inner_w = (pw - 2.0 * pad).max(160.0);

    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let lines = country_state
        .map(|s| s.production_lines.as_slice())
        .unwrap_or(&[]);

    let total_mil = count_country_buildings(world, tag, "arms_factory");
    let assigned_mil: i64 = lines
        .iter()
        .map(|l| l.active_factories.max(l.requested_factories).max(0))
        .sum();
    let free_mil = (total_mil - assigned_mil).max(0);

    // Summary bar + "Add Military Line" button.
    let bar_y = py + 52.0;
    let bar_h = 34.0;
    push_rect(
        &mut screen,
        (inner_x, bar_y),
        (inner_w, bar_h),
        [0.09, 0.11, 0.13, 0.90],
        None,
        solid,
    );
    let summary = format!("Military Factories: {assigned_mil}/{total_mil}  ({free_mil} Free)");
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs", "hoi_20b"],
        &summary,
        (inner_x + 8.0, bar_y + 4.0),
        ((inner_w - 178.0).max(60.0), bar_h - 8.0),
        "left",
        "center",
        false,
        Some([0.92, 0.90, 0.84, 1.0]),
        None,
        sink,
    );

    let add_w = 162.0_f32.min(inner_w * 0.45);
    let add_x = inner_x + inner_w - add_w - 4.0;
    let add_y = bar_y + 3.0;
    let add_h = bar_h - 6.0;
    let add_col = if panel.show_add_picker {
        [0.34, 0.42, 0.24, 0.96]
    } else {
        [0.20, 0.28, 0.22, 0.96]
    };
    let (add_quads, add_frames, add_dir_y) = push_sprite_or_fill(
        &mut screen,
        ui,
        &["GFX_button_148x34"],
        (add_x, add_y),
        (add_w, add_h),
        add_col,
        None,
        sink,
        solid,
    );
    push_border(&mut screen, (add_x, add_y), (add_w, add_h), 1.0, [0.56, 0.64, 0.46, 0.95], None, solid);
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        "Add Military Line",
        (add_x + 4.0, add_y + 2.0),
        (add_w - 8.0, add_h - 4.0),
        "center",
        "center",
        false,
        Some([0.96, 0.95, 0.90, 1.0]),
        None,
        sink,
    );
    screen.widgets.push(ScreenWidget {
        name: "prod_add_toggle".into(),
        kind: "buttonType",
        rect: (add_x, add_y, add_w, add_h),
        quads: add_quads,
        frames: add_frames,
        frame: 0,
        frame_dir_y: add_dir_y,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // Scrollable production line rows.
    let list_y = bar_y + bar_h + 10.0;
    let list_h = (py + ph - pad - list_y).max(60.0);
    let scissor = Some(rect_to_scissor((inner_x, list_y, inner_w, list_h), (vw, vh)));

    if lines.is_empty() {
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "No active military production lines. Click 'Add Military Line' to begin.",
            (inner_x + 10.0, list_y + 18.0),
            (inner_w - 20.0, 48.0),
            "center",
            "top",
            true,
            Some([0.74, 0.75, 0.78, 1.0]),
            scissor,
            sink,
        );
    }

    let row_h = 66.0;
    let row_gap = 6.0;
    let scroll = panel.scroll_y.max(0.0);

    for (i, line) in lines.iter().enumerate() {
        let ry = list_y + i as f32 * (row_h + row_gap) - scroll;
        if ry + row_h < list_y || ry > list_y + list_h {
            continue;
        }
        push_rect(
            &mut screen,
            (inner_x, ry),
            (inner_w, row_h),
            [0.14, 0.16, 0.19, 0.94],
            scissor,
            solid,
        );
        push_border(
            &mut screen,
            (inner_x, ry),
            (inner_w, row_h),
            1.0,
            [0.34, 0.37, 0.42, 0.90],
            scissor,
            solid,
        );

        let eq_name = localize_or_pretty(ui, &line.equipment);
        let daily_out = if line.speed > 0.0 {
            line.speed
        } else {
            let cost = if line.cost > 0.0 { line.cost } else { 1.0 };
            (line.active_factories.max(0) as f64 * BASE_FACTORY_SPEED_MIL * line.efficiency.max(0.0)) / cost
        };
        let eff_ratio = line.efficiency.clamp(0.0, 1.0) as f32;

        // Top row text: equipment name + daily output.
        let controls_w = 136.0;
        let text_w = (inner_w - controls_w - 18.0).max(80.0);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            &eq_name,
            (inner_x + 10.0, ry + 6.0),
            (text_w, 22.0),
            "left",
            "center",
            false,
            Some([0.95, 0.94, 0.88, 1.0]),
            scissor,
            sink,
        );
        let output_str = format!("{daily_out:.2}/day  |  Eff: {:.0}%", eff_ratio * 100.0);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &output_str,
            (inner_x + 10.0, ry + 26.0),
            (text_w, 18.0),
            "left",
            "center",
            false,
            Some([0.76, 0.84, 0.72, 1.0]),
            scissor,
            sink,
        );

        // Efficiency progress bar.
        let bar_x = inner_x + 10.0;
        let ebar_y = ry + 48.0;
        let ebar_w = text_w.min(260.0);
        let ebar_h = 10.0;
        push_rect(&mut screen, (bar_x, ebar_y), (ebar_w, ebar_h), [0.06, 0.07, 0.09, 0.95], scissor, solid);
        let fill_col = if eff_ratio >= 0.45 {
            [0.32, 0.72, 0.34, 0.95]
        } else {
            [0.82, 0.66, 0.24, 0.95]
        };
        if eff_ratio > 0.0 {
            push_rect(
                &mut screen,
                (bar_x + 1.0, ebar_y + 1.0),
                ((ebar_w - 2.0) * eff_ratio, ebar_h - 2.0),
                fill_col,
                scissor,
                solid,
            );
        }

        // Factory controls: [-] [count] [+] [X]
        let btn_y = ry + 18.0;
        let btn_h = 28.0;
        let dec_x = inner_x + inner_w - 134.0;
        let cnt_x = dec_x + 28.0;
        let inc_x = cnt_x + 42.0;
        let del_x = inc_x + 30.0;

        push_action_button(
            &mut screen,
            ui,
            &format!("prod_dec:{i}"),
            "-",
            (dec_x, btn_y),
            (26.0, btn_h),
            [0.24, 0.26, 0.30, 0.96],
            scissor,
            sink,
            solid,
        );
        let fac_text = format!("{}/{}", line.active_factories, line.requested_factories);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &fac_text,
            (cnt_x, btn_y),
            (40.0, btn_h),
            "center",
            "center",
            false,
            Some([0.96, 0.92, 0.74, 1.0]),
            scissor,
            sink,
        );
        push_action_button(
            &mut screen,
            ui,
            &format!("prod_inc:{i}"),
            "+",
            (inc_x, btn_y),
            (26.0, btn_h),
            [0.22, 0.30, 0.24, 0.96],
            scissor,
            sink,
            solid,
        );
        push_action_button(
            &mut screen,
            ui,
            &format!("prod_del:{i}"),
            "X",
            (del_x, btn_y),
            (26.0, btn_h),
            [0.42, 0.18, 0.18, 0.96],
            scissor,
            sink,
            solid,
        );
    }

    // Optional unlocked equipment picker side panel.
    if panel.show_add_picker {
        let picker_w = 276.0_f32.min((vw - 24.0).max(180.0));
        let picker_x = (px + pw + 8.0).min((vw - picker_w - 8.0).max(8.0));
        let picker_y = py + 44.0;
        let unlocked = unlocked_equipment_list(country_state);
        let item_h = 34.0;
        let item_gap = 4.0;
        let picker_h = (52.0 + unlocked.len() as f32 * (item_h + item_gap) + 12.0)
            .min((vh - picker_y - 12.0).max(160.0));

        let (p_quads, _, _) = push_sprite_or_fill(
            &mut screen,
            ui,
            &["GFX_tiled_plain_bg"],
            (picker_x, picker_y),
            (picker_w, picker_h),
            [0.12, 0.14, 0.17, 0.97],
            None,
            sink,
            solid,
        );
        push_border(&mut screen, (picker_x, picker_y), (picker_w, picker_h), 1.5, [0.54, 0.56, 0.46, 0.95], None, solid);
        screen.widgets.push(ScreenWidget {
            name: "prod_add_picker".into(),
            kind: "containerWindowType",
            rect: (picker_x, picker_y, picker_w, picker_h),
            quads: p_quads,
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

        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_20b", "hoi_18mbs"],
            "Select Equipment",
            (picker_x + 10.0, picker_y + 10.0),
            (picker_w - 20.0, 26.0),
            "left",
            "center",
            false,
            Some([0.95, 0.90, 0.72, 1.0]),
            None,
            sink,
        );

        let p_clip = Some(rect_to_scissor(
            (picker_x + 8.0, picker_y + 42.0, picker_w - 16.0, (picker_h - 50.0).max(24.0)),
            (vw, vh),
        ));
        for (idx, (eq_id, fallback)) in unlocked.iter().enumerate() {
            let iy = picker_y + 44.0 + idx as f32 * (item_h + item_gap);
            if iy + item_h > picker_y + picker_h - 6.0 {
                break;
            }
            let label = ui
                .loc
                .get(eq_id)
                .map(str::to_string)
                .unwrap_or_else(|| (*fallback).to_string());
            push_action_button(
                &mut screen,
                ui,
                &format!("prod_add:{eq_id}"),
                &label,
                (picker_x + 10.0, iy),
                (picker_w - 20.0, item_h),
                [0.19, 0.22, 0.26, 0.96],
                p_clip,
                sink,
                solid,
            );
        }
    }

    screen.dirty = true;
    screen
}

// ---------------------------------------------------------------------------
// Construction Panel
// ---------------------------------------------------------------------------

/// Transient UI state for the interactive Construction panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConstructionPanelState {
    pub selected_building: Option<String>,
    pub scroll_y: f32,
}

/// Action emitted by clicking a widget in the Construction panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstructionAction {
    None,
    SelectBuilding(String),
    CancelProject(usize),
    Close,
}

/// Route a widget click inside the Construction panel to a [`ConstructionAction`].
pub fn handle_construction_click(
    widget_name: &str,
    panel: &mut ConstructionPanelState,
) -> ConstructionAction {
    if let Some(b_id) = widget_name.strip_prefix("const_pick:") {
        if !b_id.is_empty() {
            panel.selected_building = Some(b_id.to_string());
            return ConstructionAction::SelectBuilding(b_id.to_string());
        }
        return ConstructionAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("const_cancel:") {
        if let Ok(idx) = rest.parse::<usize>() {
            return ConstructionAction::CancelProject(idx);
        }
        return ConstructionAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        panel.selected_building = None;
        return ConstructionAction::Close;
    }
    ConstructionAction::None
}

/// Build the interactive Construction panel [`Screen`] for `tag`.
pub fn build_construction_screen(
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    panel: &ConstructionPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let solid = solid_tex(sink);
    let (mut screen, bounds) = load_or_build_shell(
        ui,
        "countryconstructionsview",
        "CONSTRUCTION",
        (vw, vh),
        sink,
        solid,
    );

    let (px, py, pw, ph) = bounds;
    let pad = 14.0;
    let inner_x = px + pad;
    let inner_w = (pw - 2.0 * pad).max(160.0);

    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let queue = country_state
        .map(|s| s.construction_lines.as_slice())
        .unwrap_or(&[]);

    let total_civ = count_country_buildings(world, tag, "industrial_complex");
    let used_civ = ((queue.len() as i64) * 15).min(total_civ);
    let avail_civ = (total_civ - used_civ).max(0);

    // Civilian factory summary header.
    let bar_y = py + 52.0;
    let bar_h = 30.0;
    push_rect(
        &mut screen,
        (inner_x, bar_y),
        (inner_w, bar_h),
        [0.09, 0.11, 0.13, 0.90],
        None,
        solid,
    );
    let civ_summary = format!(
        "Civilian Factories: {avail_civ} Available / {total_civ} Total  ({} Active Projects)",
        queue.len()
    );
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs", "hoi_20b"],
        &civ_summary,
        (inner_x + 8.0, bar_y + 2.0),
        (inner_w - 16.0, bar_h - 4.0),
        "left",
        "center",
        false,
        Some([0.92, 0.90, 0.84, 1.0]),
        None,
        sink,
    );

    // Building selector palette (2 rows x 4 columns).
    let pal_y = bar_y + bar_h + 10.0;
    let cols = 4usize;
    let gap = 6.0;
    let cell_w = ((inner_w - (cols - 1) as f32 * gap) / cols as f32).max(60.0);
    let cell_h = 38.0;

    for (idx, &(b_id, fallback_label)) in BUILDING_PALETTE.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let bx = inner_x + col as f32 * (cell_w + gap);
        let by = pal_y + row as f32 * (cell_h + gap);
        let selected = panel.selected_building.as_deref() == Some(b_id);

        let bg_col = if selected {
            [0.34, 0.30, 0.14, 0.98]
        } else {
            [0.17, 0.20, 0.24, 0.95]
        };
        let border_col = if selected {
            [0.92, 0.78, 0.32, 1.0]
        } else {
            [0.36, 0.40, 0.46, 0.90]
        };
        let qi = push_rect(&mut screen, (bx, by), (cell_w, cell_h), bg_col, None, solid);
        push_border(
            &mut screen,
            (bx, by),
            (cell_w, cell_h),
            if selected { 2.0 } else { 1.0 },
            border_col,
            None,
            solid,
        );
        let label = ui.loc.get(b_id).unwrap_or(fallback_label);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            label,
            (bx + 4.0, by + 2.0),
            (cell_w - 8.0, cell_h - 4.0),
            "center",
            "center",
            true,
            Some(if selected {
                [1.0, 0.95, 0.72, 1.0]
            } else {
                [0.88, 0.89, 0.92, 1.0]
            }),
            None,
            sink,
        );
        screen.widgets.push(ScreenWidget {
            name: format!("const_pick:{b_id}"),
            kind: "buttonType",
            rect: (bx, by, cell_w, cell_h),
            quads: vec![qi],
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
    }

    // Placement hint strip.
    let rows_used = BUILDING_PALETTE.len().div_ceil(cols);
    let hint_y = pal_y + rows_used as f32 * (cell_h + gap) + 4.0;
    let hint_h = 26.0;
    let hint_active = panel.selected_building.is_some();
    push_rect(
        &mut screen,
        (inner_x, hint_y),
        (inner_w, hint_h),
        if hint_active {
            [0.24, 0.22, 0.11, 0.92]
        } else {
            [0.10, 0.12, 0.14, 0.85]
        },
        None,
        solid,
    );
    let hint_text = if let Some(ref b) = panel.selected_building {
        let bname = building_label(ui, b);
        format!("Selected: {bname} — Click any owned state on the map to queue")
    } else {
        "Click any owned state on the map to queue".to_string()
    };
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        &hint_text,
        (inner_x + 8.0, hint_y + 2.0),
        (inner_w - 16.0, hint_h - 4.0),
        "left",
        "center",
        false,
        Some(if hint_active {
            [0.98, 0.90, 0.52, 1.0]
        } else {
            [0.72, 0.74, 0.78, 1.0]
        }),
        None,
        sink,
    );

    // Scrollable construction queue.
    let list_y = hint_y + hint_h + 10.0;
    let list_h = (py + ph - pad - list_y).max(60.0);
    let scissor = Some(rect_to_scissor((inner_x, list_y, inner_w, list_h), (vw, vh)));

    if queue.is_empty() {
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "No active construction projects.",
            (inner_x + 10.0, list_y + 16.0),
            (inner_w - 20.0, 32.0),
            "center",
            "top",
            false,
            Some([0.70, 0.72, 0.76, 1.0]),
            scissor,
            sink,
        );
    }

    let row_h = 56.0;
    let row_gap = 6.0;
    let scroll = panel.scroll_y.max(0.0);

    for (i, line) in queue.iter().enumerate() {
        let ry = list_y + i as f32 * (row_h + row_gap) - scroll;
        if ry + row_h < list_y || ry > list_y + list_h {
            continue;
        }
        push_rect(
            &mut screen,
            (inner_x, ry),
            (inner_w, row_h),
            [0.14, 0.16, 0.19, 0.94],
            scissor,
            solid,
        );
        push_border(
            &mut screen,
            (inner_x, ry),
            (inner_w, row_h),
            1.0,
            [0.34, 0.37, 0.42, 0.90],
            scissor,
            solid,
        );

        let state_name = world
            .states
            .get(&line.state)
            .map(|st| ui.loc.get(&st.name).unwrap_or(&st.name).to_string())
            .unwrap_or_else(|| format!("State {}", line.state));
        let b_name = building_label(ui, &line.building);
        let levels = line.level.max(1);
        let title = format!("{state_name} — {b_name} (x{levels})");
        let ratio = if line.cost > 0.0 {
            (line.progress / line.cost).clamp(0.0, 1.0) as f32
        } else if line.instant_build {
            1.0
        } else {
            0.0
        };

        let text_w = (inner_w - 54.0).max(80.0);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            &title,
            (inner_x + 10.0, ry + 6.0),
            (text_w, 22.0),
            "left",
            "center",
            false,
            Some([0.94, 0.93, 0.88, 1.0]),
            scissor,
            sink,
        );

        // Progress bar + percentage.
        let pbar_x = inner_x + 10.0;
        let pbar_y = ry + 34.0;
        let pbar_w = (text_w - 54.0).max(60.0);
        let pbar_h = 12.0;
        push_rect(&mut screen, (pbar_x, pbar_y), (pbar_w, pbar_h), [0.06, 0.07, 0.09, 0.95], scissor, solid);
        if ratio > 0.0 {
            push_rect(
                &mut screen,
                (pbar_x + 1.0, pbar_y + 1.0),
                ((pbar_w - 2.0) * ratio, pbar_h - 2.0),
                [0.26, 0.62, 0.84, 0.96],
                scissor,
                solid,
            );
        }
        let pct_str = format!("{:.0}%", ratio * 100.0);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &pct_str,
            (pbar_x + pbar_w + 6.0, pbar_y - 2.0),
            (44.0, 16.0),
            "right",
            "center",
            false,
            Some([0.82, 0.88, 0.94, 1.0]),
            scissor,
            sink,
        );

        // Cancel button (`const_cancel:{i}`).
        push_action_button(
            &mut screen,
            ui,
            &format!("const_cancel:{i}"),
            "X",
            (inner_x + inner_w - 36.0, ry + 14.0),
            (28.0, 28.0),
            [0.42, 0.18, 0.18, 0.96],
            scissor,
            sink,
            solid,
        );
    }

    screen.dirty = true;
    screen
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn count_country_buildings(world: &cw_world::World, tag: &str, kind: &str) -> i64 {
    world
        .states
        .values()
        .filter(|st| st.owner.as_deref() == Some(tag))
        .filter_map(|st| st.buildings.get(kind))
        .sum()
}

fn unlocked_equipment_list(
    country_state: Option<&cw_world::CountryState>,
) -> Vec<(&'static str, &'static str)> {
    let has_techs = country_state
        .map(|s| !s.technologies.is_empty())
        .unwrap_or(false);
    let mut out = Vec::new();
    for &(eq_id, label, req_tech) in EQUIPMENT_CATALOG {
        let unlocked = match (req_tech, country_state) {
            (None, _) => true,
            (Some(_), None) => true,
            (Some(tech), Some(st)) => {
                !has_techs || st.technologies.get(tech).copied().unwrap_or(0) > 0
            }
        };
        if unlocked {
            out.push((eq_id, label));
        }
    }
    if out.is_empty() {
        out.push(("infantry_equipment_1", "Infantry Equipment I"));
    }
    out
}

fn building_label(ui: &Ui, id: &str) -> String {
    if let Some(loc) = ui.loc.get(id) {
        return loc.to_string();
    }
    for &(bid, label) in BUILDING_PALETTE {
        if bid == id {
            return label.to_string();
        }
    }
    pretty_id(id)
}

fn localize_or_pretty(ui: &Ui, key: &str) -> String {
    if let Some(loc) = ui.loc.get(key) {
        return loc.to_string();
    }
    for &(eq_id, label, _) in EQUIPMENT_CATALOG {
        if eq_id == key {
            return label.to_string();
        }
    }
    pretty_id(key)
}

fn pretty_id(raw: &str) -> String {
    raw.split('_')
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle.is_empty() || h.len() < needle.len() {
        return false;
    }
    h.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn load_or_build_shell(
    ui: &Ui,
    window_name: &str,
    title: &str,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
    solid: TexId,
) -> (Screen, (f32, f32, f32, f32)) {
    let (vw, vh) = viewport;
    let default_w = 548.0_f32.min((vw - 16.0).max(280.0));
    let default_h = (vh - 88.0).clamp(320.0, 720.0);
    let default_bounds = (0.0, 78.0_f32.min((vh - default_h).max(0.0)), default_w, default_h);

    if ui.gui.windows.contains_key(window_name) {
        let view_state = UiViewState::default();
        if let Ok(screen) = Screen::load(ui, window_name, (0.0, 0.0, vw, vh), &view_state, sink) {
            let bounds = screen
                .widgets
                .first()
                .map(|w| w.rect)
                .filter(|r| r.2 >= 240.0 && r.3 >= 200.0)
                .unwrap_or(default_bounds);
            return (screen, bounds);
        }
    }

    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    let (px, py, pw, ph) = default_bounds;
    let (bg_quads, _, _) = push_sprite_or_fill(
        &mut screen,
        ui,
        &["GFX_tiled_plain_bg"],
        (px, py),
        (pw, ph),
        [0.11, 0.13, 0.16, 0.96],
        None,
        sink,
        solid,
    );
    push_border(&mut screen, (px, py), (pw, ph), 2.0, [0.42, 0.44, 0.48, 0.95], None, solid);
    screen.widgets.push(ScreenWidget {
        name: window_name.to_string(),
        kind: "containerWindowType",
        rect: default_bounds,
        quads: bg_quads,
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

    // Header bar + close button.
    push_rect(&mut screen, (px + 2.0, py + 2.0), (pw - 4.0, 42.0), [0.07, 0.09, 0.11, 0.95], None, solid);
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20b", "hoi_18mbs"],
        title,
        (px + 14.0, py + 6.0),
        (pw - 64.0, 34.0),
        "left",
        "center",
        false,
        Some([0.95, 0.91, 0.78, 1.0]),
        None,
        sink,
    );
    push_action_button(
        &mut screen,
        ui,
        "close_button",
        "X",
        (px + pw - 38.0, py + 9.0),
        (28.0, 28.0),
        [0.44, 0.18, 0.18, 0.96],
        None,
        sink,
        solid,
    );

    (screen, default_bounds)
}

#[allow(clippy::too_many_arguments)]
fn push_action_button(
    screen: &mut Screen,
    ui: &Ui,
    name: &str,
    label: &str,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    solid: TexId,
) {
    let qi = push_rect(screen, pos, size, color, scissor, solid);
    push_border(screen, pos, size, 1.0, [0.54, 0.56, 0.60, 0.90], scissor, solid);
    push_text_bmfont(
        screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        label,
        (pos.0 + 2.0, pos.1 + 1.0),
        ((size.0 - 4.0).max(4.0), (size.1 - 2.0).max(4.0)),
        "center",
        "center",
        false,
        Some([0.96, 0.95, 0.92, 1.0]),
        scissor,
        sink,
    );
    screen.widgets.push(ScreenWidget {
        name: name.to_string(),
        kind: "buttonType",
        rect: (pos.0, pos.1, size.0, size.1),
        quads: vec![qi],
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
}

fn solid_tex(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite(SOLID_TEX_KEY.to_string());
    if let Some((id, _, _)) = sink.get(&key) {
        return id;
    }
    let rgba = Rgba {
        width: 1,
        height: 1,
        data: vec![255, 255, 255, 255],
    };
    sink.upload(key, &rgba).0
}

fn push_rect(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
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
        scissor,
    });
    idx
}

fn push_border(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    t: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    tex: TexId,
) {
    let (x, y) = pos;
    let (w, h) = size;
    push_rect(screen, (x, y), (w, t), color, scissor, tex);
    push_rect(screen, (x, y + h - t), (w, t), color, scissor, tex);
    push_rect(screen, (x, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, tex);
    push_rect(screen, (x + w - t, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, tex);
}

fn rect_to_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32)) -> [u32; 4] {
    let x0 = rect.0.max(0.0).min(viewport.0);
    let y0 = rect.1.max(0.0).min(viewport.1);
    let x1 = (rect.0 + rect.2).max(x0).min(viewport.0);
    let y1 = (rect.1 + rect.3).max(y0).min(viewport.1);
    [
        x0.floor() as u32,
        y0.floor() as u32,
        (x1 - x0).ceil().max(1.0) as u32,
        (y1 - y0).ceil().max(1.0) as u32,
    ]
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

#[allow(clippy::too_many_arguments)]
fn push_sprite_or_fill(
    screen: &mut Screen,
    ui: &Ui,
    candidates: &[&str],
    pos: (f32, f32),
    size: (f32, f32),
    fallback_color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    solid: TexId,
) -> (Vec<usize>, u32, bool) {
    for &name in candidates {
        if let Some(((tex_id, tw, th), def)) = resolve_sprite(ui, name, sink) {
            let frames = def.no_of_frames().max(1);
            let dir_y = def.frame_dir_y();
            let mut quads = Vec::new();
            if def.kind == SpriteKind::CorneredTileSprite {
                push_nine_slice(screen, pos, size, (tex_id, tw, th), def, scissor, &mut quads);
            } else {
                let uv = if frames > 1 {
                    let step = 1.0 / frames as f32;
                    if dir_y { (0.0, 0.0, 1.0, step) } else { (0.0, 0.0, step, 1.0) }
                } else {
                    (0.0, 0.0, 1.0, 1.0)
                };
                quads.push(screen.quads.len());
                screen.quads.push(ScreenQuad {
                    pos,
                    size,
                    texture: tex_id,
                    uv,
                    color: [1.0; 4],
                    desat: 0.0,
                    scissor,
                });
            }
            return (quads, frames, dir_y);
        }
    }
    let qi = push_rect(screen, pos, size, fallback_color, scissor, solid);
    (vec![qi], 1, false)
}

fn push_nine_slice(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    tex: (TexId, u32, u32),
    def: &SpriteDef,
    scissor: Option<[u32; 4]>,
    out: &mut Vec<usize>,
) {
    let (tex_id, tw_u, th_u) = tex;
    let (tw, th) = (tw_u as f32, th_u as f32);
    let (x, y) = pos;
    let (w, h) = size;
    if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let (rbw, rbh) = def.border_size().unwrap_or((tw * 0.25, th * 0.25));
    let bw = rbw.max(0.0).min(tw * 0.5).min(w * 0.5);
    let bh = rbh.max(0.0).min(th * 0.5).min(h * 0.5);
    let (ub, vb) = (bw / tw, bh / th);
    let (ur, vb_bot) = ((tw - bw) / tw, (th - bh) / th);
    let mut emit = |qx: f32, qy: f32, qw: f32, qh: f32, uv: (f32, f32, f32, f32)| {
        if qw > 0.0 && qh > 0.0 {
            out.push(screen.quads.len());
            screen.quads.push(ScreenQuad {
                pos: (qx, qy),
                size: (qw, qh),
                texture: tex_id,
                uv,
                color: [1.0; 4],
                desat: 0.0,
                scissor,
            });
        }
    };
    let iw = (w - 2.0 * bw).max(0.0);
    let ih = (h - 2.0 * bh).max(0.0);
    emit(x, y, bw, bh, (0.0, 0.0, ub, vb));
    emit(x + w - bw, y, bw, bh, (ur, 0.0, 1.0, vb));
    emit(x, y + h - bh, bw, bh, (0.0, vb_bot, ub, 1.0));
    emit(x + w - bw, y + h - bh, bw, bh, (ur, vb_bot, 1.0, 1.0));
    emit(x + bw, y, iw, bh, (ub, 0.0, ur, vb));
    emit(x + bw, y + h - bh, iw, bh, (ub, vb_bot, ur, 1.0));
    emit(x, y + bh, bw, ih, (0.0, vb, ub, vb_bot));
    emit(x + w - bw, y + bh, bw, ih, (ur, vb, 1.0, vb_bot));
    emit(x + bw, y + bh, iw, ih, (ub, vb, ur, vb_bot));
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
    word_wrap: bool,
    color_override: Option<[f32; 4]>,
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
) {
    if text.is_empty() || size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let Some((font_name, loaded)) = font_candidates
        .iter()
        .find_map(|&n| ui.load_font_uploaded(n, sink).map(|f| (n, f)))
    else {
        return;
    };
    let font = &loaded.font;
    let palette = ui.fonts.palette_for(font_name);
    let base = color_override.unwrap_or([
        font.color[0] as f32 / 255.0,
        font.color[1] as f32 / 255.0,
        font.color[2] as f32 / 255.0,
        font.color[3] as f32 / 255.0,
    ]);
    let lh = font.line_height().max(1) as f32;
    let lookup = |ch: char| -> Option<(usize, &cw_ui::fnt::Glyph)> {
        let code = ch as u32;
        font.sources
            .iter()
            .enumerate()
            .find_map(|(si, src)| src.glyph(code).map(|g| (si, g)))
    };
    let space_adv = lookup(' ')
        .map(|(_, g)| g.xadvance as f32)
        .unwrap_or((lh / 3.0).max(1.0));

    let mut lines: Vec<Vec<(char, [f32; 4], usize, f32)>> = Vec::new();
    let mut cur: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut word: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    let mut word_w = 0.0f32;

    let flush = |lines: &mut Vec<Vec<(char, [f32; 4], usize, f32)>>,
                 cur: &mut Vec<(char, [f32; 4], usize, f32)>,
                 cur_w: &mut f32,
                 word: &mut Vec<(char, [f32; 4], usize, f32)>,
                 word_w: &mut f32| {
        if word.is_empty() {
            return;
        }
        if word_wrap && !cur.is_empty() && (*cur_w + *word_w) > size.0 {
            lines.push(std::mem::take(cur));
            *cur_w = 0.0;
        }
        cur.append(word);
        *cur_w += *word_w;
        *word_w = 0.0;
    };

    for run in styled_runs(text) {
        let col = run
            .color
            .and_then(|k| palette.get(&k))
            .map(|rgb| [rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0, base[3]])
            .unwrap_or(base);
        for ch in run.text.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            } else if ch == ' ' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
                let (si, adv) = lookup(' ').map(|(s, g)| (s, g.xadvance as f32)).unwrap_or((usize::MAX, space_adv));
                cur.push((' ', col, si, adv));
                cur_w += adv;
            } else {
                let (si, adv) = lookup(ch).map(|(s, g)| (s, g.xadvance as f32)).unwrap_or((usize::MAX, space_adv));
                word.push((ch, col, si, adv));
                word_w += adv;
            }
        }
    }
    flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
    if !cur.is_empty() {
        lines.push(cur);
    }

    let max_lines = ((size.1 / lh).floor() as usize).max(1);
    lines.truncate(max_lines);
    let total_h = lines.len() as f32 * lh;
    let y_off = match valign {
        "center" => ((size.1 - total_h) * 0.5).max(0.0),
        "bottom" => (size.1 - total_h).max(0.0),
        _ => 0.0,
    };

    for (li, line) in lines.iter().enumerate() {
        let trimmed = line.iter().rposition(|(c, _, _, _)| *c != ' ').map(|i| i + 1).unwrap_or(0);
        let lw: f32 = line[..trimmed].iter().map(|(_, _, _, a)| *a).sum();
        let mut pen = match halign {
            "center" => pos.0 + (size.0 - lw).max(0.0) * 0.5,
            "right" => pos.0 + (size.0 - lw).max(0.0),
            _ => pos.0,
        };
        let ly = pos.1 + y_off + li as f32 * lh;
        for &(ch, col, si, adv) in &line[..trimmed] {
            if si != usize::MAX {
                if let Some(g) = font.sources[si].glyph(ch as u32) {
                    if g.w > 0 && g.h > 0 {
                        if let Some(&(tex_id, pw_u, ph_u)) =
                            loaded.page_tex.get(si).and_then(|sp| sp.get(g.page as usize))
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
                                scissor,
                            });
                            screen.text_quads += 1;
                        }
                    }
                }
            }
            pen += adv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_world::runtime::ProductionLine;
    use cw_world::{Country, CountryState, State, World};
    use std::collections::{BTreeMap, HashMap};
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

    fn sample_world() -> World {
        let mut world = World::default();
        let mut buildings = BTreeMap::new();
        buildings.insert("industrial_complex".into(), 12);
        buildings.insert("arms_factory".into(), 8);
        world.states.insert(
            64,
            State {
                id: 64,
                name: "STATE_64".into(),
                owner: Some("GER".into()),
                buildings,
                ..Default::default()
            },
        );
        let mut cs = CountryState::default();
        cs.production_lines.push(ProductionLine {
            equipment: "infantry_equipment_1".into(),
            requested_factories: 5,
            active_factories: 5,
            efficiency: 0.42,
            produced: 12.0,
            speed: 14.5,
            cost: 0.5,
        });
        cs.technologies.insert("tech_support".into(), 1);
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(cs),
                ..Default::default()
            },
        );
        world
    }

    #[test]
    fn production_click_routing_and_picker_toggle() {
        let mut st = ProductionPanelState::default();
        assert_eq!(handle_production_click("prod_inc:0", &mut st), ProductionAction::ChangeFactories { line: 0, delta: 1 });
        assert_eq!(handle_production_click("prod_dec:2", &mut st), ProductionAction::ChangeFactories { line: 2, delta: -1 });
        assert_eq!(handle_production_click("prod_del:1", &mut st), ProductionAction::RemoveLine(1));
        assert_eq!(handle_production_click("prod_add_toggle", &mut st), ProductionAction::ToggleAddPicker);
        assert!(st.show_add_picker);
        assert_eq!(
            handle_production_click("prod_add:infantry_equipment_1", &mut st),
            ProductionAction::AddLine("infantry_equipment_1".into())
        );
        assert!(!st.show_add_picker);
        assert_eq!(handle_production_click("close_button", &mut st), ProductionAction::Close);
    }

    #[test]
    fn production_screen_layout_and_picker_widgets() {
        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        let panel = ProductionPanelState { scroll_y: 0.0, show_add_picker: true };
        let screen = build_production_screen(&ui, &world, "GER", &panel, (1280.0, 720.0), &mut sink);

        for name in ["prod_add_toggle", "prod_dec:0", "prod_inc:0", "prod_del:0", "prod_add:infantry_equipment_1", "prod_add:support_equipment_1"] {
            let w = screen.widgets.iter().find(|w| w.name == name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(w.is_button);
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 1280.0);
            assert!(w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 720.0);
        }
    }

    #[test]
    fn construction_click_routing_and_palette_bounds() {
        let mut st = ConstructionPanelState::default();
        assert_eq!(
            handle_construction_click("const_pick:arms_factory", &mut st),
            ConstructionAction::SelectBuilding("arms_factory".into())
        );
        assert_eq!(st.selected_building.as_deref(), Some("arms_factory"));
        assert_eq!(handle_construction_click("const_cancel:0", &mut st), ConstructionAction::CancelProject(0));
        assert_eq!(handle_construction_click("close_button", &mut st), ConstructionAction::Close);
        assert_eq!(st.selected_building, None);

        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        st.selected_building = Some("industrial_complex".into());
        let screen = build_construction_screen(&ui, &world, "GER", &st, (1280.0, 720.0), &mut sink);
        for &(b_id, _) in BUILDING_PALETTE {
            let name = format!("const_pick:{b_id}");
            let w = screen.widgets.iter().find(|w| w.name == name).expect("palette button");
            assert!(w.is_button);
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 1280.0);
            let hit = screen.button_at(w.rect.0 + 4.0, w.rect.1 + 4.0).expect("hit palette");
            assert_eq!(screen.widgets[hit].name, name);
        }
    }

    #[test]
    fn panels_stay_within_compact_viewport() {
        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        let prod = build_production_screen(
            &ui,
            &world,
            "GER",
            &ProductionPanelState { scroll_y: 0.0, show_add_picker: true },
            (640.0, 480.0),
            &mut sink,
        );
        for w in &prod.widgets {
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 640.5, "widget {} out of X: {:?}", w.name, w.rect);
            assert!(w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 480.5, "widget {} out of Y: {:?}", w.name, w.rect);
        }
        let cons = build_construction_screen(
            &ui,
            &world,
            "GER",
            &ConstructionPanelState { selected_building: Some("bunker".into()), scroll_y: 0.0 },
            (640.0, 480.0),
            &mut sink,
        );
        for w in &cons.widgets {
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 640.5, "widget {} out of X: {:?}", w.name, w.rect);
            assert!(w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 480.5, "widget {} out of Y: {:?}", w.name, w.rect);
        }
    }
}




