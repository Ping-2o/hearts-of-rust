//! Milestone 1 interactive panel dispatch, screen assembly, wheel routing, and
//! live hover tooltips for `cw-gui`.

use crate::m2_ui;
use crate::m3_ui::{self, M3PanelStates};
use crate::mapview::MapView;
use crate::panel_combat::build_combat_inspector_screen;
use crate::panel_deployment::{
    apply_deployment_command, build_deployment_screen, handle_deployment_click,
    handle_deployment_command_click, DeploymentAction, DeploymentCommand, DeploymentPanelState,
};
use crate::panel_diplomacy::{
    build_diplomacy_screen, handle_diplomacy_click, DiplomacyAction, DiplomacyPanelState,
};
use crate::panel_economy::{
    build_construction_screen, build_production_screen, handle_construction_click,
    handle_production_click, ConstructionAction, ConstructionPanelState, ProductionAction,
    ProductionPanelState,
};
use crate::panel_events::EventPopupData;
use crate::panel_focus::{
    build_focus_screen, focus_tooltip_lines, handle_focus_click, FocusPanelAction, FocusPanelState,
};
use crate::panel_politics::{
    build_decisions_screen, build_politics_screen, handle_decisions_click,
    handle_politics_click, DecisionRowData, DecisionsAction, DecisionsPanelState, PoliticsAction,
    PoliticsPanelState,
};
use crate::panel_tech::{
    build_tech_screen, handle_tech_click, tech_tooltip_lines, TechPanelAction, TechPanelState,
};
use crate::screens::{Screen, TextureSink, Ui, UiViewState};
use crate::ui_bind::{build_state_view_bindings, format_manpower};
use crate::ui_widgets::TooltipContent;
use cw_world::decisions_rt::DecisionView;
use cw_world::economy::compute_country_economy;
use cw_world::recruit::RecruitmentQueue;
use cw_world::{GameDate, PendingEvent, PlayerCommand};

/// Mutable bundle of Milestone 1, 2 & 3 panel states passed to panel builders & handlers.
pub struct PanelStates<'a> {
    pub focus: &'a mut FocusPanelState,
    pub tech: &'a mut TechPanelState,
    pub prod: &'a mut ProductionPanelState,
    pub constr: &'a mut ConstructionPanelState,
    pub pol: &'a mut PoliticsPanelState,
    pub dec: &'a mut DecisionsPanelState,
    pub deploy: &'a mut DeploymentPanelState,
    pub diplo: &'a mut DiplomacyPanelState,
    pub m3: &'a mut M3PanelStates,
    pub army_tab: u8,
    pub selected_battle: Option<u32>,
}

/// Result of handling a click inside an active interactive panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelClickOutcome {
    /// Widget was not owned by a custom M1 panel; fall through to standard `route_button_click`.
    Unhandled,
    /// Handled inside the panel; rebuild active panel (and topbar if `rebuild_topbar`).
    Rebuild { rebuild_topbar: bool },
    /// Switch the active panel to another named panel (e.g. `"focus_tree"`).
    OpenPanel(&'static str),
    /// Close the active panel.
    ClosePanel,
}

/// Convert a [`PendingEvent`] into [`EventPopupData`] for [`crate::panel_events::build_event_popup`].
pub fn event_popup_data(event_idx: usize, pe: &PendingEvent) -> EventPopupData {
    EventPopupData {
        event_idx,
        id: pe.id.clone(),
        title: pe.title.clone(),
        desc: pe.desc.clone(),
        picture: pe.picture.clone().unwrap_or_default(),
        is_news: pe.id.starts_with("news."),
        options: pe.options.iter().map(|o| o.name.clone()).collect(),
    }
}

/// Convert live [`DecisionView`] entries into UI [`DecisionRowData`].
pub fn decision_rows(ui: &Ui, views: Vec<DecisionView>) -> Vec<DecisionRowData> {
    views
        .into_iter()
        .map(|d| {
            let name = ui
                .loc
                .get(&d.id)
                .map(str::to_string)
                .unwrap_or_else(|| prettify_key(&d.id));
            let category = ui
                .loc
                .get(&d.category)
                .map(str::to_string)
                .unwrap_or_else(|| prettify_key(&d.category));
            DecisionRowData {
                id: d.id,
                category,
                name,
                pp_cost: d.pp_cost,
                can_take: d.can_take,
                days_remove: d.days_remove,
                active_days_left: d.active_days_left,
                cooldown_days_left: d.cooldown_days_left,
                reason: d.reason,
            }
        })
        .collect()
}

