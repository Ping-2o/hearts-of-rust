//! Strategic AI Brain (Milestone 3, `m3/strategic-ai`).
//!
//! Pure, deterministic, zero-coupling grand-strategy evaluator modeled after
//! HOI4's `CStrategicAI` multi-pass daily tick. Callers project live runtime
//! state (economy, trade, diplomacy, fronts, air, naval) into an immutable
//! [`StrategicAiInput`] snapshot, invoke [`evaluate_strategic_ai`], and apply
//! the emitted [`StrategicAiDecision`] commands without merge conflicts across
//! subsystems.
//!
//! # Engine & Define Anchors (`hoi4` Mach-O x86_64, BN `view_1` + `common/defines/00_defines.lua`)
//! * `CStrategicAI` vtable (`{for CAICore}` at `0x103248798`, `Update` at
//!   `0x100c86c90`, `hoi4/source/ai/ai_strategy/ai_strategy.cpp`) — runs a
//!   fixed sequence of strategic evaluation passes per tick.
//! * `NAI::MANPOWER_RATIO_REQUIRED_TO_PRIO_MOBILIZATION_LAW = 0.4` — prioritizes
//!   conscription law escalation when manpower reserves drop low.
//! * `NAI::MAX_THREAT_FOR_FIRST_YEAR_CIVILIAN_MODE = 60` (`0x102e836e4`) and
//!   `NAI::CONSTRUCTION_PRIO_CIV_FACTORY = 0.80` / `CONSTRUCTION_PRIO_MIL_FACTORY = 0.70`
//!   — early peacetime civilian buildup shifting to military factories from 1938+ or at war.
//! * `NAI::TRADEABLE_FACTORIES_FRACTION = 0.8` (`0x102e65c98`) and
//!   `NAI::PRODUCTION_EQUIPMENT_SURPLUS_FACTOR = 0.8` (`0x102e65fc5`) —
//!   resource trade ceiling and infantry/war equipment production allocation.
//! * `NAI::DILPOMATIC_ACTION_DECLARE_WAR_WARGOAL_BASE = 50` (`0x102e63bcd`),
//!   `NAI::DECLARE_WAR_RELATIVE_FORCE_FACTOR = 0.5` (`0x102e65bc5`),
//!   `NAI::FASCISTS_ANTAGONIZE_DEMOCRACIES = 100`, `NAI::COMMUNISTS_ANTAGONIZE_FASCISTS = 100`,
//!   `NAI::CALL_ALLY_BASE_DESIRE = 20` (`0x102e6c947`), and
//!   `NCountry::MAJOR_MIN_FACTORIES = 35` — diplomatic war justification,
//!   declaration, and ally calling.
//! * `NAI::MAIN_ENEMY_FRONT_IMPORTANCE = 4.0` (`0x102e70008`),
//!   `NAI::EASY_TARGET_FRONT_IMPORTANCE = 7.5` (`0x102e700d5`), and
//!   `NAI::PLAN_VALUE_TO_EXECUTE = -0.5` (`0x102e6c7a5`) — frontline assignment
//!   and battleplan activation.
//! * `NAI::AIR_SUPERIORITY_FACTOR = 2.5` (`0x102e661ba`) and
//!   `NAI::NAVY_PREFERED_MAX_SIZE = 25` (`0x102e76012`) — air wing and naval
//!   task force mission assignment.
//! * `NDiplomacy::PEACE_SCORE_SCALE_FACTOR = 1.35` (`0x102ea603d`) and
//!   `NCountry::VICTORY_POINTS_IMPORTANCE_FACTOR = 5.0` — peace conference
//!   state bid prioritization.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// PP cost for standard conscription and economy law upgrades (`common/ideas/_manpower.txt`, `_economic.txt`).
const LAW_UPGRADE_PP_COST: f32 = 150.0;
/// Manpower reserve threshold below which the AI escalates conscription law.
const LOW_MANPOWER_THRESHOLD: i64 = 250_000;
/// World tension threshold (%) enabling peacetime economy mobilization and aggressive war prep.
const WORLD_TENSION_ESCALATION_THRESHOLD: f32 = 25.0;
/// Year at which the AI transitions from peacetime civilian buildup to military arms production.
const MIL_BUILDUP_SHIFT_YEAR: i32 = 1938;
/// Maximum simultaneous construction queue slots managed by the strategic AI.
const MAX_CONCURRENT_CONSTRUCTIONS: usize = 4;
/// `NAI::TRADEABLE_FACTORIES_FRACTION` (`0x102e65c98`): max share of available civs spent on trade.
const TRADEABLE_FACTORIES_FRACTION: f32 = 0.8;
/// Resource units imported per civilian factory in HOI4 trade (`NDiplomacy::RESOURCE_SENT_AUTONOMY_DAILY_BASE` lot = 8).
const RESOURCES_PER_TRADE_FACTORY: f32 = 8.0;
/// Infantry equipment stockpile target below which infantry production gets priority share.
const INFANTRY_STOCKPILE_PRIORITY_THRESHOLD: f32 = 5_000.0;
/// `NCountry::MAJOR_MIN_FACTORIES = 35` (`00_defines.lua:356`): factory count defining a major power.
const MAJOR_MIN_FACTORIES: u32 = 35;
/// Minimum relative strength (`our_strength / target_strength`) required for aggressive war initiation.
const AGGRESSIVE_WAR_MIN_STRENGTH: f32 = 1.4;
/// Minimum relative strength against active enemies to execute offensive battleplans instead of holding.
const BATTLEPLAN_EXECUTE_MIN_STRENGTH: f32 = 0.85;
/// `NAI::MAIN_ENEMY_FRONT_IMPORTANCE = 4.0` (`0x102e70008`).
const MAIN_ENEMY_FRONT_IMPORTANCE: f32 = 4.0;
/// `NAI::AT_WAR_THREAT_FACTOR = 2.0` (`00_defines.lua:2462`).
const AT_WAR_THREAT_FACTOR: f32 = 2.0;
/// Naval task force size threshold for `StrikeForce` (capital battlefleet).
const LARGE_FLEET_STRIKE_THRESHOLD: u32 = 12;
/// Naval task force size threshold for `Patrol` (surface scouting/escort group).
const MEDIUM_FLEET_PATROL_THRESHOLD: u32 = 5;
/// `NCountry::VICTORY_POINTS_IMPORTANCE_FACTOR = 5.0` (`00_defines.lua:370`).
const PEACE_VP_IMPORTANCE_FACTOR: f32 = 5.0;
/// Strong peace-conference preference for reclaiming own core states.
const PEACE_CORE_BONUS: f32 = 500.0;
/// Border-gore prevention preference for states adjacent to controlled/owned territory.
const PEACE_ADJACENT_BONUS: f32 = 40.0;
/// Multiplier for adjacent states in peace-conference scoring.
const PEACE_ADJACENT_MULT: f32 = 1.5;

