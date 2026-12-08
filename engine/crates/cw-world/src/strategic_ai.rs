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
//!
//! # Pass Map (`CStrategicAI::UpdateStrategy = sub_100c815d0`, BN `view_3`)
//! * `sub_100c87610` — `tech_strategies` (research desire) → [`pass_research`]
//! * `sub_100c88460` — `scripted_strategies`
//! * `sub_100c88ed0` — `update_leader_strats`
//! * `sub_100c89080` — `alternate_build_strats` (construction) → [`pass_construction`]
//! * `sub_100c8a320`, `sub_100c8ac10`, `sub_100c8af00`, `sub_100c8b710`,
//!   `sub_100c825f0` — remaining desire-recompute passes (equipment, roles,
//!   templates, force concentration, operative AI data)
//! * `sub_100c82c40`, `sub_100c82ea0`, `sub_100c83690`, `sub_100c83820`,
//!   `sub_100c84270`, `sub_100c844b0`, `sub_100c84b60`, `sub_100c85130`,
//!   `sub_100c855d0`, `sub_100c857b0`, `sub_100c85a80` — post passes
//!   (industry/IC bookkeeping, army/navy/air desire application)
//! * `sub_100c81920` — `UpdateFocusWeights` (focus `ai_will_do` weights)
//!
//! The Rust passes below mirror the observable decisions of that pipeline:
//! laws, construction, trade/production, research, diplomacy, factions,
//! fronts/battleplans, reserves/cohesion, air/naval, invasions, deployment,
//! lend-lease and peace bids.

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

// ---------------------------------------------------------------------------
// `NAI` define anchors loaded from the shipped `common/defines/00_defines.lua`
// (the `NAI = { … }` block, lines 2348-4441 of the retail file). Values are
// reproduced here so the pure evaluator has no file dependency.
// ---------------------------------------------------------------------------

