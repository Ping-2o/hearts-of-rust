//! Interactive Trade (`countrytradeview`) and Peace Conference
//! (`peaceconference_full_window`) panels rendered exclusively from shipped
//! Clausewitz `.gui` windows and entry templates via [`Screen::load_with_bindings`].
//!
//! Zero homebrew UI: every frame, resource card, trade row, winner score card,
//! state demand row, and action button comes from real shipped
//! `interface/countrytradeview.gui` and `interface/peaceconferencewindow.gui`.

use crate::screens::{GridEntrySpec, GuiBindings, Screen, TextureSink, Ui, UiViewState};
use cw_world::diplomacy::VictoryPointMap;
use cw_world::peace::PeaceConference;
use cw_world::trade::{
    ResourceKind, TradeState, MAX_CIV_FACTORIES_PER_TRADE, RESOURCES_PER_CIV_FACTORY,
};
use cw_world::{Country, World};
use std::collections::HashMap;

/// Transient UI state for the interactive `countrytradeview` panel.
#[derive(Clone, Debug, PartialEq)]
pub struct TradePanelState {
    pub selected_resource: ResourceKind,
    pub scroll_y: f32,
}

impl Default for TradePanelState {
    fn default() -> Self {
        Self {
            selected_resource: ResourceKind::Steel,
            scroll_y: 0.0,
        }
    }
}

/// Semantic action emitted when clicking a widget inside `countrytradeview`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TradeAction {
    None,
    SelectResource(ResourceKind),
    AddTrade {
        exporter: String,
        resource: ResourceKind,
    },
    SubTrade {
        exporter: String,
        resource: ResourceKind,
    },
    CancelImports(ResourceKind),
    Close,
}

/// Route a clicked widget's `action_key()` inside `countrytradeview` to a [`TradeAction`].
pub fn handle_trade_click(widget_name: &str, panel: &mut TradePanelState) -> TradeAction {
    if let Some(res_key) = widget_name.strip_prefix("trade_filter:") {
        if let Some(res) = ResourceKind::from_key(res_key) {
            panel.selected_resource = res;
            panel.scroll_y = 0.0;
            return TradeAction::SelectResource(res);
        }
        return TradeAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("trade_add:") {
        if let Some((exporter, res_key)) = rest.split_once(':') {
            if !exporter.is_empty() {
                if let Some(resource) = ResourceKind::from_key(res_key) {
                    return TradeAction::AddTrade {
                        exporter: exporter.to_string(),
                        resource,
                    };
                }
            }
        }
        return TradeAction::None;
    }
    if let Some(rest) = widget_name.strip_prefix("trade_sub:") {
        if let Some((exporter, res_key)) = rest.split_once(':') {
            if !exporter.is_empty() {
                if let Some(resource) = ResourceKind::from_key(res_key) {
                    return TradeAction::SubTrade {
                        exporter: exporter.to_string(),
                        resource,
                    };
                }
            }
        }
        return TradeAction::None;
    }
    if let Some(res_key) = widget_name.strip_prefix("trade_cancel:") {
        if let Some(resource) = ResourceKind::from_key(res_key) {
            return TradeAction::CancelImports(resource);
        }
        return TradeAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        return TradeAction::Close;
    }
    TradeAction::None
}

/// Active demand tab in the interactive `peaceconference_full_window` panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeaceDemandMode {
    #[default]
    TakeState,
    Puppet,
    Liberate,
}

/// Transient UI state for the interactive `peaceconference_full_window` panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeacePanelState {
    pub mode: PeaceDemandMode,
    pub scroll_y: f32,
}

/// Semantic action emitted when clicking a widget inside `peaceconference_full_window`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeaceAction {
    None,
    SetMode(PeaceDemandMode),
    TakeState(u32),
    Puppet(String),
    Liberate(u32),
    SubmitDemands,
    PassTurn,
    Done,
}

