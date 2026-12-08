//! Interactive Production (`countryproductionlineview`) and Construction
//! (`countryconstructionsview`) panels backed directly by shipped HOI4 `.gui`
//! windows and entry templates via [`Screen::load_with_bindings`],
//! [`GuiBindings`], [`GridEntrySpec`], and [`Screen::stamp_template`].

use crate::screens::{GridEntrySpec, GuiBindings, Screen, ScreenWidget, TextureSink, Ui, UiViewState};
use cw_world::economy::compute_country_economy;
use cw_world::runtime::BASE_FACTORY_SPEED_MIL;

/// Catalog entry for producible military equipment.
struct EquipmentCatalogEntry {
    id: &'static str,
    fallback_label: &'static str,
    category: &'static str,
    required_tech: Option<&'static str>,
    sprite_tech_key: &'static str,
    base_cost_ic: f64,
}

/// Catalog of producible military equipment.
const EQUIPMENT_CATALOG: &[EquipmentCatalogEntry] = &[
    EquipmentCatalogEntry {
        id: "infantry_equipment_1",
        fallback_label: "Infantry Equipment I",
        category: "Infantry Equipment",
        required_tech: None,
        sprite_tech_key: "infantry_weapons",
        base_cost_ic: 0.5,
    },
    EquipmentCatalogEntry {
        id: "support_equipment_1",
        fallback_label: "Support Equipment",
        category: "Support Equipment",
        required_tech: Some("tech_support"),
        sprite_tech_key: "tech_support",
        base_cost_ic: 4.0,
    },
    EquipmentCatalogEntry {
        id: "artillery_equipment_1",
        fallback_label: "Towed Artillery",
        category: "Artillery",
        required_tech: Some("gw_artillery"),
        sprite_tech_key: "gw_artillery",
        base_cost_ic: 3.5,
    },
    EquipmentCatalogEntry {
        id: "motorized_equipment_1",
        fallback_label: "Motorized",
        category: "Motorized",
        required_tech: Some("motorised_infantry"),
        sprite_tech_key: "motorized_equipment_1",
        base_cost_ic: 2.5,
    },
    EquipmentCatalogEntry {
        id: "light_tank_equipment_1",
        fallback_label: "Light Tank I",
        category: "Light Tank",
        required_tech: Some("gwtank"),
        sprite_tech_key: "gwtank",
        base_cost_ic: 8.0,
    },
    EquipmentCatalogEntry {
        id: "medium_tank_equipment_1",
        fallback_label: "Medium Tank I",
        category: "Medium Tank",
        required_tech: Some("basic_medium_tank"),
        sprite_tech_key: "basic_medium_tank",
        base_cost_ic: 12.0,
    },
    EquipmentCatalogEntry {
        id: "fighter_equipment_1",
        fallback_label: "Fighter I",
        category: "Fighter",
        required_tech: Some("fighter1"),
        sprite_tech_key: "fighter1",
        base_cost_ic: 24.0,
    },
    EquipmentCatalogEntry {
        id: "CAS_equipment_1",
        fallback_label: "Close Air Support I",
        category: "Close Air Support",
        required_tech: Some("CAS1"),
        sprite_tech_key: "CAS1",
        base_cost_ic: 22.0,
    },
    EquipmentCatalogEntry {
        id: "tac_bomber_equipment_1",
        fallback_label: "Tactical Bomber I",
        category: "Tactical Bomber",
        required_tech: Some("tactical_bomber1"),
        sprite_tech_key: "tactical_bomber1",
        base_cost_ic: 37.0,
    },
    EquipmentCatalogEntry {
        id: "anti_tank_equipment_1",
        fallback_label: "Anti-Tank I",
        category: "Anti-Tank",
        required_tech: Some("interwar_antitank"),
        sprite_tech_key: "interwar_antitank",
        base_cost_ic: 4.0,
    },
    EquipmentCatalogEntry {
        id: "anti_air_equipment_1",
        fallback_label: "Anti-Air I",
        category: "Anti-Air",
        required_tech: Some("interwar_antiair"),
        sprite_tech_key: "interwar_antiair",
        base_cost_ic: 4.0,
    },
];

/// Shared-slot state buildings (`shared_item_grid`): `(id, fallback_label, 0-based GFX_buildings_strip frame)`.
/// Frame indices verified from `common/buildings/00_buildings.txt` (`icon_frame - 1`).
const SHARED_BUILDINGS: &[(&str, &str, u32)] = &[
    ("industrial_complex", "Civilian Factory", 0), // icon_frame = 1
    ("arms_factory", "Military Factory", 1),       // icon_frame = 2
    ("dockyard", "Naval Dockyard", 3),             // icon_frame = 4
];

/// Non-shared state buildings (`non_shared_item_grid`): `(id, fallback_label, 0-based GFX_buildings_strip frame)`.
const NON_SHARED_BUILDINGS: &[(&str, &str, u32)] = &[
    ("infrastructure", "Infrastructure", 2),       // icon_frame = 3
    ("air_base", "Air Base", 4),                   // icon_frame = 5
    ("anti_air_building", "Anti-Air", 8),          // icon_frame = 9
    ("radar_station", "Radar Station", 10),        // icon_frame = 11
];