/// Build either an interactive Milestone 1 panel or a standard `.gui` [`Screen`].
pub fn build_panel_screen(
    name: &str,
    ui: &Ui,
    view: &MapView,
    state: &UiViewState,
    vp: (f32, f32, f32, f32),
    panels: &PanelStates<'_>,
    sink: &mut impl TextureSink,
) -> Result<Screen, String> {
    let vp_size = (vp.2, vp.3);
    let tag = view.player_tag();
    match name {
        "countrypoliticsview" => {
            build_politics_screen(ui, &view.world, tag, state, panels.pol, vp, sink)
        }
        "countrystateview" => {
            let bindings = build_state_view_bindings(state);
            Screen::load_with_bindings(ui, name, vp, state, &bindings, sink)
        }
        "countrydiplomacyview" => Ok(build_diplomacy_screen(
            ui,
            &view.world,
            &view.war.diplo,
            tag,
            state,
            panels.diplo,
            vp,
            sink,
        )),
        "countrydeploymentview" => {
            let empty_q = RecruitmentQueue::new();
            let q = view.war.queues.get(tag).unwrap_or(&empty_q);
            Ok(build_deployment_screen(
                ui,
                &view.world,
                tag,
                q,
                panels.deploy,
                vp,
                sink,
            ))
        }
        "landcombatview" => {
            let bid = panels
                .selected_battle
                .or_else(|| view.war.combat.battles.first().map(|b| b.id));
            if let Some(data) = bid.and_then(|id| m2_ui::build_combat_inspector_data(view, ui, id)) {
                Ok(build_combat_inspector_screen(ui, &data, vp, sink))
            } else {
                Screen::load(ui, name, vp, state, sink)
            }
        }
        "focus_tree" => Ok(build_focus_screen(ui, &view.world, tag, panels.focus, vp_size, sink)),
        "countrytechnologyview" => {
            Ok(build_tech_screen(ui, &view.world, tag, panels.tech, vp_size, sink))
        }
        "countryproductionlineview" => {
            Ok(build_production_screen(ui, &view.world, tag, panels.prod, vp_size, sink))
        }
        "countryconstructionsview" => {
            Ok(build_construction_screen(ui, &view.world, tag, panels.constr, vp_size, sink))
        }
        "countrydecisionview" => {
            let rows = decision_rows(ui, view.available_decisions(tag));
            Ok(build_decisions_screen(ui, &rows, panels.dec, vp_size, sink))
        }
        "countrytradeview" | "countryarmyview" => {
            if let Some(s) = m3_ui::build_m3_panel(name, ui, view, state, vp, panels.m3, sink) {
                Ok(s)
            } else {
                Screen::load(ui, name, vp, state, sink)
            }
        }
        _ => Screen::load(ui, name, vp, state, sink),
    }
}

