//! Interactive Recruit & Deploy (`countrydeploymentview` + `templatedeploymentwindow`)
//! panel backed directly by shipped HOI4 `.gui` windows and entry templates via
//! [`Screen::load_with_bindings`], [`GuiBindings`], [`GridEntrySpec`], and
//! [`Screen::stamp_template`].

use crate::screens::{
    GridEntrySpec, GuiBindings, Screen, ScreenWidget, TextureSink, Ui, UiViewState,
};
use cw_world::recruit::{
    country_templates, template_requirements, RecruitmentQueue, EARLY_DEPLOY_MIN_PROGRESS,
};
use cw_world::DivisionTemplate;

/// Transient UI state for the interactive Recruit & Deploy panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeploymentPanelState {
    pub scroll_y: f32,
    pub selected_line: Option<u32>,
    pub picking_location_for: Option<u32>,
    /// Template currently open in the minimal template editor.
    pub editing_template: Option<String>,
    /// Buffer used when committing an edited template name.
    pub rename_buffer: String,
}

/// Action emitted by clicking a widget in the Recruit & Deploy panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeploymentAction {
    None,
    TrainTemplate(String),
    RemoveLine(u32),
    ChangeCount { line_id: u32, delta: i32 },
    PickLocation(u32),
    ForceDeploy(u32),
    Close,
}

/// Template-editor command emitted by `edit_button` / `delete_button` and the
/// editor's confirm/cancel controls.
///
/// Kept separate from [`DeploymentAction`] so existing queue dispatch keeps
/// compiling; [`apply_deployment_command`] mutates `world.oobs` template lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeploymentCommand {
    None,
    SelectTemplate(String),
    BeginEdit(String),
    RenameTemplate { old: String, new: String },
    DeleteTemplate(String),
    CancelEdit,
}