/// Province buildings (`province_item_grid`): `(id, fallback_label, 0-based GFX_buildings_strip frame)`.
const PROVINCE_BUILDINGS: &[(&str, &str, u32)] = &[
    ("bunker", "Land Fort", 6),                    // icon_frame = 7
    ("coastal_bunker", "Coastal Fort", 7),         // icon_frame = 8
    ("naval_base", "Naval Base", 5),               // icon_frame = 6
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
    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let lines = country_state
        .map(|s| s.production_lines.as_slice())
        .unwrap_or(&[]);

    if !ui.gui.windows.contains_key("countryproductionlineview") {
        return build_production_fallback(lines, country_state, panel, (vw, vh));
    }

    let econ = compute_country_economy(world, tag);
    // Real assigned factories only: `active_factories` is rebalanced against the
    // country's military-factory pool, so the header can never exceed the total.
    let used_mil: u32 = lines.iter().map(|l| l.active_factories.max(0) as u32).sum();
    let used_mil = used_mil.min(econ.total_mil);
    let view_state = view_state_for_tag(world, tag);
    let mut bindings = GuiBindings::default();

    for glow in [
        "infantry_button_glow",
        "tank_button_glow",
        "aircraft_button_glow",
        "naval_button_glow",
        "naval_repair_button_glow",
        "tutorial_glow",
        "tutorial_glow_2",
    ] {
        bindings.hidden.insert(glow.into());
    }

    // Bind real economy topbar stats.
    bindings
        .texts
        .insert("operational_factories_value".into(), format!("{}/{}", used_mil, econ.total_mil));
    bindings
        .texts
        .insert("operational_naval_factories_value".into(), format!("0/{}", econ.total_dock));
    bindings
        .texts
        .insert("operational_naval_factories_repair_value".into(), "0/0".into());
    bindings.texts.insert(
        "production_output_value".into(),
        format!("{:+.0}%", (econ.factory_output_mult - 1.0) * 100.0),
    );
    bindings
        .texts
        .insert("docyards_output_value".into(), "+0%".into());
    bindings.texts.insert(
        "efficiency_cap_value".into(),
        format!("{:.0}%", econ.production_efficiency_cap * 100.0),
    );
    bindings.texts.insert(
        "efficiency_growth_value".into(),
        format!("{:+.2}%", econ.production_efficiency_growth * 100.0),
    );
    bindings
        .texts
        .insert("production_efficiency_loss_value".into(), "0%".into());
    bindings
        .texts
        .insert("factory_bombing_defence_value".into(), "0%".into());

    // Replace static placeholder "110" filter counts with live category counts.
    let (mut eq_fac, mut arm_fac, mut air_fac) = (0u32, 0u32, 0u32);
    for l in lines {
        let f = l.active_factories.max(0) as u32;
        if l.equipment.contains("tank") {
            arm_fac += f;
        } else if l.equipment.contains("fighter")
            || l.equipment.contains("CAS")
            || l.equipment.contains("bomber")
        {
            air_fac += f;
        } else {
            eq_fac += f;
        }
    }
    bindings
        .texts
        .insert("factories_used_equipment".into(), eq_fac.to_string());
    bindings
        .texts
        .insert("factories_used_armor".into(), arm_fac.to_string());
    bindings
        .texts
        .insert("factories_used_air".into(), air_fac.to_string());
    for zero_badge in [
        "factories_used_capital_ships",
        "factories_used_screen_ships",
        "factories_used_other_ships",
        "factories_used_resources",
        "factories_used_outdated",
        "factories_used_stockpiling",
        "factories_used_reinforcing",
        "factories_used_upgrading",
        "factories_used_refitting",
    ] {
        bindings.texts.insert(zero_badge.into(), "0".into());
    }

    // Wire add-line category buttons.
    for btn in [
        "infantry_button",
        "tank_button",
        "aircraft_button",
        "naval_button",
    ] {
        bindings
            .click_ids
            .insert(btn.into(), "prod_add_toggle".into());
    }

    // Populate military production lines grid with real `production_military_line_entry`.
    let has_fac_tpl = ui.gui.windows.contains_key("production_military_factory_item");
    let mut row_entries = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let mut eb = GuiBindings::default();
        let eq_name = localize_or_pretty(ui, &line.equipment);
        let category = equipment_category(&line.equipment);
        let daily_output = if line.speed > 0.0 {
            line.speed
        } else {
            let cost = if line.cost > 0.0 { line.cost } else { 1.0 };
            (line.active_factories.max(0) as f64 * BASE_FACTORY_SPEED_MIL * line.efficiency.max(0.0))
                / cost
        };
        let factories = line.active_factories.max(0);

        eb.texts.insert("name".into(), eq_name.clone());
        eb.texts.insert("general_name".into(), category.to_string());
        eb.texts
            .insert("speed".into(), format!("{daily_output:.1}/day"));
        eb.texts
            .insert("factories_used_txt".into(), factories.to_string());
        eb.texts.insert("priority".into(), (i + 1).to_string());
        eb.sprites.insert(
            "equipment_icon".into(),
            resolve_equipment_sprite(ui, tag, &line.equipment),
        );
        eb.fills.insert(
            "efficiency_progressbar".into(),
            line.efficiency.clamp(0.0, 1.0) as f32,
        );
        eb.fills.insert(
            "efficiency_progressbar_to_max".into(),
            econ.production_efficiency_cap.clamp(0.0, 1.0),
        );
        eb.click_ids
            .insert("factories_sub_1x".into(), format!("prod_dec:{i}"));
        eb.click_ids
            .insert("factories_add_1x".into(), format!("prod_inc:{i}"));
        eb.click_ids
            .insert("close_production_line".into(), format!("prod_del:{i}"));
        eb.tooltips.insert(
            "equipment_button".into(),
            (
                eq_name,
                vec![
                    format!("Output: {daily_output:.2}/day"),
                    format!("Efficiency: {:.0}%", line.efficiency.clamp(0.0, 1.0) * 100.0),
                    format!("Factories: {}/{}", line.active_factories, line.requested_factories),
                ],
            ),
        );

        for hidden in [
            "outdated_equipment_overlay",
            "creator_flag",
            "sub_tech",
            "carrier_fighter_icon",
            "attach_manufacturer",
            "change_manufacturer",
            "btn_x5",
            "btn_x10",
            "factories_sub_5x",
            "factories_sub_10x",
            "factories_add_5x",
            "factories_add_10x",
            "has_mio_background",
            "production_line_selected",
            "prod_line_glow",
            "equipment_designer",
            "equipment_designer_can_upgrade",
            "need_state_icon",
            "total_need",
            "convert",
            "expand",
        ] {
            eb.hidden.insert(hidden.into());
        }

        if has_fac_tpl {
            let active = line.active_factories.max(0) as usize;
            let requested = line.requested_factories.max(0) as usize;
            let mut fac_slots = Vec::with_capacity(15);
            for slot in 0..15 {
                let mut fb = GuiBindings::default();
                fb.hidden.insert("icon_overlay".into());
                if slot < active {
                    fb.frames.insert("icon".into(), 0);
                } else if slot < requested {
                    fb.frames.insert("icon".into(), 1);
                } else {
                    fb.hidden.insert("icon".into());
                }
                fac_slots.push(GridEntrySpec {
                    template: "production_military_factory_item".into(),
                    pos_override: None,
                    bindings: fb,
                });
            }
            eb.grid_items.insert("factories_grid".into(), fac_slots);
        }

        row_entries.push(GridEntrySpec {
            template: "production_military_line_entry".into(),
            pos_override: None,
            bindings: eb,
        });
    }
    bindings
        .scroll_offsets
        .insert("item_grid".into(), (0.0, panel.scroll_y.max(0.0)));
    bindings.grid_items.insert("item_grid".into(), row_entries);

    let mut screen = match Screen::load_with_bindings(
        ui,
        "countryproductionlineview",
        (0.0, 0.0, vw, vh),
        &view_state,
        &bindings,
        sink,
    ) {
        Ok(s) => s,
        Err(_) => return build_production_fallback(lines, country_state, panel, (vw, vh)),
    };

    if panel.show_add_picker && ui.gui.windows.contains_key("production_equipment_window_military") {
        stamp_production_picker(
            &mut screen,
            ui,
            tag,
            country_state,
            (vw, vh),
            &view_state,
            sink,
        );
    }

    screen.dirty = true;
    screen
}

