//! Player command interface and player-facing pending event popups (M1 live clock).
//!
//! Commands mutate the active `World` + `SimRuntime` state deterministically for
//! a target country tag without letting AI auto-pickers overwrite player choices.

use crate::exec::{
    eval_trigger_public, exec_effects, exec_effects_with_filter, ConstructionLine, CountryState,
    ExecConfig,
};
use crate::runtime::{
    country_factory_counts, ProductionLine, SimRuntime, BASE_FACTORY_START_EFFICIENCY,
    MAX_SAVED_FOCUS_PROGRESS,
};
use crate::{ro_text, GameDate, GameEvent, World};
use cw_parser::model::Doc;
use std::collections::BTreeSet;

/// A player-issued gameplay command applied to the active campaign state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerCommand {
    SelectFocus(String),
    CancelFocus,
    StartResearch { slot: usize, tech: String },
    CancelResearch { slot: usize },
    AddProductionLine { equipment: String, factories: u32 },
    SetProductionFactories { line: usize, delta: i32 },
    RemoveProductionLine(usize),
    QueueConstruction { state_id: u32, kind: String },
    CancelConstruction { index: usize },
    TakeDecision(String),
    ChooseEventOption { event_idx: usize, option_idx: usize },
    SetLawOrAdvisor { slot: String, idea: String },
}

/// One selectable option on a player-facing event popup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingEventOption {
    /// Option localization key (`name = germany.4.a`).
    pub name: String,
    /// Optional tooltip key (`custom_cost_tooltip`, `cost_tooltip`, or `custom_effect_tooltip`).
    pub tooltip: Option<String>,
    /// Index into `GameEvent::options` so filtered options still map to the exact AST node.
    pub option_idx: usize,
}

/// A triggered event waiting for a player choice instead of AI `ai_chance` resolution.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingEvent {
    pub id: String,
    pub tag: String,
    pub title: String,
    pub desc: String,
    pub picture: Option<String>,
    pub options: Vec<PendingEventOption>,
}

/// Summary returned by [`crate::HistoryRunner::tick_one_hour`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickOutcome {
    pub day_changed: bool,
    pub new_events: usize,
    pub focus_completed: Option<String>,
    pub tech_completed: Vec<String>,
    /// True when new player events arrived during this hour and the clock should pause.
    pub should_pause: bool,
}

/// Option metadata keys skipped when executing an event option's effect body.
pub(crate) const EVENT_OPTION_CONTROL_KEYS: &[&str] = &[
    "name",
    "trigger",
    "ai_chance",
    "highlight",
    "custom_cost_tooltip",
    "cost_tooltip",
];

/// Single-slot idea categories where selecting a new idea replaces any prior idea in the slot.
const SINGLE_SLOT_IDEA_CATEGORIES: &[&str] = &[
    "economy",
    "mobilization_laws",
    "trade_laws",
    "tank_manufacturer",
    "naval_manufacturer",
    "aircraft_manufacturer",
    "materiel_manufacturer",
    "industrial_concern",
    "theorist",
    "army_chief",
    "navy_chief",
    "air_chief",
];