/// Snapshot of a bordering nation's threat and diplomatic posture.
#[derive(Clone, Debug, PartialEq)]
pub struct NeighborThreat {
    pub tag: String,
    pub ideology: String,
    /// Ratio of our military strength to this neighbor's (`> 1.0` favors us).
    pub relative_strength: f32,
    pub at_war: bool,
    pub has_wargoal: bool,
    pub is_ally: bool,
}

impl Default for NeighborThreat {
    fn default() -> Self {
        Self {
            tag: String::new(),
            ideology: "neutrality".to_string(),
            relative_strength: 1.0,
            at_war: false,
            has_wargoal: false,
            is_ally: false,
        }
    }
}

/// Read-only grand-strategy snapshot consumed by [`evaluate_strategic_ai`].
#[derive(Clone, Debug, PartialEq)]
pub struct StrategicAiInput {
    pub tag: String,
    pub ideology: String,
    pub year: i32,
    pub world_tension: f32,
    pub at_war: bool,
    pub pp: f32,
    pub manpower: i64,
    pub civ_factories: u32,
    pub mil_factories: u32,
    pub available_civ: u32,
    pub active_conscription_law: String,
    pub active_economy_law: String,
    pub enemies: Vec<String>,
    pub neighbors: Vec<NeighborThreat>,
    /// Deficits (> 0.0) for the 6 strategic resources:
    /// `oil`, `aluminium`, `rubber`, `tungsten`, `steel`, `chromium`.
    pub resource_deficits: [(String, f32); 6],
    pub active_production_lines: Vec<(String, u32)>,
    pub infantry_stockpile: f32,
    pub active_constructions: usize,
    /// Idle air wings as `(wing_id, role)` pairs (e.g. `"fighter"`, `"cas"`).
    pub idle_air_wings: Vec<(u32, String)>,
    pub contested_air_regions: Vec<u32>,
    /// Idle naval task forces as `(tf_id, ship_count)` pairs.
    pub idle_task_forces: Vec<(u32, u32)>,
    pub contested_sea_regions: Vec<u32>,
    pub armies_without_front: Vec<u32>,
    pub armies_with_ready_plan: Vec<u32>,
}

impl Default for StrategicAiInput {
    fn default() -> Self {
        Self {
            tag: String::new(),
            ideology: "neutrality".to_string(),
            year: 1936,
            world_tension: 0.0,
            at_war: false,
            pp: 0.0,
            manpower: 500_000,
            civ_factories: 10,
            mil_factories: 5,
            available_civ: 5,
            active_conscription_law: "volunteer_only".to_string(),
            active_economy_law: "civilian_economy".to_string(),
            enemies: Vec::new(),
            neighbors: Vec::new(),
            resource_deficits: [
                ("oil".to_string(), 0.0),
                ("aluminium".to_string(), 0.0),
                ("rubber".to_string(), 0.0),
                ("tungsten".to_string(), 0.0),
                ("steel".to_string(), 0.0),
                ("chromium".to_string(), 0.0),
            ],
            active_production_lines: Vec::new(),
            infantry_stockpile: 10_000.0,
            active_constructions: 0,
            idle_air_wings: Vec::new(),
            contested_air_regions: Vec::new(),
            idle_task_forces: Vec::new(),
            contested_sea_regions: Vec::new(),
            armies_without_front: Vec::new(),
            armies_with_ready_plan: Vec::new(),
        }
    }
}

/// Command emitted by the Strategic AI Brain for the runtime to execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StrategicAiDecision {
    // Economy & Laws
    UpgradeConscriptionLaw(String),
    UpgradeEconomyLaw(String),
    QueueConstruction { kind: String },
    ImportResource { resource: String, factories: u32 },
    AdjustProduction { equipment: String, factories: u32 },
    // Diplomacy
    JustifyWargoal(String),
    DeclareWar(String),
    CallAllies,
    // Fronts & Battleplans
    AssignArmyToFront { army_id: u32, target_tag: String },
    ExecuteBattleplan { army_id: u32, execute: bool },
    // Air & Naval
    AssignAirWing { wing_id: u32, region_id: u32, mission: &'static str },
    AssignTaskForce { tf_id: u32, region_id: u32, mission: &'static str },
    // Peace Conference
    BidState { state_id: u32 },
}

#[inline]
fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

/// Evaluate all 6 `CStrategicAI` decision passes deterministically from a snapshot.
///
/// The returned decision list is bit-for-bit identical for repeated invocations
/// and invariant to input vector ordering (neighbors, enemies, air wings, task
/// forces, armies, and production lines are canonicalized internally).
pub fn evaluate_strategic_ai(input: &StrategicAiInput) -> Vec<StrategicAiDecision> {
    let mut decisions = Vec::new();
    let tension = sanitize_non_neg(input.world_tension);
    let mut remaining_pp = sanitize_non_neg(input.pp);

    // Pass 1 — Law Escalation
    pass_law_escalation(input, tension, &mut remaining_pp, &mut decisions);

    // Pass 2 — Construction Strategy
    pass_construction(input, &mut decisions);

    // Pass 3 — Trade & Military Production
    pass_trade_and_production(input, &mut decisions);

    // Pass 4 — Diplomatic Aggression & Alliances
    pass_diplomacy(input, tension, &mut decisions);

    // Pass 5 — Frontline & Battleplan Execution
    pass_fronts_and_battleplans(input, &mut decisions);

    // Pass 6 — Air & Naval Allocation
    pass_air_and_naval(input, &mut decisions);

    decisions
}

/// Next step on the conscription law escalation ladder.
fn next_conscription_law(current: &str) -> Option<&'static str> {
    match current {
        "disarmed_nation" => Some("volunteer_only"),
        "volunteer_only" => Some("limited_conscription"),
        "limited_conscription" => Some("extensive_conscription"),
        "extensive_conscription" => Some("service_by_requirement"),
        _ => None,
    }
}

/// Next step on the economy mobilization law ladder.
fn next_economy_law(current: &str) -> Option<&'static str> {
    match current {
        "undisturbed_isolation" => Some("isolation"),
        "isolation" => Some("civilian_economy"),
        "civilian_economy" => Some("early_mobilization"),
        "early_mobilization" | "low_economic_mobilisation" => Some("partial_economic_mobilisation"),
        "partial_economic_mobilisation" => Some("war_economy"),
        _ => None,
    }
}