fn stamp_production_picker(
    screen: &mut Screen,
    ui: &Ui,
    tag: &str,
    country_state: Option<&cw_world::CountryState>,
    viewport: (f32, f32),
    view_state: &UiViewState,
    sink: &mut impl TextureSink,
) {
    let (vw, vh) = viewport;
    let unlocked = unlocked_equipment_list(country_state);
    let mut pb = GuiBindings::default();
    pb.click_ids
        .insert("close".into(), "prod_add_toggle".into());
    pb.texts.insert("available_MIOs".into(), "0".into());

    let mut entries = Vec::with_capacity(unlocked.len());
    for item in unlocked {
        let mut eb = GuiBindings::default();
        let name = ui
            .loc
            .get(item.id)
            .map(str::to_string)
            .unwrap_or_else(|| item.fallback_label.to_string());
        eb.texts.insert("name".into(), name.clone());
        eb.texts
            .insert("general_name".into(), item.category.to_string());
        eb.texts
            .insert("production_cost".into(), format!("{:.1}", item.base_cost_ic));
        eb.sprites.insert(
            "equipment_icon".into(),
            resolve_equipment_sprite(ui, tag, item.id),
        );
        eb.click_ids
            .insert("equipment_button".into(), format!("prod_add:{}", item.id));
        eb.tooltips.insert(
            "equipment_button".into(),
            (
                name,
                vec![
                    format!("Category: {}", item.category),
                    format!("Production Cost: {:.1} IC", item.base_cost_ic),
                    "Click to add military production line".to_string(),
                ],
            ),
        );
        for hidden in [
            "outdated_equipment_overlay",
            "prod_line_glow",
            "creator_flag",
            "role_icon",
            "missions",
            "equipment_designer",
            "equipment_designer_can_upgrade",
            "sub_tech",
            "carrier_fighter_icon",
            "variant",
            "obsolete",
            "design_invalid",
            "blueprint_icon",
        ] {
            eb.hidden.insert(hidden.into());
        }
        entries.push(GridEntrySpec {
            template: "military_equipment_info_entry".into(),
            pos_override: None,
            bindings: eb,
        });
    }
    pb.grid_items.insert("equipments_grid".into(), entries);

    // Compensate for the template's own `show_position = { x=539 y=78 }` so the
    // stamped picker lands cleanly at `(545, 78)` (or clamped inside narrow viewports).
    let (tpl_x, tpl_y) = ui
        .gui
        .windows
        .get("production_equipment_window_military")
        .map(|w| {
            let ((x, _), (y, _)) = w.position_raw();
            (x as f32, y as f32)
        })
        .unwrap_or((0.0, 0.0));
    let target_x = 545.0_f32.min((vw - 500.0).max(0.0));
    let target_y = 78.0_f32.min((vh - 200.0).max(0.0));
    let target_h = 700.0_f32.min((vh - target_y).max(160.0));
    let parent_rect = (target_x - tpl_x, target_y - tpl_y, 500.0, target_h);
    let scissor = Some([0, 0, vw.ceil() as u32, vh.ceil() as u32]);

    screen.stamp_template(
        ui,
        "production_equipment_window_military",
        parent_rect,
        scissor,
        view_state,
        &pb,
        sink,
    );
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
    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let queue = country_state
        .map(|s| s.construction_lines.as_slice())
        .unwrap_or(&[]);

    if !ui.gui.windows.contains_key("countryconstructionsview") {
        return build_construction_fallback(queue, (vw, vh));
    }

    let econ = compute_country_economy(world, tag);
    let view_state = view_state_for_tag(world, tag);
    let mut bindings = GuiBindings::default();

    for hidden in [
        "tutorial_glow",
        "temp",
        "expand",
        "possible_facility_constructions",
        "factories_sub_5x",
        "factories_sub_10x",
        "factories_add_5x",
        "factories_add_10x",
    ] {
        bindings.hidden.insert(hidden.into());
    }

    // Bind real economy stats.
    bindings.texts.insert(
        "available_factories_value".into(),
        format!("{}/{}", econ.available_civ, econ.total_civ),
    );
    bindings
        .texts
        .insert("local_factories_value".into(), econ.total_civ.to_string());
    bindings
        .texts
        .insert("traded_factories_value".into(), "0".into());
    bindings.texts.insert(
        "construction_speed_value".into(),
        format!("{:+.0}%", (econ.construction_speed_mult - 1.0) * 100.0),
    );

    // Populate the 3 real building palettes with `start_construction_entry`.
    let make_palette = |items: &[(&str, &str, u32)]| -> Vec<GridEntrySpec> {
        items
            .iter()
            .map(|&(kind, fallback, frame)| {
                let mut eb = GuiBindings::default();
                let label = ui.loc.get(kind).unwrap_or(fallback).to_string();
                eb.frames
                    .insert("start_construction_button".into(), frame);
                eb.click_ids
                    .insert("start_construction_button".into(), format!("const_pick:{kind}"));
                eb.tooltips.insert(
                    "start_construction_button".into(),
                    (
                        label,
                        vec!["Click any owned state on the map to queue".into()],
                    ),
                );
                if panel.selected_building.as_deref() != Some(kind) {
                    eb.hidden.insert("start_construction_overlay".into());
                }
                GridEntrySpec {
                    template: "start_construction_entry".into(),
                    pos_override: None,
                    bindings: eb,
                }
            })
            .collect()
    };

    bindings
        .grid_items
        .insert("shared_item_grid".into(), make_palette(SHARED_BUILDINGS));
    bindings.grid_items.insert(
        "non_shared_item_grid".into(),
        make_palette(NON_SHARED_BUILDINGS),
    );
    bindings
        .grid_items
        .insert("province_item_grid".into(), make_palette(PROVINCE_BUILDINGS));

    // Populate active construction queue: static consumer goods row + project rows.
    let mut queue_entries = Vec::with_capacity(queue.len() + 1);
    {
        let mut cg = GuiBindings::default();
        cg.texts
            .insert("factories".into(), econ.consumer_goods_civ.to_string());
        queue_entries.push(GridEntrySpec {
            template: "static_consumer_goods_entry".into(),
            pos_override: None,
            bindings: cg,
        });
    }

    let mut remaining_civ = econ.available_civ;
    let mut assigned_total: u32 = 0;
    for (i, line) in queue.iter().enumerate() {
        let assigned = remaining_civ.min(15);
        remaining_civ = remaining_civ.saturating_sub(assigned);
        assigned_total += assigned;
        let state_name = world
            .states
            .get(&line.state)
            .map(|st| ui.loc.get(&st.name).unwrap_or(&st.name).to_string())
            .unwrap_or_else(|| format!("State {}", line.state));
        let ratio = if line.cost > 0.0 {
            (line.progress / line.cost).clamp(0.0, 1.0) as f32
        } else if line.instant_build {
            1.0
        } else {
            0.0
        };
        let mut eb = GuiBindings::default();
        eb.texts.insert("location".into(), state_name);
        eb.frames
            .insert("picture".into(), building_icon_frame(&line.building));
        eb.fills.insert("progress".into(), ratio);
        eb.texts
            .insert("queued".into(), line.level.max(1).to_string());
        eb.texts.insert("factories".into(), assigned.to_string());
        eb.click_ids
            .insert("close_production_line".into(), format!("const_cancel:{i}"));
        for hidden in [
            "repair",
            "scorched_icon",
            "new_glow",
            "ongoing_contruction_anim",
            "overlay",
            "relative_flag",
        ] {
            eb.hidden.insert(hidden.into());
        }
        queue_entries.push(GridEntrySpec {
            template: "production_building_line_entry".into(),
            pos_override: None,
            bindings: eb,
        });
    }
    bindings
        .scroll_offsets
        .insert("item_grid".into(), (0.0, panel.scroll_y.max(0.0)));
    bindings
        .texts
        .insert("factories_used_txt".into(), assigned_total.to_string());
    bindings
        .grid_items
        .insert("item_grid".into(), queue_entries);

    let mut screen = match Screen::load_with_bindings(
        ui,
        "countryconstructionsview",
        (0.0, 0.0, vw, vh),
        &view_state,
        &bindings,
        sink,
    ) {
        Ok(s) => s,
        Err(_) => return build_construction_fallback(queue, (vw, vh)),
    };

    // Clausewitz stacks `possible_shared_constructions` and `possible_province_constructions`
    // dynamically below each populated 44px palette row (`y=50`/`y=100` in static `.gui` are
    // pre-layout placeholders). Shift them downward so the 3 building sections never overlap.
    shift_subtree_y(
        &mut screen,
        "possible_shared_constructions",
        "possible_province_constructions",
        56.0,
        vh,
    );
    shift_subtree_y(
        &mut screen,
        "possible_province_constructions",
        "minimize",
        112.0,
        vh,
    );

    screen.dirty = true;
    screen
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn view_state_for_tag(world: &cw_world::World, tag: &str) -> UiViewState {
    let mut st = UiViewState::default();
    st.player_tag = tag.to_string();
    if let Some(pol) = world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.politics.as_ref())
    {
        if !pol.ruling_party.is_empty() {
            st.ruling_ideology = pol.ruling_party.clone();
        }
    }
    st
}