/// Route a widget click inside `panel_name`, dispatching [`PlayerCommand`]s onto `view`.
pub fn handle_active_panel_click(
    panel_name: &str,
    widget_name: &str,
    view: &mut MapView,
    panels: &mut PanelStates<'_>,
) -> PanelClickOutcome {
    let tag = view.player_tag().to_string();
    match panel_name {
        "focus_tree" => match handle_focus_click(widget_name, &view.world, &tag) {
            FocusPanelAction::SelectFocus(fid) => {
                if let Err(e) = view.apply_player_command(PlayerCommand::SelectFocus(fid)) {
                    eprintln!("SelectFocus failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            FocusPanelAction::CancelFocus => {
                if let Err(e) = view.apply_player_command(PlayerCommand::CancelFocus) {
                    eprintln!("CancelFocus failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            FocusPanelAction::Close => PanelClickOutcome::ClosePanel,
            FocusPanelAction::None => PanelClickOutcome::Unhandled,
        },
        "countrytechnologyview" => match handle_tech_click(widget_name, panels.tech) {
            TechPanelAction::PickSlot(_) | TechPanelAction::SelectFolder(_) => {
                PanelClickOutcome::Rebuild { rebuild_topbar: false }
            }
            TechPanelAction::StartResearch { slot, tech } => {
                if let Err(e) = view.apply_player_command(PlayerCommand::StartResearch { slot, tech }) {
                    eprintln!("StartResearch failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            TechPanelAction::CancelResearch { slot, tech } => {
                // Resolve the stable tech identity to its current positional slot
                // index (the world stores in-progress research in a BTreeMap keyed
                // by tech id, so positions shift when a tech finishes).
                let resolved = view
                    .world
                    .countries
                    .get(&tag)
                    .and_then(|c| c.state.as_ref())
                    .and_then(|s| s.research_slots_in_progress.keys().position(|k| k == &tech))
                    .unwrap_or(slot);
                if let Err(e) =
                    view.apply_player_command(PlayerCommand::CancelResearch { slot: resolved })
                {
                    eprintln!("CancelResearch failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            TechPanelAction::Close => PanelClickOutcome::ClosePanel,
            TechPanelAction::None => PanelClickOutcome::Unhandled,
        },
        "countryproductionlineview" => match handle_production_click(widget_name, panels.prod) {
            ProductionAction::ChangeFactories { line, delta } => {
                // Never request more factories than the country actually owns:
                // the header must stay `used <= total` and rebalance otherwise
                // silently starves lower lines.
                let can_grow = if delta <= 0 {
                    true
                } else {
                    let econ = compute_country_economy(&view.world, &tag);
                    let requested: i64 = view
                        .world
                        .countries
                        .get(&tag)
                        .and_then(|c| c.state.as_ref())
                        .map(|s| {
                            s.production_lines
                                .iter()
                                .map(|l| l.requested_factories.max(0))
                                .sum()
                        })
                        .unwrap_or(0);
                    requested < econ.total_mil as i64
                };
                if can_grow {
                    if let Err(e) = view.apply_player_command(
                        PlayerCommand::SetProductionFactories { line, delta },
                    ) {
                        eprintln!("SetProductionFactories failed: {e}");
                    }
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            ProductionAction::RemoveLine(line) => {
                if let Err(e) = view.apply_player_command(PlayerCommand::RemoveProductionLine(line)) {
                    eprintln!("RemoveProductionLine failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            ProductionAction::AddLine(equipment) => {
                if let Err(e) = view.apply_player_command(PlayerCommand::AddProductionLine {
                    equipment,
                    factories: 1,
                }) {
                    eprintln!("AddProductionLine failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            ProductionAction::ToggleAddPicker => {
                PanelClickOutcome::Rebuild { rebuild_topbar: false }
            }
            ProductionAction::Close => PanelClickOutcome::ClosePanel,
            ProductionAction::None => PanelClickOutcome::Unhandled,
        },
        "countryconstructionsview" => match handle_construction_click(widget_name, panels.constr) {
            ConstructionAction::SelectBuilding(_) => {
                PanelClickOutcome::Rebuild { rebuild_topbar: false }
            }
            ConstructionAction::CancelProject(idx) => {
                if let Err(e) =
                    view.apply_player_command(PlayerCommand::CancelConstruction { index: idx })
                {
                    eprintln!("CancelConstruction failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            ConstructionAction::Close => PanelClickOutcome::ClosePanel,
            ConstructionAction::None => PanelClickOutcome::Unhandled,
        },
        "countrypoliticsview" => match handle_politics_click(widget_name, panels.pol) {
            PoliticsAction::OpenFocusTree => PanelClickOutcome::OpenPanel("focus_tree"),
            PoliticsAction::OpenSlotPicker(_) | PoliticsAction::CloseSlotPicker => {
                PanelClickOutcome::Rebuild { rebuild_topbar: false }
            }
            PoliticsAction::PickIdea { slot, idea } => {
                if let Err(e) =
                    view.apply_player_command(PlayerCommand::SetLawOrAdvisor { slot, idea })
                {
                    eprintln!("SetLawOrAdvisor failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            PoliticsAction::Close => PanelClickOutcome::ClosePanel,
            PoliticsAction::None => PanelClickOutcome::Unhandled,
        },
        "countrydecisionview" => match handle_decisions_click(widget_name) {
            DecisionsAction::TakeDecision(id) => {
                if let Err(e) = view.apply_player_command(PlayerCommand::TakeDecision(id)) {
                    eprintln!("TakeDecision failed: {e}");
                }
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            DecisionsAction::Close => PanelClickOutcome::ClosePanel,
            DecisionsAction::None => PanelClickOutcome::Unhandled,
        },
        "countrydeploymentview" => {
            // Template-editor widgets (select/edit/rename/delete) route through
            // the command path; queue widgets fall through to the action path.
            let cmd = handle_deployment_command_click(widget_name, panels.deploy);
            if cmd != DeploymentCommand::None {
                let changed = apply_deployment_command(cmd, panels.deploy, &mut view.world);
                return PanelClickOutcome::Rebuild {
                    rebuild_topbar: changed,
                };
            }
            match handle_deployment_click(widget_name, panels.deploy) {
                DeploymentAction::Close => PanelClickOutcome::ClosePanel,
                DeploymentAction::None => PanelClickOutcome::Unhandled,
                act => {
                    m2_ui::apply_deployment_action(act, view, &tag);
                    PanelClickOutcome::Rebuild { rebuild_topbar: true }
                }
            }
        }
        "countrydiplomacyview" => match handle_diplomacy_click(widget_name, panels.diplo) {
            DiplomacyAction::Close => PanelClickOutcome::ClosePanel,
            DiplomacyAction::None => PanelClickOutcome::Unhandled,
            act => {
                m2_ui::apply_diplomacy_action(act, view, &tag);
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
        },
        "countrytradeview" | "countryarmyview" => {
            m3_ui::handle_m3_panel_click(panel_name, panels.army_tab, widget_name, view, panels.m3)
        }
        "landcombatview" => {
            if widget_name.to_ascii_lowercase().contains("close") {
                PanelClickOutcome::ClosePanel
            } else {
                PanelClickOutcome::Unhandled
            }
        }
        _ => PanelClickOutcome::Unhandled,
    }
}

/// Scroll or zoom an open interactive panel when the mouse wheel moves over it.
pub fn handle_panel_wheel(
    panel_name: &str,
    delta_lines: f32,
    shift: bool,
    panels: &mut PanelStates<'_>,
) -> bool {
    let scroll_px = -delta_lines * 36.0;
    match panel_name {
        "focus_tree" => {
            if shift {
                panels.focus.pan_by(0.0, delta_lines * 42.0);
            } else {
                let next = panels.focus.zoom * (1.0 + delta_lines * 0.12);
                panels.focus.set_zoom(next);
            }
            true
        }
        "countrytechnologyview" => {
            panels.tech.scroll_by(scroll_px);
            true
        }
        "countryproductionlineview" => {
            panels.prod.scroll_y = (panels.prod.scroll_y + scroll_px).max(0.0);
            true
        }
        "countryconstructionsview" => {
            panels.constr.scroll_y = (panels.constr.scroll_y + scroll_px).max(0.0);
            true
        }
        "countrypoliticsview" => {
            panels.pol.scroll_y = (panels.pol.scroll_y + scroll_px).max(0.0);
            true
        }
        "countrydecisionview" => {
            panels.dec.scroll_y = (panels.dec.scroll_y + scroll_px).max(0.0);
            true
        }
        "countrydeploymentview" => {
            panels.deploy.scroll_y = (panels.deploy.scroll_y + scroll_px).max(0.0);
            true
        }
        "countrydiplomacyview" => {
            panels.diplo.scroll_y = (panels.diplo.scroll_y + scroll_px).max(0.0);
            true
        }
        other => m3_ui::handle_m3_wheel(other, panels.army_tab, scroll_px, panels.m3),
    }
}

/// Build hover tooltip content for focus nodes, tech nodes, or topbar stat boxes.
/// Returns `(cache_key, TooltipContent)` if the cursor is over a tooltipped widget.
pub fn build_hover_tooltip_content(
    cursor: (f32, f32),
    ui: &Ui,
    view: &MapView,
    active_panel: Option<(&str, &Screen)>,
    topbar: Option<&Screen>,
) -> Option<(String, TooltipContent)> {
    let tag = view.player_tag();

    // 1. Focus or tech node hover inside the active panel.
    if let Some((panel_name, screen)) = active_panel {
        if let Some(idx) = screen.button_at(cursor.0, cursor.1) {
            let wname = screen.widgets[idx].action_key();
            if panel_name == "focus_tree" {
                if let Some(fid) = wname.strip_prefix("focus_node:") {
                    let (title, body) = focus_tooltip_lines(&view.world, tag, fid, &ui.loc);
                    return Some((format!("focus:{fid}"), TooltipContent::new(title, body)));
                }
            } else if panel_name == "countrytechnologyview" {
                if let Some(tid) = wname.strip_prefix("tech_node:") {
                    let (title, body) = tech_tooltip_lines(&view.world, tag, tid, &ui.loc);
                    return Some((format!("tech:{tid}"), TooltipContent::new(title, body)));
                }
            }
        }
    }

    // 2. Topbar stat boxes (`pol_power`, `industrial_capacity`, `manpower`).
    if let Some(tb) = topbar {
        let hit_name = tb.widgets.iter().rev().find_map(|w| {
            let (wx, wy, ww, wh) = w.rect;
            let inside = ww > 0.0
                && wh > 0.0
                && cursor.0 >= wx
                && cursor.1 >= wy
                && cursor.0 < wx + ww
                && cursor.1 < wy + wh;
            if inside
                && matches!(
                    w.name.as_str(),
                    "pol_power" | "industrial_capacity" | "manpower"
                )
            {
                Some(w.name.as_str())
            } else {
                None
            }
        });
        if let Some(stat_name) = hit_name {
            let econ = compute_country_economy(&view.world, tag);
            let content = match stat_name {
                "pol_power" => {
                    let sign = if econ.pp_daily_net >= 0.0 { "§G+" } else { "§R" };
                    let mut lines = vec![
                        format!("Daily gain: {sign}{:.2}§! / day", econ.pp_daily_net),
                        format!("Base: §Y+{:.2}§!", econ.pp_daily_base),
                    ];
                    if econ.pp_focus_cost > 0.0 {
                        lines.push(format!("Active Focus: §R-{:.2}§!", econ.pp_focus_cost));
                    }
                    for (src, mname, val) in econ.breakdown.iter().filter(|(_, m, _)| {
                        matches!(
                            m.as_str(),
                            "political_power_gain" | "political_power_factor" | "political_power_cost"
                        )
                    }) {
                        let s = if *val >= 0.0 { "+" } else { "" };
                        lines.push(format!("  {src} ({mname}): {s}{val:.2}"));
                    }
                    TooltipContent::new("§YPolitical Power§!", lines)
                }
                "industrial_capacity" => {
                    let lines = vec![
                        format!(
                            "Civilian Factories: §Y{}§!  (Consumer Goods: §R{}§!, Available: §G{}§!)",
                            econ.total_civ, econ.consumer_goods_civ, econ.available_civ
                        ),
                        format!(
                            "Consumer Goods Ratio: §Y{:.1}%§!",
                            econ.consumer_goods_ratio * 100.0
                        ),
                        format!("Military Factories: §Y{}§!", econ.total_mil),
                        format!("Naval Dockyards: §Y{}§!", econ.total_dock),
                        format!(
                            "Factory Output: §G{:.0}%§!  |  Construction Speed: §G{:.0}%§!",
                            econ.factory_output_mult * 100.0,
                            econ.construction_speed_mult * 100.0
                        ),
                    ];
                    TooltipContent::new("§YIndustrial Capacity§!", lines)
                }
                "manpower" => {
                    let lines = vec![
                        format!("Available Manpower: §G{}§!", format_manpower(econ.available_manpower)),
                        format!("Recruitable Pool: §Y{}§!", format_manpower(econ.recruitable_manpower)),
                        format!("Conscription Law Rate: §Y{:.2}%§!", econ.conscription_rate * 100.0),
                        format!("Core Population: {}", format_manpower(econ.manpower_core)),
                        format!("Non-Core Population: {}", format_manpower(econ.manpower_noncore)),
                    ];
                    TooltipContent::new("§YManpower§!", lines)
                }
                _ => return None,
            };
            return Some((format!("topbar:{stat_name}"), content));
        }
    }

    None
}

/// Parse a bookmark date string such as `"1936.1.1.12"` into `(GameDate, hour)`.
pub fn parse_bookmark_date(raw: &str) -> Option<(GameDate, u8)> {
    let mut parts = raw.split('.');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    let h: u8 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(12).min(23);
    Some((GameDate { y, m, d }, h))
}

fn prettify_key(id: &str) -> String {
    id.split('_')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