/// Pass 1 — Law Escalation (conscription priority when manpower < 250k, then economy mobilization).
fn pass_law_escalation(
    input: &StrategicAiInput,
    tension: f32,
    remaining_pp: &mut f32,
    decisions: &mut Vec<StrategicAiDecision>,
) {
    if input.manpower < LOW_MANPOWER_THRESHOLD && *remaining_pp >= LAW_UPGRADE_PP_COST {
        if let Some(next_law) = next_conscription_law(&input.active_conscription_law) {
            decisions.push(StrategicAiDecision::UpgradeConscriptionLaw(
                next_law.to_string(),
            ));
            *remaining_pp -= LAW_UPGRADE_PP_COST;
        }
    }

    if (input.at_war || tension >= WORLD_TENSION_ESCALATION_THRESHOLD)
        && *remaining_pp >= LAW_UPGRADE_PP_COST
    {
        if let Some(next_law) = next_economy_law(&input.active_economy_law) {
            decisions.push(StrategicAiDecision::UpgradeEconomyLaw(
                next_law.to_string(),
            ));
            *remaining_pp -= LAW_UPGRADE_PP_COST;
        }
    }
}

/// Pass 2 — Construction Strategy (civ buildup pre-1938 peacetime, mil buildup 1938+ or at war).
fn pass_construction(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    if input.available_civ == 0 {
        return;
    }
    let desired_slots = ((input.available_civ.saturating_add(14)) / 15)
        .clamp(1, MAX_CONCURRENT_CONSTRUCTIONS as u32) as usize;
    if input.active_constructions >= desired_slots {
        return;
    }

    let kind = if input.year < MIL_BUILDUP_SHIFT_YEAR && !input.at_war {
        "industrial_complex"
    } else {
        "arms_factory"
    };
    decisions.push(StrategicAiDecision::QueueConstruction {
        kind: kind.to_string(),
    });
}

/// Canonical strategic priority rank for the 6 core HOI4 resources (lower = higher urgency).
fn resource_priority_rank(resource: &str) -> u8 {
    match resource {
        "steel" => 0,
        "oil" => 1,
        "rubber" => 2,
        "aluminium" => 3,
        "tungsten" => 4,
        "chromium" => 5,
        _ => 6,
    }
}

/// Pass 3 — Trade & Military Production.
fn pass_trade_and_production(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    // 3a. Resource imports when available civilian factories >= 2.
    if input.available_civ >= 2 {
        let max_trade_civs = ((input.available_civ as f32) * TRADEABLE_FACTORIES_FRACTION).floor()
            as u32;
        let mut trade_budget = max_trade_civs.min(input.available_civ.saturating_sub(1)).max(1);

        let mut deficits: Vec<(&str, f32)> = input
            .resource_deficits
            .iter()
            .filter_map(|(res, amount)| {
                let name = res.as_str();
                if !name.is_empty() && amount.is_finite() && *amount > 0.0 {
                    Some((name, *amount))
                } else {
                    None
                }
            })
            .collect();

        deficits.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| resource_priority_rank(a.0).cmp(&resource_priority_rank(b.0)))
                .then_with(|| a.0.cmp(b.0))
        });

        for (resource, deficit) in deficits {
            if trade_budget == 0 {
                break;
            }
            let needed = ((deficit / RESOURCES_PER_TRADE_FACTORY).ceil() as u32).max(1);
            let alloc = needed.min(trade_budget);
            if alloc > 0 {
                decisions.push(StrategicAiDecision::ImportResource {
                    resource: resource.to_string(),
                    factories: alloc,
                });
                trade_budget -= alloc;
            }
        }
    }

    // 3b. Military factory production line allocation.
    if input.mil_factories == 0 {
        return;
    }

    let mut current_lines: BTreeMap<&str, u32> = BTreeMap::new();
    for (equip, count) in &input.active_production_lines {
        *current_lines.entry(equip.as_str()).or_insert(0) = current_lines
            .get(equip.as_str())
            .copied()
            .unwrap_or(0)
            .saturating_add(*count);
    }

    let stockpile = if input.infantry_stockpile.is_finite() {
        input.infantry_stockpile
    } else {
        0.0
    };
    let inf_share = if stockpile < INFANTRY_STOCKPILE_PRIORITY_THRESHOLD {
        0.55
    } else {
        0.30
    };

    let inf_target = ((input.mil_factories as f32 * inf_share).ceil() as u32)
        .clamp(1, input.mil_factories);
    let surplus = input.mil_factories.saturating_sub(inf_target);

    let mut art_target = 0u32;
    let mut sup_target = 0u32;
    let mut ftr_target = 0u32;

    if surplus > 0 {
        // Split surplus across artillery (~40%), support (~25%), fighters (~35%).
        art_target = ((surplus as f32 * 0.40).round() as u32).clamp(1, surplus);
        let after_art = surplus.saturating_sub(art_target);
        if after_art > 0 {
            if after_art == 1 {
                sup_target = 1;
            } else {
                sup_target = ((surplus as f32 * 0.25).round() as u32).clamp(1, after_art - 1);
                ftr_target = after_art.saturating_sub(sup_target);
            }
        }
    }

    let desired_plan = [
        ("infantry_equipment", inf_target),
        ("artillery_equipment", art_target),
        ("support_equipment", sup_target),
        ("fighter_equipment", ftr_target),
    ];

    for (equipment, target) in desired_plan {
        if target == 0 {
            continue;
        }
        let current = current_lines.get(equipment).copied().unwrap_or(0);
        if current != target {
            decisions.push(StrategicAiDecision::AdjustProduction {
                equipment: equipment.to_string(),
                factories: target,
            });
        }
    }
}

fn is_aggressive_ideology(ideology: &str) -> bool {
    ideology.eq_ignore_ascii_case("fascism") || ideology.eq_ignore_ascii_case("communism")
}

/// Ideological antagonism score anchored to `NAI::FASCISTS_ANTAGONIZE_*` / `COMMUNISTS_ANTAGONIZE_*`.
fn ideological_antagonism(our_ideology: &str, target_ideology: &str) -> i32 {
    if our_ideology.eq_ignore_ascii_case("fascism") {
        if target_ideology.eq_ignore_ascii_case("democratic")
            || target_ideology.eq_ignore_ascii_case("communism")
        {
            100
        } else if target_ideology.eq_ignore_ascii_case("fascism") {
            -10
        } else {
            50
        }
    } else if our_ideology.eq_ignore_ascii_case("communism") {
        if target_ideology.eq_ignore_ascii_case("fascism") {
            100
        } else if target_ideology.eq_ignore_ascii_case("democratic") {
            50
        } else if target_ideology.eq_ignore_ascii_case("communism") {
            -10
        } else {
            25
        }
    } else {
        0
    }
}