/// Route a clicked widget's `action_key()` inside `peaceconference_full_window` to a [`PeaceAction`].
pub fn handle_peace_click(widget_name: &str, panel: &mut PeacePanelState) -> PeaceAction {
    match widget_name {
        "peace_mode:take" | "take_state_action" => {
            panel.mode = PeaceDemandMode::TakeState;
            panel.scroll_y = 0.0;
            return PeaceAction::SetMode(PeaceDemandMode::TakeState);
        }
        "peace_mode:puppet" | "puppet_action" => {
            panel.mode = PeaceDemandMode::Puppet;
            panel.scroll_y = 0.0;
            return PeaceAction::SetMode(PeaceDemandMode::Puppet);
        }
        "peace_mode:liberate" | "liberate_action" => {
            panel.mode = PeaceDemandMode::Liberate;
            panel.scroll_y = 0.0;
            return PeaceAction::SetMode(PeaceDemandMode::Liberate);
        }
        "peace_submit" | "end_turn_button" => return PeaceAction::SubmitDemands,
        "peace_pass" | "reset_button" => return PeaceAction::PassTurn,
        "peace_done" | "done_button" => return PeaceAction::Done,
        _ => {}
    }
    if let Some(sid_str) = widget_name.strip_prefix("peace_take:") {
        if let Ok(sid) = sid_str.parse::<u32>() {
            return PeaceAction::TakeState(sid);
        }
    }
    if let Some(sid_str) = widget_name.strip_prefix("peace_liberate:") {
        if let Ok(sid) = sid_str.parse::<u32>() {
            return PeaceAction::Liberate(sid);
        }
    }
    if let Some(loser) = widget_name.strip_prefix("peace_puppet:") {
        if !loser.is_empty() {
            return PeaceAction::Puppet(loser.to_string());
        }
    }
    PeaceAction::None
}