/// Shift all widgets and quads belonging to `start_widget` (up to `end_widget`)
/// downward by `dy` pixels, updating clip scissors within `[0, vh]`.
fn shift_subtree_y(screen: &mut Screen, start_widget: &str, end_widget: &str, dy: f32, vh: f32) {
    let Some(w_start) = screen.widgets.iter().position(|w| w.name == start_widget) else {
        return;
    };
    let w_end = screen.widgets[w_start + 1..]
        .iter()
        .position(|w| w.name == end_widget)
        .map(|rel| w_start + 1 + rel)
        .unwrap_or(screen.widgets.len());

    let q_start = screen.widgets[w_start..w_end]
        .iter()
        .find_map(|w| w.quads.first().copied());
    let q_end = screen.widgets[w_end..]
        .iter()
        .find_map(|w| w.quads.first().copied())
        .unwrap_or(screen.quads.len());

    for w in &mut screen.widgets[w_start..w_end] {
        w.rect.1 += dy;
    }
    if let Some(qs) = q_start {
        let vh_u = vh.ceil().max(1.0) as u32;
        let dy_u = dy.round().max(0.0) as u32;
        for q in &mut screen.quads[qs..q_end] {
            q.pos.1 += dy;
            if let Some(ref mut sc) = q.scissor {
                sc[1] = sc[1].saturating_add(dy_u).min(vh_u);
                sc[3] = sc[3].min(vh_u.saturating_sub(sc[1]));
            }
        }
    }
}

