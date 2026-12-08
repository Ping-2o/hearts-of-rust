//! Milestone 3 GUI glue: 3D instanced model builders for live land divisions &
//! naval task forces, plus interactive Army/Fronts, Air, Naval, Trade, and Peace
//! Conference panel dispatch & click handling.

use crate::m1_ui::PanelClickOutcome;
use crate::mapview::MapView;
use crate::models_3d::{instance_matrix, ModelInstance};
use crate::panel_air::{build_air_screen, handle_air_click, AirPanelAction, AirPanelState};
use crate::panel_army::{
    apply_pending_army_command, build_army_screen, handle_army_click, ArmyPanelAction,
    ArmyPanelState,
};
use crate::panel_naval::{
    build_naval_combat_screen, build_navy_overview_screen, handle_naval_click, NavalPanelAction,
    NavalPanelState,
};
use crate::panel_trade_peace::{
    build_peace_screen, build_trade_screen, handle_peace_click, handle_trade_click, PeaceAction,
    PeacePanelState, TradeAction, TradePanelState,
};
use crate::screens::{Screen, TextureSink, Ui, UiViewState};
use crate::terrain::{TerrainData, WATER_HEIGHT};
use cw_world::peace::{PeaceConference, PeaceDemand};
use std::collections::HashMap;

/// Transient UI state bundle for all Milestone 3 panels.
#[derive(Clone, Debug, Default)]
pub struct M3PanelStates {
    pub army: ArmyPanelState,
    pub air: AirPanelState,
    pub naval: NavalPanelState,
    pub trade: TradePanelState,
    pub peace: PeacePanelState,
}

/// Build `(land_instances, naval_instances)` for [`crate::models_3d::InstancedModelRenderer`]
/// from live divisions and naval task forces at province centroids + terrain elevation.
pub fn build_model_instances(
    view: &MapView,
    terr: &TerrainData,
) -> (Vec<ModelInstance>, Vec<ModelInstance>) {
    let mut land = Vec::new();
    let mut seen_land_prov: HashMap<u32, usize> = HashMap::new();
    for d in &view.war.units.divisions {
        let Some(&c) = terr.centroids.get(d.province as usize) else {
            continue;
        };
        if c == (0.0, 0.0) {
            continue;
        }
        let stack_idx = seen_land_prov.entry(d.province).or_insert(0);
        if *stack_idx >= 3 {
            continue;
        }
        let off = (*stack_idx as f32) * 1.4;
        *stack_idx += 1;
        let h = terr.height_at(c.0 as u32, c.1 as u32).max(WATER_HEIGHT);
        let rgb = view.tag_colors.get(&d.owner).copied().unwrap_or([190, 190, 190]);
        let tint = [
            0.35 + (rgb[0] as f32 / 255.0) * 0.65,
            0.35 + (rgb[1] as f32 / 255.0) * 0.65,
            0.35 + (rgb[2] as f32 / 255.0) * 0.65,
            1.0,
        ];
        land.push(instance_matrix([c.0 + off, h + 0.15, c.1 + off * 0.5], 0.0, 4.5, tint));
    }

    let mut naval = Vec::new();
    let mut seen_sea_prov: HashMap<u32, usize> = HashMap::new();
    for tf in &view.war.naval.task_forces {
        if tf.ships.is_empty() {
            continue;
        }
        let Some(&c) = terr.centroids.get(tf.location_prov as usize) else {
            continue;
        };
        if c == (0.0, 0.0) {
            continue;
        }
        let stack_idx = seen_sea_prov.entry(tf.location_prov).or_insert(0);
        if *stack_idx >= 2 {
            continue;
        }
        let off = (*stack_idx as f32) * 3.5;
        *stack_idx += 1;
        let rgb = view.tag_colors.get(&tf.owner).copied().unwrap_or([160, 185, 220]);
        let tint = [
            0.55 + (rgb[0] as f32 / 255.0) * 0.45,
            0.55 + (rgb[1] as f32 / 255.0) * 0.45,
            0.55 + (rgb[2] as f32 / 255.0) * 0.45,
            1.0,
        ];
        naval.push(instance_matrix([c.0 + off, WATER_HEIGHT + 0.25, c.1], 0.35, 7.5, tint));
    }

    (land, naval)
}