/// Build the interactive `countrytradeview` [`Screen`] from the shipped `.gui`
/// window using [`Screen::load_with_bindings`].
///
/// Populates:
/// * `resources_grid` with 6 real `resources_info_entry` templates (`Oil..Chromium`)
/// * `trade_grid` with real `country_trade_entry` rows with clickable
///   `trade_add:{exporter}:{res}` and `trade_sub:{exporter}:{res}` targets.
#[allow(clippy::too_many_arguments)]
pub fn build_trade_screen(
    ui: &Ui,
    world: &World,
    trade: &TradeState,
    state_controllers: &HashMap<u32, String>,
    production_demand: [f32; 6],
    player_tag: &str,
    state: &UiViewState,
    panel: &TradePanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let balance = trade.compute_balance(world, player_tag, state_controllers, production_demand);
    let total_civ = count_country_civ_factories(world, player_tag, state_controllers);
    let avail_civ = total_civ
        .saturating_add(balance.civ_received)
        .saturating_sub(balance.civ_paid);

    let mut b = GuiBindings::default();
    // Hide the duplicate `filters/resources_grid` and unused filter strip so `resources/resources_grid`
    // renders cleanly with the 6 `resources_info_entry` cards.
    b.hidden.insert("filters".into());
    b.hidden.insert("country_filters".into());

    b.texts
        .insert("factories_total".into(), total_civ.to_string());
    b.texts.insert(
        "factories_used".into(),
        format!("Used: {}", balance.civ_paid),
    );
    b.texts.insert(
        "factories_available".into(),
        format!("Avail: {}", avail_civ),
    );
    if panel.scroll_y > 0.0 {
        b.scroll_offsets
            .insert("trade_grid".into(), (0.0, panel.scroll_y));
    }

    // 1. Six resource summary cards (`resources_info_entry`) inside `resources_grid`.
    let mut resource_entries = Vec::with_capacity(ResourceKind::ALL.len());
    for res in ResourceKind::ALL {
        let idx = res.index();
        let net = balance.net[idx];
        let net_txt = if net >= 0.0 {
            format!("+{:.0}", net)
        } else {
            format!("{:.0}", net)
        };
        let mut eb = GuiBindings::default();
        eb.frames.insert("resources_icon".into(), res.icon_frame());
        eb.click_ids
            .insert("resources_icon".into(), format!("trade_filter:{}", res.key()));
        eb.tooltips.insert(
            "resources_icon".into(),
            (
                res.display_name().to_string(),
                vec![
                    format!("Produced: {:.0}  Exported: {:.0}", balance.produced[idx], balance.exported[idx]),
                    format!("Imported: {:.0}  Consumed: {:.0}", balance.imported[idx], balance.consumed[idx]),
                    "Click to view exporters for this resource.".into(),
                ],
            ),
        );
        eb.texts.insert("balance".into(), net_txt);
        eb.texts
            .insert("produced".into(), format!("{:.0}", balance.produced[idx]));
        eb.texts
            .insert("imported".into(), format!("{:.0}", balance.imported[idx]));
        eb.texts
            .insert("exported".into(), format!("{:.0}", balance.exported[idx]));
        eb.texts.insert("special_project".into(), "0".into());
        eb.texts.insert(
            "production_line".into(),
            format!("{:.0}", balance.consumed[idx]),
        );
        let needed_val = if net < 0.0 { -net } else { net };
        eb.texts.insert("needed".into(), format!("{:.0}", needed_val));
        eb.texts.insert(
            "neededType".into(),
            if net < 0.0 { "DEF" } else { "SUR" }.into(),
        );
        eb.click_ids
            .insert("cancel_imports".into(), format!("trade_cancel:{}", res.key()));
        eb.tooltips.insert(
            "cancel_imports".into(),
            (
                format!("Cancel {} Imports", res.display_name()),
                vec!["Cancel all active import deals for this resource.".into()],
            ),
        );
        resource_entries.push(GridEntrySpec {
            template: "resources_info_entry".into(),
            pos_override: None,
            bindings: eb,
        });
    }
    b.grid_items
        .insert("resources_grid".into(), resource_entries);

    // 2. Exporter rows (`country_trade_entry`) inside `trade_grid`.
    let sel_res = panel.selected_resource;
    let res_idx = sel_res.index();
    let res_key = sel_res.key();

    struct ExporterRow {
        tag: String,
        name: String,
        ideology: String,
        available: f32,
        active_units: u32,
        active_civ: u32,
        convoys: u32,
    }

    let mut rows = Vec::new();
    for (tag, country) in &world.countries {
        if tag == player_tag {
            continue;
        }
        // Enemies (and others we cannot legally trade with) are not offered.
        if !TradeState::can_trade_with(world, player_tag, tag) {
            continue;
        }
        let avail = trade.available_for_export(world, tag, state_controllers)[res_idx];
        let active_deal = trade.deals.iter().find(|d| {
            d.importer == player_tag && d.exporter == *tag && d.resource == sel_res
        });
        let (active_units, active_civ, convoys) = active_deal
            .map(|d| (d.units, d.civ_cost, d.convoy_cost))
            .unwrap_or((0, 0, 0));
        if avail < 1.0 && active_civ == 0 {
            continue;
        }
        let ideology = country_ideology(country).to_string();
        let name = localized_country_name(ui, tag, &ideology, &country.name);
        rows.push(ExporterRow {
            tag: tag.clone(),
            name,
            ideology,
            available: avail,
            active_units,
            active_civ,
            convoys,
        });
    }

    rows.sort_by(|a, b| {
        b.active_civ
            .cmp(&a.active_civ)
            .then_with(|| {
                b.available
                    .partial_cmp(&a.available)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.tag.cmp(&b.tag))
    });

    let trade_entries: Vec<GridEntrySpec> = rows
        .into_iter()
        .map(|row| {
            let add_id = format!("trade_add:{}:{}", row.tag, res_key);
            let sub_id = format!("trade_sub:{}:{}", row.tag, res_key);
            let mut eb = GuiBindings::default();
            eb.flags
                .insert("country_flag".into(), (row.tag.clone(), row.ideology));
            eb.texts.insert("country".into(), row.name.clone());
            eb.texts
                .insert("available_export".into(), format!("{:.0}", row.available));
            eb.texts.insert(
                "exported".into(),
                if row.active_civ > 0 {
                    format!("{} ({}F)", row.active_units, row.active_civ)
                } else {
                    "0".into()
                },
            );
            eb.texts
                .insert("convoys".into(), row.convoys.to_string());
            let at_cap = row.active_civ >= MAX_CIV_FACTORIES_PER_TRADE;
            if !at_cap {
                eb.click_ids.insert("Background".into(), add_id);
            }
            eb.tooltips.insert(
                "Background".into(),
                (
                    format!("Import {} from {}", sel_res.display_name(), row.name),
                    vec![
                        format!("Available: {:.0} units", row.available),
                        format!("Cost: 1 Civilian Factory per {} units", RESOURCES_PER_CIV_FACTORY),
                        if at_cap {
                            format!("Contract cap reached ({MAX_CIV_FACTORIES_PER_TRADE} factories).")
                        } else {
                            "Click row to add +1 factory (+8 units).".into()
                        },
                    ],
                ),
            );
            eb.click_ids.insert("exported".into(), sub_id);
            eb.tooltips.insert(
                "exported".into(),
                (
                    format!("Reduce {} Import from {}", sel_res.display_name(), row.name),
                    vec![
                        format!("Active: {} units ({} CIV)", row.active_units, row.active_civ),
                        "Click to reduce by -1 factory (-8 units).".into(),
                    ],
                ),
            );
            GridEntrySpec {
                template: "country_trade_entry".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect();

    b.grid_items.insert("trade_grid".into(), trade_entries);

    let mut screen = Screen::load_with_bindings(
        ui,
        "countrytradeview",
        viewport,
        state,
        &b,
        sink,
    )
    .unwrap_or(Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    });
    screen.dirty = true;
    screen
}

/// Build the interactive Peace Conference [`Screen`] from the shipped
/// `peaceconference_full_window` (`interface/peaceconferencewindow.gui`) via
/// [`Screen::load_with_bindings`].
///
/// Populates:
/// * Winner war-score entries (`conference_winner_biddings` inside `country_biddings_list`)
/// * Clickable state / puppet / liberate demand rows (`available_action_item` inside
///   `available_actions_list`, with `peace_take:{state_id}`, `peace_puppet:{loser}`,
///   `peace_liberate:{state_id}`)
/// * Real `"Submit Demands"` (`peace_submit`), `"Pass"` (`peace_pass`), and `"Done"` (`peace_done`) buttons.
#[allow(clippy::too_many_arguments)]
pub fn build_peace_screen(
    ui: &Ui,
    world: &World,
    vps: &VictoryPointMap,
    conf: &PeaceConference,
    player_tag: &str,
    state: &UiViewState,
    panel: &PeacePanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut b = GuiBindings::default();
    b.hidden.insert("peaceconference_chat_window".into());
    b.hidden.insert("reopen_ingame_lobby_container".into());
    b.hidden.insert("tutorial_peace_conference_glow_1".into());

    let active_winner = conf
        .winners
        .iter()
        .find(|w| w.tag == player_tag)
        .or_else(|| conf.winners.first());
    let (active_tag, active_rem, active_tot) = active_winner
        .map(|w| (w.tag.as_str(), w.remaining_score, w.total_score))
        .unwrap_or((player_tag, 0.0, 0.0));
    let active_ideol = world
        .countries
        .get(active_tag)
        .map(country_ideology)
        .unwrap_or("neutrality");
    let active_name = world
        .countries
        .get(active_tag)
        .map(|c| localized_country_name(ui, active_tag, active_ideol, &c.name))
        .unwrap_or_else(|| active_tag.to_string());

    let unclaimed = conf.unclaimed_states(world);

    // Top bar & center turn/score summary.
    b.texts.insert(
        "title".into(),
        format!("Peace Conference (Turn {})", conf.turn),
    );
    b.texts.insert("done_button".into(), "Done".into());
    b.click_ids.insert("done_button".into(), "peace_done".into());
    b.tooltips.insert(
        "done_button".into(),
        (
            "Conclude Peace Conference".into(),
            vec!["Execute all accepted demands and return to the map.".into()],
        ),
    );

    b.texts.insert("current_player".into(), active_name);
    b.texts.insert(
        "current_score".into(),
        format!("Score: {:.0} / {:.0}", active_rem, active_tot),
    );
    b.texts
        .insert("tension".into(), format!("Turn {}", conf.turn));
    b.texts.insert(
        "bidphase_text".into(),
        if conf.finished {
            "Conference Finished".into()
        } else {
            format!("Turn {} — Select Demands", conf.turn)
        },
    );
    b.texts
        .insert("scorethisturn_text".into(), format!("{:.0}", active_rem));
    b.texts.insert(
        "remainingturns_text".into(),
        format!("{} left", unclaimed.len()),
    );

    // Left action mode buttons.
    b.click_ids
        .insert("take_state_action".into(), "peace_mode:take".into());
    b.click_ids
        .insert("puppet_action".into(), "peace_mode:puppet".into());
    b.click_ids
        .insert("liberate_action".into(), "peace_mode:liberate".into());
    let mode_desc = match panel.mode {
        PeaceDemandMode::TakeState => "Take States: click any contested state to annex it.",
        PeaceDemandMode::Puppet => "Puppet Nation: click a defeated nation to make it a subject.",
        PeaceDemandMode::Liberate => "Liberate States: restore states to a liberated tag.",
    };
    b.texts
        .insert("make_demands_filter_description".into(), mode_desc.into());

    // Bottom left "Pass" (`reset_button`) and bottom right "Submit Demands" (`end_turn_button`).
    b.texts.insert("reset_button".into(), "Pass".into());
    b.click_ids
        .insert("reset_button".into(), "peace_pass".into());
    b.tooltips.insert(
        "reset_button".into(),
        (
            "Pass Turn".into(),
            vec!["Pass your remaining turns in this peace conference.".into()],
        ),
    );

    b.texts
        .insert("end_turn_button".into(), "Submit Demands".into());
    b.click_ids
        .insert("end_turn_button".into(), "peace_submit".into());
    b.tooltips.insert(
        "end_turn_button".into(),
        (
            "Submit Demands".into(),
            vec!["Lock in demands and run AI conference turns.".into()],
        ),
    );

    // Left list: clickable state / puppet demands (`available_action_item`).
    if panel.scroll_y > 0.0 {
        b.scroll_offsets
            .insert("available_actions_list".into(), (0.0, panel.scroll_y));
    }

    let mut demand_rows: Vec<GridEntrySpec> = Vec::new();
    match panel.mode {
        PeaceDemandMode::TakeState | PeaceDemandMode::Liberate => {
            for &sid in &unclaimed {
                let st = world.states.get(&(sid as i64));
                let owner = st.and_then(|s| s.owner.as_deref()).unwrap_or("POL");
                let owner_ideol = world
                    .countries
                    .get(owner)
                    .map(country_ideology)
                    .unwrap_or("neutrality");
                let is_core = st
                    .map(|s| s.cores.iter().any(|c| c == player_tag))
                    .unwrap_or(false);
                let cost = PeaceConference::state_cost(world, vps, sid, is_core);
                let state_name = localized_state_name(ui, world, sid);
                let cid = if panel.mode == PeaceDemandMode::TakeState {
                    format!("peace_take:{sid}")
                } else {
                    format!("peace_liberate:{sid}")
                };

                let mut eb = GuiBindings::default();
                eb.flags.insert(
                    "country_flag".into(),
                    (owner.to_string(), owner_ideol.to_string()),
                );
                eb.texts.insert("score".into(), format!("{:.0}", cost));
                eb.texts.insert("action_name".into(), state_name.clone());
                eb.hidden.insert("contested_icon".into());
                if !is_core {
                    eb.hidden.insert("wargoal_icon".into());
                }
                eb.click_ids.insert("Background".into(), cid);
                eb.tooltips.insert(
                    "Background".into(),
                    (
                        format!("{} (State {})", state_name, sid),
                        vec![
                            format!(
                                "Cost: {:.0} war score{}",
                                cost,
                                if is_core { " (50% core discount)" } else { "" }
                            ),
                            format!("Victory Points: {}", vps.state_total_vp(sid)),
                        ],
                    ),
                );
                demand_rows.push(GridEntrySpec {
                    template: "available_action_item".into(),
                    pos_override: None,
                    bindings: eb,
                });
            }
        }
        PeaceDemandMode::Puppet => {
            for loser in &conf.losers {
                if conf.is_loser_puppeted(loser) {
                    continue;
                }
                let ideol = world
                    .countries
                    .get(loser)
                    .map(country_ideology)
                    .unwrap_or("neutrality");
                let name = world
                    .countries
                    .get(loser)
                    .map(|c| localized_country_name(ui, loser, ideol, &c.name))
                    .unwrap_or_else(|| loser.clone());
                let cost = conf.puppet_cost(world, vps, loser);
                let mut eb = GuiBindings::default();
                eb.flags
                    .insert("country_flag".into(), (loser.clone(), ideol.to_string()));
                eb.texts.insert("score".into(), format!("{:.0}", cost));
                eb.texts
                    .insert("action_name".into(), format!("Puppet {name}"));
                eb.hidden.insert("contested_icon".into());
                eb.hidden.insert("wargoal_icon".into());
                eb.click_ids
                    .insert("Background".into(), format!("peace_puppet:{loser}"));
                eb.tooltips.insert(
                    "Background".into(),
                    (
                        format!("Puppet {name}"),
                        vec![format!("Cost: {:.0} war score", cost)],
                    ),
                );
                demand_rows.push(GridEntrySpec {
                    template: "available_action_item".into(),
                    pos_override: None,
                    bindings: eb,
                });
            }
        }
    }

    if !demand_rows.is_empty() {
        b.hidden.insert("instructions".into());
    }
    b.grid_items
        .insert("available_actions_list".into(), demand_rows);

    // Right list: winner war-score cards (`conference_winner_biddings`).
    let total_all_score: f32 = conf
        .winners
        .iter()
        .map(|w| w.total_score.max(0.0))
        .sum::<f32>()
        .max(1.0);
    let winner_entries: Vec<GridEntrySpec> = conf
        .winners
        .iter()
        .map(|w| {
            let ideol = world
                .countries
                .get(&w.tag)
                .map(country_ideology)
                .unwrap_or("neutrality");
            let name = world
                .countries
                .get(&w.tag)
                .map(|c| localized_country_name(ui, &w.tag, ideol, &c.name))
                .unwrap_or_else(|| w.tag.clone());
            let bid_count = conf
                .demands
                .iter()
                .filter(|d| d.winner() == w.tag)
                .count();
            let pct = (w.total_score / total_all_score * 100.0).clamp(0.0, 100.0);

            let mut eb = GuiBindings::default();
            eb.flags
                .insert("country_flag".into(), (w.tag.clone(), ideol.to_string()));
            eb.texts.insert("country_name".into(), name);
            eb.texts.insert(
                "score".into(),
                format!("{:.0}/{:.0}", w.remaining_score, w.total_score),
            );
            eb.texts
                .insert("number_of_bids".into(), format!("{} bids", bid_count));
            eb.texts
                .insert("number_of_contested_bids".into(), "0".into());
            eb.texts
                .insert("peacescore_ratio".into(), format!("{:.0}%", pct));
            if !w.passed {
                eb.hidden.insert("exited_pc_icon".into());
            }
            if w.tag != player_tag {
                eb.hidden.insert("player_icon".into());
            }
            GridEntrySpec {
                template: "conference_winner_biddings".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect();
    b.grid_items
        .insert("country_biddings_list".into(), winner_entries);

    let mut screen = Screen::load_with_bindings(
        ui,
        "peaceconference_full_window",
        viewport,
        state,
        &b,
        sink,
    )
    .unwrap_or(Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    });

    if conf.finished {
        let to_disable: Vec<usize> = screen
            .widgets
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                if matches!(w.action_key(), "peace_submit" | "peace_pass") {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        for idx in to_disable {
            screen.set_widget_state(idx, 4);
        }
    }

    screen.dirty = true;
    screen
}

fn count_country_civ_factories(
    world: &World,
    tag: &str,
    state_controllers: &HashMap<u32, String>,
) -> u32 {
    let mut total: i64 = 0;
    for (&sid, st) in &world.states {
        if sid <= 0 {
            continue;
        }
        let ctrl = state_controllers
            .get(&(sid as u32))
            .map(String::as_str)
            .or(st.owner.as_deref());
        if ctrl == Some(tag) {
            total += st.buildings.get("industrial_complex").copied().unwrap_or(0);
        }
    }
    total.max(0) as u32
}

fn country_ideology(country: &Country) -> &str {
    country
        .state
        .as_ref()
        .and_then(|s| s.politics.as_ref())
        .map(|p| p.ruling_party.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("neutrality")
}

fn localized_country_name(ui: &Ui, tag: &str, ideology: &str, fallback_name: &str) -> String {
    if !ideology.is_empty() {
        let key = format!("{tag}_{ideology}");
        if let Some(s) = ui.loc.get(&key) {
            return s.to_string();
        }
    }
    if let Some(s) = ui.loc.get(tag) {
        return s.to_string();
    }
    if !fallback_name.is_empty() {
        return fallback_name.to_string();
    }
    tag.to_string()
}

fn localized_state_name(ui: &Ui, world: &World, state_id: u32) -> String {
    if let Some(st) = world.states.get(&(state_id as i64)) {
        if !st.name.is_empty() {
            if let Some(s) = ui.loc.get(&st.name) {
                return s.to_string();
            }
            return st.name.clone();
        }
    }
    format!("State {state_id}")
}

fn contains_ascii_ci(haystack: &str, needle_lower: &[u8]) -> bool {
    let hb = haystack.as_bytes();
    if needle_lower.is_empty() || hb.len() < needle_lower.len() {
        return false;
    }
    hb.windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{TexId, TexKey};
    use cw_ui::Rgba;
    use cw_world::peace::WarScoreEntry;
    use cw_world::trade::StateResources;
    use cw_world::{CountryState, State};
    use std::path::PathBuf;

    #[derive(Default)]
    struct MockSink {
        next: usize,
        map: HashMap<TexKey, (TexId, u32, u32)>,
    }

    impl TextureSink for MockSink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }
        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            let id = TexId(self.next);
            self.next += 1;
            let entry = (id, rgba.width, rgba.height);
            self.map.insert(key, entry);
            entry
        }
    }

    #[test]
    fn trade_and_peace_click_routing() {
        let mut tp = TradePanelState::default();
        assert_eq!(
            handle_trade_click("trade_filter:oil", &mut tp),
            TradeAction::SelectResource(ResourceKind::Oil)
        );
        assert_eq!(tp.selected_resource, ResourceKind::Oil);
        assert_eq!(
            handle_trade_click("trade_add:SWE:steel", &mut tp),
            TradeAction::AddTrade {
                exporter: "SWE".into(),
                resource: ResourceKind::Steel,
            }
        );
        assert_eq!(
            handle_trade_click("trade_sub:SWE:steel", &mut tp),
            TradeAction::SubTrade {
                exporter: "SWE".into(),
                resource: ResourceKind::Steel,
            }
        );
        assert_eq!(
            handle_trade_click("trade_cancel:rubber", &mut tp),
            TradeAction::CancelImports(ResourceKind::Rubber)
        );
        assert_eq!(handle_trade_click("close_button", &mut tp), TradeAction::Close);

        let mut pp = PeacePanelState::default();
        assert_eq!(
            handle_peace_click("peace_mode:puppet", &mut pp),
            PeaceAction::SetMode(PeaceDemandMode::Puppet)
        );
        assert_eq!(pp.mode, PeaceDemandMode::Puppet);
        assert_eq!(handle_peace_click("peace_take:85", &mut pp), PeaceAction::TakeState(85));
        assert_eq!(
            handle_peace_click("peace_puppet:POL", &mut pp),
            PeaceAction::Puppet("POL".into())
        );
        assert_eq!(handle_peace_click("peace_submit", &mut pp), PeaceAction::SubmitDemands);
        assert_eq!(handle_peace_click("peace_pass", &mut pp), PeaceAction::PassTurn);
        assert_eq!(handle_peace_click("peace_done", &mut pp), PeaceAction::Done);
    }

    #[test]
    fn real_hoi4_countrytradeview_and_peaceconference_render() {
        let Some(game_dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from) else {
            return;
        };
        if !game_dir.is_dir() {
            return;
        }
        let ui = Ui::load(&game_dir).expect("Ui::load failed");
        let world = World::load_for_gui(&game_dir).expect("World::load_for_gui failed");
        let mut trade = TradeState::load(&game_dir).expect("TradeState::load failed");
        trade.set_trade_deal("GER", "SWE", ResourceKind::Steel, 1);
        let vps = VictoryPointMap::load(&game_dir).expect("VictoryPointMap::load failed");

        let state = UiViewState {
            player_tag: "GER".into(),
            ruling_ideology: "fascism".into(),
            ..Default::default()
        };
        let mut sink = MockSink::default();
        let controllers = HashMap::new();

        // 1. Real `countrytradeview` with resources_grid & trade_grid.
        let tp = TradePanelState {
            selected_resource: ResourceKind::Steel,
            scroll_y: 0.0,
        };
        let trade_screen = build_trade_screen(
            &ui,
            &world,
            &trade,
            &controllers,
            [0.0, 0.0, 0.0, 0.0, 80.0, 0.0],
            "GER",
            &state,
            &tp,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(!trade_screen.quads.is_empty(), "expected countrytradeview quads");
        assert!(
            trade_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "trade_filter:steel" && w.is_button),
            "expected clickable trade_filter:steel card in resources_grid"
        );
        assert!(
            trade_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "trade_add:SWE:steel" && w.is_button),
            "expected clickable trade_add:SWE:steel row in trade_grid"
        );
        assert!(
            trade_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "trade_sub:SWE:steel" && w.is_button),
            "expected clickable trade_sub:SWE:steel widget in trade_grid"
        );

        // 2. Real `peaceconference_full_window` with state demands & control buttons.
        let conf = PeaceConference::new(
            1,
            1,
            vec![WarScoreEntry::new("GER", 500.0), WarScoreEntry::new("SOV", 300.0)],
            vec!["POL".into()],
            &world,
        );
        let pp = PeacePanelState::default();
        let peace_screen = build_peace_screen(
            &ui,
            &world,
            &vps,
            &conf,
            "GER",
            &state,
            &pp,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(
            !peace_screen.quads.is_empty(),
            "expected peaceconference_full_window quads"
        );
        assert!(
            peace_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "peace_submit" && w.is_button),
            "expected clickable peace_submit button"
        );
        assert!(
            peace_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "peace_pass" && w.is_button),
            "expected clickable peace_pass button"
        );
        assert!(
            peace_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "peace_done" && w.is_button),
            "expected clickable peace_done button"
        );
        assert!(
            peace_screen
                .widgets
                .iter()
                .any(|w| w.action_key().starts_with("peace_take:") && w.is_button),
            "expected clickable peace_take:<state_id> demand rows"
        );
    }

    #[test]
    fn synthetic_trade_and_peace_panels_smoke() {
        let mut world = World::default();
        for (tag, name) in [("GER", "Germany"), ("SWE", "Sweden"), ("POL", "Poland")] {
            let mut c = Country {
                tag: tag.into(),
                name: name.into(),
                ..Default::default()
            };
            c.state = Some(CountryState::default());
            world.countries.insert(tag.into(), c);
        }
        world.states.insert(
            10,
            State {
                id: 10,
                name: "Warsaw".into(),
                owner: Some("POL".into()),
                cores: vec!["POL".into()],
                ..Default::default()
            },
        );
        let mut sr = HashMap::new();
        let mut s666 = StateResources::default();
        s666.set(ResourceKind::Steel, 64.0);
        sr.insert(666, s666);
        world.states.insert(
            666,
            State {
                id: 666,
                owner: Some("SWE".into()),
                ..Default::default()
            },
        );
        let trade = TradeState::new(sr);
        let controllers = HashMap::new();
        let avail = trade.available_for_export(&world, "SWE", &controllers);
        assert!((avail[ResourceKind::Steel.index()] - 32.0).abs() < 1e-4);
    }
}