/// Pass 4 — Diplomatic Aggression & Ally Calling.
fn pass_diplomacy(
    input: &StrategicAiInput,
    tension: f32,
    decisions: &mut Vec<StrategicAiDecision>,
) {
    if input.at_war {
        decisions.push(StrategicAiDecision::CallAllies);
    }

    let total_factories = input.civ_factories.saturating_add(input.mil_factories);
    if !is_aggressive_ideology(&input.ideology)
        || total_factories < MAJOR_MIN_FACTORIES
        || (input.year < MIL_BUILDUP_SHIFT_YEAR && tension < WORLD_TENSION_ESCALATION_THRESHOLD)
    {
        return;
    }

    let mut enemy_set: BTreeSet<&str> = input.enemies.iter().map(String::as_str).collect();
    for n in &input.neighbors {
        if n.at_war && !n.is_ally {
            enemy_set.insert(n.tag.as_str());
        }
    }

    let mut candidates: Vec<&NeighborThreat> = input
        .neighbors
        .iter()
        .filter(|n| {
            !n.tag.is_empty()
                && n.tag != input.tag
                && !n.is_ally
                && !n.at_war
                && !enemy_set.contains(n.tag.as_str())
                && !n.ideology.eq_ignore_ascii_case(&input.ideology)
                && n.relative_strength.is_finite()
                && n.relative_strength >= AGGRESSIVE_WAR_MIN_STRENGTH
        })
        .collect();

    if candidates.is_empty() {
        return;
    }

    candidates.sort_by(|a, b| {
        b.has_wargoal
            .cmp(&a.has_wargoal)
            .then_with(|| {
                ideological_antagonism(&input.ideology, &b.ideology)
                    .cmp(&ideological_antagonism(&input.ideology, &a.ideology))
            })
            .then_with(|| b.relative_strength.total_cmp(&a.relative_strength))
            .then_with(|| a.tag.cmp(&b.tag))
    });

    if let Some(target) = candidates.first() {
        if target.has_wargoal {
            decisions.push(StrategicAiDecision::DeclareWar(target.tag.clone()));
        } else if !input.at_war {
            decisions.push(StrategicAiDecision::JustifyWargoal(target.tag.clone()));
        }
    }
}

/// Pass 5 — Frontline Assignment & Battleplan Execution.
fn pass_fronts_and_battleplans(
    input: &StrategicAiInput,
    decisions: &mut Vec<StrategicAiDecision>,
) {
    let mut enemy_set: BTreeSet<&str> = input
        .enemies
        .iter()
        .map(String::as_str)
        .filter(|t| !t.is_empty() && *t != input.tag.as_str())
        .collect();
    for n in &input.neighbors {
        if n.at_war && !n.is_ally && !n.tag.is_empty() && n.tag != input.tag {
            enemy_set.insert(n.tag.as_str());
        }
    }

    // 5a. Assign unassigned armies to the highest-threat enemy (or rival border in peacetime).
    if !input.armies_without_front.is_empty() {
        let mut target_scores: BTreeMap<&str, f32> = BTreeMap::new();

        if !enemy_set.is_empty() {
            let base_enemy_score = MAIN_ENEMY_FRONT_IMPORTANCE * AT_WAR_THREAT_FACTOR;
            for enemy_tag in &enemy_set {
                target_scores.insert(*enemy_tag, base_enemy_score);
            }
            for n in &input.neighbors {
                if enemy_set.contains(n.tag.as_str()) {
                    let rel = if n.relative_strength.is_finite() {
                        n.relative_strength.clamp(0.1, 10.0)
                    } else {
                        1.0
                    };
                    let score = base_enemy_score + (10.0 / rel);
                    target_scores
                        .entry(n.tag.as_str())
                        .and_modify(|s| *s = s.max(score))
                        .or_insert(score);
                }
            }
        } else {
            for n in &input.neighbors {
                if n.tag.is_empty() || n.tag == input.tag || n.is_ally {
                    continue;
                }
                let rel = if n.relative_strength.is_finite() {
                    n.relative_strength.clamp(0.1, 10.0)
                } else {
                    1.0
                };
                let mut score = 10.0 / rel;
                if n.has_wargoal {
                    score += 25.0;
                }
                if !n.ideology.eq_ignore_ascii_case(&input.ideology) {
                    score += 5.0;
                }
                target_scores
                    .entry(n.tag.as_str())
                    .and_modify(|s| *s = s.max(score))
                    .or_insert(score);
            }
        }

        let best_target = target_scores
            .into_iter()
            .max_by(|(tag_a, score_a), (tag_b, score_b)| {
                score_a
                    .total_cmp(score_b)
                    .then_with(|| tag_b.cmp(tag_a))
            })
            .map(|(tag, _)| tag.to_string());

        if let Some(target_tag) = best_target {
            let armies: BTreeSet<u32> = input.armies_without_front.iter().copied().collect();
            for army_id in armies {
                decisions.push(StrategicAiDecision::AssignArmyToFront {
                    army_id,
                    target_tag: target_tag.clone(),
                });
            }
        }
    }

    // 5b. Execute or hold ready battleplans based on war state, manpower, and force balance.
    if !input.armies_with_ready_plan.is_empty() {
        let in_active_war = input.at_war || !enemy_set.is_empty();
        let enemy_strengths: Vec<f32> = input
            .neighbors
            .iter()
            .filter(|n| enemy_set.contains(n.tag.as_str()) && n.relative_strength.is_finite())
            .map(|n| n.relative_strength)
            .collect();

        let strength_favors_attack = if enemy_strengths.is_empty() {
            true
        } else {
            enemy_strengths
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max)
                >= BATTLEPLAN_EXECUTE_MIN_STRENGTH
        };

        let execute = in_active_war && input.manpower > 0 && strength_favors_attack;
        let ready_armies: BTreeSet<u32> = input.armies_with_ready_plan.iter().copied().collect();
        for army_id in ready_armies {
            decisions.push(StrategicAiDecision::ExecuteBattleplan { army_id, execute });
        }
    }
}

/// Map an air wing role string to its primary HOI4 air mission.
fn air_mission_for_role(role: &str) -> &'static str {
    let lower = role.to_ascii_lowercase();
    if lower.contains("cas")
        || lower.contains("close_air")
        || lower.contains("tac")
    {
        "CloseAirSupport"
    } else if lower.contains("nav") {
        "NavalStrike"
    } else if lower.contains("strat") {
        "StrategicBombing"
    } else {
        "AirSuperiority"
    }
}

/// Classify a naval task force's primary mission from its hull count.
fn naval_mission_for_size(ship_count: u32) -> &'static str {
    if ship_count >= LARGE_FLEET_STRIKE_THRESHOLD {
        "StrikeForce"
    } else if ship_count >= MEDIUM_FLEET_PATROL_THRESHOLD {
        "Patrol"
    } else {
        "ConvoyRaiding"
    }
}