/// Extract UI-facing metadata and trigger-valid options for a player event popup.
pub(crate) fn extract_player_event(
    ev: &GameEvent,
    doc: &Doc,
    st: &mut CountryState,
    cfg: &ExecConfig,
    tag: &str,
) -> PendingEvent {
    let mut title = String::new();
    let mut desc = String::new();
    let mut picture = None;

    for m in doc.members_ro(ev.block_idx) {
        let Some(k) = m.key else { continue };
        match k {
            "title" if title.is_empty() => {
                if let Some(s) = ro_text(doc, m.idx) {
                    title = s;
                }
            }
            "desc" if desc.is_empty() => {
                if doc.is_container(m.idx) {
                    // Conditional desc block: `desc = { text = foo trigger = { ... } }`
                    let mut text = None;
                    let mut passes = true;
                    for sub in doc.members_ro(m.idx) {
                        match sub.key {
                            Some("text") => text = ro_text(doc, sub.idx),
                            Some("trigger") => {
                                passes &= matches!(
                                    eval_trigger_public(st, doc, sub.idx, cfg),
                                    Some(true)
                                );
                            }
                            _ => {}
                        }
                    }
                    if passes {
                        if let Some(t) = text {
                            desc = t;
                        }
                    }
                } else if let Some(s) = ro_text(doc, m.idx) {
                    desc = s;
                }
            }
            "picture" if picture.is_none() => {
                picture = ro_text(doc, m.idx);
            }
            _ => {}
        }
    }

    let mut options = Vec::new();
    for (raw_idx, &opt_node) in ev.options.iter().enumerate() {
        let mut passes = true;
        let mut name = String::new();
        let mut tooltip = None;
        for m in doc.members_ro(opt_node) {
            let Some(k) = m.key else { continue };
            if k.eq_ignore_ascii_case("trigger") {
                passes &= matches!(eval_trigger_public(st, doc, m.idx, cfg), Some(true));
            } else if k.eq_ignore_ascii_case("name") && name.is_empty() {
                if let Some(s) = ro_text(doc, m.idx) {
                    name = s;
                }
            } else if tooltip.is_none()
                && (k.eq_ignore_ascii_case("custom_cost_tooltip")
                    || k.eq_ignore_ascii_case("cost_tooltip")
                    || k.eq_ignore_ascii_case("custom_effect_tooltip"))
            {
                tooltip = ro_text(doc, m.idx);
            }
        }
        if passes {
            if name.is_empty() {
                name = format!("{}.option_{raw_idx}", ev.id);
            }
            options.push(PendingEventOption {
                name,
                tooltip,
                option_idx: raw_idx,
            });
        }
    }

    if title.is_empty() {
        title = ev.id.clone();
    }

    PendingEvent {
        id: ev.id.clone(),
        tag: tag.to_string(),
        title,
        desc,
        picture,
        options,
    }
}

/// Rebalance `active_factories` across a country's military production lines in
/// priority order (top to bottom) against its available military factories.
pub(crate) fn rebalance_production_factories(world: &World, st: &mut CountryState) {
    if world.states.is_empty() {
        for l in &mut st.production_lines {
            l.active_factories = l.requested_factories.max(0);
        }
        return;
    }
    let (total_mil, _) = country_factory_counts(world, st);
    let mut remaining = total_mil.max(0);
    for l in &mut st.production_lines {
        let want = l.requested_factories.max(0);
        let assign = want.min(remaining);
        l.active_factories = assign;
        remaining -= assign;
    }
}