fn state_controllers_u32(view: &MapView) -> HashMap<u32, String> {
    view.war
        .units
        .state_controllers
        .iter()
        .filter(|(&sid, _)| sid > 0)
        .map(|(&sid, c)| (sid as u32, c.clone()))
        .collect()
}

/// Build an authentic `.gui` Milestone 3 panel (`countrytradeview`, or `countryarmyview`
/// tabs 0=Army, 1=Navy, 2=Air). Returns `None` if `name` is not an M3 panel.
pub fn build_m3_panel(
    name: &str,
    ui: &Ui,
    view: &MapView,
    state: &UiViewState,
    vp: (f32, f32, f32, f32),
    m3: &M3PanelStates,
    sink: &mut impl TextureSink,
) -> Option<Screen> {
    let tag = view.player_tag();
    match name {
        "countrytradeview" => {
            let ctrls = state_controllers_u32(view);
            Some(build_trade_screen(
                ui,
                &view.world,
                &view.war.trade,
                &ctrls,
                [0.0; 6],
                tag,
                state,
                &m3.trade,
                vp,
                sink,
            ))
        }
        "countryarmyview" => match state.army_tab {
            1 => {
                // A clicked battle badge ("naval_battle:<id>") opens the real
                // shipped `navalcombatview` inspector for that battle.
                if let Some(bid) = m3.naval.selected_battle_id {
                    if let Some(battle) = view.war.naval.battles.iter().find(|b| b.id == bid) {
                        return Some(build_naval_combat_screen(
                            ui,
                            &view.world,
                            battle,
                            state,
                            &m3.naval,
                            vp,
                            sink,
                        ));
                    }
                }
                Some(build_navy_overview_screen(
                    ui,
                    &view.world,
                    &view.war.naval,
                    tag,
                    state,
                    &m3.naval,
                    vp,
                    sink,
                ))
            }
            2 => Some(build_air_screen(
                ui,
                &view.world,
                &view.war.air,
                tag,
                state,
                &m3.air,
                vp,
                sink,
            )),
            _ => Some(build_army_screen(
                ui,
                &view.world,
                &view.war.fronts,
                &view.war.units,
                tag,
                state,
                &m3.army,
                vp,
                sink,
            )),
        },
        _ => None,
    }
}