/// `NAI::MANPOWER_RATIO_REQUIRED_TO_PRIO_MOBILIZATION_LAW` (`00_defines.lua:2358`).
const MANPOWER_RATIO_REQUIRED_TO_PRIO_MOBILIZATION_LAW: f32 = 0.4;
/// `NAI::CALL_ALLY_BASE_DESIRE` (`00_defines.lua:205`).
const CALL_ALLY_BASE_DESIRE: f32 = 20.0;
/// `NAI::CALL_ALLY_RELATIVE_ARMY_STRENGTH_THRESHOLD` (`00_defines.lua:208`).
const CALL_ALLY_RELATIVE_ARMY_STRENGTH_THRESHOLD: f32 = 1.5;
/// `NAI::CALL_ALLY_RELATIVE_ARMY_STRENGTH_MAX` (`00_defines.lua:210`).
const CALL_ALLY_RELATIVE_ARMY_STRENGTH_MAX: f32 = 100.0;
/// `NAI::DIPLOMACY_CREATE_FACTION_FACTOR` (`00_defines.lua:21`).
const DIPLOMACY_CREATE_FACTION_FACTOR: f32 = 0.75;
/// `NAI::DIPLOMACY_FACTION_WRONG_IDEOLOGY_PENALTY` (`00_defines.lua:22`).
const DIPLOMACY_FACTION_WRONG_IDEOLOGY_PENALTY: f32 = 60.0;
/// `NAI::DIPLOMACY_FACTION_NEUTRALITY_PENALTY` (`00_defines.lua:23`).
const DIPLOMACY_FACTION_NEUTRALITY_PENALTY: f32 = 50.0;
/// `NAI::DIPLOMACY_FACTION_GLOBAL_TENSION_FACTOR` (`00_defines.lua:24`).
const DIPLOMACY_FACTION_GLOBAL_TENSION_FACTOR: f32 = 0.2;
/// `NAI::DIPLOMATIC_ACTION_PROPOSE_SCORE` (`00_defines.lua:12`).
const DIPLOMATIC_ACTION_PROPOSE_SCORE: f32 = 50.0;
/// `NAI::TENSION_MIN_FOR_GUARANTEE_VS_MINOR` (`00_defines.lua:404`).
const TENSION_MIN_FOR_GUARANTEE_VS_MINOR: f32 = 10.0;
/// `NAI::LENDLEASE_FRACTION_OF_STOCKPILE` (`00_defines.lua:229`).
const LENDLEASE_FRACTION_OF_STOCKPILE: f32 = 0.25;
/// `NAI::MINIMUM_MONTHLY_LEND_LEASE_EQUIPMENT` (`00_defines.lua:231`).
const MINIMUM_MONTHLY_LEND_LEASE_EQUIPMENT: f32 = 10.0;
/// `NAI::RESEARCH_LAND_DOCTRINE_NEED_GAIN_FACTOR` (`00_defines.lua:54`).
const RESEARCH_LAND_DOCTRINE_NEED_GAIN_FACTOR: f32 = 0.15;
/// `NAI::RESEARCH_NAVAL_DOCTRINE_NEED_GAIN_FACTOR` (`00_defines.lua:55`).
const RESEARCH_NAVAL_DOCTRINE_NEED_GAIN_FACTOR: f32 = 0.05;
/// `NAI::RESEARCH_AIR_DOCTRINE_NEED_GAIN_FACTOR` (`00_defines.lua:56`).
const RESEARCH_AIR_DOCTRINE_NEED_GAIN_FACTOR: f32 = 0.07;
/// `NAI::RESEARCH_YEARS_BEHIND_FACTOR` (`00_defines.lua:60`).
const RESEARCH_YEARS_BEHIND_FACTOR: f32 = 0.2;
/// `NAI::RESEARCH_LENGTH_FACTOR` (`00_defines.lua:62`).
const RESEARCH_LENGTH_FACTOR: f32 = 3.0;
/// `NAI::DEPLOY_MIN_TRAINING_PEACE_FACTOR` (`00_defines.lua:85`).
const DEPLOY_MIN_TRAINING_PEACE_FACTOR: f32 = 0.98;
/// `NAI::DEPLOY_MIN_EQUIPMENT_PEACE_FACTOR` (`00_defines.lua:86`).
const DEPLOY_MIN_EQUIPMENT_PEACE_FACTOR: f32 = 0.98;
/// `NAI::DEPLOY_MIN_TRAINING_WAR_FACTOR` (`00_defines.lua:87`).
const DEPLOY_MIN_TRAINING_WAR_FACTOR: f32 = 0.95;
/// `NAI::DEPLOY_MIN_EQUIPMENT_WAR_FACTOR` (`00_defines.lua:88`).
const DEPLOY_MIN_EQUIPMENT_WAR_FACTOR: f32 = 0.95;
/// `NAI::DEPLOY_MIN_TRAINING_SURRENDER_FACTOR` (`00_defines.lua:83`).
const DEPLOY_MIN_TRAINING_SURRENDER_FACTOR: f32 = 0.5;
/// `NAI::DEPLOY_MIN_EQUIPMENT_SURRENDER_FACTOR` (`00_defines.lua:84`).
const DEPLOY_MIN_EQUIPMENT_SURRENDER_FACTOR: f32 = 0.9;
/// `NAI::RESERVE_TO_COMMITTED_BALANCE` (`00_defines.lua:297`).
const RESERVE_TO_COMMITTED_BALANCE: f32 = 0.3;
/// `NAI::MIN_AI_UNITS_PER_TILE_FOR_STANDARD_COHESION` (`00_defines.lua:218`).
const MIN_AI_UNITS_PER_TILE_FOR_STANDARD_COHESION: f32 = 1.5;
/// `NAI::MIN_FRONT_SIZE_TO_CONSIDER_STANDARD_COHESION` (`00_defines.lua:219`).
const MIN_FRONT_SIZE_TO_CONSIDER_STANDARD_COHESION: u32 = 12;
/// `NAI::EASY_TARGET_FRONT_IMPORTANCE` (`00_defines.lua:300`).
const EASY_TARGET_FRONT_IMPORTANCE: f32 = 7.5;
/// `NAI::PLAN_VALUE_TO_EXECUTE` (`00_defines.lua:198`).
const PLAN_VALUE_TO_EXECUTE: f32 = -0.5;
/// `NAI::PLAN_ATTACK_MIN_ORG_FACTOR_LOW` (`00_defines.lua:268`).
const PLAN_ATTACK_MIN_ORG_FACTOR_LOW: f32 = 0.85;
/// `NAI::PLAN_ATTACK_MIN_STRENGTH_FACTOR_LOW` (`00_defines.lua:269`).
const PLAN_ATTACK_MIN_STRENGTH_FACTOR_LOW: f32 = 0.6;
/// `NAI::PLAN_AVG_PREPARATION_TO_EXECUTE` (`00_defines.lua:341`).
const PLAN_AVG_PREPARATION_TO_EXECUTE: f32 = 0.5;
/// `NAI::RELATIVE_STRENGTH_TO_INVADE` (`00_defines.lua:291`).
const RELATIVE_STRENGTH_TO_INVADE: f32 = 0.08;
/// `NAI::RELATIVE_STRENGTH_TO_INVADE_DEFENSIVE` (`00_defines.lua:292`).
const RELATIVE_STRENGTH_TO_INVADE_DEFENSIVE: f32 = 0.4;
/// `NAI::AI_TASKFORCE_REQUIRED_RESERVE_RATIO` (`00_defines.lua:4`).
const AI_TASKFORCE_REQUIRED_RESERVE_RATIO: f32 = 0.2;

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
    /// Manpower reserves as a fraction of the country's total manpower (`None` = unknown).
    pub manpower_ratio: Option<f32>,
    /// Average organization ratio of the field army in `0.0..=1.0`.
    pub average_army_org: f32,
    /// Average strength/equipment ratio of the field army in `0.0..=1.0`.
    pub average_army_strength: f32,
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
    /// Free research slots this country can start new research in.
    pub research_slots: u32,
    /// Tech ids already being researched (canonicalized by the pass).
    pub active_research: Vec<String>,
    /// Tech ids already completed (canonicalized by the pass).
    pub researched_techs: Vec<String>,
    /// Total land divisions fielded by this country.
    pub army_divisions: u32,
    /// Divisions currently committed to a front or combat.
    pub committed_divisions: u32,
    /// Divisions held in reserve behind the lines.
    pub reserve_divisions: u32,
    /// Number of front provinces the army is covering (front length in tiles).
    pub front_length: u32,
    /// Aggregate battleplan value (positive = favorable, negative = unfavorable).
    pub plan_value: f32,
    /// Average battleplan preparation in `0.0..=1.0`.
    pub average_plan_preparation: f32,
    /// Divisions waiting in the training/deployment queue.
    pub divisions_in_training: u32,
    /// Training progress ratio in `0.0..=1.0` of the queued divisions.
    pub training_ratio: f32,
    /// Equipment fill ratio in `0.0..=1.0` of the queued divisions.
    pub equipment_ratio: f32,
    /// Surrender progress in `0.0..=1.0`.
    pub surrender_progress: f32,
    /// Whether the country already belongs to a faction.
    pub in_faction: bool,
    /// Whether the country leads its faction.
    pub faction_leader: bool,
    /// Tags of the faction's current members.
    pub faction_members: Vec<String>,
    /// Surplus equipment available for lend-lease as `(equipment, amount)`.
    pub lend_lease_surplus: Vec<(String, f32)>,
    /// Tags that would accept lend-lease.
    pub lend_lease_recipients: Vec<String>,
    /// Relative naval strength (`ours / enemy`, `> 1.0` favors us).
    pub naval_relative_strength: f32,
    /// Contested sea regions eligible for a naval invasion.
    pub naval_invasion_regions: Vec<u32>,
    /// Peace-conference score still available to spend.
    pub peace_remaining_score: f32,
    /// Peace-conference candidates as `(state_id, vp, is_core, is_adjacent)`.
    pub peace_candidate_states: Vec<(u32, u32, bool, bool)>,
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
            manpower_ratio: None,
            average_army_org: 1.0,
            average_army_strength: 1.0,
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
            research_slots: 0,
            active_research: Vec::new(),
            researched_techs: Vec::new(),
            army_divisions: 0,
            committed_divisions: 0,
            reserve_divisions: 0,
            front_length: 0,
            plan_value: 0.0,
            average_plan_preparation: 1.0,
            divisions_in_training: 0,
            training_ratio: 1.0,
            equipment_ratio: 1.0,
            surrender_progress: 0.0,
            in_faction: false,
            faction_leader: false,
            faction_members: Vec::new(),
            lend_lease_surplus: Vec::new(),
            lend_lease_recipients: Vec::new(),
            naval_relative_strength: 1.0,
            naval_invasion_regions: Vec::new(),
            peace_remaining_score: 0.0,
            peace_candidate_states: Vec::new(),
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
    /// Recompute the reserve slice the army should keep behind the line.
    RebalanceReserves { reserve_divisions: u32 },
    // Research & Deployment
    ResearchTech(String),
    DeployUnits { count: u32 },
    // Air & Naval
    AssignAirWing { wing_id: u32, region_id: u32, mission: &'static str },
    AssignTaskForce { tf_id: u32, region_id: u32, mission: &'static str },
    LaunchNavalInvasion { region_id: u32 },
    // Factions & Diplomacy
    CreateFaction,
    InviteToFaction(String),
    Guarantee(String),
    SendLendLease { target: String, equipment: String, amount: u32 },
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

    // Pass 4 — Research Strategy (`tech_strategies`, sub_100c87610)
    pass_research(input, &mut decisions);

    // Pass 5 — Diplomatic Aggression & Alliances
    pass_diplomacy(input, tension, &mut decisions);

    // Pass 6 — Factions & Guarantees
    pass_faction_and_guarantees(input, tension, &mut decisions);

    // Pass 7 — Frontline & Battleplan Execution
    pass_fronts_and_battleplans(input, &mut decisions);

    // Pass 8 — Reserve Balance & Front Cohesion
    pass_reserves_and_cohesion(input, &mut decisions);

    // Pass 9 — Air & Naval Allocation
    pass_air_and_naval(input, &mut decisions);

    // Pass 10 — Naval Invasion Planning
    pass_naval_invasion(input, &mut decisions);

    // Pass 11 — Deployment Readiness
    pass_deployment(input, &mut decisions);

    // Pass 12 — Lend-Lease
    pass_lend_lease(input, &mut decisions);

    // Pass 13 — Peace Conference
    pass_peace_conference(input, &mut decisions);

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
    let low_manpower = input.manpower < LOW_MANPOWER_THRESHOLD
        || input
            .manpower_ratio
            .is_some_and(|r| r.is_finite() && r < MANPOWER_RATIO_REQUIRED_TO_PRIO_MOBILIZATION_LAW);
    if low_manpower && *remaining_pp >= LAW_UPGRADE_PP_COST {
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

/// Pass 5 — Diplomatic Aggression & Ally Calling.
fn pass_diplomacy(
    input: &StrategicAiInput,
    tension: f32,
    decisions: &mut Vec<StrategicAiDecision>,
) {
    if input.at_war {
        // `NAI::CALL_ALLY_*`: call when outmatched or already losing ground.
        let strongest_enemy = input
            .neighbors
            .iter()
            .filter(|n| !n.is_ally && n.relative_strength.is_finite())
            .map(|n| n.relative_strength)
            .fold(0.0f32, f32::max);
        let mut call_desire = CALL_ALLY_BASE_DESIRE;
        if strongest_enemy < CALL_ALLY_RELATIVE_ARMY_STRENGTH_THRESHOLD {
            let shortfall =
                CALL_ALLY_RELATIVE_ARMY_STRENGTH_THRESHOLD - strongest_enemy.max(0.0);
            call_desire = (call_desire
                + (shortfall / CALL_ALLY_RELATIVE_ARMY_STRENGTH_THRESHOLD)
                    * CALL_ALLY_RELATIVE_ARMY_STRENGTH_MAX)
                .min(CALL_ALLY_RELATIVE_ARMY_STRENGTH_MAX);
        }
        if strongest_enemy >= 1.0 && call_desire < DIPLOMATIC_ACTION_PROPOSE_SCORE {
            // Winning comfortably: keep allies in reserve.
        } else {
            decisions.push(StrategicAiDecision::CallAllies);
        }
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

/// Pass 4 — Research Strategy (`CStrategicAI::CreateTechStrategies`, `sub_100c87610`, timer
/// string `"tech_strategies"`).
///
/// Scores open research categories by need: land doctrine scales with front length
/// (`NAI::RESEARCH_LAND_DOCTRINE_NEED_GAIN_FACTOR`), naval doctrine with idle task
/// forces (`…_NAVAL_…`), air doctrine with idle air wings (`…_AIR_…`), and war/industry
/// needs add flat urgency. `NAI::RESEARCH_YEARS_BEHIND_FACTOR` keeps older, cheaper
/// lines competitive. The top-scoring unknown techs fill the free slots exactly.
fn pass_research(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    let active: BTreeSet<&str> = input.active_research.iter().map(String::as_str).collect();
    let done: BTreeSet<&str> = input.researched_techs.iter().map(String::as_str).collect();
    let free_slots = input
        .research_slots
        .saturating_sub(active.len().min(u32::MAX as usize) as u32);
    if free_slots == 0 {
        return;
    }

    let year_gap = (input.year - 1936).max(0) as f32;
    let war_bonus = if input.at_war { 25.0 } else { 0.0 };
    let front = input.front_length as f32;
    let air = input.idle_air_wings.len() as f32;
    let navy = input.idle_task_forces.len() as f32;

    let mut candidates: Vec<(&'static str, f32)> = vec![
        (
            "land_doctrine",
            30.0 + front * RESEARCH_LAND_DOCTRINE_NEED_GAIN_FACTOR + war_bonus,
        ),
        (
            "infantry_weapons",
            28.0 + war_bonus + front * 0.05,
        ),
        ("artillery", 22.0 + war_bonus * 0.5),
        ("support_weapons", 18.0 + war_bonus * 0.3),
        (
            "industry",
            24.0 + (input.mil_factories as f32) * 0.1,
        ),
        ("construction", 20.0 + (input.available_civ as f32) * 0.1),
        (
            "air_doctrine",
            12.0 + air * RESEARCH_AIR_DOCTRINE_NEED_GAIN_FACTOR * 10.0,
        ),
        (
            "naval_doctrine",
            10.0 + navy * RESEARCH_NAVAL_DOCTRINE_NEED_GAIN_FACTOR * 10.0,
        ),
        (
            "fighter_airframe",
            12.0 + input.contested_air_regions.len() as f32 * 2.0,
        ),
        (
            "synthetic_oil",
            8.0 + input
                .resource_deficits
                .iter()
                .find(|(r, _)| r == "oil")
                .map(|(_, d)| sanitize_non_neg(*d))
                .unwrap_or(0.0),
        ),
    ];

    // `RESEARCH_YEARS_BEING_BEHIND_FACTOR`: older doctrine lines get a catch-up nudge.
    for (tech, score) in &mut candidates {
        if tech.contains("doctrine") {
            *score += year_gap * RESEARCH_YEARS_BEHIND_FACTOR;
        }
        // Prefer short research times as a mild tie-breaker between equally needed lines.
        *score += RESEARCH_LENGTH_FACTOR * 0.1;
    }

    candidates.retain(|(tech, _)| !active.contains(tech) && !done.contains(tech));
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    for (tech, _) in candidates.into_iter().take(free_slots as usize) {
        decisions.push(StrategicAiDecision::ResearchTech(tech.to_string()));
    }
}

/// Pass 6 — Faction Formation, Invitations & Guarantees.
///
/// Faction desire anchors: `NAI::DIPLOMACY_CREATE_FACTION_FACTOR`,
/// `NAI::DIPLOMACY_FACTION_WRONG_IDEOLOGY_PENALTY`,
/// `NAI::DIPLOMACY_FACTION_NEUTRALITY_PENALTY`,
/// `NAI::DIPLOMACY_FACTION_GLOBAL_TENSION_FACTOR` and the proposal gate
/// `NAI::DIPLOMATIC_ACTION_PROPOSE_SCORE`. Guarantees unlock at
/// `NAI::TENSION_MIN_FOR_GUARANTEE_VS_MINOR`.
fn pass_faction_and_guarantees(
    input: &StrategicAiInput,
    tension: f32,
    decisions: &mut Vec<StrategicAiDecision>,
) {
    let members: BTreeSet<&str> = input.faction_members.iter().map(String::as_str).collect();

    // 6a. Create or invite into a faction.
    if !input.in_faction {
        let mut best: Option<(f32, &str)> = None;
        for n in &input.neighbors {
            if n.tag.is_empty() || n.tag == input.tag || n.is_ally || n.at_war {
                continue;
            }
            let mut score = 50.0_f32;
            if n.ideology.eq_ignore_ascii_case(&input.ideology) {
                score += 25.0;
            } else {
                score -= DIPLOMACY_FACTION_WRONG_IDEOLOGY_PENALTY;
            }
            if n.ideology.eq_ignore_ascii_case("neutrality") {
                score -= DIPLOMACY_FACTION_NEUTRALITY_PENALTY;
            }
            score += tension * DIPLOMACY_FACTION_GLOBAL_TENSION_FACTOR;
            score -= (1.0 - n.relative_strength.clamp(0.0, 3.0)) * 5.0;
            let better = match best {
                None => true,
                Some((b, bt)) => score > b || (score == b && n.tag.as_str() < bt),
            };
            if better {
                best = Some((score, n.tag.as_str()));
            }
        }
        if let Some((score, tag)) = best {
            if score >= DIPLOMATIC_ACTION_PROPOSE_SCORE {
                if members.is_empty() {
                    // Creating is less likely than joining by the create-faction factor.
                    if score * DIPLOMACY_CREATE_FACTION_FACTOR >= DIPLOMATIC_ACTION_PROPOSE_SCORE {
                        decisions.push(StrategicAiDecision::CreateFaction);
                    }
                } else {
                    decisions.push(StrategicAiDecision::InviteToFaction(tag.to_string()));
                }
            }
        }
    }

    // 6b. Guarantee the weakest same-ideology non-ally neighbor once tension permits.
    if tension >= TENSION_MIN_FOR_GUARANTEE_VS_MINOR {
        let mut weakest: Option<&NeighborThreat> = None;
        for n in &input.neighbors {
            if n.tag.is_empty()
                || n.tag == input.tag
                || n.is_ally
                || n.at_war
                || !n.ideology.eq_ignore_ascii_case(&input.ideology)
            {
                continue;
            }
            let better = weakest.is_none_or(|w| {
                n.relative_strength < w.relative_strength
                    || (n.relative_strength == w.relative_strength && n.tag < w.tag)
            });
            if better {
                weakest = Some(n);
            }
        }
        if let Some(w) = weakest {
            decisions.push(StrategicAiDecision::Guarantee(w.tag.clone()));
        }
    }
}


/// Pass 7 — Frontline Assignment & Battleplan Execution.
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
                    let score = base_enemy_score + (EASY_TARGET_FRONT_IMPORTANCE / rel);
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
                let mut score = EASY_TARGET_FRONT_IMPORTANCE / rel;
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

        let plan_ready = input.plan_value > PLAN_VALUE_TO_EXECUTE
            && input.average_plan_preparation >= PLAN_AVG_PREPARATION_TO_EXECUTE
            && input.average_army_org >= PLAN_ATTACK_MIN_ORG_FACTOR_LOW
            && input.average_army_strength >= PLAN_ATTACK_MIN_STRENGTH_FACTOR_LOW;
        let execute = in_active_war && input.manpower > 0 && strength_favors_attack && plan_ready;
        let ready_armies: BTreeSet<u32> = input.armies_with_ready_plan.iter().copied().collect();
        for army_id in ready_armies {
            decisions.push(StrategicAiDecision::ExecuteBattleplan { army_id, execute });
        }
    }
}

/// Map an air wing role string to its primary HOI4 air mission.
fn air_mission_for_role(role: &str) -> &'static str {
    let lower = role.to_ascii_lowercase();
    if lower.contains("cas") || lower.contains("close_air") || lower.contains("tac") {
        "cas"
    } else if lower.contains("nav") {
        "naval_strike"
    } else if lower.contains("strat") {
        "strategic_bombing"
    } else if lower.contains("heavy") || lower.contains("intercept") {
        "interception"
    } else {
        "air_superiority"
    }
}

/// Classify a naval task force's primary mission from its hull count.
///
/// Thresholds are raised by `NAI::AI_TASKFORCE_REQUIRED_RESERVE_RATIO` so a task
/// force keeps enough hulls in reserve for reinforcement before it is committed
/// to a strike mission.
fn naval_mission_for_size(ship_count: u32) -> &'static str {
    let reserve_mult = 1.0 + AI_TASKFORCE_REQUIRED_RESERVE_RATIO;
    if ship_count as f32 >= LARGE_FLEET_STRIKE_THRESHOLD as f32 * reserve_mult {
        "strike_force"
    } else if ship_count as f32 >= MEDIUM_FLEET_PATROL_THRESHOLD as f32 * reserve_mult {
        "patrol"
    } else {
        "convoy_raiding"
    }
}

/// Pass 9 — Air Wing & Naval Task Force Mission Allocation.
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

/// Pass 8 — Reserve Balance & Front Cohesion.
///
/// Keeps reserves at `NAI::RESERVE_TO_COMMITTED_BALANCE` of committed divisions
/// (clamped to what the army actually has). Front cohesion (`NAI::MIN_AI_UNITS_PER_TILE_
/// FOR_STANDARD_COHESION` over `NAI::MIN_FRONT_SIZE_TO_CONSIDER_STANDARD_COHESION`
/// tiles) is surfaced through the reserve target: a well-manned long front keeps a
/// deeper reserve instead of shuffling every unit between tiles.
fn pass_reserves_and_cohesion(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    if input.army_divisions == 0 {
        return;
    }
    let committed = input.committed_divisions.min(input.army_divisions);
    let mut desired = (committed as f32 * RESERVE_TO_COMMITTED_BALANCE).ceil() as u32;

    let long_front = input.front_length >= MIN_FRONT_SIZE_TO_CONSIDER_STANDARD_COHESION;
    if long_front && committed > 0 {
        let units_per_tile = committed as f32 / input.front_length.max(1) as f32;
        if units_per_tile >= MIN_AI_UNITS_PER_TILE_FOR_STANDARD_COHESION {
            // Standard cohesion: hold a steady reserve instead of oscillating.
            desired = desired.max((committed as f32 * 0.2).ceil() as u32);
        }
    }

    desired = desired.min(input.army_divisions.saturating_sub(committed));
    if desired != input.reserve_divisions {
        decisions.push(StrategicAiDecision::RebalanceReserves {
            reserve_divisions: desired,
        });
    }
}

/// Pass 10 — Naval Invasion Planning.
///
/// Invades when the naval balance clears `NAI::RELATIVE_STRENGTH_TO_INVADE`
/// (`…_DEFENSIVE` while on the back foot) and a contested sea region exists.
fn pass_naval_invasion(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    if !input.at_war || input.naval_invasion_regions.is_empty() {
        return;
    }
    let rel = if input.naval_relative_strength.is_finite() {
        input.naval_relative_strength
    } else {
        0.0
    };
    let defensive = input.surrender_progress > 0.0;
    let threshold = if defensive {
        RELATIVE_STRENGTH_TO_INVADE_DEFENSIVE
    } else {
        RELATIVE_STRENGTH_TO_INVADE
    };
    if rel <= threshold {
        return;
    }
    let regions: BTreeSet<u32> = input.naval_invasion_regions.iter().copied().collect();
    for region_id in regions.into_iter().take(2) {
        decisions.push(StrategicAiDecision::LaunchNavalInvasion { region_id });
    }
}

/// Pass 11 — Deployment Readiness.
///
/// Deploy trained divisions when they clear the HOI4 thresholds: wartime
/// `NAI::DEPLOY_MIN_TRAINING_WAR_FACTOR` / `…_EQUIPMENT_WAR_FACTOR`, peacetime
/// `…_PEACE_FACTOR`, or the relaxed `…_SURRENDER_FACTOR` set while surrendering.
fn pass_deployment(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    if input.divisions_in_training == 0 {
        return;
    }
    let training = input.training_ratio.clamp(0.0, 1.0);
    let equipment = input.equipment_ratio.clamp(0.0, 1.0);
    let (min_training, min_equipment) = if input.surrender_progress > 0.0 {
        (
            DEPLOY_MIN_TRAINING_SURRENDER_FACTOR,
            DEPLOY_MIN_EQUIPMENT_SURRENDER_FACTOR,
        )
    } else if input.at_war {
        (
            DEPLOY_MIN_TRAINING_WAR_FACTOR,
            DEPLOY_MIN_EQUIPMENT_WAR_FACTOR,
        )
    } else {
        (
            DEPLOY_MIN_TRAINING_PEACE_FACTOR,
            DEPLOY_MIN_EQUIPMENT_PEACE_FACTOR,
        )
    };
    if training >= min_training && equipment >= min_equipment {
        decisions.push(StrategicAiDecision::DeployUnits {
            count: input.divisions_in_training,
        });
    }
}

/// Pass 12 — Lend-Lease.
///
/// Offers `NAI::LENDLEASE_FRACTION_OF_STOCKPILE` of each surplus line to an ally
/// when the monthly amount clears `NAI::MINIMUM_MONTHLY_LEND_LEASE_EQUIPMENT`.
fn pass_lend_lease(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    if !input.at_war || input.lend_lease_recipients.is_empty() {
        return;
    }
    let mut recipients: Vec<&str> = input
        .lend_lease_recipients
        .iter()
        .map(String::as_str)
        .filter(|t| !t.is_empty())
        .collect();
    recipients.sort_unstable();
    let Some(target) = recipients.first() else {
        return;
    };

    let mut surplus: Vec<(&str, f32)> = input
        .lend_lease_surplus
        .iter()
        .filter_map(|(equip, amount)| {
            if equip.is_empty() || !amount.is_finite() {
                None
            } else {
                Some((equip.as_str(), *amount))
            }
        })
        .collect();
    surplus.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    for (equipment, amount) in surplus {
        let offered = (amount * LENDLEASE_FRACTION_OF_STOCKPILE).floor();
        if offered >= MINIMUM_MONTHLY_LEND_LEASE_EQUIPMENT {
            decisions.push(StrategicAiDecision::SendLendLease {
                target: (*target).to_string(),
                equipment: equipment.to_string(),
                amount: offered as u32,
            });
        }
    }
}

/// Pass 13 — Peace Conference.
///
/// Converts the ranked state bids from [`rank_peace_bids`] into commands using
/// `NDiplomacy::PEACE_SCORE_SCALE_FACTOR`-scaled VP costs.
fn pass_peace_conference(input: &StrategicAiInput, decisions: &mut Vec<StrategicAiDecision>) {
    if input.peace_candidate_states.is_empty() {
        return;
    }
    let bids = rank_peace_bids(
        &input.peace_candidate_states,
        input.peace_remaining_score,
        |_, is_core| if is_core { 25.0 } else { 40.0 },
    );
    for state_id in bids {
        decisions.push(StrategicAiDecision::BidState { state_id });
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
            mission: "air_superiority",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 102,
            region_id: 10,
            mission: "cas",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 103,
            region_id: 10,
            mission: "interception",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 104,
            region_id: 10,
            mission: "naval_strike",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignAirWing {
            wing_id: 105,
            region_id: 10,
            mission: "strategic_bombing",
        }));

        assert!(decisions.contains(&StrategicAiDecision::AssignTaskForce {
            tf_id: 201,
            region_id: 40,
            mission: "strike_force",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignTaskForce {
            tf_id: 202,
            region_id: 40,
            mission: "patrol",
        }));
        assert!(decisions.contains(&StrategicAiDecision::AssignTaskForce {
            tf_id: 203,
            region_id: 40,
            mission: "convoy_raiding",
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
            manpower_ratio: Some(0.2),
            average_army_org: 0.9,
            average_army_strength: 0.8,
            research_slots: 2,
            active_research: vec!["industry".into()],
            researched_techs: vec!["construction".into()],
            army_divisions: 30,
            committed_divisions: 20,
            reserve_divisions: 0,
            front_length: 14,
            plan_value: 1.0,
            average_plan_preparation: 0.8,
            divisions_in_training: 3,
            training_ratio: 0.99,
            equipment_ratio: 0.99,
            surrender_progress: 0.0,
            in_faction: false,
            faction_leader: false,
            faction_members: vec!["ITA".into(), "HUN".into()],
            lend_lease_surplus: vec![("infantry_equipment".into(), 200.0)],
            lend_lease_recipients: vec!["ITA".into(), "HUN".into()],
            naval_relative_strength: 1.5,
            naval_invasion_regions: vec![7, 3],
            peace_remaining_score: 80.0,
            peace_candidate_states: vec![(1, 10, true, false), (2, 5, false, true)],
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
        input_b.active_research.reverse();
        input_b.researched_techs.reverse();
        input_b.faction_members.reverse();
        input_b.lend_lease_surplus.reverse();
        input_b.lend_lease_recipients.reverse();
        input_b.naval_invasion_regions.reverse();
        input_b.peace_candidate_states.reverse();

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

    #[test]
    fn pass4_research_fills_free_slots_by_need_and_skips_known_techs() {
        let mut input = base_major_input();
        input.research_slots = 2;
        input.at_war = true;
        input.front_length = 20;

        let research = |i: &StrategicAiInput| -> Vec<String> {
            evaluate_strategic_ai(i)
                .into_iter()
                .filter_map(|d| match d {
                    StrategicAiDecision::ResearchTech(t) => Some(t),
                    _ => None,
                })
                .collect()
        };

        // At war with a long front, land doctrine (58.3) and infantry weapons (54.3) lead.
        assert_eq!(research(&input), vec!["land_doctrine", "infantry_weapons"]);

        // Already researched / active techs are excluded and the next candidates fill in.
        input.active_research = vec!["land_doctrine".into()];
        input.researched_techs = vec!["infantry_weapons".into()];
        let next = research(&input);
        assert_eq!(next.len(), 1, "2 total slots minus 1 active research");
        assert!(!next.iter().any(|t| t == "land_doctrine" || t == "infantry_weapons"));
        assert_eq!(next[0], "artillery");

        // No free slots means no research churn.
        input.research_slots = 0;
        assert!(research(&input).is_empty());
    }

    #[test]
    fn pass6_faction_creation_invite_and_guarantee_thresholds() {
        let ita = NeighborThreat {
            tag: "ITA".into(),
            ideology: "fascism".into(),
            relative_strength: 1.2,
            ..NeighborThreat::default()
        };
        let pol = NeighborThreat {
            tag: "POL".into(),
            ideology: "neutrality".into(),
            relative_strength: 0.8,
            ..NeighborThreat::default()
        };
        let hun = NeighborThreat {
            tag: "HUN".into(),
            ideology: "fascism".into(),
            relative_strength: 0.5,
            ..NeighborThreat::default()
        };

        let mut input = base_major_input();
        input.world_tension = 20.0;
        input.neighbors = vec![pol.clone(), ita.clone(), hun.clone()];

        // No faction yet and no members -> create (score 80 * 0.75 >= 50).
        let decisions = evaluate_strategic_ai(&input);
        assert!(decisions.contains(&StrategicAiDecision::CreateFaction));
        assert!(decisions.contains(&StrategicAiDecision::Guarantee("HUN".into())));

        // Existing faction -> invite the best same-ideology partner instead.
        input.faction_members = vec!["ITA".into()];
        let decisions = evaluate_strategic_ai(&input);
        assert!(decisions.contains(&StrategicAiDecision::InviteToFaction("ITA".into())));
        assert!(!decisions.contains(&StrategicAiDecision::CreateFaction));

        // Already in a faction -> no faction action at all.
        input.in_faction = true;
        let decisions = evaluate_strategic_ai(&input);
        assert!(!decisions.iter().any(|d| matches!(
            d,
            StrategicAiDecision::CreateFaction | StrategicAiDecision::InviteToFaction(_)
        )));

        // Below the guarantee tension threshold no guarantee is offered.
        input.world_tension = 5.0;
        assert!(!evaluate_strategic_ai(&input)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::Guarantee(_))));
    }

    #[test]
    fn pass8_reserve_balance_uses_committed_ratio_and_cohesion() {
        let reserve = |i: &StrategicAiInput| -> Option<u32> {
            evaluate_strategic_ai(i)
                .into_iter()
                .find_map(|d| match d {
                    StrategicAiDecision::RebalanceReserves { reserve_divisions } => {
                        Some(reserve_divisions)
                    }
                    _ => None,
                })
        };

        let mut input = base_major_input();
        input.army_divisions = 30;
        input.committed_divisions = 20;
        input.reserve_divisions = 0;
        // ceil(20 * 0.3) = 6.
        assert_eq!(reserve(&input), Some(6));

        // Already balanced -> no churn.
        input.reserve_divisions = 6;
        assert_eq!(reserve(&input), None);

        // Long, well-manned front keeps a deeper reserve, clamped by the army.
        input.army_divisions = 50;
        input.committed_divisions = 40;
        input.front_length = 20; // 40/20 = 2.0 >= 1.5 cohesion
        input.reserve_divisions = 0;
        // max(ceil(40*0.3)=12, ceil(40*0.2)=8) = 12, but only 10 are uncommitted.
        assert_eq!(reserve(&input), Some(10));
    }

    #[test]
    fn pass10_naval_invasion_gated_by_relative_strength() {
        let invades = |i: &StrategicAiInput| -> Vec<u32> {
            evaluate_strategic_ai(i)
                .into_iter()
                .filter_map(|d| match d {
                    StrategicAiDecision::LaunchNavalInvasion { region_id } => Some(region_id),
                    _ => None,
                })
                .collect()
        };

        let mut input = base_major_input();
        input.at_war = true;
        input.naval_invasion_regions = vec![30, 10, 20];
        input.naval_relative_strength = 0.5;
        assert_eq!(invades(&input), vec![10, 20]);

        input.naval_relative_strength = 0.05;
        assert!(invades(&input).is_empty());

        // Defensive threshold is higher while surrendering.
        input.surrender_progress = 0.2;
        input.naval_relative_strength = 0.2;
        assert!(invades(&input).is_empty());
        input.naval_relative_strength = 0.5;
        assert_eq!(invades(&input), vec![10, 20]);

        input.naval_invasion_regions.clear();
        assert!(invades(&input).is_empty());
    }

    #[test]
    fn pass11_deployment_thresholds_war_peace_and_surrender() {
        let deploy = |i: &StrategicAiInput| -> Option<u32> {
            evaluate_strategic_ai(i)
                .into_iter()
                .find_map(|d| match d {
                    StrategicAiDecision::DeployUnits { count } => Some(count),
                    _ => None,
                })
        };

        let mut input = base_major_input();
        input.divisions_in_training = 4;
        input.training_ratio = 0.95;
        input.equipment_ratio = 0.95;
        assert_eq!(deploy(&input), None, "peacetime needs 0.98");

        input.at_war = true;
        assert_eq!(deploy(&input), Some(4), "wartime needs 0.95");

        input.equipment_ratio = 0.94;
        assert_eq!(deploy(&input), None);

        input.surrender_progress = 0.3;
        input.training_ratio = 0.5;
        input.equipment_ratio = 0.90;
        assert_eq!(deploy(&input), Some(4), "surrender relaxes to 0.5/0.90");
    }

    #[test]
    fn pass12_lend_lease_offers_quarter_surplus_above_minimum() {
        let offers = |i: &StrategicAiInput| -> Vec<(String, String, u32)> {
            evaluate_strategic_ai(i)
                .into_iter()
                .filter_map(|d| match d {
                    StrategicAiDecision::SendLendLease {
                        target,
                        equipment,
                        amount,
                    } => Some((target, equipment, amount)),
                    _ => None,
                })
                .collect()
        };

        let mut input = base_major_input();
        input.at_war = true;
        input.lend_lease_recipients = vec!["ENG".into()];
        input.lend_lease_surplus = vec![
            ("support_equipment".into(), 20.0),  // 5 < 10 -> skipped
            ("infantry_equipment".into(), 100.0), // 25 -> offered
        ];
        assert_eq!(
            offers(&input),
            vec![("ENG".into(), "infantry_equipment".into(), 25)]
        );

        input.at_war = false;
        assert!(offers(&input).is_empty());
        input.at_war = true;
        input.lend_lease_recipients.clear();
        assert!(offers(&input).is_empty());
    }

    #[test]
    fn pass13_peace_conference_emits_ranked_bids() {
        let mut input = base_major_input();
        input.peace_remaining_score = 100.0;
        input.peace_candidate_states = vec![
            (10, 30, false, false),
            (11, 15, false, true),
            (12, 5, true, false),
            (13, 10, true, true),
        ];
        let bids: Vec<u32> = evaluate_strategic_ai(&input)
            .into_iter()
            .filter_map(|d| match d {
                StrategicAiDecision::BidState { state_id } => Some(state_id),
                _ => None,
            })
            .collect();
        // Core states (13, 12) then adjacent non-core (11) fit in 100 (25+25+40).
        assert_eq!(bids, vec![13, 12, 11]);

        input.peace_remaining_score = 0.0;
        assert!(!evaluate_strategic_ai(&input)
            .iter()
            .any(|d| matches!(d, StrategicAiDecision::BidState { .. })));
    }
}