/// Apply a [`PlayerCommand`] to country `tag` against `world`, `sim`, and `pending_events`.
pub(crate) fn execute_command(
    world: &mut World,
    sim: &mut SimRuntime,
    pending_events: &mut Vec<PendingEvent>,
    date: GameDate,
    tag: &str,
    cmd: PlayerCommand,
) -> Result<(), String> {
    if !world.countries.contains_key(tag) {
        return Err(format!("unknown country tag: {tag}"));
    }
    // Ensure CountryState exists for this country.
    if world.countries[tag].state.is_none() {
        let mut st = CountryState {
            tag: tag.to_string(),
            ..Default::default()
        };
        for (&sid, s) in &world.states {
            if s.owner.as_deref() == Some(tag) {
                st.owned_states.insert(sid);
            }
        }
        world.countries.get_mut(tag).unwrap().state = Some(st);
    }

    let day = cw_sim::days_from_civil(date.y, date.m, date.d);
    sim.cfg.current_date = Some(date);
    // Fresh day snapshot for gate evaluation (TAG-scope peers +
    // state facts) — the SAME builder the daily tick installs, so a
    // SelectFocus command evaluates exactly what the runtime would.
    world.install_scope_snapshot(&mut sim.cfg);

    match cmd {
        PlayerCommand::SelectFocus(focus_id) => {
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            let res = apply_select_focus(sim, &mut st, &focus_id);
            world.countries.get_mut(tag).unwrap().state = Some(st);
            res?;
            world.fixup_relations();
            Ok(())
        }
        PlayerCommand::CancelFocus => {
            let st = world.countries.get_mut(tag).unwrap().state.as_mut().unwrap();
            if st.focus.is_none() {
                return Err(format!("{tag} has no active focus to cancel"));
            }
            st.focus = None;
            st.focus_progress = 0.0;
            Ok(())
        }
        PlayerCommand::StartResearch { slot, tech } => {
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            let res = apply_start_research(sim, &mut st, slot, &tech, day);
            world.countries.get_mut(tag).unwrap().state = Some(st);
            res
        }
        PlayerCommand::CancelResearch { slot } => {
            let st = world.countries.get_mut(tag).unwrap().state.as_mut().unwrap();
            let key = st.research_slots_in_progress.keys().nth(slot).cloned();
            match key {
                Some(k) => {
                    st.research_slots_in_progress.remove(&k);
                    Ok(())
                }
                None => Err(format!("research slot {slot} is empty or out of range")),
            }
        }
        PlayerCommand::AddProductionLine { equipment, factories } => {
            let cost = if let Some(def) = sim.dbs.equipment.get(&equipment) {
                def.build_cost_ic.unwrap_or(1.0)
            } else if sim.dbs.equipment.is_empty() {
                1.0
            } else {
                return Err(format!("unknown equipment: {equipment}"));
            };
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            st.production_lines.push(ProductionLine {
                equipment,
                requested_factories: factories as i64,
                active_factories: 0,
                efficiency: BASE_FACTORY_START_EFFICIENCY,
                produced: 0.0,
                speed: 0.0,
                cost,
            });
            rebalance_production_factories(world, &mut st);
            world.countries.get_mut(tag).unwrap().state = Some(st);
            Ok(())
        }
        PlayerCommand::SetProductionFactories { line, delta } => {
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            let res = if let Some(l) = st.production_lines.get_mut(line) {
                l.requested_factories = (l.requested_factories + delta as i64).max(0);
                rebalance_production_factories(world, &mut st);
                Ok(())
            } else {
                Err(format!("production line {line} out of range"))
            };
            world.countries.get_mut(tag).unwrap().state = Some(st);
            res
        }
        PlayerCommand::RemoveProductionLine(line) => {
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            let res = if line < st.production_lines.len() {
                st.production_lines.remove(line);
                rebalance_production_factories(world, &mut st);
                Ok(())
            } else {
                Err(format!("production line {line} out of range"))
            };
            world.countries.get_mut(tag).unwrap().state = Some(st);
            res
        }
        PlayerCommand::QueueConstruction { state_id, kind } => {
            let sid = state_id as i64;
            let state = world
                .states
                .get(&sid)
                .ok_or_else(|| format!("unknown state id: {state_id}"))?;
            if state.owner.as_deref() != Some(tag) {
                return Err(format!("state {state_id} is not owned by {tag}"));
            }
            let cost = if let Some(b) = sim.dbs.buildings.get(&kind) {
                b.base_cost.unwrap_or(6000.0)
            } else if sim.dbs.buildings.is_empty() {
                6000.0
            } else {
                return Err(format!("unknown building kind: {kind}"));
            };
            let st = world.countries.get_mut(tag).unwrap().state.as_mut().unwrap();
            st.construction_lines.push(ConstructionLine {
                building: kind,
                state: sid,
                level: 1,
                progress: 0.0,
                speed: 0.0,
                cost,
                instant_build: false,
            });
            Ok(())
        }
        PlayerCommand::CancelConstruction { index } => {
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            let res = if index < st.construction_lines.len() {
                st.construction_lines.remove(index);
                Ok(())
            } else {
                Err(format!("construction line {index} out of range"))
            };
            world.countries.get_mut(tag).unwrap().state = Some(st);
            res
        }
        PlayerCommand::TakeDecision(decision_id) => {
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            let res = apply_take_decision(world, sim, &mut st, &decision_id, day);
            world.countries.get_mut(tag).unwrap().state = Some(st);
            res?;
            world.fixup_relations();
            Ok(())
        }
        PlayerCommand::ChooseEventOption { event_idx, option_idx } => {
            if event_idx >= pending_events.len() {
                return Err(format!("pending event index {event_idx} out of range"));
            }
            if pending_events[event_idx].tag != tag {
                return Err(format!(
                    "pending event {event_idx} belongs to {}, not {tag}",
                    pending_events[event_idx].tag
                ));
            }
            if option_idx >= pending_events[event_idx].options.len() {
                return Err(format!(
                    "event option index {option_idx} out of range for event {}",
                    pending_events[event_idx].id
                ));
            }
            let pe = pending_events.remove(event_idx);
            let raw_opt_idx = pe.options[option_idx].option_idx;
            let mut st = world.countries.get_mut(tag).unwrap().state.take().unwrap();
            if let Some(ev) = sim.event_db().events.get(&pe.id).cloned() {
                if let Some(&opt_node) = ev.options.get(raw_opt_idx) {
                    let doc = sim.event_doc(ev.doc_id);
                    exec_effects_with_filter(
                        &mut st,
                        doc,
                        opt_node,
                        &sim.cfg,
                        EVENT_OPTION_CONTROL_KEYS,
                    );
                }
            }
            let queued: Vec<(String, Option<i64>)> = std::mem::take(&mut st.queued_events);
            for (id, days) in queued {
                sim.pending.push(crate::runtime::PendingEvent {
                    due_day: day + days.unwrap_or(0),
                    id,
                    tag: tag.to_string(),
                });
            }
            world.countries.get_mut(tag).unwrap().state = Some(st);
            world.fixup_relations();
            Ok(())
        }
        PlayerCommand::SetLawOrAdvisor { slot, idea } => {
            let st = world.countries.get_mut(tag).unwrap().state.as_mut().unwrap();
            apply_set_law_or_advisor(sim, st, &slot, &idea)
        }
    }
}