/// Build the Peace Conference modal screen when `view.war.active_peace` is active.
pub fn build_peace_modal(
    ui: &Ui,
    view: &MapView,
    state: &UiViewState,
    panel: &PeacePanelState,
    vp: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Option<Screen> {
    let conf = view.war.active_peace.as_ref()?;
    Some(build_peace_screen(
        ui,
        &view.world,
        &view.war.vps,
        conf,
        view.player_tag(),
        state,
        panel,
        vp,
        sink,
    ))
}

/// Handle a widget click inside a Milestone 3 active panel.
pub fn handle_m3_panel_click(
    panel_name: &str,
    army_tab: u8,
    widget_name: &str,
    view: &mut MapView,
    m3: &mut M3PanelStates,
) -> PanelClickOutcome {
    let tag = view.player_tag().to_string();
    match panel_name {
        "countrytradeview" => match handle_trade_click(widget_name, &mut m3.trade) {
            TradeAction::SelectResource(_) => PanelClickOutcome::Rebuild { rebuild_topbar: false },
            TradeAction::AddTrade { exporter, resource } => {
                view.war.trade.adjust_trade_deal(&tag, &exporter, resource, 1);
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            TradeAction::SubTrade { exporter, resource } => {
                view.war.trade.adjust_trade_deal(&tag, &exporter, resource, -1);
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            TradeAction::CancelImports(resource) => {
                view.war.trade.cancel_imports(&tag, resource);
                PanelClickOutcome::Rebuild { rebuild_topbar: true }
            }
            TradeAction::Close => PanelClickOutcome::ClosePanel,
            TradeAction::None => PanelClickOutcome::Unhandled,
        },
        "countryarmyview" => match army_tab {
            1 => {
                // While the naval-combat inspector is open, its close button
                // returns to the navy overview instead of closing the panel.
                if m3.naval.selected_battle_id.is_some()
                    && matches!(widget_name, "close" | "close_button" | "naval_close")
                {
                    m3.naval.selected_battle_id = None;
                    return PanelClickOutcome::Rebuild { rebuild_topbar: false };
                }
                match handle_naval_click(widget_name, &mut m3.naval) {
                    NavalPanelAction::Close => PanelClickOutcome::ClosePanel,
                    NavalPanelAction::None => PanelClickOutcome::Unhandled,
                    NavalPanelAction::AssignMission { tf_id, mission } => {
                        let cur_regions = view
                            .war
                            .naval
                            .task_forces
                            .iter()
                            .find(|t| t.id == tf_id)
                            .map(|t| t.assigned_regions.clone())
                            .unwrap_or_default();
                        view.war.naval.assign_mission(tf_id, mission, cur_regions);
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                    NavalPanelAction::DisengageBattle(bid) => {
                        view.war.naval.disengage_battle(bid);
                        if m3.naval.selected_battle_id == Some(bid) {
                            m3.naval.selected_battle_id = None;
                        }
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                    NavalPanelAction::SelectTaskForce(_)
                    | NavalPanelAction::SelectBattle(_)
                    | NavalPanelAction::FilterClass(_)
                    | NavalPanelAction::SetSort(_) => {
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                }
            }
            2 => match handle_air_click(widget_name, &mut m3.air) {
                AirPanelAction::Close => PanelClickOutcome::ClosePanel,
                AirPanelAction::None => PanelClickOutcome::Unhandled,
                AirPanelAction::SelectRegion(_) => {
                    PanelClickOutcome::Rebuild { rebuild_topbar: false }
                }
                AirPanelAction::SelectWing(_) | AirPanelAction::SetSort(_) => {
                    PanelClickOutcome::Rebuild { rebuild_topbar: false }
                }
                AirPanelAction::AssignMission { wing_id, mission } => {
                    let reg = m3
                        .air
                        .selected_region
                        .or_else(|| {
                            view.war
                                .air
                                .wings_for_country(&tag)
                                .iter()
                                .find(|w| w.id == wing_id)
                                .and_then(|w| w.target_region)
                        })
                        .unwrap_or(1);
                    let _ = view.war.air.assign_wing(wing_id, reg, mission);
                    PanelClickOutcome::Rebuild { rebuild_topbar: false }
                }
            },
            _ => {
                let outcome = match handle_army_click(widget_name, &mut m3.army) {
                    ArmyPanelAction::Close => PanelClickOutcome::ClosePanel,
                    ArmyPanelAction::None => PanelClickOutcome::Unhandled,
                    ArmyPanelAction::SelectArmy(_) => {
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                    ArmyPanelAction::ToggleExecute(army_id) => {
                        let cur = view
                            .war
                            .fronts
                            .army_by_id(army_id)
                            .and_then(|a| a.frontline.as_ref())
                            .map(|f| f.executing)
                            .unwrap_or(false);
                        view.war.fronts.toggle_execute(army_id, !cur);
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                    ArmyPanelAction::CycleMode(army_id) => {
                        if let Some(next_mode) = view
                            .war
                            .fronts
                            .army_by_id(army_id)
                            .and_then(|a| a.frontline.as_ref())
                            .map(|f| f.mode.next())
                        {
                            view.war.fronts.set_mode(army_id, next_mode);
                        }
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                    ArmyPanelAction::CreateFrontline(army_id) => {
                        let target = view
                            .war
                            .diplo
                            .enemies_of(&tag)
                            .into_iter()
                            .next()
                            .or_else(|| {
                                view.selected_owner()
                                    .filter(|o| *o != tag.as_str())
                                    .map(str::to_string)
                            });
                        if let Some(t) = target {
                            let _ = view.war.fronts.create_frontline(
                                army_id,
                                &t,
                                &view.war.adj,
                                &view.war.units.province_controllers,
                            );
                        }
                        PanelClickOutcome::Rebuild { rebuild_topbar: false }
                    }
                };
                // Execute any mutating command queued by the management widgets.
                if apply_pending_army_command(
                    &mut m3.army,
                    &mut view.war.fronts,
                    &mut view.war.units,
                    &view.world,
                ) {
                    PanelClickOutcome::Rebuild { rebuild_topbar: true }
                } else {
                    outcome
                }
            }
        },
        _ => PanelClickOutcome::Unhandled,
    }
}

/// Apply every accepted demand of a finished conference to the live world and
/// mark the map dirty. A finished conference is always finalized, never dropped.
fn finalize_peace(conf: &mut PeaceConference, view: &mut MapView) {
    let transferred = conf.finalize(
        &mut view.world,
        &mut view.war.units.province_controllers,
    );
    if !transferred.is_empty() {
        view.war.map_dirty = true;
    }
}

/// Handle a click inside the Peace Conference modal. Returns `true` if handled.
pub fn handle_peace_modal_click(
    widget_name: &str,
    view: &mut MapView,
    panel: &mut PeacePanelState,
) -> bool {
    let tag = view.player_tag().to_string();
    let act = handle_peace_click(widget_name, panel);
    let Some(mut conf) = view.war.active_peace.take() else {
        return false;
    };
    let mut keep_open = true;
    match act {
        PeaceAction::None => {
            view.war.active_peace = Some(conf);
            return false;
        }
        PeaceAction::SetMode(_) => {}
        PeaceAction::TakeState(state_id) => {
            let is_core = view
                .world
                .states
                .get(&(state_id as i64))
                .is_some_and(|s| s.cores.iter().any(|c| c == &tag));
            let cost = PeaceConference::state_cost(&view.world, &view.war.vps, state_id, is_core);
            let _ = conf.submit_demand(PeaceDemand::TakeState {
                winner: tag,
                state_id,
                cost,
            });
        }
        PeaceAction::Liberate(state_id) => {
            let cost = PeaceConference::state_cost(&view.world, &view.war.vps, state_id, true);
            let _ = conf.submit_demand(PeaceDemand::Liberate {
                winner: tag.clone(),
                tag,
                state_id,
                cost,
            });
        }
        PeaceAction::Puppet(loser) => {
            let cost = conf.puppet_cost(&view.world, &view.war.vps, &loser);
            let _ = conf.submit_demand(PeaceDemand::Puppet {
                winner: tag,
                loser,
                cost,
            });
        }
        PeaceAction::SubmitDemands | PeaceAction::PassTurn => {
            // End the player's turn, then let every AI winner bid before the
            // next player action (real HOI4 turn order).
            let _ = conf.pass_turn(&tag);
            let _ = conf.run_ai_turn(&view.world, &view.war.vps, Some(&tag));
            if conf.finished {
                finalize_peace(&mut conf, view);
                keep_open = false;
            }
        }
        PeaceAction::Done => {
            finalize_peace(&mut conf, view);
            keep_open = false;
        }
    }
    if keep_open {
        if conf.finished {
            // Never drop a finished conference: apply its demands.
            finalize_peace(&mut conf, view);
        } else {
            view.war.active_peace = Some(conf);
        }
    }
    true
}

/// Handle mouse wheel scrolling inside a Milestone 3 panel.
pub fn handle_m3_wheel(
    panel_name: &str,
    army_tab: u8,
    scroll_px: f32,
    m3: &mut M3PanelStates,
) -> bool {
    match panel_name {
        "countrytradeview" => {
            m3.trade.scroll_y = (m3.trade.scroll_y + scroll_px).max(0.0);
            true
        }
        "countryarmyview" => {
            match army_tab {
                1 => m3.naval.scroll_y = (m3.naval.scroll_y + scroll_px).max(0.0),
                2 => m3.air.scroll_y = (m3.air.scroll_y + scroll_px).max(0.0),
                _ => m3.army.scroll_y = (m3.army.scroll_y + scroll_px).max(0.0),
            }
            true
        }
        _ => false,
    }
}