fn resolve_equipment_sprite(ui: &Ui, tag: &str, eq_id: &str) -> String {
    let tag_u = tag.to_ascii_uppercase();
    let candidates = [
        format!("GFX_{tag_u}_{eq_id}_medium"),
        format!("GFX_{eq_id}_medium"),
    ];
    for c in &candidates {
        if ui.gfx.sprites.contains_key(c.as_str()) {
            return c.clone();
        }
    }
    if let Some(entry) = EQUIPMENT_CATALOG.iter().find(|e| e.id == eq_id) {
        let tech_tag = format!("GFX_{tag_u}_{}_medium", entry.sprite_tech_key);
        if ui.gfx.sprites.contains_key(tech_tag.as_str()) {
            return tech_tag;
        }
        let tech_gen = format!("GFX_{}_medium", entry.sprite_tech_key);
        if ui.gfx.sprites.contains_key(tech_gen.as_str()) {
            return tech_gen;
        }
    }
    for fallback in [
        "GFX_infantry_equipment_1_medium",
        "GFX_infantry_weapons_medium",
        "GFX_technology_medium",
    ] {
        if ui.gfx.sprites.contains_key(fallback) {
            return fallback.to_string();
        }
    }
    "GFX_infantry_equipment_1_medium".to_string()
}

fn equipment_category(eq_id: &str) -> &'static str {
    if let Some(e) = EQUIPMENT_CATALOG.iter().find(|e| e.id == eq_id) {
        return e.category;
    }
    if eq_id.contains("tank") {
        "Armor"
    } else if eq_id.contains("fighter") || eq_id.contains("bomber") || eq_id.contains("CAS") {
        "Aircraft"
    } else if eq_id.contains("artillery") || eq_id.contains("anti_") {
        "Artillery"
    } else {
        "Infantry Equipment"
    }
}

/// 0-based `GFX_buildings_strip` frame index for a building id (verified from `00_buildings.txt`).
fn building_icon_frame(kind: &str) -> u32 {
    for list in [SHARED_BUILDINGS, NON_SHARED_BUILDINGS, PROVINCE_BUILDINGS] {
        if let Some(&(_, _, frame)) = list.iter().find(|&&(id, _, _)| id == kind) {
            return frame;
        }
    }
    match kind {
        "synthetic_refinery" => 9,
        "rocket_site" => 11,
        "nuclear_reactor" => 12,
        "fuel_silo" => 13,
        "supply_node" => 14,
        "rail_way" => 15,
        _ => 0,
    }
}