fn apply_select_focus(
    sim: &SimRuntime,
    st: &mut CountryState,
    focus_id: &str,
) -> Result<(), String> {
    if st.completed_focuses.iter().any(|f| f == focus_id) {
        return Err(format!("focus '{focus_id}' is already completed"));
    }
    // Never silently discard progress: selecting the active focus is a
    // no-op, selecting another one requires cancelling first.
    if st.focus.as_deref() == Some(focus_id) {
        return Ok(());
    }
    if let Some(active) = st.focus.as_deref() {
        return Err(format!(
            "focus '{active}' is in progress; cancel it before selecting '{focus_id}'"
        ));
    }
    let has_db = !sim.focus_db().trees.is_empty() || !sim.focus_db().shared.is_empty();
    if has_db {
        let Some(f) = sim.focus_db().focus(focus_id) else {
            return Err(format!("unknown focus: {focus_id}"));
        };
        let completed: BTreeSet<&String> = st.completed_focuses.iter().collect();
        let prereqs_ok = f
            .prerequisites
            .iter()
            .all(|ors| ors.iter().any(|p| completed.contains(&p)));
        if !prereqs_ok {
            return Err(format!("prerequisites not met for focus '{focus_id}'"));
        }
        let mx_ok = f
            .mutually_exclusive
            .iter()
            .all(|m| !completed.contains(&m) && m != focus_id);
        if !mx_ok {
            return Err(format!("mutually exclusive focus blocks '{focus_id}'"));
        }
        let doc = sim.focus_doc(f.doc_id);
        // Tri-state gates: only an explicit false refuses; an unmodelled
        // trigger (None) passes with the honesty ledger, matching the
        // runtime's daily pass instead of blocking forever.
        if let Some(av) = f.available_idx {
            if matches!(eval_trigger_public(st, doc, av, &sim.cfg), Some(false)) {
                return Err(format!("focus '{focus_id}' is not currently available"));
            }
        }
        if let Some(vi) = f.visible_idx {
            if matches!(eval_trigger_public(st, doc, vi, &sim.cfg), Some(false)) {
                return Err(format!("focus '{focus_id}' is not currently visible"));
            }
        }
        let carried = st.focus_bank.clamp(0.0, MAX_SAVED_FOCUS_PROGRESS);
        st.focus = Some(focus_id.to_string());
        st.focus_progress = carried;
        st.focus_bank = 0.0;
        if let Some(se) = f.select_effect_idx {
            exec_effects(st, doc, se, &sim.cfg);
        }
    } else {
        let carried = st.focus_bank.clamp(0.0, MAX_SAVED_FOCUS_PROGRESS);
        st.focus = Some(focus_id.to_string());
        st.focus_progress = carried;
        st.focus_bank = 0.0;
    }
    Ok(())
}