/// Route a widget click inside the Recruit & Deploy panel to a [`DeploymentAction`].
pub fn handle_deployment_click(
    widget_name: &str,
    panel: &mut DeploymentPanelState,
) -> DeploymentAction {
    if let Some(tmpl) = widget_name.strip_prefix("deploy_train:") {
        if !tmpl.is_empty() {
            return DeploymentAction::TrainTemplate(tmpl.to_string());
        }
        return DeploymentAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("deploy_inc:") {
        if let Ok(line_id) = rest.parse::<u32>() {
            panel.selected_line = Some(line_id);
            return DeploymentAction::ChangeCount { line_id, delta: 1 };
        }
        return DeploymentAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("deploy_dec:") {
        if let Ok(line_id) = rest.parse::<u32>() {
            panel.selected_line = Some(line_id);
            return DeploymentAction::ChangeCount { line_id, delta: -1 };
        }
        return DeploymentAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("deploy_loc:") {
        if let Ok(line_id) = rest.parse::<u32>() {
            panel.selected_line = Some(line_id);
            panel.picking_location_for = Some(line_id);
            return DeploymentAction::PickLocation(line_id);
        }
        return DeploymentAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("deploy_now:") {
        if let Ok(line_id) = rest.parse::<u32>() {
            panel.selected_line = Some(line_id);
            if panel.picking_location_for == Some(line_id) {
                panel.picking_location_for = None;
            }
            return DeploymentAction::ForceDeploy(line_id);
        }
        return DeploymentAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("deploy_del:") {
        if let Ok(line_id) = rest.parse::<u32>() {
            if panel.selected_line == Some(line_id) {
                panel.selected_line = None;
            }
            if panel.picking_location_for == Some(line_id) {
                panel.picking_location_for = None;
            }
            return DeploymentAction::RemoveLine(line_id);
        }
        return DeploymentAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        panel.picking_location_for = None;
        return DeploymentAction::Close;
    }
    DeploymentAction::None
}

/// Route a template-editor widget click to a [`DeploymentCommand`].
pub fn handle_deployment_command_click(
    widget_name: &str,
    panel: &mut DeploymentPanelState,
) -> DeploymentCommand {
    if let Some(name) = widget_name.strip_prefix("deploy_sel:") {
        if !name.is_empty() {
            panel.editing_template = None;
            return DeploymentCommand::SelectTemplate(name.to_string());
        }
        return DeploymentCommand::None;
    }
    if let Some(name) = widget_name.strip_prefix("deploy_edit:") {
        if !name.is_empty() {
            panel.editing_template = Some(name.to_string());
            return DeploymentCommand::BeginEdit(name.to_string());
        }
        return DeploymentCommand::None;
    }
    if let Some(name) = widget_name.strip_prefix("deploy_rename:") {
        if !name.is_empty() {
            let new = panel.rename_buffer.trim().to_string();
            if !new.is_empty() {
                return DeploymentCommand::RenameTemplate {
                    old: name.to_string(),
                    new,
                };
            }
        }
        return DeploymentCommand::None;
    }
    if let Some(name) = widget_name.strip_prefix("deploy_delete:") {
        if !name.is_empty() {
            if panel.editing_template.as_deref() == Some(name) {
                panel.editing_template = None;
            }
            return DeploymentCommand::DeleteTemplate(name.to_string());
        }
        return DeploymentCommand::None;
    }
    if widget_name == "deploy_edit_cancel" {
        panel.editing_template = None;
        return DeploymentCommand::CancelEdit;
    }
    DeploymentCommand::None
}

/// Apply a [`DeploymentCommand`] to the panel state and `world.oobs` template lists.
///
/// Returns `true` when world data changed (and the panel should rebuild).
pub fn apply_deployment_command(
    cmd: DeploymentCommand,
    panel: &mut DeploymentPanelState,
    world: &mut cw_world::World,
) -> bool {
    match cmd {
        DeploymentCommand::None | DeploymentCommand::SelectTemplate(_) => false,
        DeploymentCommand::BeginEdit(name) => {
            panel.editing_template = Some(name);
            false
        }
        DeploymentCommand::CancelEdit => {
            panel.editing_template = None;
            panel.rename_buffer.clear();
            false
        }
        DeploymentCommand::RenameTemplate { old, new } => {
            let mut changed = false;
            for oob in world.oobs.values_mut() {
                for tmpl in &mut oob.templates {
                    if tmpl.name == old {
                        tmpl.name = new.clone();
                        changed = true;
                    }
                }
            }
            if changed {
                panel.editing_template = None;
                panel.rename_buffer.clear();
            }
            changed
        }
        DeploymentCommand::DeleteTemplate(name) => {
            let mut changed = false;
            for oob in world.oobs.values_mut() {
                let before = oob.templates.len();
                oob.templates.retain(|t| t.name != name);
                changed |= oob.templates.len() != before;
            }
            if changed && panel.editing_template.as_deref() == Some(name.as_str()) {
                panel.editing_template = None;
            }
            changed
        }
    }
}

///
/// Loads the real shipped `countrydeploymentview` window via
/// [`Screen::load_with_bindings`], populates `deployments_list_gridbox` with
/// `deploy_entry` + `military_deployment_conveyor_view` /
/// `military_deployment_line_view` rows, and stamps `templatedeploymentwindow`
/// on the right side with `named_division_template_entry` cards for each of
/// `tag`'s division templates from `world.oobs`.
pub fn build_deployment_screen(
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    queue: &RecruitmentQueue,
    panel: &DeploymentPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vx, vy, vw_raw, vh_raw) = viewport;
    let vw = vw_raw.max(320.0);
    let vh = vh_raw.max(240.0);
    let templates = country_templates(world, tag);

    if !ui.gui.windows.contains_key("countrydeploymentview") {
        return build_deployment_fallback(world, tag, &templates, queue, panel, (vx, vy, vw, vh));
    }

    let view_state = view_state_for_tag(world, tag);
    let mut bindings = GuiBindings::default();
    let mut grid_entries: Vec<GridEntrySpec> = Vec::new();

    // 1. Top Reinforcements priority header row (`deploy_entry`).
    if ui.gui.windows.contains_key("deploy_entry") {
        let mut rb = GuiBindings::default();
        let reinforce_label = ui
            .loc
            .get("DEPLOYMENT_REINFORCEMENTS_LABEL")
            .or_else(|| ui.loc.get("REINFORCEMENTS"))
            .unwrap_or("Reinforcements")
            .to_string();
        rb.texts.insert("name".into(), reinforce_label);
        rb.fills.insert(
            "equipment_progressbar".into(),
            stockpile_fill_ratio(world, tag),
        );
        grid_entries.push(GridEntrySpec {
            template: "deploy_entry".into(),
            pos_override: None,
            bindings: rb,
        });
    }

    // 2. Active training lines (`military_deployment_conveyor_view` + `military_deployment_line_view`).
    let has_conveyor = ui
        .gui
        .windows
        .contains_key("military_deployment_conveyor_view");
    let has_line_view = ui.gui.windows.contains_key("military_deployment_line_view");
    let has_end_view = ui
        .gui
        .windows
        .contains_key("military_deployment_conveyor_end_view");

    for line in &queue.lines {
        let req = template_requirements(world, tag, &line.template);
        let tmpl_ref = templates.iter().copied().find(|t| t.name == line.template);
        let icon_sprite = resolve_template_counter_sprite(ui, tmpl_ref);
        let loc_label = format_deploy_location(
            world,
            line.target_province,
            panel.picking_location_for == Some(line.id),
        );
        let pct = (line.progress.clamp(0.0, 1.0) * 100.0).round() as u32;
        let eq_pct = (line.equipment_fill.clamp(0.0, 1.0) * 100.0).round() as u32;
        let can_early_deploy = line.progress + 1e-5 >= EARLY_DEPLOY_MIN_PROGRESS;

        if has_conveyor {
            let mut cb = GuiBindings::default();
            cb.texts
                .insert("generic_name_edit".into(), line.template.clone());
            cb.texts.insert("amount".into(), line.count.to_string());
            cb.texts
                .insert("deploy_location_button".into(), loc_label.clone());
            cb.sprites.insert("template_icon".into(), icon_sprite);

            cb.click_ids.insert(
                "deploy_location_button".into(),
                format!("deploy_loc:{}", line.id),
            );
            cb.click_ids
                .insert("decrease_amount".into(), format!("deploy_dec:{}", line.id));
            cb.click_ids
                .insert("increase_amount".into(), format!("deploy_inc:{}", line.id));
            cb.click_ids.insert(
                "deploy_conveyor_button".into(),
                format!("deploy_now:{}", line.id),
            );
            cb.click_ids.insert(
                "cancel_conveyor_button".into(),
                format!("deploy_del:{}", line.id),
            );

            cb.frames
                .insert("low_prio".into(), if line.priority == 0 { 2 } else { 0 });
            cb.frames
                .insert("medium_prio".into(), if line.priority == 1 { 2 } else { 0 });
            cb.frames
                .insert("high_prio".into(), if line.priority >= 2 { 2 } else { 0 });

            cb.tooltips.insert(
                "deploy_conveyor_button".into(),
                (
                    format!("Deploy {}", line.template),
                    vec![
                        format!("Training: {pct}% ({} days total)", req.training_days),
                        format!(
                            "Equipment: {eq_pct}% | Manpower: {}/{}",
                            line.manpower_filled, req.manpower
                        ),
                        if can_early_deploy {
                            "Ready for immediate deployment".to_string()
                        } else {
                            "Requires at least 20% training to deploy early".to_string()
                        },
                    ],
                ),
            );
            cb.tooltips.insert(
                "deploy_location_button".into(),
                (
                    "Deployment Location".to_string(),
                    vec![
                        format!("Current: {loc_label}"),
                        "Click to pick a province on the map".to_string(),
                    ],
                ),
            );

            for hidden in [
                "foreign_template_flag",
                "colonial_force_flag_frame",
                "exile_force_flag_frame",
                "obsolete_template_warning",
                "tutorial_highlight_add_unit",
                "deploy_group_button",
                "deploy_group_button_icon",
                "add_button",
                "add_limit_bg",
                "add_limit",
            ] {
                cb.hidden.insert(hidden.into());
            }

            grid_entries.push(GridEntrySpec {
                template: "military_deployment_conveyor_view".into(),
                pos_override: None,
                bindings: cb,
            });
        }

        if has_line_view {
            let mut lb = GuiBindings::default();
            lb.texts
                .insert("editbox".into(), format!("{} ({pct}%)", line.template));
            lb.texts
                .insert("series_number".into(), format!("x{}", line.count));
            lb.fills.insert(
                "equipment_progressbar".into(),
                line.equipment_fill.clamp(0.0, 1.0),
            );
            lb.fills
                .insert("training_progressbar".into(), line.progress.clamp(0.0, 1.0));
            lb.click_ids.insert(
                "deploy_line_button".into(),
                format!("deploy_now:{}", line.id),
            );
            lb.click_ids.insert(
                "cancel_line_button".into(),
                format!("deploy_del:{}", line.id),
            );
            lb.hidden.insert("expanded_window".into());
            lb.hidden.insert("expand_button".into());

            grid_entries.push(GridEntrySpec {
                template: "military_deployment_line_view".into(),
                pos_override: None,
                bindings: lb,
            });
        }

        if has_end_view {
            grid_entries.push(GridEntrySpec {
                template: "military_deployment_conveyor_end_view".into(),
                pos_override: None,
                bindings: GuiBindings::default(),
            });
        }
    }

    bindings.scroll_offsets.insert(
        "deployments_list_gridbox".into(),
        (0.0, panel.scroll_y.max(0.0)),
    );
    bindings
        .grid_items
        .insert("deployments_list_gridbox".into(), grid_entries);

    let mut screen = match Screen::load_with_bindings(
        ui,
        "countrydeploymentview",
        (vx, vy, vw, vh),
        &view_state,
        &bindings,
        sink,
    ) {
        Ok(s) => s,
        Err(_) => {
            return build_deployment_fallback(
                world,
                tag,
                &templates,
                queue,
                panel,
                (vx, vy, vw, vh),
            )
        }
    };

    // 3. Stamp real `templatedeploymentwindow` on the right side.
    if ui.gui.windows.contains_key("templatedeploymentwindow") {
        stamp_template_window(
            &mut screen,
            ui,
            world,
            tag,
            &templates,
            panel,
            (vx, vy, vw, vh),
            &view_state,
            sink,
        );
    }

    screen.dirty = true;
    screen
}

#[allow(clippy::too_many_arguments)]
fn stamp_template_window(
    screen: &mut Screen,
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    templates: &[&DivisionTemplate],
    panel: &DeploymentPanelState,
    viewport: (f32, f32, f32, f32),
    view_state: &UiViewState,
    sink: &mut impl TextureSink,
) {
    let (vx, vy, vw, vh) = viewport;
    let mut tb = GuiBindings::default();

    // Hide subviews, dropdown overlays, and tutorial highlights.
    for hidden in [
        "div_templ_custom_icon_view",
        "tutorial_highlight_train",
        "expanded_window",
        "show_decommissioned_templates_window",
    ] {
        tb.hidden.insert(hidden.into());
    }
    tb.texts.insert(
        "special_forces_cap".into(),
        format!("{}/24", templates.len()),
    );

    // Minimal template editor: while a template is being edited, the designer
    // button commits the rename buffer and the foreign-template dropdown cancels.
    if let Some(editing) = &panel.editing_template {
        tb.texts
            .insert("template_title".into(), format!("Editing: {editing}"));
        tb.click_ids.insert(
            "open_designer_button".into(),
            format!("deploy_rename:{editing}"),
        );
        tb.click_ids.insert(
            "foreign_templates_drop_down".into(),
            "deploy_edit_cancel".into(),
        );
        tb.tooltips.insert(
            "open_designer_button".into(),
            (
                "Commit Rename".into(),
                vec![
                    format!("Rename {editing} to '{}'", panel.rename_buffer),
                    "Set the name through DeploymentPanelState::rename_buffer".into(),
                ],
            ),
        );
        tb.tooltips.insert(
            "foreign_templates_drop_down".into(),
            (
                "Cancel Edit".into(),
                vec!["Close the template editor".into()],
            ),
        );
    }

    let has_entry = ui.gui.windows.contains_key("named_division_template_entry");
    if has_entry {
        let mut entries = Vec::with_capacity(templates.len());
        for tmpl in templates {
            let req = template_requirements(world, tag, &tmpl.name);
            let mut eb = GuiBindings::default();
            eb.texts.insert("name".into(), tmpl.name.clone());
            eb.texts.insert(
                "template_cap".into(),
                format!("{}K", (req.manpower + 500) / 1000),
            );
            eb.sprites.insert(
                "counter".into(),
                resolve_template_counter_sprite(ui, Some(tmpl)),
            );
            eb.click_ids.insert(
                "add_template_button".into(),
                format!("deploy_train:{}", tmpl.name),
            );

            let mut tip_lines = vec![
                format!(
                    "Battalions: {} line, {} support",
                    tmpl.regiments.len(),
                    tmpl.support.len()
                ),
                format!(
                    "Manpower: {} | Training: {} days",
                    req.manpower, req.training_days
                ),
            ];
            for (eq, amt) in &req.equipment {
                tip_lines.push(format!("{eq}: {:.0}", amt));
            }
            eb.tooltips.insert(
                "add_template_button".into(),
                (tmpl.name.clone(), tip_lines.clone()),
            );
            eb.tooltips
                .insert("counter".into(), (tmpl.name.clone(), tip_lines));

            for hidden in [
                "Background_obsolete",
                "obsolete_template_warning",
                "special_forces_icon",
                "can_paradrop_icon",
                "tutorial_highlight_train",
                "foreign_template_flag",
                "colonial_force_flag_frame",
                "exile_force_flag_frame",
                "obsolete",
            ] {
                eb.hidden.insert(hidden.into());
            }
            eb.click_ids
                .insert("edit_button".into(), format!("deploy_edit:{}", tmpl.name));
            eb.click_ids.insert(
                "delete_button".into(),
                format!("deploy_delete:{}", tmpl.name),
            );
            eb.tooltips.insert(
                "edit_button".into(),
                (
                    format!("Edit {}", tmpl.name),
                    vec!["Open the minimal template editor".into()],
                ),
            );
            eb.tooltips.insert(
                "delete_button".into(),
                (
                    format!("Delete {}", tmpl.name),
                    vec!["Remove this division template".into()],
                ),
            );
            if panel.editing_template.as_deref() == Some(tmpl.name.as_str()) {
                eb.texts.insert("template_cap".into(), "EDIT".into());
            }

            entries.push(GridEntrySpec {
                template: "named_division_template_entry".into(),
                pos_override: None,
                bindings: eb,
            });
        }
        tb.grid_items.insert("templates_grid".into(), entries);
    }

    // Compensate for the template's own position so `templatedeploymentwindow`
    // lands cleanly to the right of `countrydeploymentview` at `(vx + 538, vy + 78)`.
    let (tpl_x, tpl_y) = ui
        .gui
        .windows
        .get("templatedeploymentwindow")
        .map(|w| {
            let ((x, _), (y, _)) = w.position_raw();
            (x as f32, y as f32)
        })
        .unwrap_or((0.0, 0.0));

    let target_w = 375.0_f32;
    let target_x = (vx + 538.0).min((vx + vw - target_w).max(vx));
    let target_y = (vy + 78.0).min((vy + vh - 200.0).max(vy));
    let target_h = (vh - (target_y - vy)).max(160.0);
    let parent_rect = (target_x - tpl_x, target_y - tpl_y, target_w, target_h);
    let scissor = Some([
        vx.max(0.0) as u32,
        vy.max(0.0) as u32,
        vw.ceil().max(1.0) as u32,
        vh.ceil().max(1.0) as u32,
    ]);

    screen.stamp_template(
        ui,
        "templatedeploymentwindow",
        parent_rect,
        scissor,
        view_state,
        &tb,
        sink,
    );
}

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

fn stockpile_fill_ratio(world: &cw_world::World, tag: &str) -> f32 {
    let total: i64 = world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .map(|s| s.equipment_stockpile.values().filter(|&&v| v > 0).sum())
        .unwrap_or(0);
    if total <= 0 {
        0.0
    } else {
        (total as f32 / 2000.0).clamp(0.15, 1.0)
    }
}

fn resolve_template_counter_sprite(ui: &Ui, tmpl: Option<&DivisionTemplate>) -> String {
    if let Some(t) = tmpl {
        // Pick highest-priority combat battalion type for the counter sprite.
        let priority = |u: &str| -> u8 {
            if u.contains("armor") {
                5
            } else if u.contains("mechanized") {
                4
            } else if u.contains("motorized") {
                3
            } else if u.contains("mountaineers")
                || u.contains("marine")
                || u.contains("paratrooper")
            {
                2
            } else if u.contains("cavalry") {
                1
            } else {
                0
            }
        };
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

fn format_deploy_location(
    world: &cw_world::World,
    target_province: Option<u32>,
    is_picking: bool,
) -> String {
    if is_picking {
        return "Select Province...".to_string();
    }
    let Some(prov) = target_province else {
        return "No Location".to_string();
    };
    let prov_i64 = prov as i64;
    if let Some(st) = world
        .states
        .values()
        .find(|s| s.provinces.contains(&prov_i64))
    {
        if !st.name.is_empty() {
            return format!("{} (#{prov})", st.name);
        }
    }
    format!("Province #{prov}")
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle.is_empty() || h.len() < needle.len() {
        return false;
    }
    h.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn stub_widget(
    name: String,
    kind: &'static str,
    rect: (f32, f32, f32, f32),
    is_button: bool,
    click_id: Option<String>,
) -> ScreenWidget {
    ScreenWidget {
        name,
        kind,
        rect,
        quads: Vec::new(),
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: is_button || click_id.is_some(),
        always_transparent: false,
        no_down_effect: !is_button,
        only_disable: false,
        click_id,
        tooltip: None,
    }
}

/// Headless widget-only fallback used only in unit tests without `HOI4_DIR` (no `.gui` loaded).
fn build_deployment_fallback(
    _world: &cw_world::World,
    _tag: &str,
    templates: &[&DivisionTemplate],
    queue: &RecruitmentQueue,
    panel: &DeploymentPanelState,
    viewport: (f32, f32, f32, f32),
) -> Screen {
    let (vx, vy, vw, vh) = viewport;
    let pw = 544.0_f32.min((vw - 16.0).max(280.0));
    let ph = (vh - 88.0).clamp(240.0, 720.0).min(vh);
    let py = (vy + 78.0).min((vy + vh - ph).max(vy));
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };

    screen.widgets.push(stub_widget(
        "countrydeploymentview".into(),
        "containerWindowType",
        (vx, py, pw, ph),
        false,
        None,
    ));
    screen.widgets.push(stub_widget(
        "close_button".into(),
        "buttonType",
        (vx + pw - 38.0, py + 9.0, 28.0, 28.0),
        true,
        None,
    ));

    let scroll = panel.scroll_y.max(0.0);
    for (i, line) in queue.lines.iter().enumerate() {
        let ry = py + 64.0 + i as f32 * 96.0 - scroll;
        if ry < py + 48.0 || ry + 84.0 > py + ph {
            continue;
        }
        screen.widgets.push(stub_widget(
            "deploy_location_button".into(),
            "buttonType",
            (vx + 90.0, ry + 46.0, 140.0, 28.0),
            true,
            Some(format!("deploy_loc:{}", line.id)),
        ));
        screen.widgets.push(stub_widget(
            "decrease_amount".into(),
            "buttonType",
            (vx + 312.0, ry + 10.0, 28.0, 28.0),
            true,
            Some(format!("deploy_dec:{}", line.id)),
        ));
        screen.widgets.push(stub_widget(
            "increase_amount".into(),
            "buttonType",
            (vx + 383.0, ry + 10.0, 28.0, 28.0),
            true,
            Some(format!("deploy_inc:{}", line.id)),
        ));
        screen.widgets.push(stub_widget(
            "deploy_conveyor_button".into(),
            "buttonType",
            (vx + 421.0, ry + 47.0, 26.0, 26.0),
            true,
            Some(format!("deploy_now:{}", line.id)),
        ));
        screen.widgets.push(stub_widget(
            "cancel_conveyor_button".into(),
            "buttonType",
            (vx + 450.0, ry + 47.0, 26.0, 26.0),
            true,
            Some(format!("deploy_del:{}", line.id)),
        ));
    }

    let tw = 375.0_f32.min((vw - 16.0).max(200.0));
    let tx = (vx + 538.0).min((vx + vw - tw).max(vx));
    screen.widgets.push(stub_widget(
        "templatedeploymentwindow".into(),
        "containerWindowType",
        (tx, py, tw, ph),
        false,
        None,
    ));
    for (i, tmpl) in templates.iter().enumerate() {
        let ty = py + 138.0 + i as f32 * 76.0;
        if ty + 68.0 > py + ph {
            break;
        }
        screen.widgets.push(stub_widget(
            "add_template_button".into(),
            "buttonType",
            (tx + 158.0, ty + 40.0, 71.0, 26.0),
            true,
            Some(format!("deploy_train:{}", tmpl.name)),
        ));
        screen.widgets.push(stub_widget(
            "edit_button".into(),
            "buttonType",
            (tx + 118.0, ty + 40.0, 18.0, 18.0),
            true,
            Some(format!("deploy_edit:{}", tmpl.name)),
        ));
        screen.widgets.push(stub_widget(
            "delete_button".into(),
            "buttonType",
            (tx + 138.0, ty + 40.0, 18.0, 18.0),
            true,
            Some(format!("deploy_delete:{}", tmpl.name)),
        ));
    }

    screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{TexId, TexKey};
    use cw_ui::Rgba;
    use cw_world::{
        Country, CountryState, DivisionTemplate, Oob, OobKind, OobRef, Slot, State, World,
    };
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
        Ui::load(Path::new("/nonexistent_cw_gui_deploy_test_dir")).expect("empty Ui::load")
    }

    fn sample_world() -> World {
        let mut world = World::default();
        world.states.insert(
            64,
            State {
                id: 64,
                name: "STATE_64".into(),
                owner: Some("GER".into()),
                provinces: vec![6521],
                ..Default::default()
            },
        );
        let inf = DivisionTemplate {
            name: "Infanterie-Division".into(),
            regiments: vec![
                Slot {
                    unit_type: "infantry".into(),
                    x: 0,
                    y: 0,
                },
                Slot {
                    unit_type: "infantry".into(),
                    x: 0,
                    y: 1,
                },
            ],
            ..Default::default()
        };
        let panzer = DivisionTemplate {
            name: "Panzer-Division".into(),
            regiments: vec![
                Slot {
                    unit_type: "light_armor".into(),
                    x: 0,
                    y: 0,
                },
                Slot {
                    unit_type: "motorized".into(),
                    x: 1,
                    y: 0,
                },
            ],
            ..Default::default()
        };
        world.oobs.insert(
            "GER_1936".into(),
            Oob {
                name: "GER_1936".into(),
                templates: vec![inf, panzer],
                ..Default::default()
            },
        );
        let mut cs = CountryState::default();
        cs.equipment_stockpile
            .insert("infantry_equipment_1".into(), 2500);
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                oobs: vec![OobRef {
                    kind: OobKind::Army,
                    name: "GER_1936".into(),
                }],
                state: Some(cs),
                ..Default::default()
            },
        );
        world
    }

    #[test]
    fn deployment_click_routing() {
        let mut st = DeploymentPanelState::default();
        assert_eq!(
            handle_deployment_click("deploy_train:Infanterie-Division", &mut st),
            DeploymentAction::TrainTemplate("Infanterie-Division".into())
        );
        assert_eq!(
            handle_deployment_click("deploy_inc:1", &mut st),
            DeploymentAction::ChangeCount {
                line_id: 1,
                delta: 1
            }
        );
        assert_eq!(st.selected_line, Some(1));
        assert_eq!(
            handle_deployment_click("deploy_dec:1", &mut st),
            DeploymentAction::ChangeCount {
                line_id: 1,
                delta: -1
            }
        );
        assert_eq!(
            handle_deployment_click("deploy_loc:1", &mut st),
            DeploymentAction::PickLocation(1)
        );
        assert_eq!(st.picking_location_for, Some(1));
        assert_eq!(
            handle_deployment_click("deploy_now:1", &mut st),
            DeploymentAction::ForceDeploy(1)
        );
        assert_eq!(st.picking_location_for, None);
        assert_eq!(
            handle_deployment_click("deploy_del:1", &mut st),
            DeploymentAction::RemoveLine(1)
        );
        assert_eq!(st.selected_line, None);
        assert_eq!(
            handle_deployment_click("close_button", &mut st),
            DeploymentAction::Close
        );
        assert_eq!(
            handle_deployment_click("unknown_widget", &mut st),
            DeploymentAction::None
        );
    }

    #[test]
    fn template_editor_commands_rename_delete_and_cancel() {
        let mut world = sample_world();
        let mut panel = DeploymentPanelState::default();

        assert_eq!(
            handle_deployment_command_click("deploy_edit:Infanterie-Division", &mut panel),
            DeploymentCommand::BeginEdit("Infanterie-Division".into())
        );
        assert_eq!(
            panel.editing_template.as_deref(),
            Some("Infanterie-Division")
        );

        panel.rename_buffer = "  Grenadier-Division  ".into();
        let cmd = handle_deployment_command_click("deploy_rename:Infanterie-Division", &mut panel);
        assert_eq!(
            cmd,
            DeploymentCommand::RenameTemplate {
                old: "Infanterie-Division".into(),
                new: "Grenadier-Division".into()
            }
        );
        assert!(apply_deployment_command(cmd, &mut panel, &mut world));
        assert_eq!(panel.editing_template, None);
        let names: Vec<&str> = world.oobs["GER_1936"]
            .templates
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert!(names.contains(&"Grenadier-Division"));
        assert!(!names.contains(&"Infanterie-Division"));

        let cmd = handle_deployment_command_click("deploy_delete:Panzer-Division", &mut panel);
        assert_eq!(
            cmd,
            DeploymentCommand::DeleteTemplate("Panzer-Division".into())
        );
        assert!(apply_deployment_command(cmd, &mut panel, &mut world));
        assert!(world.oobs["GER_1936"]
            .templates
            .iter()
            .all(|t| t.name != "Panzer-Division"));

        assert_eq!(
            handle_deployment_command_click("deploy_edit_cancel", &mut panel),
            DeploymentCommand::CancelEdit
        );
        assert_eq!(
            handle_deployment_command_click("nope", &mut panel),
            DeploymentCommand::None
        );
    }

    #[test]
    fn deployment_fallback_screen_emits_expected_click_ids() {
        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        let mut queue = RecruitmentQueue::new();
        let line_id = queue.add_line("Infanterie-Division".into(), 2, Some(6521));
        queue.lines[0].progress = 0.45;
        queue.lines[0].equipment_fill = 0.85;

        let panel = DeploymentPanelState::default();
        let screen = build_deployment_screen(
            &ui,
            &world,
            "GER",
            &queue,
            &panel,
            (0.0, 0.0, 1280.0, 720.0),
            &mut sink,
        );

        for expected in [
            format!("deploy_loc:{line_id}"),
            format!("deploy_dec:{line_id}"),
            format!("deploy_inc:{line_id}"),
            format!("deploy_now:{line_id}"),
            format!("deploy_del:{line_id}"),
            "deploy_train:Infanterie-Division".to_string(),
            "deploy_train:Panzer-Division".to_string(),
            "deploy_edit:Infanterie-Division".to_string(),
            "deploy_delete:Infanterie-Division".to_string(),
            "close_button".to_string(),
        ] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == expected)
                .unwrap_or_else(|| panic!("missing widget {expected}"));
            assert!(w.is_button, "{expected} must be a button");
        }
    }

    #[test]
    fn real_hoi4_deployment_panel_uses_authentic_gui_templates() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let root = Path::new(&game_dir);
        if !root.join("interface/countrydeploymentview.gui").is_file() {
            return;
        }

        let ui = Ui::load(root).expect("load real HOI4 UI");
        let world = sample_world();
        let mut sink = MockSink::default();
        let mut queue = RecruitmentQueue::new();
        let line_id = queue.add_line("Infanterie-Division".into(), 3, Some(6521));
        queue.lines[0].progress = 0.35;
        queue.lines[0].equipment_fill = 0.90;
        queue.lines[0].manpower_filled = 2000;

        let panel = DeploymentPanelState::default();
        let screen = build_deployment_screen(
            &ui,
            &world,
            "GER",
            &queue,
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
            "countrydeploymentview",
            "deploy_entry",
            "military_deployment_conveyor_view",
            "military_deployment_line_view",
            "templatedeploymentwindow",
            "named_division_template_entry",
        ] {
            assert!(
                screen.widgets.iter().any(|w| w.name == tmpl),
                "missing real shipped template widget {tmpl}"
            );
        }

        for hidden in ["div_templ_custom_icon_view", "tutorial_highlight_train"] {
            assert!(
                !screen.widgets.iter().any(|w| w.name == hidden),
                "overlay widget {hidden} should be hidden"
            );
        }

        for expected in [
            format!("deploy_loc:{line_id}"),
            format!("deploy_dec:{line_id}"),
            format!("deploy_inc:{line_id}"),
            format!("deploy_now:{line_id}"),
            format!("deploy_del:{line_id}"),
            "deploy_train:Infanterie-Division".to_string(),
            "deploy_train:Panzer-Division".to_string(),
            "deploy_edit:Infanterie-Division".to_string(),
            "deploy_delete:Infanterie-Division".to_string(),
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