fn unlocked_equipment_list(
    country_state: Option<&cw_world::CountryState>,
) -> Vec<&'static EquipmentCatalogEntry> {
    let has_techs = country_state
        .map(|s| !s.technologies.is_empty())
        .unwrap_or(false);
    let mut out = Vec::new();
    for entry in EQUIPMENT_CATALOG {
        let unlocked = match (entry.required_tech, country_state) {
            (None, _) => true,
            (Some(_), None) => true,
            (Some(tech), Some(st)) => {
                !has_techs || st.technologies.get(tech).copied().unwrap_or(0) > 0
            }
        };
        if unlocked {
            out.push(entry);
        }
    }
    if out.is_empty() {
        out.push(&EQUIPMENT_CATALOG[0]);
    }
    out
}

fn localize_or_pretty(ui: &Ui, key: &str) -> String {
    if let Some(loc) = ui.loc.get(key) {
        return loc.to_string();
    }
    if let Some(e) = EQUIPMENT_CATALOG.iter().find(|e| e.id == key) {
        return e.fallback_label.to_string();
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

fn stub_widget(name: String, kind: &'static str, rect: (f32, f32, f32, f32), is_button: bool) -> ScreenWidget {
    ScreenWidget {
        name,
        kind,
        rect,
        quads: Vec::new(),
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button,
        always_transparent: false,
        no_down_effect: !is_button,
        only_disable: false,
        click_id: None,
        tooltip: None,
    }
}

/// Headless widget-only fallback used only in unit tests without `HOI4_DIR` (no `.gui` loaded).
fn build_production_fallback(
    lines: &[cw_world::runtime::ProductionLine],
    country_state: Option<&cw_world::CountryState>,
    panel: &ProductionPanelState,
    viewport: (f32, f32),
) -> Screen {
    let (vw, vh) = viewport;
    let pw = 548.0_f32.min((vw - 16.0).max(280.0));
    let ph = (vh - 88.0).clamp(320.0, 720.0).min(vh);
    let py = 78.0_f32.min((vh - ph).max(0.0));
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    screen
        .widgets
        .push(stub_widget("countryproductionlineview".into(), "containerWindowType", (0.0, py, pw, ph), false));
    screen
        .widgets
        .push(stub_widget("close_button".into(), "buttonType", (pw - 38.0, py + 9.0, 28.0, 28.0), true));
    screen
        .widgets
        .push(stub_widget("prod_add_toggle".into(), "buttonType", (pw - 180.0, py + 55.0, 160.0, 28.0), true));

    let list_y = py + 96.0;
    let row_h = 66.0;
    let scroll = panel.scroll_y.max(0.0);
    for (i, _) in lines.iter().enumerate() {
        let ry = list_y + i as f32 * (row_h + 6.0) - scroll;
        if ry < list_y || ry + 46.0 > py + ph {
            continue;
        }
        let dec_x = (pw - 148.0).max(16.0);
        screen.widgets.push(stub_widget(format!("prod_dec:{i}"), "buttonType", (dec_x, ry + 18.0, 26.0, 28.0), true));
        screen.widgets.push(stub_widget(format!("prod_inc:{i}"), "buttonType", (dec_x + 70.0, ry + 18.0, 26.0, 28.0), true));
        screen.widgets.push(stub_widget(format!("prod_del:{i}"), "buttonType", (dec_x + 100.0, ry + 18.0, 26.0, 28.0), true));
    }

    if panel.show_add_picker {
        let picker_w = 276.0_f32.min((vw - 24.0).max(180.0));
        let picker_x = (pw + 8.0).min((vw - picker_w - 8.0).max(8.0));
        let picker_y = py + 44.0;
        let picker_h = (vh - picker_y - 12.0).max(120.0);
        screen
            .widgets
            .push(stub_widget("prod_add_picker".into(), "containerWindowType", (picker_x, picker_y, picker_w, picker_h), false));
        for (idx, item) in unlocked_equipment_list(country_state).iter().enumerate() {
            let iy = picker_y + 44.0 + idx as f32 * 38.0;
            if iy + 34.0 > picker_y + picker_h {
                break;
            }
            screen.widgets.push(stub_widget(
                format!("prod_add:{}", item.id),
                "buttonType",
                (picker_x + 10.0, iy, picker_w - 20.0, 34.0),
                true,
            ));
        }
    }
    screen
}

/// Headless widget-only fallback used only in unit tests without `HOI4_DIR` (no `.gui` loaded).
fn build_construction_fallback(
    queue: &[cw_world::ConstructionLine],
    viewport: (f32, f32),
) -> Screen {
    let (vw, vh) = viewport;
    let pw = 548.0_f32.min((vw - 16.0).max(280.0));
    let ph = (vh - 88.0).clamp(320.0, 720.0).min(vh);
    let py = 78.0_f32.min((vh - ph).max(0.0));
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    screen
        .widgets
        .push(stub_widget("countryconstructionsview".into(), "containerWindowType", (0.0, py, pw, ph), false));
    screen
        .widgets
        .push(stub_widget("close_button".into(), "buttonType", (pw - 38.0, py + 9.0, 28.0, 28.0), true));

    let all_buildings = SHARED_BUILDINGS
        .iter()
        .chain(NON_SHARED_BUILDINGS.iter())
        .chain(PROVINCE_BUILDINGS.iter());
    let cols = 4usize;
    let inner_x = 14.0;
    let inner_w = (pw - 28.0).max(160.0);
    let cell_w = ((inner_w - (cols - 1) as f32 * 6.0) / cols as f32).max(40.0);
    let cell_h = 34.0;
    for (idx, &(b_id, _, _)) in all_buildings.enumerate() {
        let bx = inner_x + (idx % cols) as f32 * (cell_w + 6.0);
        let by = py + 52.0 + (idx / cols) as f32 * (cell_h + 6.0);
        if by + cell_h <= py + ph {
            screen
                .widgets
                .push(stub_widget(format!("const_pick:{b_id}"), "buttonType", (bx, by, cell_w, cell_h), true));
        }
    }
    let list_y = py + 180.0;
    for (i, _) in queue.iter().enumerate() {
        let ry = list_y + i as f32 * 44.0;
        if ry + 28.0 > py + ph {
            break;
        }
        screen
            .widgets
            .push(stub_widget(format!("const_cancel:{i}"), "buttonType", (pw - 44.0, ry + 6.0, 28.0, 28.0), true));
    }
    screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{TexId, TexKey};
    use cw_ui::Rgba;
    use cw_world::runtime::ProductionLine;
    use cw_world::{ConstructionLine, Country, CountryState, State, World};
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
        buildings.insert("dockyard".into(), 4);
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
        cs.construction_lines.push(ConstructionLine {
            building: "arms_factory".into(),
            state: 64,
            level: 1,
            progress: 1800.0,
            speed: 60.0,
            cost: 7200.0,
            instant_build: false,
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
        assert_eq!(
            handle_production_click("prod_inc:0", &mut st),
            ProductionAction::ChangeFactories { line: 0, delta: 1 }
        );
        assert_eq!(
            handle_production_click("prod_dec:2", &mut st),
            ProductionAction::ChangeFactories { line: 2, delta: -1 }
        );
        assert_eq!(
            handle_production_click("prod_del:1", &mut st),
            ProductionAction::RemoveLine(1)
        );
        assert_eq!(
            handle_production_click("prod_add_toggle", &mut st),
            ProductionAction::ToggleAddPicker
        );
        assert!(st.show_add_picker);
        assert_eq!(
            handle_production_click("prod_add:infantry_equipment_1", &mut st),
            ProductionAction::AddLine("infantry_equipment_1".into())
        );
        assert!(!st.show_add_picker);
        assert_eq!(
            handle_production_click("close_button", &mut st),
            ProductionAction::Close
        );
    }

    #[test]
    fn production_screen_layout_and_picker_widgets() {
        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        let panel = ProductionPanelState {
            scroll_y: 0.0,
            show_add_picker: true,
        };
        let screen = build_production_screen(&ui, &world, "GER", &panel, (1280.0, 720.0), &mut sink);

        for name in [
            "prod_add_toggle",
            "prod_dec:0",
            "prod_inc:0",
            "prod_del:0",
            "prod_add:infantry_equipment_1",
            "prod_add:support_equipment_1",
        ] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == name)
                .unwrap_or_else(|| panic!("missing {name}"));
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
        assert_eq!(
            handle_construction_click("const_cancel:0", &mut st),
            ConstructionAction::CancelProject(0)
        );
        assert_eq!(
            handle_construction_click("close_button", &mut st),
            ConstructionAction::Close
        );
        assert_eq!(st.selected_building, None);

        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        st.selected_building = Some("industrial_complex".into());
        let screen = build_construction_screen(&ui, &world, "GER", &st, (1280.0, 720.0), &mut sink);
        for &(b_id, _, _) in SHARED_BUILDINGS
            .iter()
            .chain(NON_SHARED_BUILDINGS.iter())
            .chain(PROVINCE_BUILDINGS.iter())
        {
            let name = format!("const_pick:{b_id}");
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == name)
                .unwrap_or_else(|| panic!("missing palette button {name}"));
            assert!(w.is_button);
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 1280.0);
            let hit = screen
                .button_at(w.rect.0 + 4.0, w.rect.1 + 4.0)
                .expect("hit palette");
            assert_eq!(screen.widgets[hit].action_key(), name);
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
            &ProductionPanelState {
                scroll_y: 0.0,
                show_add_picker: true,
            },
            (640.0, 480.0),
            &mut sink,
        );
        for w in &prod.widgets {
            assert!(
                w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 640.5,
                "widget {} out of X: {:?}",
                w.name,
                w.rect
            );
            assert!(
                w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 480.5,
                "widget {} out of Y: {:?}",
                w.name,
                w.rect
            );
        }
        let cons = build_construction_screen(
            &ui,
            &world,
            "GER",
            &ConstructionPanelState {
                selected_building: Some("bunker".into()),
                scroll_y: 0.0,
            },
            (640.0, 480.0),
            &mut sink,
        );
        for w in &cons.widgets {
            assert!(
                w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 640.5,
                "widget {} out of X: {:?}",
                w.name,
                w.rect
            );
            assert!(
                w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 480.5,
                "widget {} out of Y: {:?}",
                w.name,
                w.rect
            );
        }
    }

    #[test]
    fn real_hoi4_economy_panels_use_authentic_gui_templates() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let root = Path::new(&game_dir);
        if !root.join("interface/countryproductionlineview.gui").is_file() {
            return;
        }
        let ui = Ui::load(root).expect("load real HOI4 UI");
        let world = sample_world();
        let mut sink = MockSink::default();

        // 1. Production panel with active line + equipment picker open.
        let prod_state = ProductionPanelState {
            scroll_y: 0.0,
            show_add_picker: true,
        };
        let prod = build_production_screen(
            &ui,
            &world,
            "GER",
            &prod_state,
            (1280.0, 720.0),
            &mut sink,
        );
        assert!(prod.quads.len() > 20, "expected real .gui quads");
        assert!(prod.text_quads > 20, "expected real BMFont text quads");
        for tmpl in [
            "countryproductionlineview",
            "production_military_line_entry",
            "production_equipment_window_military",
            "military_equipment_info_entry",
        ] {
            assert!(
                prod.widgets.iter().any(|w| w.name == tmpl),
                "missing real template widget {tmpl}"
            );
        }
        for glow in [
            "infantry_button_glow",
            "tank_button_glow",
            "aircraft_button_glow",
            "naval_button_glow",
            "tutorial_glow",
            "tutorial_glow_2",
            "outdated_equipment_overlay",
            "factories_sub_5x",
            "factories_add_10x",
        ] {
            assert!(
                !prod.widgets.iter().any(|w| w.name == glow),
                "glow/overlay {glow} should be hidden"
            );
        }
        for key in [
            "prod_add_toggle",
            "prod_dec:0",
            "prod_inc:0",
            "prod_del:0",
            "prod_add:infantry_equipment_1",
            "prod_add:support_equipment_1",
            "close_button",
        ] {
            let w = prod
                .widgets
                .iter()
                .find(|w| w.action_key() == key)
                .unwrap_or_else(|| panic!("missing production action_key {key}"));
            assert!(w.is_button, "{key} should be clickable");
            assert!(w.rect.2 > 0.0 && w.rect.3 > 0.0, "{key} has zero rect");
            let cx = w.rect.0 + w.rect.2 * 0.5;
            let cy = w.rect.1 + w.rect.3 * 0.5;
            let hit = prod
                .button_at(cx, cy)
                .unwrap_or_else(|| panic!("button_at missed production {key} at ({cx}, {cy})"));
            assert_eq!(
                prod.widgets[hit].action_key(),
                key,
                "wrong production button hit for {key} at ({cx}, {cy})"
            );
        }
        // Picker close button routes to prod_add_toggle (not Panel Close).
        let picker_close = prod
            .widgets
            .iter()
            .find(|w| w.name == "close")
            .expect("picker close button");
        assert_eq!(picker_close.action_key(), "prod_add_toggle");

        // 2. Construction panel with selected building + active queue item.
        let cons_state = ConstructionPanelState {
            selected_building: Some("arms_factory".into()),
            scroll_y: 0.0,
        };
        let cons = build_construction_screen(
            &ui,
            &world,
            "GER",
            &cons_state,
            (1280.0, 720.0),
            &mut sink,
        );
        assert!(cons.quads.len() > 20, "expected real construction .gui quads");
        assert!(cons.text_quads > 10, "expected real construction BMFont text quads");
        for tmpl in [
            "countryconstructionsview",
            "start_construction_entry",
            "static_consumer_goods_entry",
            "production_building_line_entry",
        ] {
            assert!(
                cons.widgets.iter().any(|w| w.name == tmpl),
                "missing real construction template {tmpl}"
            );
        }
        for hidden in [
            "tutorial_glow",
            "temp",
            "repair",
            "scorched_icon",
            "new_glow",
            "ongoing_contruction_anim",
        ] {
            assert!(
                !cons.widgets.iter().any(|w| w.name == hidden),
                "construction widget {hidden} should be hidden"
            );
        }
        // Only the selected building keeps `start_construction_overlay` visible.
        let overlays = cons
            .widgets
            .iter()
            .filter(|w| w.name == "start_construction_overlay")
            .count();
        assert_eq!(overlays, 1, "expected exactly 1 selected building overlay");

        // Every palette building button must be hit-testable (non-overlapping sections).
        for &(b_id, _, expected_frame) in SHARED_BUILDINGS
            .iter()
            .chain(NON_SHARED_BUILDINGS.iter())
            .chain(PROVINCE_BUILDINGS.iter())
        {
            let key = format!("const_pick:{b_id}");
            let w = cons
                .widgets
                .iter()
                .find(|w| w.action_key() == key)
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(w.is_button);
            assert_eq!(w.frame, expected_frame, "wrong GFX_buildings_strip frame for {b_id}");
            let cx = w.rect.0 + w.rect.2 * 0.5;
            let cy = w.rect.1 + w.rect.3 * 0.5;
            let hit = cons
                .button_at(cx, cy)
                .unwrap_or_else(|| panic!("button_at missed {key} at ({cx}, {cy})"));
            assert_eq!(
                cons.widgets[hit].action_key(),
                key,
                "wrong button hit at ({cx}, {cy})"
            );
        }

        let cancel = cons
            .widgets
            .iter()
            .find(|w| w.action_key() == "const_cancel:0")
            .expect("missing const_cancel:0");
        assert!(cancel.is_button);
        let cx = cancel.rect.0 + cancel.rect.2 * 0.5;
        let cy = cancel.rect.1 + cancel.rect.3 * 0.5;
        let hit = cons
            .button_at(cx, cy)
            .expect("button_at missed const_cancel:0");
        assert_eq!(cons.widgets[hit].action_key(), "const_cancel:0");

        // Zero homebrew solid white textures uploaded.
        for key in sink.map.keys() {
            if let TexKey::Sprite(s) = key {
                assert!(
                    !s.contains("white_1x1") && !s.contains("solid_white"),
                    "unexpected homebrew solid texture uploaded: {s}"
                );
            }
        }
    }
}