fn apply_start_research(
    sim: &SimRuntime,
    st: &mut CountryState,
    slot: usize,
    tech: &str,
    day: i64,
) -> Result<(), String> {
    let max_slots = st.research_slots.unwrap_or(2).max(0) as usize;
    if slot >= max_slots {
        return Err(format!(
            "research slot {slot} out of range (country has {max_slots} slots)"
        ));
    }
    if st.technologies.contains_key(tech) {
        return Err(format!("technology '{tech}' is already researched"));
    }
    if st.research_slots_in_progress.contains_key(tech) {
        return Err(format!("technology '{tech}' is already being researched"));
    }
    if !sim.dbs.techs.is_empty() {
        if !sim.dbs.techs.contains_key(tech) {
            return Err(format!("unknown technology: {tech}"));
        }
        if let Some(parents) = sim.dbs.tech_parents.get(tech) {
            if !parents.is_empty() && !parents.iter().any(|p| st.technologies.contains_key(p)) {
                return Err(format!("prerequisite technology not met for '{tech}'"));
            }
        }
    }
    // If all slots are occupied, replace the requested slot index.
    if st.research_slots_in_progress.len() >= max_slots {
        if let Some(old_key) = st.research_slots_in_progress.keys().nth(slot).cloned() {
            st.research_slots_in_progress.remove(&old_key);
        }
    }
    sim.assign_research(st, tech, day);
    Ok(())
}

fn apply_take_decision(
    world: &World,
    sim: &mut SimRuntime,
    st: &mut CountryState,
    decision_id: &str,
    day: i64,
) -> Result<(), String> {
    if !world.game_dir.as_os_str().is_empty() {
        sim.ensure_decisions_loaded(&world.game_dir)?;
    }
    if let Some((dec, doc_id)) = sim.find_decision(decision_id).cloned() {
        if dec.fire_only_once && st.decisions.iter().any(|d| d == decision_id) {
            return Err(format!("decision '{decision_id}' has already been taken"));
        }
        let cost = dec.cost.unwrap_or(0.0);
        if st.political_power + 1e-9 < cost {
            return Err(format!(
                "insufficient political power for decision '{decision_id}' (need {cost}, have {:.1})",
                st.political_power
            ));
        }
        if let Some(&av) = dec.raw_blocks.get("available") {
            let doc = sim.decision_doc(doc_id);
            if matches!(eval_trigger_public(st, doc, av, &sim.cfg), Some(false)) {
                return Err(format!("decision '{decision_id}' is not currently available"));
            }
        }
        st.political_power -= cost;
        st.decisions.push(decision_id.to_string());
        if let Some(&eff) = dec.raw_blocks.get("complete_effect") {
            let doc = sim.decision_doc(doc_id);
            exec_effects(st, doc, eff, &sim.cfg);
            let queued: Vec<(String, Option<i64>)> = std::mem::take(&mut st.queued_events);
            for (id, days) in queued {
                sim.pending.push(crate::runtime::PendingEvent {
                    due_day: day + days.unwrap_or(0),
                    id,
                    tag: st.tag.clone(),
                });
            }
        }
        Ok(())
    } else if world.game_dir.as_os_str().is_empty() {
        // Synthetic test world with no on-disk decision catalog.
        st.decisions.push(decision_id.to_string());
        Ok(())
    } else {
        Err(format!("unknown decision: {decision_id}"))
    }
}