/// Pass 6 — Air Wing & Naval Task Force Mission Allocation.
fn pass_air_and_naval(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    // 6a. Air wing allocation over contested air regions.
    if !input.idle_air_wings.is_empty() && !input.contested_air_regions.is_empty() {
        let regions: Vec<u32> = input
            .contested_air_regions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut wings: Vec<(u32, &str)> = input
            .idle_air_wings
            .iter()
            .map(|(id, role)| (*id, role.as_str()))
            .collect();
        wings.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));

        let mut mission_cursors: BTreeMap<&'static str, usize> = BTreeMap::new();
        for (wing_id, role) in wings {
            let mission = air_mission_for_role(role);
            let cursor = mission_cursors.entry(mission).or_insert(0);
            let region_id = regions[*cursor % regions.len()];
            *cursor += 1;
            decisions.push(StrategicAiDecision::AssignAirWing {
                wing_id,
                region_id,
                mission,
            });
        }
    }

    // 6b. Naval task force allocation over contested sea regions.
    if !input.idle_task_forces.is_empty() && !input.contested_sea_regions.is_empty() {
        let sea_regions: Vec<u32> = input
            .contested_sea_regions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let mut task_forces: Vec<(u32, u32)> = input
            .idle_task_forces
            .iter()
            .copied()
            .filter(|(_, ships)| *ships > 0)
            .collect();
        task_forces.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));

        let mut mission_cursors: BTreeMap<&'static str, usize> = BTreeMap::new();
        for (tf_id, ship_count) in task_forces {
            let mission = naval_mission_for_size(ship_count);
            let cursor = mission_cursors.entry(mission).or_insert(0);
            let region_id = sea_regions[*cursor % sea_regions.len()];
            *cursor += 1;
            decisions.push(StrategicAiDecision::AssignTaskForce {
                tf_id,
                region_id,
                mission,
            });
        }
    }
}

/// Deterministic peace-conference priority score for one candidate state.
#[inline]
fn peace_state_priority(vp: u32, is_core: bool, is_adjacent: bool) -> f32 {
    let base = 10.0 + (vp as f32) * PEACE_VP_IMPORTANCE_FACTOR;
    let adj_score = if is_adjacent {
        base * PEACE_ADJACENT_MULT + PEACE_ADJACENT_BONUS
    } else {
        base
    };
    adj_score + if is_core { PEACE_CORE_BONUS } else { 0.0 }
}

/// Deterministically rank and greedily select peace-conference state bids within `remaining_score`.
///
/// Each element of `candidate_states` is `(state_id, vp, is_core, is_adjacent)`.
/// `state_cost_fn(state_id, is_core)` returns the peace-score cost to annex that state.
/// Core states always rank first, followed by adjacent high-VP states (border-gore
/// prevention) and remaining high-VP states, tie-broken by ascending `state_id`.
pub fn rank_peace_bids(
    candidate_states: &[(u32, u32, bool, bool)],
    remaining_score: f32,
    state_cost_fn: impl Fn(u32, bool) -> f32,
) -> Vec<u32> {
    if !remaining_score.is_finite() || remaining_score <= 0.0 || candidate_states.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(u32, bool, f32)> = candidate_states
        .iter()
        .map(|&(state_id, vp, is_core, is_adjacent)| {
            (state_id, is_core, peace_state_priority(vp, is_core, is_adjacent))
        })
        .collect();

    scored.sort_by(|a, b| match b.2.total_cmp(&a.2) {
        Ordering::Equal => a.0.cmp(&b.0),
        other => other,
    });

    let mut budget = remaining_score;
    let mut chosen = Vec::new();
    let mut seen = BTreeSet::new();

    for (state_id, is_core, _priority) in scored {
        if !seen.insert(state_id) {
            continue;
        }
        let cost = state_cost_fn(state_id, is_core);
        if !cost.is_finite() || cost < 0.0 {
            continue;
        }
        if cost <= budget {
            budget -= cost;
            chosen.push(state_id);
        }
    }

    chosen
}