fn apply_set_law_or_advisor(
    sim: &SimRuntime,
    st: &mut CountryState,
    slot: &str,
    idea: &str,
) -> Result<(), String> {
    if st.ideas.iter().any(|existing| existing == idea) {
        return Err(format!("idea '{idea}' is already active"));
    }
    if let Some(slot_ideas) = sim.dbs.ideas.get(slot) {
        let Some(def) = slot_ideas.iter().find(|i| i.name == idea) else {
            return Err(format!("unknown idea '{idea}' in slot '{slot}'"));
        };
        let cost = def.cost.unwrap_or(150) as f64;
        if st.political_power + 1e-9 < cost {
            return Err(format!(
                "insufficient political power for '{idea}' (need {cost}, have {:.1})",
                st.political_power
            ));
        }
        st.political_power -= cost;
        if SINGLE_SLOT_IDEA_CATEGORIES
            .iter()
            .any(|c| c.eq_ignore_ascii_case(slot))
        {
            let slot_names: BTreeSet<&str> = slot_ideas.iter().map(|i| i.name.as_str()).collect();
            st.ideas.retain(|existing| !slot_names.contains(existing.as_str()));
        }
        st.ideas.push(idea.to_string());
        Ok(())
    } else if sim.dbs.ideas.is_empty() {
        // Synthetic test world with no on-disk ideas catalog.
        st.ideas.push(idea.to_string());
        Ok(())
    } else {
        Err(format!("unknown idea slot: {slot}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, ExecConfig, HistoryRunner, State, World};

    fn make_two_country_world() -> World {
        let mut w = World::default();
        for (tag, sid, mil, civ) in [("GER", 64i64, 10i64, 15i64), ("FRA", 16i64, 8i64, 12i64)] {
            let mut st = CountryState {
                tag: tag.into(),
                capital: Some(sid),
                political_power: 200.0,
                command_power: 25.0,
                stability: Some(0.8),
                war_support: Some(0.4),
                research_slots: Some(3),
                ..Default::default()
            };
            st.owned_states.insert(sid);
            w.countries.insert(
                tag.into(),
                Country {
                    tag: tag.into(),
                    name: tag.into(),
                    capital: Some(sid),
                    state: Some(st),
                    ..Default::default()
                },
            );
            let mut state = State {
                id: sid,
                name: format!("STATE_{sid}"),
                owner: Some(tag.into()),
                ..Default::default()
            };
            state.buildings.insert("arms_factory".into(), mil);
            state.buildings.insert("industrial_complex".into(), civ);
            w.states.insert(sid, state);
        }
        w
    }

    #[test]
    fn commands_focus_research_production_construction_decision_law() {
        let mut w = make_two_country_world();
        let mut runner = HistoryRunner::new(&mut w, &ExecConfig::default()).expect("runner");
        runner.player_tag = Some("GER".into());

        // Focus select + cancel
        runner
            .apply_command("GER", PlayerCommand::SelectFocus("GER_rhineland".into()))
            .unwrap();
        assert_eq!(
            runner.country("GER").unwrap().focus.as_deref(),
            Some("GER_rhineland")
        );
        runner.apply_command("GER", PlayerCommand::CancelFocus).unwrap();
        assert!(runner.country("GER").unwrap().focus.is_none());

        // Research start + cancel
        runner
            .apply_command(
                "GER",
                PlayerCommand::StartResearch {
                    slot: 0,
                    tech: "basic_machine_tools".into(),
                },
            )
            .unwrap();
        assert!(runner
            .country("GER")
            .unwrap()
            .research_slots_in_progress
            .contains_key("basic_machine_tools"));
        runner
            .apply_command("GER", PlayerCommand::CancelResearch { slot: 0 })
            .unwrap();
        assert!(runner
            .country("GER")
            .unwrap()
            .research_slots_in_progress
            .is_empty());

        // Production add + delta + remove with 10 mil factories
        runner
            .apply_command(
                "GER",
                PlayerCommand::AddProductionLine {
                    equipment: "infantry_equipment_1".into(),
                    factories: 7,
                },
            )
            .unwrap();
        runner
            .apply_command(
                "GER",
                PlayerCommand::AddProductionLine {
                    equipment: "artillery_equipment_1".into(),
                    factories: 6,
                },
            )
            .unwrap();
        {
            let lines = &runner.country("GER").unwrap().production_lines;
            assert_eq!(lines[0].active_factories, 7);
            assert_eq!(lines[1].active_factories, 3, "capped by remaining 3 of 10 mil");
        }
        runner
            .apply_command(
                "GER",
                PlayerCommand::SetProductionFactories { line: 0, delta: -2 },
            )
            .unwrap();
        {
            let lines = &runner.country("GER").unwrap().production_lines;
            assert_eq!(lines[0].active_factories, 5);
            assert_eq!(lines[1].active_factories, 5, "freed factories rebalanced");
        }
        runner
            .apply_command("GER", PlayerCommand::RemoveProductionLine(0))
            .unwrap();
        {
            let lines = &runner.country("GER").unwrap().production_lines;
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].active_factories, 6);
        }

        // Construction queue + reject foreign state
        assert!(runner
            .apply_command(
                "GER",
                PlayerCommand::QueueConstruction {
                    state_id: 16,
                    kind: "industrial_complex".into(),
                },
            )
            .is_err());
        runner
            .apply_command(
                "GER",
                PlayerCommand::QueueConstruction {
                    state_id: 64,
                    kind: "industrial_complex".into(),
                },
            )
            .unwrap();
        assert_eq!(runner.country("GER").unwrap().construction_lines.len(), 1);

        // Decision + law/advisor
        runner
            .apply_command("GER", PlayerCommand::TakeDecision("war_bonds".into()))
            .unwrap();
        assert!(runner
            .country("GER")
            .unwrap()
            .decisions
            .contains(&"war_bonds".to_string()));
        runner
            .apply_command(
                "GER",
                PlayerCommand::SetLawOrAdvisor {
                    slot: "economy".into(),
                    idea: "war_economy".into(),
                },
            )
            .unwrap();
        assert!(runner
            .country("GER")
            .unwrap()
            .ideas
            .contains(&"war_economy".to_string()));
    }

    #[test]
    fn player_events_defer_and_signal_pause_while_ai_auto_picks() {
        let mut w = make_two_country_world();
        let mut runner = HistoryRunner::new(&mut w, &ExecConfig::default()).expect("runner");
        runner.player_tag = Some("GER".into());
        runner
            .sim
            .register_event_script(
                br#"
country_event = {
    id = live.1
    title = live.1.t
    desc = live.1.d
    picture = GFX_report_event_generic
    is_triggered_only = yes
    option = {
        name = live.1.a
        ai_chance = { factor = 100 }
        add_political_power = 42
    }
    option = {
        name = live.1.b
        ai_chance = { factor = 0 }
        add_political_power = -10
    }
}
"#,
            )
            .expect("register");

        let due = cw_sim::days_from_civil(1936, 1, 2);
        runner.sim.pending.push(crate::runtime::PendingEvent {
            due_day: due,
            id: "live.1".into(),
            tag: "GER".into(),
        });
        runner.sim.pending.push(crate::runtime::PendingEvent {
            due_day: due,
            id: "live.1".into(),
            tag: "FRA".into(),
        });

        // Tick 24 hours to roll over from 1936.1.1 to 1936.1.2
        let mut last = TickOutcome::default();
        for _ in 0..24 {
            last = runner.tick_one_hour();
        }
        assert!(last.day_changed);
        assert_eq!(last.new_events, 1);
        assert!(last.should_pause);

        // AI country FRA auto-picked option A (+42 PP -> 242)
        assert!((runner.country("FRA").unwrap().political_power - 242.0).abs() < 1e-6);
        // Player country GER did NOT auto-pick option A (+42); only 1 day of economy PP (~2.12) accrued.
        let ger_pp_after_tick = runner.country("GER").unwrap().political_power;
        assert!(
            ger_pp_after_tick > 200.0 && ger_pp_after_tick < 205.0,
            "expected ~202.12 PP from daily economy, got {ger_pp_after_tick}"
        );
        assert_eq!(runner.pending_events.len(), 1);
        assert_eq!(runner.pending_events[0].id, "live.1");
        assert_eq!(runner.pending_events[0].options.len(), 2);

        // Player chooses option B (-10 PP)
        runner
            .apply_command(
                "GER",
                PlayerCommand::ChooseEventOption {
                    event_idx: 0,
                    option_idx: 1,
                },
            )
            .unwrap();
        assert!(runner.pending_events.is_empty());
        assert!(
            (runner.country("GER").unwrap().political_power - (ger_pp_after_tick - 10.0)).abs()
                < 1e-6
        );
    }

    #[test]
    fn ai_skips_player_tag_on_real_world() {
        let Ok(dir) = std::env::var("HOI4_DIR") else {
            eprintln!("set HOI4_DIR=<game dir>: skipping");
            return;
        };
        let mut w = World::load(&std::path::PathBuf::from(&dir)).expect("world");
        let mut runner = HistoryRunner::new(&mut w, &ExecConfig::default()).expect("runner");
        runner.run_setup();
        runner.player_tag = Some("GER".into());

        // Tick 1 full day (24 hours)
        let mut outcome = TickOutcome::default();
        for _ in 0..24 {
            outcome = runner.tick_one_hour();
        }
        assert!(outcome.day_changed);

        // Player GER must NOT have AI-selected focus, research, or production lines
        let ger = runner.country("GER").unwrap();
        assert!(ger.focus.is_none(), "AI must not auto-pick focus for player_tag");
        assert!(
            ger.research_slots_in_progress.is_empty(),
            "AI must not auto-pick research for player_tag"
        );
        assert!(
            ger.production_lines.is_empty(),
            "AI must not auto-create production lines for player_tag"
        );
        // Idle focus & research banking still accrue for the player
        assert!(ger.focus_bank > 0.0);
        assert!(ger.research_bank > 0.0);

        // AI major SOV MUST still get AI focus, research, and production lines
        let sov = runner.country("SOV").unwrap();
        assert!(sov.focus.is_some(), "AI must still pick focus for SOV");
        assert!(
            !sov.research_slots_in_progress.is_empty(),
            "AI must still pick research for SOV"
        );
    }
}