/// Convenience wrapper converting [`rank_peace_bids`] results directly into
/// [`StrategicAiDecision::BidState`] commands.
pub fn rank_peace_bid_decisions(
    candidate_states: &[(u32, u32, bool, bool)],
    remaining_score: f32,
    state_cost_fn: impl Fn(u32, bool) -> f32,
) -> Vec<StrategicAiDecision> {
    rank_peace_bids(candidate_states, remaining_score, state_cost_fn)
        .into_iter()
        .map(|state_id| StrategicAiDecision::BidState { state_id })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_major_input() -> StrategicAiInput {
        StrategicAiInput {
            tag: "GER".to_string(),
            ideology: "fascism".to_string(),
            year: 1936,
            world_tension: 5.0,
            at_war: false,
            pp: 200.0,
            manpower: 1_000_000,
            civ_factories: 30,
            mil_factories: 20,
            available_civ: 15,
            active_conscription_law: "volunteer_only".to_string(),
            active_economy_law: "civilian_economy".to_string(),
            infantry_stockpile: 10_000.0,
            ..StrategicAiInput::default()
        }
    }

    #[test]
    fn pass1_conscription_law_escalation_full_ladder() {
        let ladder = [
            ("volunteer_only", Some("limited_conscription")),
            ("limited_conscription", Some("extensive_conscription")),
            ("extensive_conscription", Some("service_by_requirement")),
            ("service_by_requirement", None),
        ];

        for (current, expected_next) in ladder {
            let mut input = base_major_input();
            input.manpower = 120_000;
            input.pp = 150.0;
            input.active_conscription_law = current.to_string();

            let decisions = evaluate_strategic_ai(&input);
            let conscription_upgrade = decisions.iter().find_map(|d| match d {
                StrategicAiDecision::UpgradeConscriptionLaw(law) => Some(law.as_str()),
                _ => None,
            });
            assert_eq!(conscription_upgrade, expected_next, "from {current}");
        }

        // Sufficient manpower or insufficient PP must not upgrade conscription.
        let mut rich_mp = base_major_input();
        rich_mp.manpower = 250_000;
        rich_mp.pp = 300.0;
        assert!(!evaluate_strategic_ai(&rich_mp)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::UpgradeConscriptionLaw(_))));

        let mut low_pp = base_major_input();
        low_pp.manpower = 50_000;
        low_pp.pp = 149.9;
        assert!(!evaluate_strategic_ai(&low_pp)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::UpgradeConscriptionLaw(_))));
    }

    #[test]
    fn pass1_economy_law_escalation_tension_and_war() {
        let ladder = [
            ("civilian_economy", Some("early_mobilization")),
            ("early_mobilization", Some("partial_economic_mobilisation")),
            ("low_economic_mobilisation", Some("partial_economic_mobilisation")),
            ("partial_economic_mobilisation", Some("war_economy")),
            ("war_economy", None),
        ];

        for (current, expected_next) in ladder {
            let mut input = base_major_input();
            input.world_tension = 25.0;
            input.pp = 150.0;
            input.active_economy_law = current.to_string();

            let decisions = evaluate_strategic_ai(&input);
            let econ_upgrade = decisions.iter().find_map(|d| match d {
                StrategicAiDecision::UpgradeEconomyLaw(law) => Some(law.as_str()),
                _ => None,
            });
            assert_eq!(econ_upgrade, expected_next, "from {current}");
        }

        // Low tension at peace must not mobilize economy; at_war overrides low tension.
        let mut peaceful = base_major_input();
        peaceful.world_tension = 10.0;
        peaceful.at_war = false;
        assert!(!evaluate_strategic_ai(&peaceful)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::UpgradeEconomyLaw(_))));

        let mut wartime = peaceful.clone();
        wartime.at_war = true;
        assert!(evaluate_strategic_ai(&wartime)
            .contains(&StrategicAiDecision::UpgradeEconomyLaw("early_mobilization".into())));

        // PP budget is shared: 150 PP buys conscription first; 300 PP buys both.
        let mut both_tight = base_major_input();
        both_tight.manpower = 100_000;
        both_tight.at_war = true;
        both_tight.pp = 150.0;
        let dec_tight = evaluate_strategic_ai(&both_tight);
        assert!(dec_tight
            .contains(&StrategicAiDecision::UpgradeConscriptionLaw("limited_conscription".into())));
        assert!(!dec_tight
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::UpgradeEconomyLaw(_))));

        both_tight.pp = 300.0;
        let dec_both = evaluate_strategic_ai(&both_tight);
        assert!(dec_both
            .contains(&StrategicAiDecision::UpgradeConscriptionLaw("limited_conscription".into())));
        assert!(dec_both
            .contains(&StrategicAiDecision::UpgradeEconomyLaw("early_mobilization".into())));
    }

    #[test]
    fn pass2_construction_shifts_from_civ_pre1938_to_mil_1938_and_war() {
        let mut pre_war = base_major_input();
        pre_war.year = 1937;
        pre_war.at_war = false;
        pre_war.active_constructions = 0;
        assert!(evaluate_strategic_ai(&pre_war).contains(&StrategicAiDecision::QueueConstruction {
            kind: "industrial_complex".into(),
        }));

        // 1938+ shifts to military arms factories even during peace.
        let mut rearm_1938 = pre_war.clone();
        rearm_1938.year = 1938;
        assert!(evaluate_strategic_ai(&rearm_1938).contains(&StrategicAiDecision::QueueConstruction {
            kind: "arms_factory".into(),
        }));

        // War in 1936 immediately shifts construction to arms factories.
        let mut early_war = pre_war.clone();
        early_war.year = 1936;
        early_war.at_war = true;
        assert!(evaluate_strategic_ai(&early_war).contains(&StrategicAiDecision::QueueConstruction {
            kind: "arms_factory".into(),
        }));

        // No available civs or saturated queue emits no new construction.
        let mut no_civ = pre_war.clone();
        no_civ.available_civ = 0;
        assert!(!evaluate_strategic_ai(&no_civ)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::QueueConstruction { .. })));

        let mut saturated = pre_war;
        saturated.available_civ = 15;
        saturated.active_constructions = 1;
        assert!(!evaluate_strategic_ai(&saturated)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::QueueConstruction { .. })));
    }

    #[test]
    fn pass3_resource_imports_and_production_allocation() {
        let mut input = base_major_input();
        input.available_civ = 6;
        input.mil_factories = 20;
        input.infantry_stockpile = 2_000.0; // critical infantry shortage (< 5000)
        input.resource_deficits = [
            ("oil".into(), 12.0),       // needs 2 civs
            ("aluminium".into(), 0.0),
            ("rubber".into(), 8.0),     // needs 1 civ
            ("tungsten".into(), 0.0),
            ("steel".into(), 20.0),     // needs 3 civs (largest deficit first)
            ("chromium".into(), 0.0),
        ];

        let decisions = evaluate_strategic_ai(&input);
        let imports: Vec<(&str, u32)> = decisions
            .iter()
            .filter_map(|d| match d {
                StrategicAiDecision::ImportResource { resource, factories } => {
                    Some((resource.as_str(), *factories))
                }
                _ => None,
            })
            .collect();
        // trade_budget = floor(6 * 0.8) = 4 civs -> 3 for steel, 1 remaining for oil.
        assert_eq!(imports, vec![("steel", 3), ("oil", 1)]);

        // Infantry shortage prioritizes infantry_equipment (>= 55% = 11 of 20 mils).
        let prod: BTreeMap<&str, u32> = decisions
            .iter()
            .filter_map(|d| match d {
                StrategicAiDecision::AdjustProduction { equipment, factories } => {
                    Some((equipment.as_str(), *factories))
                }
                _ => None,
            })
            .collect();
        assert_eq!(prod.get("infantry_equipment"), Some(&11));
        assert!(prod.get("artillery_equipment").copied().unwrap_or(0) > 0);
        assert!(prod.get("support_equipment").copied().unwrap_or(0) > 0);
        assert!(prod.get("fighter_equipment").copied().unwrap_or(0) > 0);
        assert_eq!(prod.values().sum::<u32>(), 20);

        // Healthy infantry stockpile shifts factories toward artillery/support/fighters.
        let mut surplus_inf = input.clone();
        surplus_inf.infantry_stockpile = 12_000.0;
        let dec_surplus = evaluate_strategic_ai(&surplus_inf);
        let inf_surplus_mils = dec_surplus.iter().find_map(|d| match d {
            StrategicAiDecision::AdjustProduction { equipment, factories }
                if equipment == "infantry_equipment" =>
            {
                Some(*factories)
            }
            _ => None,
        });
        assert_eq!(inf_surplus_mils, Some(6)); // ceil(20 * 0.30) = 6

        // Already-matched production lines emit zero AdjustProduction churn.
        let mut matched = input.clone();
        matched.active_production_lines = prod
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        assert!(!evaluate_strategic_ai(&matched)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::AdjustProduction { .. })));

        // available_civ < 2 skips all imports.
        let mut low_civ = input;
        low_civ.available_civ = 1;
        assert!(!evaluate_strategic_ai(&low_civ)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::ImportResource { .. })));
    }

    #[test]
    fn pass4_diplomatic_aggression_major_vs_minor_and_call_allies() {
        let pol = NeighborThreat {
            tag: "POL".into(),
            ideology: "neutrality".into(),
            relative_strength: 2.2,
            at_war: false,
            has_wargoal: false,
            is_ally: false,
        };
        let fra = NeighborThreat {
            tag: "FRA".into(),
            ideology: "democratic".into(),
            relative_strength: 1.5,
            at_war: false,
            has_wargoal: false,
            is_ally: false,
        };
        let ita = NeighborThreat {
            tag: "ITA".into(),
            ideology: "fascism".into(),
            relative_strength: 3.0,
            at_war: false,
            has_wargoal: false,
            is_ally: true,
        };

        // Fascist major in 1938 justifies against ideological rival (FRA beats POL via antagonism).
        let mut ger = base_major_input();
        ger.year = 1938;
        ger.neighbors = vec![pol.clone(), fra.clone(), ita.clone()];
        let dec_justify = evaluate_strategic_ai(&ger);
        assert!(dec_justify.contains(&StrategicAiDecision::JustifyWargoal("FRA".into())));
        assert!(!dec_justify.contains(&StrategicAiDecision::CallAllies));

        // Once wargoal exists on POL, DeclareWar takes immediate precedence.
        let mut pol_wg = pol.clone();
        pol_wg.has_wargoal = true;
        ger.neighbors = vec![pol_wg, fra.clone(), ita];
        let dec_war = evaluate_strategic_ai(&ger);
        assert!(dec_war.contains(&StrategicAiDecision::DeclareWar("POL".into())));

        // Communist major with high world tension in 1937 also acts aggressively.
        let mut sov = base_major_input();
        sov.tag = "SOV".into();
        sov.ideology = "communism".into();
        sov.year = 1937;
        sov.world_tension = 30.0;
        sov.neighbors = vec![pol.clone()];
        assert!(evaluate_strategic_ai(&sov)
            .contains(&StrategicAiDecision::JustifyWargoal("POL".into())));

        // Democracies, minors (< 35 factories), low strength (< 1.4), and pre-1938 low tension stay peaceful.
        let mut dem = ger.clone();
        dem.ideology = "democratic".into();
        assert!(!evaluate_strategic_ai(&dem).iter().any(|d| matches!(
            d,
            StrategicAiDecision::JustifyWargoal(_) | StrategicAiDecision::DeclareWar(_)
        )));

        let mut minor = ger.clone();
        minor.civ_factories = 10;
        minor.mil_factories = 5;
        assert!(!evaluate_strategic_ai(&minor).iter().any(|d| matches!(
            d,
            StrategicAiDecision::JustifyWargoal(_) | StrategicAiDecision::DeclareWar(_)
        )));

        let mut weak_ratio = base_major_input();
        weak_ratio.year = 1939;
        weak_ratio.neighbors = vec![NeighborThreat {
            tag: "SOV".into(),
            ideology: "communism".into(),
            relative_strength: 1.1,
            ..NeighborThreat::default()
        }];
        assert!(!evaluate_strategic_ai(&weak_ratio).iter().any(|d| matches!(
            d,
            StrategicAiDecision::JustifyWargoal(_) | StrategicAiDecision::DeclareWar(_)
        )));

        // Calling allies triggers whenever at_war is true.
        let mut at_war = base_major_input();
        at_war.at_war = true;
        at_war.enemies = vec!["POL".into()];
        assert!(evaluate_strategic_ai(&at_war).contains(&StrategicAiDecision::CallAllies));
    }

    #[test]
    fn pass5_frontline_assignment_and_battleplan_execution() {
        let mut input = base_major_input();
        input.at_war = true;
        input.enemies = vec!["POL".into(), "FRA".into()];
        input.neighbors = vec![
            NeighborThreat {
                tag: "POL".into(),
                ideology: "neutrality".into(),
                relative_strength: 2.5,
                at_war: true,
                has_wargoal: false,
                is_ally: false,
            },
            NeighborThreat {
                tag: "FRA".into(),
                ideology: "democratic".into(),
                relative_strength: 0.9, // higher threat than POL (lower relative_strength)
                at_war: true,
                has_wargoal: false,
                is_ally: false,
            },
        ];
        input.armies_without_front = vec![7, 3];
        input.armies_with_ready_plan = vec![10, 2];

        let decisions = evaluate_strategic_ai(&input);
        assert!(decisions.contains(&StrategicAiDecision::AssignArmyToFront {
            army_id: 3,
            target_tag: "FRA".into(),
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignArmyToFront {
            army_id: 7,
            target_tag: "FRA".into(),
        }));
        assert!(decisions.contains(&StrategicAiDecision::ExecuteBattleplan {
            army_id: 2,
            execute: true,
        }));
        assert!(decisions.contains(&StrategicAiDecision::ExecuteBattleplan {
            army_id: 10,
            execute: true,
        }));

        // Outmatched on all active fronts halts offensive battleplans (execute = false).
        let mut outmatched = input.clone();
        outmatched.enemies = vec!["SOV".into()];
        outmatched.neighbors = vec![NeighborThreat {
            tag: "SOV".into(),
            ideology: "communism".into(),
            relative_strength: 0.4,
            at_war: true,
            has_wargoal: false,
            is_ally: false,
        }];
        assert!(evaluate_strategic_ai(&outmatched).contains(&StrategicAiDecision::ExecuteBattleplan {
            army_id: 2,
            execute: false,
        }));

        // Peacetime assigns idle army to highest-threat rival border and holds battleplan.
        let mut peace = base_major_input();
        peace.armies_without_front = vec![5];
        peace.armies_with_ready_plan = vec![6];
        peace.neighbors = vec![
            NeighborThreat {
                tag: "ITA".into(),
                ideology: "fascism".into(),
                relative_strength: 0.5,
                is_ally: true,
                ..NeighborThreat::default()
            },
            NeighborThreat {
                tag: "SOV".into(),
                ideology: "communism".into(),
                relative_strength: 0.8,
                is_ally: false,
                ..NeighborThreat::default()
            },
        ];
        let dec_peace = evaluate_strategic_ai(&peace);
        assert!(dec_peace.contains(&StrategicAiDecision::AssignArmyToFront {
            army_id: 5,
            target_tag: "SOV".into(),
        }));
        assert!(dec_peace.contains(&StrategicAiDecision::ExecuteBattleplan {
            army_id: 6,
            execute: false,
        }));
    }

    #[test]
    fn pass6_air_and_naval_mission_allocation() {
        let mut input = base_major_input();
        input.idle_air_wings = vec![
            (101, "fighter".into()),
            (102, "cas".into()),
            (103, "heavy_fighter".into()),
            (104, "nav_bomber".into()),
            (105, "strat_bomber".into()),
        ];
        input.contested_air_regions = vec![20, 10];
        input.idle_task_forces = vec![
            (201, 24), // large -> StrikeForce
            (202, 8),  // medium -> Patrol
            (203, 3),  // small/sub -> ConvoyRaiding
            (204, 0),  // empty -> ignored
        ];
        input.contested_sea_regions = vec![50, 40];

        let decisions = evaluate_strategic_ai(&input);
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 101,
            region_id: 10,
            mission: "AirSuperiority",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 102,
            region_id: 10,
            mission: "CloseAirSupport",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 103,
            region_id: 20,
            mission: "AirSuperiority",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 104,
            region_id: 10,
            mission: "NavalStrike",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 105,
            region_id: 10,
            mission: "StrategicBombing",
        }));

        assert!(decisions.contains(&StrategicAiDecision::AssignTaskForce {
            tf_id: 201,
            region_id: 40,
            mission: "StrikeForce",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignTaskForce {
            tf_id: 202,
            region_id: 40,
            mission: "Patrol",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignTaskForce {
            tf_id: 203,
            region_id: 40,
            mission: "ConvoyRaiding",
        }));
        assert!(!decisions.iter().any(|d| matches!(
            d,
            StrategicAiDecision::AssignTaskForce { tf_id: 204, .. }
        )));
    }

    #[test]
    fn peace_bid_ranking_cores_adjacency_vp_and_budget() {
        // (state_id, vp, is_core, is_adjacent)
        let candidates = vec![
            (10, 30, false, false), // non-core distant high VP (cost 90)
            (11, 15, false, true),  // non-core adjacent mid VP (cost 60)
            (12, 5, true, false),   // core distant low VP (cost 30)
            (13, 10, true, true),   // core adjacent (cost 40) -> top priority
            (14, 5, false, true),   // non-core adjacent cheap (cost 20)
            (13, 10, true, true),   // duplicate ID -> deduplicated
        ];
        let cost_fn = |id: u32, is_core: bool| match (id, is_core) {
            (13, true) => 40.0,
            (12, true) => 30.0,
            (11, false) => 60.0,
            (10, false) => 90.0,
            (14, false) => 20.0,
            _ => 50.0,
        };

        // Budget 100: buys 13 (40 -> rem 60), 12 (30 -> rem 30), skips 11 (60) and 10 (90), buys 14 (20 -> rem 10).
        let bids = rank_peace_bids(&candidates, 100.0, cost_fn);
        assert_eq!(bids, vec![13, 12, 14]);

        let bid_decisions = rank_peace_bid_decisions(&candidates, 100.0, cost_fn);
        assert_eq!(
            bid_decisions,
            vec![
                StrategicAiDecision::BidState { state_id: 13 },
                StrategicAiDecision::BidState { state_id: 12 },
                StrategicAiDecision::BidState { state_id: 14 },
            ]
        );

        // Zero / negative / NaN budget returns empty.
        assert!(rank_peace_bids(&candidates, 0.0, cost_fn).is_empty());
        assert!(rank_peace_bids(&candidates, -10.0, cost_fn).is_empty());
        assert!(rank_peace_bids(&candidates, f32::NAN, cost_fn).is_empty());
    }

    #[test]
    fn determinism_bit_for_bit_across_repeated_and_shuffled_inputs() {
        let input_a = StrategicAiInput {
            tag: "GER".into(),
            ideology: "fascism".into(),
            year: 1939,
            world_tension: 65.0,
            at_war: true,
            pp: 320.0,
            manpower: 180_000,
            civ_factories: 40,
            mil_factories: 32,
            available_civ: 12,
            active_conscription_law: "limited_conscription".into(),
            active_economy_law: "partial_economic_mobilisation".into(),
            enemies: vec!["POL".into(), "FRA".into()],
            neighbors: vec![
                NeighborThreat {
                    tag: "POL".into(),
                    ideology: "neutrality".into(),
                    relative_strength: 2.1,
                    at_war: true,
                    has_wargoal: false,
                    is_ally: false,
                },
                NeighborThreat {
                    tag: "FRA".into(),
                    ideology: "democratic".into(),
                    relative_strength: 1.2,
                    at_war: true,
                    has_wargoal: false,
                    is_ally: false,
                },
                NeighborThreat {
                    tag: "BEL".into(),
                    ideology: "democratic".into(),
                    relative_strength: 4.5,
                    at_war: false,
                    has_wargoal: true,
                    is_ally: false,
                },
            ],
            resource_deficits: [
                ("oil".into(), 18.0),
                ("aluminium".into(), 4.0),
                ("rubber".into(), 16.0),
                ("tungsten".into(), 0.0),
                ("steel".into(), 24.0),
                ("chromium".into(), 2.0),
            ],
            active_production_lines: vec![
                ("fighter_equipment".into(), 3),
                ("infantry_equipment".into(), 8),
            ],
            infantry_stockpile: 3_200.0,
            active_constructions: 0,
            idle_air_wings: vec![
                (1, "fighter".into()),
                (2, "cas".into()),
                (3, "fighter".into()),
                (4, "cas".into()),
            ],
            contested_air_regions: vec![5, 12, 3],
            idle_task_forces: vec![(11, 18), (12, 7), (13, 3), (14, 15)],
            contested_sea_regions: vec![42, 18],
            armies_without_front: vec![9, 4, 7],
            armies_with_ready_plan: vec![15, 11],
        };

        // Reversed/shuffled mirror of input_a must yield identical decisions.
        let mut input_b = input_a.clone();
        input_b.enemies.reverse();
        input_b.neighbors.reverse();
        input_b.resource_deficits.reverse();
        input_b.active_production_lines.reverse();
        input_b.idle_air_wings.reverse();
        input_b.contested_air_regions.reverse();
        input_b.idle_task_forces.reverse();
        input_b.contested_sea_regions.reverse();
        input_b.armies_without_front.reverse();
        input_b.armies_with_ready_plan.reverse();

        let first = evaluate_strategic_ai(&input_a);
        assert!(!first.is_empty());
        for _ in 0..8 {
            assert_eq!(evaluate_strategic_ai(&input_a), first);
            assert_eq!(evaluate_strategic_ai(&input_b), first);
        }

        // Peace bid ranking is also invariant to candidate input ordering.
        let peace_a = vec![
            (101, 20, false, true),
            (102, 20, false, true),
            (103, 5, true, false),
            (104, 10, true, true),
        ];
        let mut peace_b = peace_a.clone();
        peace_b.reverse();
        let cost_fn = |_: u32, is_core: bool| if is_core { 25.0 } else { 40.0 };
        assert_eq!(
            rank_peace_bids(&peace_a, 120.0, cost_fn),
            rank_peace_bids(&peace_b, 120.0, cost_fn)
        );
    }

    #[test]
    fn nan_and_empty_input_safety() {
        let mut input = StrategicAiInput::default();
        input.pp = f32::NAN;
        input.world_tension = f32::INFINITY;
        input.infantry_stockpile = f32::NAN;
        input.civ_factories = 0;
        input.mil_factories = 0;
        input.available_civ = 0;
        input.resource_deficits[0].1 = f32::NAN;
        input.resource_deficits[1].1 = -5.0;
        input.neighbors = vec![NeighborThreat {
            tag: "POL".into(),
            ideology: "neutrality".into(),
            relative_strength: f32::NAN,
            ..NeighborThreat::default()
        }];

        let decisions = evaluate_strategic_ai(&input);
        assert!(decisions.is_empty());
    }
}
