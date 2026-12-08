//! S7-lite effect executor: evaluates a country's history script to
//! the concrete 1936 start state (`CountryState`).
//!
//! Scope (per the measured top-level surface across all 350 shipped
//! country files): politics, popularities, research slots, convoys,
//! stability, war support, PP/CP, fuel, ideas, technologies,
//! doctrines, country flags — plus the conditional layer that gates
//! them: `if = { limit = {…} … else = {…} }` with `has_dlc` and
//! `NOT` triggers (1,622 `has_dlc` uses; uppercase `IF`/`ELSE`
//! variants occur — the engine's token lookup is case-insensitive,
//! session-4 evidence). Everything the executor does not model is
//! recorded in `skipped_effects` — an honesty ledger, never silently
//! dropped.
//!
//! DLC configuration is explicit (`ExecConfig::dlcs`); the default
//! "no DLC" evaluation is the deterministic base-game start state.
//! Date-keyed blocks are NOT executed here (timed events are the
//! date-tick executor's job — already inventoried in
//! `Country::dated_events`).

use crate::{GameDate, Val};
use cw_parser::model::Doc;
use std::collections::{BTreeMap, BTreeSet};

/// The while-loop iteration cap — engine define
/// `NBase.MAX_EFFECT_ITERATION = 1000` ("maximum allowed iteration
/// for loop effects", 00_defines.lua:25), read into `data_103423c98`
/// and enforced by CWhileEffect::Execute (0x100ffa070,
/// effectimplementation.cpp:0x41eb, "non terminated loop").
pub const MAX_EFFECT_ITERATION: i64 = 1000;

/// Canonical variable-store key: variable names are LOWERCASED by
/// the engine (empirical: history writes
/// `DEN_original_core_states_array` / `SOV_gosproyektstroy_decision_cost`,
/// real saves store `den_original_core_states_array` /
/// `sov_gosproyektstroy_decision_cost` — names resolve through the
/// case-insensitive token table, session-4 evidence).
pub fn vkey(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// The evaluation environment.
#[derive(Clone)]
pub struct ExecConfig {
    /// DLC names treated as owned (exact `has_dlc = "…"` strings).
    /// Empty = base game.
    pub dlcs: BTreeSet<String>,
    /// The engine's effect-keyword surface (extracted registry) —
    /// used to tell unmodeled *effects* apart from scope blocks
    /// (state/tag/character keys) in the honesty ledger.
    pub effects: cw_script::Registry,
    /// The bookmark start date (`has_start_date < 1939.1.1`
    /// triggers; default = the 1936.1.1 bookmark). FIXED for a
    /// campaign: a 1936 game that ticks to 1939 still evaluates
    /// `has_start_date` against 1936 (the tick executor keeps this
    /// while the clock advances; the 1939 fast-forward models the
    /// 1939 *bookmark*, where it IS 1939 — differential-found,
    /// session 31).
    pub start_date: GameDate,
    /// Date-keyed blocks fire up to this date (None = start_date —
    /// the engine's bookmark setup). `HistoryRunner::tick_to`
    /// advances it day by day instead.
    pub eval_until: Option<GameDate>,
    /// Historical focus game rule (`is_historical_focus_on`;
    /// default true).
    pub historical_focus: bool,
    /// The focus database (common/national_focus) — enables
    /// `complete_national_focus` / `unlock_national_focus`
    /// resolution. Absent = focus effects land in the honesty
    /// ledger unresolved.
    pub focus_db: Option<crate::focus::FocusDb>,
    /// The event database (events/) — enables `country_event` /
    /// `news_event` resolution in history files.
    pub event_db: Option<crate::events::EventDb>,
    /// The CURRENT game date (the tick runtime threads it per day;
    /// None = the setup pass → `start_date` semantics for the
    /// `date` comparison trigger).
    pub current_date: Option<GameDate>,
    /// The world's country-tag registry snapshot (the runner
    /// threads it) — enables `country_exists = <tag>` in the
    /// state-local evaluator.
    pub known_tags: std::collections::BTreeSet<String>,
    /// The per-day cross-country state snapshot (the tick runtime
    /// refreshes it once per day) — enables TAG-SCOPE blocks
    /// (`GER = { has_war_with = … }`) in reward/event gate
    /// evaluation against the PEER's state (read-only core; Arc —
    /// the runner and the runtime share one snapshot).
    pub peers: Option<std::sync::Arc<BTreeMap<String, CountryState>>>,
    /// The idea-trait index (trait → idea names, from
    /// common/ideas) — `has_idea_with_trait`.
    pub idea_trait_index: BTreeMap<String, BTreeSet<String>>,
    /// The per-state facts snapshot (buildings + cores; refreshed
    /// per tick day) — the state-scope trigger family
    /// (`any_owned_state = { air_base > 3 }`).
    pub state_facts: Option<std::sync::Arc<StateFacts>>,
}

impl Default for ExecConfig {
    fn default() -> ExecConfig {
        ExecConfig {
            dlcs: BTreeSet::new(),
            effects: cw_script::Registry::load(),
            start_date: GameDate { y: 1936, m: 1, d: 1 },
            eval_until: None,
            historical_focus: true,
            focus_db: None,
            event_db: None,
            current_date: None,
            known_tags: std::collections::BTreeSet::new(),
            peers: None,
            idea_trait_index: BTreeMap::new(),
            state_facts: None,
        }
    }
}

/// `set_politics` state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoliticsState {
    pub ruling_party: String,
    pub last_election: Option<String>,
    pub election_frequency: Option<i64>,
    pub elections_allowed: Option<bool>,
}

/// A party popularity map from `set_popularities`.
pub type Popularities = BTreeMap<String, f64>;

/// The executed 1936 start state of one country.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CountryState {
    pub politics: Option<PoliticsState>,
    pub popularities: Popularities,
    pub research_slots: Option<i64>,
    pub convoys: Option<i64>,
    pub stability: Option<f64>,
    pub war_support: Option<f64>,
    /// `add_political_power` / `add_command_power` accumulations.
    pub political_power: f64,
    pub command_power: f64,
    pub fuel_ratio: Option<f64>,
    /// `add_ideas` (order preserved, duplicates kept).
    pub ideas: Vec<String>,
    /// `set_technology` merged (tech → level, last write wins).
    pub technologies: BTreeMap<String, i64>,
    /// `set_grand_doctrine` / `set_sub_doctrine` values in order.
    pub doctrines: Vec<String>,
    /// `set_country_flag` values.
    pub country_flags: BTreeSet<String>,
    /// Effects present but not executed (keyword → count). Honesty
    /// ledger: the unexecuted part of the surface.
    pub skipped_effects: BTreeMap<String, usize>,
    /// `if` blocks skipped because their limit contained an
    /// unmodeled trigger — with the trigger keyword that caused it.
    pub skipped_triggers: BTreeMap<String, usize>,
    /// Scope blocks at the country root that are NOT country effects:
    /// * state-id keys (`323 = {…}` — state-scoped effects,
    ///   e.g. per-state resistance/dynamic modifiers)
    /// * country-tag keys (`ITA = {…}` — country-scope blocks)
    /// * character keys (`SOV_lev_trotsky = {…}` — character-scope
    ///   effects, e.g. character flags)
    /// Bucketed per kind (count of blocks), never executed here.
    pub scope_blocks: BTreeMap<String, usize>,
    /// The recruited 1936 character roster (`recruit_character =
    /// <id>`, order preserved) — ids into the character catalog.
    pub roster: Vec<String>,
    /// `give_guarantee` targets (drives `has_guaranteed` triggers —
    /// order-faithful within the country's own history).
    pub guarantees: std::collections::BTreeSet<String>,
    /// The scoped-variable store (`set_variable = { var = X value =
    /// N }` — engine: CSetVariableEffect etc., resolver
    /// sub_1009300c0 scopedvariable.cpp; storage empirically
    /// confirmed: saves carry variables as name-keyed F32 members
    /// inside the country block, e.g. USA `senators_total`).
    pub variables: std::collections::BTreeMap<String, f64>,
    /// Named event targets (`save_event_target_as = NAME` /
    /// `save_global_event_target_as`): lowercase name → country tag.
    /// Scope links (`event_target:NAME = { … }`) resolve through this
    /// map. Runtime-only (not part of the save writer's sandbox
    /// subset).
    pub event_targets: std::collections::BTreeMap<String, String>,
    /// `set_temp_variable`/`add_to_temp_variable` — event-local
    /// temporaries (engine prefix `temp_var:`).
    pub temp_variables: std::collections::BTreeMap<String, f64>,
    /// `create_country_leader = { name = … ideology = … }` inline
    /// leaders (81 uses in shipped histories) — defined directly,
    /// see [`CreatedLeader`].
    pub created_leaders: Vec<CreatedLeader>,
    /// `complete_national_focus = <id>` in timed history — the
    /// 1939 fast-forward completes focuses without cost/prereq
    /// (engine: the focus's completion is registered; its
    /// completion_reward is NOT auto-fired by the history load).
    pub completed_focuses: Vec<String>,
    /// The currently selected national focus (save member
    /// `focus.current`; set by `select_focus` in the tick executor
    /// or `unlock_national_focus`-adjacent effects).
    pub focus: Option<String>,
    /// Accumulated focus points on [`CountryState::focus`] (save
    /// member `focus.progress`; +1/day at base speed — the tick
    /// executor's focus model).
    pub focus_progress: f64,
    /// Research in progress (save member `technology.slots`: tech →
    /// slot state, empirical schema: points_factor / used_saved_points).
    pub research_slots_in_progress: BTreeMap<String, ResearchSlot>,
    /// The empty-slot research bank (+1.0/day while a slot is empty,
    /// cap BASE_RESEARCH_POINTS_SAVED — per-slot in the engine; one
    /// representative pool in this model, ledgered).
    pub research_bank: f64,
    /// Military production lines (the save's `production.
    /// military_lines` subset the runtime drives).
    pub production_lines: Vec<crate::runtime::ProductionLine>,
    /// Invested research points per COMPLETED tech (the save's
    /// `research_points` field — the serializer law: 110×cost for
    /// researched techs, 0 for granted ones; 100% empirical
    /// differential, tests/research.rs).
    pub research_points: BTreeMap<String, f64>,
    // ---- session-48 relation/leader fields (the peer-evaluation
    // batch; populated by the runner's post-setup fixup) ----
    /// This country's overlord (puppet/set_autonomy — the reverse
    /// index of the overlord's `subjects`; `is_subject`/`is_subject_of`).
    pub overlord: Option<String>,
    /// Countries that declared war ON this country (the reverse
    /// index of the declarers' `wars_with`; `has_defensive_war`).
    pub defensive_wars: BTreeSet<String>,
    /// The union of the country leaders' traits (created_leaders +
    /// the roster's country_leader characters; the container form
    /// of `has_country_leader = { trait = … }`).
    pub leader_traits: BTreeSet<String>,
    /// `add_state_claim = { state = N }` records.
    pub state_claims: BTreeSet<i64>,
    /// `add_doctrine_cost_reduction = N` accumulator.
    pub doctrine_cost_reduction: f64,
    /// `add_breakthrough_progress = N` accumulator.
    pub breakthrough: f64,
    /// `add_timed_idea = { idea = X days = N }` — (idea, days
    /// remaining); the runtime expires them daily.
    pub timed_ideas: Vec<(String, i64)>,
    /// `set_major` (the save's `major` member; is_major).
    pub major: Option<bool>,
    /// The ambient STATE scope during state-scope iterator execution
    /// (`random_owned_controlled_state = {…}` — the executor routes
    /// state-scoped effects here).
    pub ambient_state: Option<i64>,
    /// `add_extra_state_shared_building_slots` — state → extra
    /// slots (state-scoped effect).
    pub extra_shared_slots: BTreeMap<i64, i64>,
    /// Construction lines (the `general_lines` production subset —
    /// the add_building_construction queue driven daily; completions
    /// apply to the world's states).
    pub construction_lines: Vec<ConstructionLine>,
    /// Ship count (Σ ships across the country's OOBs — the
    /// fixup pass computes it; `has_navy_size`).
    pub navy_size: i64,
    /// Idle-banked focus progress (the `nationalfocus.daily` idle
    /// path — clamped to NFocus.MAX_SAVED_FOCUS_PROGRESS = 10;
    /// session-46 evidence §3).
    pub focus_bank: f64,
    /// Experience accumulators (army/air/navy/civilian) —
    /// `army_experience = N` and friends in focus/idea rewards.
    pub experience: BTreeMap<String, f64>,
    /// The country's owned states (ids; from history/states — the
    /// runner populates at setup; 1936 ownership is static).
    pub owned_states: BTreeSet<i64>,
    /// `unlock_national_focus = <id>` (available bypass).
    pub unlocked_focuses: Vec<String>,
    /// `country_event`/`news_event` firings in history files:
    /// (event id, days delay) — resolved against the event db.
    pub queued_events: Vec<(String, Option<i64>)>,
    /// `capital = N` top-level OR `set_capital = { state = N }` from
    /// the EXECUTED branch (e.g. PRC's DLC-gated capital).
    pub capital: Option<i64>,
    /// `add_nuclear_bombs` accumulation (CHistoryEntry hardcoded
    /// member 0x3185 → CCountryNukesChange; decompiled session 23).
    pub nuclear_bombs: i64,
    /// `starting_truck_buffer` (CHistory member 0x4cf3 →
    /// CCountryStartingTruckChange).
    pub starting_trucks: Option<i64>,
    /// `starting_train_buffer` (CHistory member 0x4cfe →
    /// CCountryStartingTrainChange).
    pub starting_trains: Option<i64>,
    /// `decision = "<id>"` activations (CHistory member 0x2b86 →
    /// CCountryDecisionChange).
    pub decisions: Vec<String>,
    // ---- S7 relation surface (session 34; the top census triggers:
    // has_government/original_tag/has_cosmetic_tag/is_subject_of/
    // has_autonomy_state/has_war_with/is_in_faction_with/owns_state/
    // has_completed_focus and friends) ----
    /// The country's own tag (set by the runner; `original_tag` and
    /// `tag` compare against it).
    pub tag: String,
    /// `declare_war_on` / `add_to_war` targets — the start-state
    /// wars (one-sided here; the world trigger evaluator mirrors
    /// both directions for `has_war_with`).
    pub wars_with: BTreeSet<String>,
    /// `set_cosmetic_tag` (INS → IN1 etc.; `has_cosmetic_tag`).
    pub cosmetic_tag: Option<String>,
    /// `create_faction` / `create_faction_from_template` — the
    /// faction this country LEADS.
    pub faction: Option<String>,
    /// `add_to_faction = <leader tag>` — the faction this country
    /// JOINED (leader's tag).
    pub faction_leader: Option<String>,
    /// `puppet` / `set_autonomy` — subjects this country controls:
    /// target tag → (autonomy state, freedom level).
    pub subjects: BTreeMap<String, (String, Option<f64>)>,
    /// `add_popularity` accumulations (ideology → delta, applied on
    /// top of `set_popularities`).
    pub popularity_deltas: BTreeMap<String, f64>,
    /// `swap_ideas` applications, in order: (removed, added).
    pub idea_swaps: Vec<(String, String)>,
    /// `create_unit` blocks (2,111 shipped uses — decompiled
    /// CCreateUnitEffect::Execute 0x100fe4de0, session 34: the
    /// division string is the OOB division grammar; owner may be a
    /// scope link (PREV/ROOT); the engine picks the best location in
    /// the scope state by the event-scope seeded dice).
    pub created_units: Vec<CreatedUnit>,
    /// `add_building_construction` blocks (4,629 uses) — kept as
    /// data; `building` validated against the S5 typed db.
    pub building_construction: Vec<BuildingConstruction>,
    /// `add_equipment_to_stockpile` accumulations (type → amount,
    /// 1,346 uses).
    pub equipment_stockpile: BTreeMap<String, i64>,
    /// `set_state_flag` records from state-scope blocks
    /// (`48 = { set_state_flag = X }` — BUL ships 6): state id →
    /// flags.
    pub state_flags: BTreeMap<i64, BTreeSet<String>>,
    /// `create_wargoal` records (GER's 1939 take_state_focus vs
    /// POL): target → the wargoal block's raw idx.
    pub wargoals: BTreeMap<String, u32>,
    /// `add_dynamic_modifier = { modifier = X }` records (CHI ships
    /// several at 1936; token kept).
    pub dynamic_modifiers: Vec<String>,
    /// `set_global_flag` records (world-level flags; kept per
    /// country, `has_global_flag` scans all).
    pub global_flags: BTreeSet<String>,
    /// `add_tech_bonus` grants, PARSED (the research runtime's
    /// bonus surface: category-matched, Σ capped at
    /// MAX_TECH_SHARING_BONUS — session-47 research evidence).
    pub tech_bonuses: Vec<TechBonus>,
    // ---- S7 coverage batch (fidelity/script-vm): effects whose
    // start-state result is a recorded value, plus the trigger
    // stores they feed. Semantics from documentation/
    // effects_documentation.md + triggers_documentation.html.
    /// `add_manpower = N` (STATE, COUNTRY): country manpower pool
    /// accumulator.
    pub manpower: f64,
    /// `add_opinion_modifier = { target = TAG modifier = X }`:
    /// target tag → the opinion modifier names added toward it.
    pub opinion_modifiers: BTreeMap<String, BTreeSet<String>>,
    /// `add_relation_modifier = { target = TAG modifier = X }`.
    pub relation_modifiers: BTreeMap<String, BTreeSet<String>>,
    /// `add_opinion = { target = TAG value = N }` / raw opinion
    /// values (has_opinion reads them).
    pub opinions: BTreeMap<String, f64>,
    /// `add_non_aggression_pact = TAG` / `non_aggression_pact`:
    /// countries this country has a non-aggression pact with.
    pub non_aggression_pacts: BTreeSet<String>,
    /// `set_government_in_exile = yes` (is_government_in_exile).
    pub government_in_exile: bool,
    /// `set_character_flag = { character = X flag = Y }`:
    /// character id → flags.
    pub character_flags: BTreeMap<String, BTreeSet<String>>,
    /// `save_event_target_as = NAME` / `save_global_event_target_as`:
    /// name → the saved scope's tag.
    pub event_targets: BTreeMap<String, String>,
    pub global_event_targets: BTreeMap<String, String>,
    /// `add_core_of = TAG` (STATE scope) / `add_state_core`:
    /// states made core of this country.
    pub added_cores: BTreeSet<i64>,
    /// `transfer_state` / `transfer_state_to` records, in order:
    /// (state id, new owner tag).
    pub state_transfers: Vec<(i64, String)>,
    /// `add_claim_by = TAG` (STATE scope): claimant → claimed
    /// states (is_claimed_by).
    pub claims_by: BTreeMap<String, BTreeSet<i64>>,
    /// `annex_country = { target = TAG }`.
    pub annexed: BTreeSet<String>,
    /// `release = TAG` / `release_puppet`.
    pub released: BTreeSet<String>,
    /// `create_equipment_variant = { name = X … }` names.
    pub equipment_variants: Vec<String>,
    /// `activate_mission = X` ids.
    pub activated_missions: Vec<String>,
    /// `add_ai_strategy = { type = T id = I value = N }`.
    pub ai_strategies: Vec<(String, String, f64)>,
    /// `set_rule = { <rule> = yes }` overrides.
    pub rules: BTreeMap<String, bool>,
    /// `create_ship = { type = … name = … }` names/types.
    pub created_ships: Vec<String>,
    /// `add_offsite_building = { type = T level = N }`.
    pub offsite_buildings: Vec<(String, i64)>,
    /// `add_resource = { type = T amount = N state = S }`:
    /// state → resource → amount.
    pub state_resources: BTreeMap<i64, BTreeMap<String, i64>>,
    /// `set_nationality = { character = X target_country = Y }`:
    /// character → new country.
    pub nationality_changes: BTreeMap<String, String>,
    /// `political_power_growth` (political_power_growth trigger):
    /// the daily PP growth accumulator, set by effects/modifiers.
    pub political_power_growth: f64,
    /// `set_war_support`-style support for `surrender_progress`
    /// (the surrender machinery accumulates in play; a history
    /// effect may seed it).
    pub surrender_progress: f64,
}

/// One research slot's runtime state — the save `technology.slots`
/// member shape (empirical: `fuel_refining2 = { points_factor = 1.0,
/// used_saved_points = 37.0 }`). Evidence semantics (session-47,
/// sub_1015ba8d0): `used_saved_points` = the BANK-DAYS withdrawn
/// into the tech at assignment (head start = days × factor); the
/// accumulated points (CTechnologyProgress+0x198) are the tech's
/// `research_points` member (in-progress techs appear in the save's
/// `technologies` container with level 0 + partial points).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResearchSlot {
    /// The slot's speed multiplier — `(1 + Σbonuses)/(1 + penalty)`
    /// at assignment (sub_1015ba8d0).
    pub points_factor: f64,
    /// Bank-days withdrawn into the tech (the save field).
    pub used_saved_points: f64,
    /// Accumulated research points toward the tech's cost (the
    /// save's `research_points` for the in-progress tech).
    pub points: f64,
}

/// One construction line (the save's `general_lines` entry subset
/// the runtime models): a building under construction in a state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConstructionLine {
    pub building: String,
    /// Target state.
    pub state: i64,
    /// Levels requested (`level = N`; 0 = the 1-level form).
    pub level: i64,
    /// Accumulated progress (the line's internal counter).
    pub progress: f64,
    /// The per-day progress (civilian-factory output share).
    pub speed: f64,
    /// Cost per level: (base + level×per-level)×(1+mod) — the
    /// session-47 construction evidence (sub_101335860).
    pub cost: f64,
    /// Instant-build flag (skip time; the engine's instant_build).
    pub instant_build: bool,
}

/// One parsed `add_tech_bonus = {…}` grant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TechBonus {
    /// `category` / `categories = {…}` — matched against the tech's
    /// categories (empty = all).
    pub categories: Vec<String>,
    /// `bonus = N` (fraction).
    pub bonus: f64,
    /// `uses = N` (limited-use count; None = unlimited).
    pub uses: Option<i64>,
}

/// An inline `create_country_leader` leader.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreatedLeader {
    pub name: Option<String>,
    pub picture: Option<String>,
    pub ideology: Option<String>,
    pub traits: Vec<String>,
}

/// One `create_unit = {…}` block (CCreateUnitEffect, evidence:
/// sub_100fe4de0 — the inline `division = "…"` string carries the
/// OOB division grammar: name / division_template /
/// start_experience_factor / start_equipment_factor).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreatedUnit {
    /// `owner = <tag or scope link>` (PREV/THIS/FROM/ROOT kept raw).
    pub owner: Option<String>,
    pub division_name: Option<String>,
    /// Resolves against the OOB template UNION (session-17 finding)
    /// or same-file inline `division_template = {…}` blocks.
    pub division_template: Option<String>,
    pub start_experience_factor: Option<f64>,
    pub start_equipment_factor: Option<f64>,
    /// `amount` (default 1).
    pub amount: Option<i64>,
    /// The raw block (unmodeled members visible to the caller).
    pub raw: u32,
}

/// One `add_building_construction = {…}` block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildingConstruction {
    pub building: Option<String>,
    /// State scope (`state = N`), if given.
    pub state: Option<i64>,
    /// Province scope (`province = N`), if given.
    pub province: Option<i64>,
    pub level: Option<i64>,
    pub instant_build: bool,
    /// The raw block (shared slots / speed / inherited members).
    pub raw: u32,
}

/// Parse the inline `division = "…"` string (the OOB division
/// grammar — binary-confirmed the engine parses it through the same
/// reader family, sub_1005944b0, session 22 + the Execute decompile
/// session 34: the string is handed to CReader).
/// Public for the sweep differentials.
pub fn parse_division_string_public(
    s: &str,
) -> Option<(Option<String>, Option<String>, Option<f64>, Option<f64>)> {
    let data = s.as_bytes().to_vec();
    let parsed = cw_parser::text::parse(&data, 0).ok()?;
    let doc = cw_parser::Doc {
        path: "division-string".into(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: cw_parser::Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    };
    let mut name = None;
    let mut template = None;
    let mut exp = None;
    let mut equip = None;
    for m in doc.members(0) {
        match m.key.as_deref().map(|k| k.to_ascii_lowercase()) {
            Some(ref k) if k == "name" => name = as_text(&m.val),
            Some(ref k) if k == "division_template" => template = as_text(&m.val),
            Some(ref k) if k == "start_experience_factor" => exp = as_f64(&m.val),
            Some(ref k) if k == "start_equipment_factor" => equip = as_f64(&m.val),
            _ => {}
        }
    }
    Some((name, template, exp, equip))
}

fn parse_division_string(s: &str) -> (Option<String>, Option<String>, Option<f64>, Option<f64>) {
    parse_division_string_public(s).unwrap_or((None, None, None, None))
}

impl CountryState {
    /// The elements of array `name` in the persistent store (count
    /// taken from `<name>^num`), or empty if the array does not
    /// exist. Engine model: numbered variables, session 31.
    pub fn array(&self, name: &str) -> Vec<f64> {
        let num = self.variables.get(&arr_num_key(name)).copied().unwrap_or(0.0);
        (0..num.max(0.0) as usize)
            .map(|i| self.variables.get(&arr_elem_key(name, i)).copied().unwrap_or(0.0))
            .collect()
    }

    /// The elements of array `name` in the TEMPORARY store
    /// (`add_to_temp_array` etc.).
    pub fn temp_array(&self, name: &str) -> Vec<f64> {
        let num = self.temp_variables.get(&arr_num_key(name)).copied().unwrap_or(0.0);
        (0..num.max(0.0) as usize)
            .map(|i| {
                self.temp_variables
                    .get(&arr_elem_key(name, i))
                    .copied()
                    .unwrap_or(0.0)
            })
            .collect()
    }
}

/// Date-keyed blocks of a history doc, sorted by date (stable —
/// file order preserved within the same date). Container values
/// only, exactly as the engine's reader accepts them.
pub fn dated_blocks(doc: &Doc) -> Vec<(GameDate, u32)> {
    let mut timed: Vec<(GameDate, u32)> = Vec::new();
    for m in doc.members(0) {
        let Some(key) = m.key.clone() else { continue };
        if let Some(date) = GameDate::parse(&key) {
            if let Val::Container(_) = m.val {
                timed.push((date, m.idx));
            }
        }
    }
    timed.sort_by_key(|(d, _)| *d);
    timed
}

/// Execute ONE date-keyed block's members into `st` (the engine
/// applies a timed history entry's effects when the game date
/// reaches it — the observable contract; the exact engine phase is
/// UNVERIFIED at instruction level, see tick.rs).
pub fn exec_dated_block(st: &mut CountryState, doc: &Doc, idx: u32, cfg: &ExecConfig) {
    let members: Vec<_> = doc.members(idx).collect();
    for m in members {
        exec_member(st, doc, &m, cfg);
    }
}

/// The top-level (setup) pass: everything that is not a date-keyed
/// block. Date-keyed blocks are NOT executed here (timed events
/// fire on their date — the date-tick executor's job).
pub fn execute_setup(doc: &Doc, cfg: &ExecConfig) -> CountryState {
    let mut st = CountryState::default();
    for m in doc.members(0) {
        let Some(key) = m.key.clone() else { continue };
        if GameDate::parse(&key).is_some() {
            continue;
        }
        exec_member(&mut st, doc, &m, cfg);
    }
    st
}

/// Execute a country history document to its start state:
/// 1. the top-level (setup) effects, then
/// 2. date-keyed timed blocks in date order — the engine's
///    fast-forward — for every block whose date is on/before the
///    evaluation cutoff (`eval_until`, default = the bookmark
///    `start_date`: a 1936.1.1 bookmark fires none; a 1939 bookmark
///    fires all blocks up to 1939.1.1, in file order within the
///    same date). `has_start_date` triggers keep evaluating against
///    `start_date` — the campaign's bookmark stays fixed while the
///    block cutoff advances (HistoryRunner models the same split
///    incrementally).
pub fn execute_history(doc: &Doc, cfg: &ExecConfig) -> CountryState {
    let mut st = execute_setup(doc, cfg);
    let until = cfg.eval_until.unwrap_or(cfg.start_date);
    for (date, idx) in dated_blocks(doc) {
        if date <= until {
            exec_dated_block(&mut st, doc, idx, cfg);
        }
    }
    st
}

/// Variable NAMES only (for `round_variable = { var = c }`,
/// `clear_variable`): the `var =` member plus shorthand keys.
fn var_names(doc: &Doc, idx: u32) -> Vec<String> {
    let mut out = Vec::new();
    for m in doc.members(idx) {
        let Some(k) = &m.key else { continue };
        let kl = k.to_ascii_lowercase();
        if kl == "var" {
            if let Some(n) = as_text(&m.val) {
                out.push(n);
            }
        } else if !VAR_CONTROL_KEYS.contains(&kl.as_str()) {
            out.push(k.clone());
        }
    }
    out
}

/// The variable store a temp-suffixed keyword targets.
fn var_store<'a>(
    st: &'a mut CountryState,
    kind: &str,
) -> &'a mut std::collections::BTreeMap<String, f64> {
    if kind.contains("temp") {
        &mut st.temp_variables
    } else {
        &mut st.variables
    }
}

/// Apply one variable arithmetic op (`set_*`, `add_to_*`,
/// `subtract_from_*`, `multiply_*`, `divide_*`).
fn apply_var(st: &mut CountryState, kind: &str, name: String, v: f64) {
    let op = if kind.starts_with("set") {
        0
    } else if kind.starts_with("add_to") {
        1
    } else if kind.starts_with("subtract_from") {
        2
    } else if kind.starts_with("multiply") {
        3
    } else {
        4 // divide
    };
    let store = var_store(st, kind);
    let cur = store.entry(vkey(&name)).or_insert(0.0);
    *cur = match op {
        0 => v,
        1 => *cur + v,
        2 => *cur - v,
        3 => *cur * v,
        _ => {
            if v != 0.0 {
                *cur / v
            } else {
                *cur
            }
        }
    };
}

/// clamp_variable: min/max bounds (values may be references).
fn clamp_var(
    st: &mut CountryState,
    kind: &str,
    name: &str,
    min: Option<f64>,
    max: Option<f64>,
) {
    let key = vkey(name);
    let store = var_store(st, kind);
    if let Some(cur) = store.get_mut(&key) {
        if let Some(lo) = min {
            *cur = cur.max(lo);
        }
        if let Some(hi) = max {
            *cur = cur.min(hi);
        }
    }
}

/// round_variable.
fn round_var(st: &mut CountryState, kind: &str, name: &str) {
    let key = vkey(name);
    let store = var_store(st, kind);
    if let Some(cur) = store.get_mut(&key) {
        *cur = cur.round();
    }
}

/// Deterministic stand-in for the engine RNG behind `random`,/// `random_list` and `random_state`. The engine draws from a seeded
/// scope RNG; the seed is not part of the script data, so this model
/// derives a stable uniform value in `[0,1)` from the block index and
/// the evaluating tag. Same input → same choice, which keeps
/// start-state execution reproducible and testable.
fn roll01(salt: u32, tag: &str) -> f64 {
    // FNV-1a over the tag, mixed with the salt.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in tag.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= salt as u64;
    h = h.wrapping_mul(0x100000001b3);
    h ^= h >> 33;
    // take the top 53 bits → exact f64 in [0,1)
    ((h >> 11) as f64) / ((1u64 << 53) as f64)
}

/// Numeric comparison by engine operator lexeme (`=`, `>`, `<`; other
/// lexemes fall back to equality, matching the reader's accepted set).
fn cmp_f64(have: f64, want: f64, op: u16) -> bool {
    match cw_parser::reader::Op::from_lexeme(op) {
        cw_parser::reader::Op::GreaterThan => have > want,
        cw_parser::reader::Op::LessThan => have < want,
        _ => (have - want).abs() < 1e-9,
    }
}

fn as_f64(v: &Val) -> Option<f64> {    match v {
        Val::F32(x) | Val::F64(x) => Some(*x),
        Val::I32(x) => Some(*x as f64),
        Val::I64(x) => Some(*x as f64),
        Val::Bool(b) => Some(*b as i64 as f64),
        Val::Bare(s) | Val::Str(s) => s.parse().ok(),
        _ => None,
    }
}

/// One variable-operation argument pair, either form:
/// * long: `var = NAME` + `value = <num|ref>`
/// * shorthand (shipped data uses both): `NAME = <num|ref>`
/// Control keys that are NOT a variable pair in these blocks.
#[derive(Debug)]
struct VarArg {
    name: String,
    value: Val,
}

const VAR_CONTROL_KEYS: &[&str] = &[
    "var", "value", "which", "tooltip", "min", "max", "compare",
];

fn var_args(doc: &Doc, idx: u32) -> Vec<VarArg> {
    let mut out = Vec::new();
    let mut long_name: Option<String> = None;
    let mut long_value: Option<Val> = None;
    for m in doc.members(idx) {
        let Some(k) = &m.key else { continue };
        let kl = k.to_ascii_lowercase();
        if kl == "var" {
            if let Some(n) = as_text(&m.val) {
                long_name = Some(n);
            }
        } else if kl == "value" || kl == "which" {
            long_value = Some(m.val.clone());
        } else if !VAR_CONTROL_KEYS.contains(&kl.as_str()) {
            // shorthand pair: key = variable name, val = value
            out.push(VarArg { name: k.clone(), value: m.val.clone() });
        }
    }
    if let (Some(n), Some(v)) = (long_name, long_value) {
        out.push(VarArg { name: n, value: v });
    }
    out
}

/// Resolve a variable-op value: a numeric literal, or a bare
/// reference to another variable (engine resolver
/// sub_1009300c0: bare name → scope chain; country history uses
/// same-object references, so look in variables then temporaries).
fn var_value(st: &CountryState, v: &Val) -> Option<f64> {
    if let Some(n) = as_f64(v) {
        return Some(n);
    }
    let name = as_text(v)?;
    let name = vkey(&name);
    st.variables.get(&name).copied().or_else(|| st.temp_variables.get(&name).copied())
}

pub(crate) fn as_i64(v: &Val) -> Option<i64> {
    match v {
        Val::I32(x) => Some(*x as i64),
        Val::U32(x) => Some(*x as i64),
        Val::I64(x) => Some(*x),
        Val::Bool(b) => Some(*b as i64),
        Val::Bare(s) | Val::Str(s) => s.parse().ok(),
        _ => None,
    }
}

pub fn as_text(v: &Val) -> Option<String> {
    match v {
        Val::Bare(s) | Val::Str(s) => Some(s.clone()),
        Val::Bool(b) => Some(if *b { "yes" } else { "no" }.into()),
        _ => None,
    }
}

pub(crate) fn as_bool(v: &Val) -> Option<bool> {
    match v {
        Val::Bool(b) => Some(*b),
        Val::Bare(s) | Val::Str(s) => match s.as_str() {
            "yes" | "true" => Some(true),
            "no" | "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn elements_text(doc: &Doc, idx: u32) -> Vec<String> {
    let mut out = Vec::new();
    for e in doc.elements(idx) {
        if let Some(s) = as_text(&e.val) {
            out.push(s);
        }
    }
    out
}

/// The text value of the first member named `key` in container `idx`.
fn child_text(doc: &Doc, idx: u32, key: &str) -> Option<String> {
    for f in doc.members(idx) {
        if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case(key)) {
            return as_text(&f.val);
        }
    }
    None
}

/// Substitute `[NAME]` placeholders in a meta_effect template string
/// from the parameter map. `None` when a placeholder has no parameter
/// (or the parameter itself is a runtime loc command, i.e. it still
/// contains a bracket after substitution).
fn subst_params(s: &str, params: &BTreeMap<String, String>) -> Option<String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let name = &after[..close];
        let key = name.to_ascii_uppercase();
        let Some(v) = params.get(&key) else { return None };
        if v.contains('[') {
            // the parameter resolves at runtime (loc command) — the
            // resulting script text is not statically known
            return None;
        }
        out.push_str(v);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Serialize one parsed block back to script text with meta_effect
/// parameter substitution. `None` when a template slot cannot be
/// resolved statically.
fn serialize_with_params(
    doc: &Doc,
    idx: u32,
    params: &BTreeMap<String, String>,
) -> Option<String> {
    let mut out = String::new();
    for m in doc.members(idx) {
        let key = m.key.as_deref()?;
        let key = subst_params(key, params)?;
        match &m.val {
            Val::Container(_) => {
                let inner = serialize_with_params(doc, m.idx, params)?;
                out.push_str(&format!("{key} = {{ {inner} }}\n"));
            }
            v => {
                let val = match v {
                    Val::Bare(s) | Val::Str(s) => subst_params(s, params)?,
                    Val::Bool(b) => (if *b { "yes" } else { "no" }).to_string(),
                    Val::I32(x) => x.to_string(),
                    Val::U32(x) => x.to_string(),
                    Val::I64(x) => x.to_string(),
                    Val::F32(x) => x.to_string(),
                    Val::F64(x) => x.to_string(),
                    _ => return None,
                };
                out.push_str(&format!("{key} = {val}\n"));
            }
        }
    }
    Some(out)
}

/// `<name>^num` — the array count variable key.
fn arr_num_key(name: &str) -> String {
    format!("{}^num", vkey(name))
}

/// `<name>^<i>` — the array element key.
fn arr_elem_key(name: &str, i: usize) -> String {
    format!("{}^{}", vkey(name), i)
}

/// Current element count of array `name` in `store`.
fn arr_count(store: &BTreeMap<String, f64>, name: &str) -> i64 {
    store.get(&arr_num_key(name)).copied().unwrap_or(0.0) as i64
}

/// The array-effect family (engine: CAddToArrayEffectImp /
/// CRemoveFromArrayEffectImp / CClearArrayEffectImp /
/// CResizeArrayEffectImp — `<bool>` template = is-temp; all Execute
/// bodies decompiled, evidence in
/// analysis/decomp/scriptvm/ARRAY_VARIABLES.md):
///
/// * long form: `array = A` (token 0x3ba6), `value = V` (0x308),
///   `index = I` (0x20c, `size` 0x2f alias), `size = N`
/// * shorthand: `A = <x>` — x is the VALUE for add/remove and the
///   SIZE for resize (the two engine readers parse the shorthand
///   into different member slots)
fn exec_array(
    st: &mut CountryState,
    kind: &str,
    doc: &Doc,
    m: &cw_parser::reader::Member,
) {
    let op = if kind.starts_with("add_to") {
        0
    } else if kind.starts_with("remove_from") {
        1
    } else if kind.starts_with("clear") {
        2
    } else {
        3 // resize
    };
    let temp = kind.contains("temp");
    // scalar `clear_array = <name>` (engine ReadMember = plain-name
    // reader 0x100f03700)
    if op == 2 && !matches!(m.val, Val::Container(_)) {
        if let Some(n) = as_text(&m.val) {
            let store = if temp { &mut st.temp_variables } else { &mut st.variables };
            let count = arr_count(store, &n);
            for j in 0..count.max(0) as usize {
                store.remove(&arr_elem_key(&n, j));
            }
            store.remove(&arr_num_key(&n));
        }
        return;
    }
    let Val::Container(_) = m.val else { return };
    // long + shorthand member parse (ReadMember 0x100ff28a0 shared
    // by add/remove; 0x100ff58e0 for resize)
    let mut name: Option<String> = None;
    let mut value: Option<Val> = None;
    let mut index: Option<Val> = None;
    let mut size: Option<Val> = None;
    for f in doc.members(m.idx) {
        let Some(k) = &f.key else { continue };
        match k.to_ascii_lowercase().as_str() {
            "array" => name = as_text(&f.val),
            "value" => value = Some(f.val.clone()),
            "index" => index = Some(f.val.clone()),
            "size" => size = Some(f.val.clone()),
            "tooltip" => {}
            _ if name.is_none() => {
                name = Some(k.clone());
                if op == 3 {
                    size = Some(f.val.clone());
                } else {
                    value = Some(f.val.clone());
                }
            }
            _ => {}
        }
    }
    let Some(name) = name else { return };
    // resolve operands first (values may be variable references)
    let count = arr_count(
        if temp { &st.temp_variables } else { &st.variables },
        &name,
    );
    let value_v = value.and_then(|v| var_value(st, &v));
    let index_v = index.and_then(|v| var_value(st, &v));
    let size_v = size.and_then(|v| var_value(st, &v));
    let store = if temp { &mut st.temp_variables } else { &mut st.variables };
    match op {
        // CAddToArrayEffectImp::Execute 0x100ff2cb0,
        // effectimplementation.cpp:0x3ec3
        0 => {
            let Some(value) = value_v else {
                // engine default = the scope id ("if not defined adds
                // scope"); country history has no shipped use — the
                // engine-side default is honestly ledgered, not invented
                *st
                    .skipped_effects
                    .entry(format!("{kind}:no-value"))
                    .or_default() += 1;
                return;
            };
            let idx = index_v.map(|x| x as i64).unwrap_or(count);
            if !(0..=count).contains(&idx) {
                *st
                    .skipped_effects
                    .entry(format!("{kind}:invalid-index"))
                    .or_default() += 1;
                return;
            }
            let idx = idx as usize;
            for j in (idx..count as usize).rev() {
                let v = store.get(&arr_elem_key(&name, j)).copied().unwrap_or(0.0);
                store.insert(arr_elem_key(&name, j + 1), v);
            }
            store.insert(arr_elem_key(&name, idx), value);
            store.insert(arr_num_key(&name), (count + 1) as f64);
        }
        // CRemoveFromArrayEffectImp::Execute 0x100ff3ad0,
        // effectimplementation.cpp:0x3f1f
        1 => {
            let idx: Option<i64> = if let Some(t) = value_v {
                (0..count).find(|&j| {
                    store.get(&arr_elem_key(&name, j as usize)).copied() == Some(t)
                })
            } else if let Some(i) = index_v {
                Some(i as i64)
            } else {
                Some(count - 1)
            };
            match idx {
                Some(i) if (0..count).contains(&i) => {
                    let i = i as usize;
                    for j in i..(count as usize - 1) {
                        let v = store.get(&arr_elem_key(&name, j + 1)).copied().unwrap_or(0.0);
                        store.insert(arr_elem_key(&name, j), v);
                    }
                    store.remove(&arr_elem_key(&name, count as usize - 1));
                    store.insert(arr_num_key(&name), (count - 1) as f64);
                }
                _ => {
                    *st
                        .skipped_effects
                        .entry(format!("{kind}:invalid-index"))
                        .or_default() += 1;
                }
            }
        }
        // CClearArrayEffectImp::Execute 0x100ff4eb0: erase every
        // element, then the count variable itself
        2 => {
            for j in 0..count.max(0) as usize {
                store.remove(&arr_elem_key(&name, j));
            }
            store.remove(&arr_num_key(&name));
        }
        // CResizeArrayEffectImp::Execute 0x100ff5b60,
        // effectimplementation.cpp:0x3fc6
        _ => {
            let Some(size) = size_v.map(|x| x as i64) else {
                *st
                    .skipped_effects
                    .entry(format!("{kind}:no-size"))
                    .or_default() += 1;
                return;
            };
            if size < 0 {
                *st
                    .skipped_effects
                    .entry(format!("{kind}:invalid-size"))
                    .or_default() += 1;
                return;
            }
            if size != count {
                store.insert(arr_num_key(&name), size as f64);
                if count < size {
                    let v = value_v.unwrap_or(0.0);
                    for j in count..size {
                        store.insert(arr_elem_key(&name, j as usize), v);
                    }
                } else {
                    for j in size..count {
                        store.remove(&arr_elem_key(&name, j as usize));
                    }
                }
            }
        }
    }
}

/// Execute ONE effect member. Shared by the root walk, `if` bodies
/// and `else` bodies — the engine dispatches per keyword the same
/// way (Register → CEffectEntry, session-13 evidence).
fn exec_member(
    st: &mut CountryState,
    doc: &Doc,
    m: &cw_parser::reader::Member,
    cfg: &ExecConfig,
) {
    let Some(key) = m.key.clone() else { return };
    // date-keyed timed blocks do not execute at start
    if GameDate::parse(&key).is_some() {
        return;
    }
    let kl = key.to_ascii_lowercase();
    match kl.as_str() {
        // already statically extracted — not effects to execute
        "capital" => {
            st.capital = as_i64(&m.val);
        }
        // experience accumulators (focus/idea rewards:
        // `army_experience = 25`)
        "army_experience" | "air_experience" | "navy_experience" | "experience" => {
            let kind = match kl.as_str() {
                "army_experience" => "army",
                "air_experience" => "air",
                "navy_experience" => "navy",
                _ => "civilian",
            };
            let delta = as_f64(&m.val).unwrap_or(0.0);
            *st.experience.entry(kind.to_string()).or_insert(0.0) += delta;
        }
        "add_research_slot" => {
            let n = as_i64(&m.val).unwrap_or(1).max(0);
            st.research_slots = Some(st.research_slots.unwrap_or(0) + n);
        }
        // ---- session-48 effect batch (the census residue) ----
        "remove_ideas" => match m.val {
            Val::Container(_) => {
                let removed: Vec<String> = elements_text(doc, m.idx);
                st.ideas.retain(|i| !removed.iter().any(|r| r.eq_ignore_ascii_case(i)));
            }
            ref v => {
                if let Some(r) = as_text(v) {
                    st.ideas.retain(|i| !i.eq_ignore_ascii_case(&r));
                }
            }
        },
        "add_state_claim" => {
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("state")) {
                        if let Some(id) = as_i64(&f.val) {
                            st.state_claims.insert(id);
                        }
                    }
                }
            }
        }
        "add_doctrine_cost_reduction" => {
            if let Some(v) = as_f64(&m.val) {
                st.doctrine_cost_reduction += v;
            }
        }
        "add_breakthrough_progress" => {
            if let Some(v) = as_f64(&m.val) {
                st.breakthrough += v;
            }
        }
        // set_major (registry 0x34bd: "Sets mandatory major country
        // flag"; the save's `major` member)
        "set_major" => {
            st.major = Some(as_bool(&m.val).unwrap_or(true));
        }
        // character management: promote adds to the roster, retire
        // removes from it
        "promote_character" => {
            if let Some(id) = as_text(&m.val) {
                if !st.roster.iter().any(|r| r.eq_ignore_ascii_case(&id)) {
                    st.roster.push(id);
                }
            }
        }
        "retire_character" => {
            if let Some(id) = as_text(&m.val) {
                let id = id;
                st.roster.retain(|r| !r.eq_ignore_ascii_case(&id));
            }
        }
        "add_timed_idea" => {
            if let Val::Container(_) = m.val {
                let mut idea = None;
                let mut days = 0i64;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "idea" => idea = as_text(&f.val),
                        Some(ref k) if k == "days" => days = as_i64(&f.val).unwrap_or(0),
                        _ => {}
                    }
                }
                if let Some(idea) = idea {
                    st.timed_ideas.push((idea.clone(), days));
                    st.ideas.push(idea);
                }
            }
        }
        // transparent wrappers: hidden_effect / custom_effect_tooltip
        // / effect_tooltip wrap real effects (executed; the tooltip
        // is presentation-only)
        "hidden_effect" | "custom_effect_tooltip" | "effect_tooltip" => {
            if let Val::Container(_) = m.val {
                exec_effects(st, doc, m.idx, cfg);
            }
        }
        // STATE-SCOPE ITERATORS: pick a state (deterministic: the
        // lowest-id owned state; the engine uses the scope RNG —
        // model choice, ledgered) and execute the inner effects
        // with the ambient state set. The `limit` member is a
        // TRIGGER GATE (state-scope: building-level compares).
        "random_owned_controlled_state" | "random_owned_state" | "random_core_state"
        | "every_owned_state" => {
            let Val::Container(_) = m.val else { return };
            let ids: Vec<i64> = match kl.as_str() {
                "random_core_state" => {
                    // states CORE to the country (the state-facts cores)
                    match &cfg.state_facts {
                        Some(facts) => facts
                            .cores
                            .iter()
                            .filter(|(_, cs)| cs.iter().any(|c| c.eq_ignore_ascii_case(&st.tag)))
                            .map(|(id, _)| *id)
                            .collect(),
                        None => Vec::new(),
                    }
                }
                _ => st.owned_states.iter().copied().collect(),
            };
            let picked: Vec<i64> = if kl == "every_owned_state" {
                ids
            } else {
                // deterministic pick: the first (lowest) id
                ids.first().copied().into_iter().collect()
            };
            let _ = ids;
            for id in picked {
                let prev = st.ambient_state.replace(id);
                // the state-scope limit gate (the limit's CHILDREN
                // are the state-scoped conditions)
                let gate = match &cfg.state_facts {
                    Some(facts) => {
                        let Some(sf) = facts.buildings.get(&id) else { continue };
                        let mut ok = true;
                        let hm = HotM::new(doc, &m);
                        for f in hm.kids() {
                            if f.key.map_or(false, |k| k.eq_ignore_ascii_case("limit")) {
                                if !f.is_container() { continue; }
                                for cond in f.kids() {
                                    match eval_state_member(sf, facts, id, &cond) {
                                        Some(true) => {}
                                        _ => {
                                            ok = false;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        ok
                    }
                    None => true,
                };
                if gate {
                    exec_effects(st, doc, m.idx, cfg);
                }
                st.ambient_state = prev;
            }
        }
        // state-scoped: extra shared building slots
        "add_extra_state_shared_building_slots" => {
            if let Some(v) = as_f64(&m.val) {
                let id = st.ambient_state.unwrap_or(0);
                *st.extra_shared_slots.entry(id).or_insert(0) += v as i64;
            }
        }
        "oob" | "set_oob" | "set_air_oob" | "set_naval_oob" => {}
        // conditionals
        "if" => {
            if let Val::Container(_) = m.val {
                exec_if(st, doc, m.idx, cfg);
            }
        }
        // container-bodied effects
        "set_capital" => {
            // `set_capital = { state = 622 }` (from an executed branch)
            match m.val {
                Val::Container(_) => {
                    for f in doc.members(m.idx) {
                        if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("state")).unwrap_or(false)
                        {
                            st.capital = as_i64(&f.val);
                        }
                    }
                }
                ref v => st.capital = as_i64(v),
            }
        }
        "set_politics" => {
            if let Val::Container(_) = m.val {
                let mut p = PoliticsState::default();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "ruling_party" => {
                            p.ruling_party = as_text(&f.val).unwrap_or_default()
                        }
                        Some(ref k) if k == "last_election" => p.last_election = as_text(&f.val),
                        Some(ref k) if k == "election_frequency" => {
                            p.election_frequency = as_i64(&f.val)
                        }
                        Some(ref k) if k == "elections_allowed" => {
                            p.elections_allowed = as_bool(&f.val)
                        }
                        _ => {}
                    }
                }
                if !p.ruling_party.is_empty() {
                    st.politics = Some(p);
                }
            }
        }
        "set_popularities" => {
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    if let (Some(party), Some(v)) = (&f.key, as_f64(&f.val)) {
                        st.popularities.insert(party.clone(), v);
                    }
                }
            }
        }
        "add_popularity" => {
            // engine doc: add popularity to an ideology in a country
            // `add_popularity = { ideology = X popularity = N }`
            if let Val::Container(_) = m.val {
                let mut ideology = None;
                let mut delta = 0.0;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "ideology" => ideology = as_text(&f.val),
                        Some(ref k) if k == "popularity" => delta = as_f64(&f.val).unwrap_or(0.0),
                        _ => {}
                    }
                }
                if let Some(i) = ideology {
                    *st.popularity_deltas.entry(i.to_ascii_lowercase()).or_default() += delta;
                }
            }
        }
        "declare_war_on" => {
            // engine doc: declares war on specified country
            // `declare_war_on = { target = X type = … }` (target only
            // modeled — war semantics start-state)
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("target")).unwrap_or(false)
                    {
                        if let Some(t) = as_text(&f.val) {
                            st.wars_with.insert(t.to_ascii_uppercase());
                        }
                    }
                }
            }
        }
        "add_to_war" => {
            // `add_to_war = { target = X }` (also enemy = in war joins)
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    let k = f.key.as_deref().map(|k| k.to_ascii_lowercase());
                    if matches!(k.as_deref(), Some("target") | Some("enemy")) {
                        if let Some(t) = as_text(&f.val) {
                            st.wars_with.insert(t.to_ascii_uppercase());
                        }
                    }
                }
            }
        }
        "create_faction" | "create_faction_from_template" => {
            st.faction = as_text(&m.val);
        }
        "add_to_faction" => {
            if let Some(t) = as_text(&m.val) {
                st.faction_leader = Some(t.to_ascii_uppercase());
            }
        }
        "puppet" => match &m.val {
            Val::Container(_) => {
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("target")).unwrap_or(false)
                    {
                        if let Some(t) = as_text(&f.val) {
                            st.subjects
                                .insert(t.to_ascii_uppercase(), ("autonomy_puppet".into(), None));
                        }
                    }
                }
            }
            v => {
                if let Some(t) = as_text(v) {
                    st.subjects.insert(t.to_ascii_uppercase(), ("autonomy_puppet".into(), None));
                }
            }
        },
        "set_autonomy" => {
            // `set_autonomy = { target = X autonomous_state = Y
            // freedom_level = Z }` (BEL → COG colony; DEN → ICE
            // dominion — the OVERLORD's file carries it)
            if let Val::Container(_) = m.val {
                let mut target = None;
                let mut auto = "autonomy_puppet".to_string();
                let mut freedom = None;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "target" => target = as_text(&f.val),
                        Some(ref k) if k == "autonomous_state" => {
                            auto = as_text(&f.val).unwrap_or(auto)
                        }
                        Some(ref k) if k == "freedom_level" => freedom = as_f64(&f.val),
                        _ => {}
                    }
                }
                if let Some(t) = target {
                    st.subjects.insert(t.to_ascii_uppercase(), (auto, freedom));
                }
            }
        }
        "set_cosmetic_tag" => {
            st.cosmetic_tag = as_text(&m.val);
        }
        "swap_ideas" => {
            // engine doc: swap 2 ideas — remove_idea/add_idea pair
            if let Val::Container(_) = m.val {
                let mut rm = None;
                let mut add = None;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "remove_idea" => rm = as_text(&f.val),
                        Some(ref k) if k == "add_idea" => add = as_text(&f.val),
                        _ => {}
                    }
                }
                if let (Some(r), Some(a)) = (rm, add) {
                    st.idea_swaps.push((r.clone(), a.clone()));
                    if let Some(pos) = st.ideas.iter().position(|i| i.eq_ignore_ascii_case(&r)) {
                        st.ideas.remove(pos);
                    }
                    st.ideas.push(a);
                }
            }
        }
        "add_tech_bonus" => {
            if let Val::Container(_) = m.val {
                // parse (categories + bonus + uses) — the research
                // runtime consumes these (session-47 evidence)
                let mut b = TechBonus::default();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "bonus" => b.bonus = as_f64(&f.val).unwrap_or(0.0),
                        Some(ref k) if k == "uses" => b.uses = as_i64(&f.val),
                        Some(ref k) if k == "category" => {
                            if let Some(s) = as_text(&f.val) {
                                b.categories.push(s);
                            }
                        }
                        Some(ref k) if k == "categories" => {
                            if let Val::Container(_) = f.val {
                                for c in doc.elements(f.idx) {
                                    if let Some(s) = as_text(&c.val) {
                                        b.categories.push(s);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                st.tech_bonuses.push(b);
            }
        }
        "create_unit" => {
            // CCreateUnitEffect::Execute 0x100fe4de0 (session 34):
            // the inline division string + owner/count members.
            if let Val::Container(_) = m.val {
                let mut u = CreatedUnit { raw: m.idx, ..Default::default() };
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "division" => {
                            if let Some(s) = as_text(&f.val) {
                                let (name, template, exp, equip) = parse_division_string(&s);
                                u.division_name = name;
                                u.division_template = template;
                                u.start_experience_factor = exp;
                                u.start_equipment_factor = equip;
                            }
                        }
                        Some(ref k) if k == "owner" => u.owner = as_text(&f.val),
                        Some(ref k) if k == "amount" || k == "count" => u.amount = as_i64(&f.val),
                        _ => {}
                    }
                }
                st.created_units.push(u);
            }
        }
        "add_building_construction" => {
            if let Val::Container(_) = m.val {
                let mut bc = BuildingConstruction::default();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "building" => bc.building = as_text(&f.val),
                        Some(ref k) if k == "state" => bc.state = as_i64(&f.val),
                        Some(ref k) if k == "province" => bc.province = as_i64(&f.val),
                        Some(ref k) if k == "level" => bc.level = as_i64(&f.val),
                        Some(ref k) if k == "instant_build" => {
                            bc.instant_build = as_bool(&f.val).unwrap_or(true)
                        }
                        _ => {}
                    }
                }
                // ambient state scope (state-scope iterators)
                let state = bc.state.or(st.ambient_state);
                st.building_construction.push(BuildingConstruction { state, ..bc.clone() });
                st.construction_lines.push(ConstructionLine {
                    building: bc.building.clone().unwrap_or_default(),
                    state: state.unwrap_or(0),
                    level: bc.level.unwrap_or(1),
                    progress: 0.0,
                    speed: 0.0,
                    cost: 0.0, // filled by the runtime from the buildings db
                    instant_build: bc.instant_build,
                });
            }
        }
        "add_equipment_to_stockpile" => {
            // `= { type = X amount = N producer = … }` (DEN ships
            // train_equipment_1 at 1936)
            if let Val::Container(_) = m.val {
                let mut typ = None;
                let mut amount = 0i64;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "type" => typ = as_text(&f.val),
                        Some(ref k) if k == "amount" => amount = as_i64(&f.val).unwrap_or(0),
                        _ => {}
                    }
                }
                if let Some(t) = typ {
                    *st.equipment_stockpile.entry(t.to_ascii_lowercase()).or_default() += amount;
                }
            }
        }
        "create_wargoal" => {
            // `= { type = … target = TAG generator = {…} }` (GER's
            // 1939 take_state_focus vs POL)
            if let Val::Container(_) = m.val {
                let mut target = None;
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("target")).unwrap_or(false)
                    {
                        target = as_text(&f.val);
                    }
                }
                if let Some(t) = target {
                    st.wargoals.entry(t.to_ascii_uppercase()).or_insert(m.idx);
                }
            }
        }
        "add_dynamic_modifier" => {
            // `add_dynamic_modifier = { modifier = X }` (CHI 1936)
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("modifier")).unwrap_or(false)
                    {
                        if let Some(t) = as_text(&f.val) {
                            st.dynamic_modifiers.push(t);
                        }
                    }
                }
            }
        }
        "set_global_flag" => {
            if let Some(f) = as_text(&m.val) {
                st.global_flags.insert(f.to_ascii_lowercase());
            }
        }
        "set_technology" => {
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    if let (Some(t), Some(lvl)) = (&f.key, as_i64(&f.val)) {
                        st.technologies.insert(t.clone(), lvl);
                        // granted techs invest 0 points (the
                        // serializer law's granted path)
                        st.research_points.insert(t.clone(), 0.0);
                    }
                }
            }
        }
        "add_ideas" => match m.val {
            Val::Container(_) => st.ideas.extend(elements_text(doc, m.idx)),
            ref v => {
                if let Some(s) = as_text(v) {
                    st.ideas.push(s);
                }
            }
        },
        // characters: recruit from the catalog, or inline-create
        "recruit_character" => match &m.val {
            Val::Container(_) => {
                // container form carries extra fields; the id is
                // still the first element (e.g. set_character_flag
                // usage) — record the element ids
                st.roster.extend(elements_text(doc, m.idx));
            }
            v => {
                if let Some(id) = as_text(v) {
                    st.roster.push(id);
                }
            }
        },
        "create_country_leader" => {
            if let Val::Container(_) = m.val {
                let mut l = CreatedLeader::default();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "name" => l.name = as_text(&f.val),
                        Some(ref k) if k == "picture" => l.picture = as_text(&f.val),
                        Some(ref k) if k == "ideology" => l.ideology = as_text(&f.val),
                        Some(ref k) if k == "traits" => {
                            if let Val::Container(_) = f.val {
                                l.traits = elements_text(doc, f.idx);
                            }
                        }
                        _ => {}
                    }
                }
                st.created_leaders.push(l);
            }
        }
        // scalar-bodied effects
        "set_research_slots" => st.research_slots = as_i64(&m.val),
        "set_convoys" => st.convoys = as_i64(&m.val),
        "set_stability" => st.stability = as_f64(&m.val),
        "set_war_support" => st.war_support = as_f64(&m.val),
        // additive stats (e.g. GER's 1939 `add_stability = -0.05`)
        "add_stability" => st.stability = Some(st.stability.unwrap_or(0.0) + as_f64(&m.val).unwrap_or(0.0)),
        "add_war_support" => {
            st.war_support = Some(st.war_support.unwrap_or(0.0) + as_f64(&m.val).unwrap_or(0.0))
        }
        "add_political_power" => st.political_power += as_f64(&m.val).unwrap_or(0.0),
        "add_command_power" => st.command_power += as_f64(&m.val).unwrap_or(0.0),
        "set_fuel_ratio" => st.fuel_ratio = as_f64(&m.val),
        "set_grand_doctrine" | "set_sub_doctrine" => {
            if let Some(s) = as_text(&m.val) {
                st.doctrines.push(s);
            }
        }
        "set_country_flag" => {
            if let Some(s) = as_text(&m.val) {
                st.country_flags.insert(s);
            }
        }
        // Named event targets (the scope-link store). The target is the
        // current scope's country; `event_target:NAME = {…}` resolves it.
        "save_event_target_as" | "save_global_event_target_as" => {
            if let Some(name) = as_text(&m.val) {
                st.event_targets
                    .insert(name.to_ascii_lowercase(), st.tag.clone());
            }
        }
        "give_guarantee" => {
            if let Some(tag) = as_text(&m.val) {
                st.guarantees.insert(tag);
            }
        }
        // CHistoryEntry hardcoded members (sub_100221630, session 23):
        // the RTTI-named change-object family outside the effect registry
        "add_nuclear_bombs" => st.nuclear_bombs += as_i64(&m.val).unwrap_or(0),
        "starting_truck_buffer" => st.starting_trucks = as_i64(&m.val),
        "starting_train_buffer" => st.starting_trains = as_i64(&m.val),
        // Scoped-variable system (engine: CVariableEffect family,
        // CSetVariableEffect vtable 0x103282058; resolver grammar
        // sub_1009300c0 scopedvariable.cpp — var:/temp_var:/…;
        // storage = name-keyed F32 members in the country save
        // section, empirically confirmed on real saves).
        "set_variable" | "set_temp_variable" | "add_to_variable" | "add_to_temp_variable"
        | "subtract_from_variable" | "subtract_from_temp_variable" | "multiply_variable"
        | "multiply_temp_variable" | "divide_variable" | "divide_temp_variable" => {
            if let Val::Container(_) = m.val {
                for a in var_args(doc, m.idx) {
                    if let Some(v) = var_value(st, &a.value) {
                        apply_var(st, kl.as_str(), a.name, v);
                    }
                }
            }
        }
        "clamp_variable" | "clamp_temp_variable" => {
            if let Val::Container(_) = m.val {
                let mut min = None;
                let mut max = None;
                for f in doc.members(m.idx) {
                    let k = f.key.as_deref().map(|k| k.to_ascii_lowercase());
                    if k.as_deref() == Some("min") {
                        min = var_value(st, &f.val);
                    } else if k.as_deref() == Some("max") {
                        max = var_value(st, &f.val);
                    }
                }
                for a in var_args(doc, m.idx) {
                    clamp_var(st, &kl, &a.name, min, max);
                }
            }
        }
        "round_variable" | "round_temp_variable" => {
            if let Val::Container(_) = m.val {
                for name in var_names(doc, m.idx) {
                    round_var(st, &kl, &name);
                }
            }
        }
        "clear_variable" | "clear_temp_variable" => {
            let temp = kl.starts_with("clear_temp");
            if let Some(n) = as_text(&m.val) {
                if temp {
                    st.temp_variables.remove(&vkey(&n));
                } else {
                    st.variables.remove(&vkey(&n));
                }
            } else if let Val::Container(_) = m.val {
                for a in var_args(doc, m.idx) {
                    if temp {
                        st.temp_variables.remove(&vkey(&a.name));
                    } else {
                        st.variables.remove(&vkey(&a.name));
                    }
                }
            }
        }
        // Focus completion in timed history (queue item 4):
        // `complete_national_focus = <id>` — resolves against the
        // focus database; unresolved ids stay in the ledger.
        "complete_national_focus" | "unlock_national_focus" => {
            let id = as_text(&m.val);
            if let Some(id) = id {
                let resolves = cfg
                    .focus_db
                    .as_ref()
                    .map_or(false, |db| db.focus(&id).is_some());
                if resolves {
                    if kl == "complete_national_focus" {
                        st.completed_focuses.push(id);
                    } else {
                        st.unlocked_focuses.push(id);
                    }
                } else {
                    *st
                        .skipped_effects
                        .entry(format!("{kl}:{id}"))
                        .or_default() += 1;
                }
            }
        }
        // Event firing in history files:
        // `country_event = { id = X days = 30 random_days = 15 }`
        // (or scalar `country_event = X`) — engine queues the
        // event with a delay.
        "country_event" | "news_event" => {
            let (id, days) = match &m.val {
                Val::Container(_) => {
                    let mut id = None;
                    let mut days = None;
                    for f in doc.members(m.idx) {
                        match f.key.as_deref() {
                            Some("id") => id = as_text(&f.val),
                            Some("days") => days = as_i64(&f.val),
                            _ => {}
                        }
                    }
                    (id, days)
                }
                v => (as_text(v), None),
            };
            if let Some(id) = id {
                let resolves = cfg
                    .event_db
                    .as_ref()
                    .map_or(false, |db| db.get(&id).is_some());
                if resolves {
                    st.queued_events.push((id, days));
                } else {
                    *st
                        .skipped_effects
                        .entry(format!("{kl}:{id}"))
                        .or_default() += 1;
                }
            }
        }
        "decision" => {
            if let Some(d) = as_text(&m.val) {
                st.decisions.push(d);
            }
        }
        // Array variables (queue item 1, session 31): the engine
        // stores an array as a FAMILY of numbered scoped variables —
        // count at `<name>^num`, elements at `<name>^<i>` (decompiled:
        // CAddToArrayEffectImp::Execute 0x100ff2cb0 etc., and
        // empirically confirmed on real saves — see
        // analysis/decomp/scriptvm/ARRAY_VARIABLES.md).
        "add_to_array" | "add_to_temp_array" | "remove_from_array"
        | "remove_from_temp_array" | "clear_array" | "clear_temp_array"
        | "resize_array" | "resize_temp_array" => {
            exec_array(st, &kl, doc, m);
        }
        // while_loop_effect — CWhileEffect::Execute 0x100ffa070:
        // evaluate the limit, run the body, repeat; iteration cap =
        // MAX_EFFECT_ITERATION (define, "non terminated loop").
        "while_loop_effect" => {
            let Val::Container(_) = m.val else { return };
            let mut limit_idx = None;
            let mut body: Vec<_> = Vec::new();
            for f in doc.members(m.idx) {
                let Some(k) = &f.key else { continue };
                match k.to_ascii_lowercase().as_str() {
                    "limit" => limit_idx = Some(f.idx),
                    // `break = <name>` (token 0x33a7) marks the
                    // break-scope name; no shipped country history
                    // uses it — unmodeled, honestly noted here.
                    "break" => {}
                    _ => body.push(f),
                }
            }
            let mut bodies = 0i64;
            while limit_idx.map_or(Some(true), |li| eval_trigger(st, doc, li, cfg)) == Some(true) {
                if bodies > MAX_EFFECT_ITERATION {
                    *st
                        .skipped_effects
                        .entry("while_loop_effect:non-terminated".into())
                        .or_default() += 1;
                    break;
                }
                for b in &body {
                    exec_member(st, doc, b, cfg);
                }
                bodies += 1;
            }
        }
        // ---- S7 coverage batch (fidelity/script-vm) ----
        // Flag clearing (clr_country_flag / clr_global_flag).
        "clr_country_flag" => {
            if let Some(s) = as_text(&m.val) {
                st.country_flags.remove(&s);
            }
        }
        "clr_global_flag" => {
            if let Some(s) = as_text(&m.val) {
                st.global_flags.remove(&s.to_ascii_lowercase());
            }
        }
        "remove_dynamic_modifier" => {
            let name = match &m.val {
                Val::Container(_) => child_text(doc, m.idx, "modifier"),
                v => as_text(v),
            };
            if let Some(n) = name {
                st.dynamic_modifiers.retain(|d| !d.eq_ignore_ascii_case(&n));
            }
        }
        // Manpower accumulator (STATE, COUNTRY): `add_manpower = N`.
        "add_manpower" => {
            if let Some(v) = var_value(st, &m.val) {
                st.manpower += v;
            }
        }
        // Opinion / relation modifiers: `{ target = TAG modifier = X
        // days = N }` (COUNTRY scope, any target).
        "add_opinion_modifier" | "add_relation_modifier" => {
            if let Val::Container(_) = m.val {
                let mut target = None;
                let mut modifier = None;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "target" => target = as_text(&f.val),
                        Some(ref k) if k == "modifier" => modifier = as_text(&f.val),
                        _ => {}
                    }
                }
                if let (Some(t), Some(md)) = (target, modifier) {
                    let map = if kl == "add_opinion_modifier" {
                        &mut st.opinion_modifiers
                    } else {
                        &mut st.relation_modifiers
                    };
                    map.entry(t.to_ascii_uppercase()).or_default().insert(md);
                }
            }
        }
        // raw opinion value (`add_opinion = { target = TAG value = N }`)
        "add_opinion" | "set_opinion" => {
            if let Val::Container(_) = m.val {
                let mut target = None;
                let mut value = 0.0;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "target" => target = as_text(&f.val),
                        Some(ref k) if k == "value" => value = as_f64(&f.val).unwrap_or(0.0),
                        _ => {}
                    }
                }
                if let Some(t) = target {
                    *st.opinions.entry(t.to_ascii_uppercase()).or_default() += value;
                }
            }
        }
        "add_non_aggression_pact" | "non_aggression_pact" => {
            if let Some(t) = as_text(&m.val) {
                st.non_aggression_pacts.insert(t.to_ascii_uppercase());
            }
        }
        "set_government_in_exile" => {
            st.government_in_exile = as_bool(&m.val).unwrap_or(true);
        }
        // STATE-scope core/claim/transfer recorders.
        "add_core_of" | "add_state_core" => {
            if let Some(sid) = st.ambient_state {
                st.added_cores.insert(sid);
            }
        }
        "add_claim_by" => {
            if let Some(tag) = as_text(&m.val) {
                if let Some(sid) = st.ambient_state {
                    st.claims_by.entry(tag.to_ascii_uppercase()).or_default().insert(sid);
                }
            }
        }
        "transfer_state" => {
            // COUNTRY scope: scalar state id (`transfer_state = 273`)
            // transfers that state to the current country; a scope
            // link / tag transfers the ambient state to it. Container
            // form: `{ state = N target = TAG }`.
            match &m.val {
                Val::Container(_) => {
                    let mut sid = st.ambient_state;
                    let mut target = st.tag.to_ascii_uppercase();
                    for f in doc.members(m.idx) {
                        match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                            Some(ref k) if k == "state" => sid = as_i64(&f.val),
                            Some(ref k) if k == "target" || k == "country" || k == "owner" => {
                                if let Some(t) = as_text(&f.val) {
                                    target = t.to_ascii_uppercase();
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(sid) = sid {
                        st.state_transfers.push((sid, target));
                    }
                }
                v => {
                    if let Some(sid) = as_i64(v) {
                        st.state_transfers.push((sid, st.tag.to_ascii_uppercase()));
                    } else if let Some(t) = as_text(v) {
                        if let Some(sid) = st.ambient_state {
                            st.state_transfers.push((sid, t.to_ascii_uppercase()));
                        }
                    }
                }
            }
        }
        "transfer_state_to" => {
            // STATE scope: set owner and controller to a country.
            if let Some(sid) = st.ambient_state {
                if let Some(t) = as_text(&m.val) {
                    st.state_transfers.push((sid, t.to_ascii_uppercase()));
                }
            }
        }
        "annex_country" => {
            let target = match &m.val {
                Val::Container(_) => child_text(doc, m.idx, "target"),
                v => as_text(v),
            };
            if let Some(t) = target {
                st.annexed.insert(t.to_ascii_uppercase());
            }
        }
        "release" | "release_puppet" => {
            if let Some(t) = as_text(&m.val) {
                st.released.insert(t.to_ascii_uppercase());
            }
        }
        // Character bookkeeping.
        "set_character_flag" => {
            let (character, flag) = match &m.val {
                Val::Container(_) => {
                    let mut c = String::new();
                    let mut fl = None;
                    for f in doc.members(m.idx) {
                        match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                            Some(ref k) if k == "character" => c = as_text(&f.val).unwrap_or_default(),
                            Some(ref k) if k == "flag" => fl = as_text(&f.val),
                            _ => {}
                        }
                    }
                    (c, fl)
                }
                v => (String::new(), as_text(v)),
            };
            if let Some(fl) = flag {
                st.character_flags.entry(character).or_default().insert(fl);
            }
        }
        "add_trait" => {
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("trait")) {
                        if let Some(t) = as_text(&f.val) {
                            st.leader_traits.insert(t);
                        }
                    }
                }
            }
        }
        "promote_leader" => {
            let id = match &m.val {
                Val::Container(_) => child_text(doc, m.idx, "character"),
                v => as_text(v),
            };
            if let Some(id) = id {
                if !st.roster.iter().any(|r| r.eq_ignore_ascii_case(&id)) {
                    st.roster.push(id);
                }
            }
        }
        "add_country_leader_role" => {
            if let Val::Container(_) = m.val {
                let mut l = CreatedLeader::default();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "character" => l.name = as_text(&f.val),
                        Some(ref k) if k == "country_leader" => {
                            for g in doc.members(f.idx) {
                                match g.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                                    Some(ref k) if k == "ideology" => l.ideology = as_text(&g.val),
                                    Some(ref k) if k == "traits" => {
                                        if let Val::Container(_) = g.val {
                                            l.traits.extend(elements_text(doc, g.idx));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                for t in &l.traits {
                    st.leader_traits.insert(t.clone());
                }
                // NOTE: add_country_leader_role adds a ROLE to an
                // existing character; it does not create a new leader.
                // Keeping it out of `created_leaders` preserves the
                // start-state differential (the role's traits feed
                // `leader_traits` / has_country_leader).
            }
        }
        "set_nationality" => {
            let (character, target) = match &m.val {
                Val::Container(_) => {
                    let mut c = None;
                    let mut t = None;
                    for f in doc.members(m.idx) {
                        match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                            Some(ref k) if k == "character" => c = as_text(&f.val),
                            Some(ref k) if k == "target_country" => t = as_text(&f.val),
                            _ => {}
                        }
                    }
                    (c, t)
                }
                v => (None, as_text(v)),
            };
            if let Some(t) = target {
                st.nationality_changes
                    .insert(character.unwrap_or_else(|| "scope".into()), t.to_ascii_uppercase());
            }
        }
        // Event-target saves (has_event_target reads them).
        "save_event_target_as" => {
            if let Some(n) = as_text(&m.val) {
                st.event_targets.insert(n, st.tag.to_ascii_uppercase());
            }
        }
        "save_global_event_target_as" => {
            if let Some(n) = as_text(&m.val) {
                st.global_event_targets.insert(n, st.tag.to_ascii_uppercase());
            }
        }
        // Equipment variants / missions (history residue: GER 1936
        // ships create_equipment_variant ×4 and activate_mission).
        "create_equipment_variant" => {
            if let Val::Container(_) = m.val {
                if let Some(name) = child_text(doc, m.idx, "name") {
                    st.equipment_variants.push(name);
                } else if let Some(typ) = child_text(doc, m.idx, "type") {
                    st.equipment_variants.push(typ);
                }
            }
        }
        "activate_mission" => match &m.val {
            Val::Container(_) => {
                if let Some(id) = child_text(doc, m.idx, "id") {
                    st.activated_missions.push(id);
                }
            }
            v => {
                if let Some(id) = as_text(v) {
                    st.activated_missions.push(id);
                }
            }
        },
        "add_ai_strategy" => {
            if let Val::Container(_) = m.val {
                let mut typ = String::new();
                let mut id = String::new();
                let mut value = 0.0;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "type" => typ = as_text(&f.val).unwrap_or_default(),
                        Some(ref k) if k == "id" => id = as_text(&f.val).unwrap_or_default(),
                        Some(ref k) if k == "value" => value = as_f64(&f.val).unwrap_or(0.0),
                        _ => {}
                    }
                }
                if !typ.is_empty() {
                    st.ai_strategies.push((typ, id, value));
                }
            }
        }
        "set_rule" => {
            if let Val::Container(_) = m.val {
                for f in doc.members(m.idx) {
                    let Some(k) = &f.key else { continue };
                    if k.eq_ignore_ascii_case("desc") || k.eq_ignore_ascii_case("tooltip") {
                        continue;
                    }
                    if let Some(b) = as_bool(&f.val) {
                        st.rules.insert(k.to_ascii_lowercase(), b);
                    }
                }
            }
        }
        "create_ship" => {
            if let Val::Container(_) = m.val {
                let mut label = String::new();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "name" => {
                            label = as_text(&f.val).unwrap_or_default()
                        }
                        Some(ref k) if k == "type" && label.is_empty() => {
                            label = as_text(&f.val).unwrap_or_default()
                        }
                        _ => {}
                    }
                }
                if !label.is_empty() {
                    st.created_ships.push(label);
                }
            }
        }
        "add_offsite_building" => {
            if let Val::Container(_) = m.val {
                let mut typ = String::new();
                let mut level = 1i64;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "type" || k == "building" => {
                            typ = as_text(&f.val).unwrap_or_default()
                        }
                        Some(ref k) if k == "level" => level = as_i64(&f.val).unwrap_or(1),
                        _ => {}
                    }
                }
                if !typ.is_empty() {
                    st.offsite_buildings.push((typ, level));
                }
            }
        }
        "add_resource" => {
            if let Val::Container(_) = m.val {
                let mut typ = None;
                let mut amount = 0i64;
                let mut sid = st.ambient_state;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "type" => typ = as_text(&f.val),
                        Some(ref k) if k == "amount" => amount = as_i64(&f.val).unwrap_or(0),
                        Some(ref k) if k == "state" => sid = as_i64(&f.val).or(sid),
                        _ => {}
                    }
                }
                if let (Some(t), Some(sid)) = (typ, sid) {
                    *st.state_resources
                        .entry(sid)
                        .or_default()
                        .entry(t.to_ascii_lowercase())
                        .or_default() += amount;
                }
            }
        }
        // `random = { chance = N <effects…> }` (documentation: execute
        // the children with N% chance). Deterministic model of the
        // engine RNG (see roll01).
        "random" => {
            if let Val::Container(_) = m.val {
                let mut chance = 100.0f64;
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("chance")) {
                        chance = as_f64(&f.val).unwrap_or(100.0);
                    }
                }
                if roll01(m.idx, &st.tag) * 100.0 < chance {
                    for f in doc.members(m.idx).collect::<Vec<_>>() {
                        if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("chance")) {
                            continue;
                        }
                        exec_member(st, doc, &f, cfg);
                    }
                }
            }
        }
        // `random_list = { <weight> = { … } … }` (weighted pick).
        "random_list" => {
            if let Val::Container(_) = m.val {
                let mut branches: Vec<(f64, u32)> = Vec::new();
                let mut total = 0.0;
                for f in doc.members(m.idx) {
                    let Some(k) = &f.key else { continue };
                    let kl2 = k.to_ascii_lowercase();
                    if kl2 == "log" || kl2 == "seed" {
                        continue;
                    }
                    let Ok(w) = k.parse::<f64>() else { continue };
                    if w <= 0.0 || !matches!(f.val, Val::Container(_)) {
                        continue;
                    }
                    total += w;
                    branches.push((total, f.idx));
                }
                if total > 0.0 {
                    let roll = roll01(m.idx, &st.tag) * total;
                    if let Some((_, idx)) = branches.iter().find(|(cum, _)| roll < *cum) {
                        exec_effects(st, doc, *idx, cfg);
                    }
                }
            }
        }
        // `for_each_loop = { array = A value = v index = i break = b … }`
        // (documentation: iterate an array; current value/index in temp
        // variables; a non-zero break variable stops the loop).
        "for_each_loop" | "for_each_scope_loop" => {
            if let Val::Container(_) = m.val {
                let mut array = None;
                let mut value_name = "v".to_string();
                let mut index_name = "i".to_string();
                let mut break_name = "break".to_string();
                let mut body: Vec<cw_parser::reader::Member> = Vec::new();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "array" => array = as_text(&f.val),
                        Some(ref k) if k == "value" => {
                            value_name = as_text(&f.val).unwrap_or(value_name)
                        }
                        Some(ref k) if k == "index" => {
                            index_name = as_text(&f.val).unwrap_or(index_name)
                        }
                        Some(ref k) if k == "break" => {
                            break_name = as_text(&f.val).unwrap_or(break_name)
                        }
                        Some(ref k) if k == "tooltip" => {}
                        _ => body.push(f),
                    }
                }
                let Some(array) = array else { return };
                let elems = st.array(&array);
                for (i, elem) in elems.iter().enumerate() {
                    st.temp_variables.insert(vkey(&value_name), *elem);
                    st.temp_variables.insert(vkey(&index_name), i as f64);
                    for b in &body {
                        exec_member(st, doc, b, cfg);
                    }
                    let br = st.temp_variables.get(&vkey(&break_name)).copied().unwrap_or(0.0);
                    if br != 0.0 {
                        break;
                    }
                }
            }
        }
        // `meta_effect = { text = {…template…} PARAM = value … }`
        // (documentation: build script text from a template and run it).
        "meta_effect" => {
            if let Val::Container(_) = m.val {
                let mut text_idx = None;
                let mut params: BTreeMap<String, String> = BTreeMap::new();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "text" => text_idx = Some(f.idx),
                        Some(ref k) if k == "debug" => {}
                        Some(k) => {
                            if let Some(v) = as_text(&f.val) {
                                params.insert(k.to_ascii_uppercase(), v);
                            }
                        }
                        None => {}
                    }
                }
                let Some(text_idx) = text_idx else { return };
                if let Some(script) = serialize_with_params(doc, text_idx, &params) {
                    let bytes = script.as_bytes().to_vec();
                    if let Ok(parsed) = cw_parser::text::parse(&bytes, 0) {
                        let sub = Doc {
                            path: "<meta_effect>".into(),
                            data: bytes,
                            nodes: parsed.nodes,
                            strkeys: parsed.strkeys,
                            binkeys: Vec::new(),
                            fmt: cw_parser::Format::Text,
                            start: 0,
                            tokens: cw_tokens::Tokens::default(),
                        };
                        exec_effects(st, &sub, 0, cfg);
                    } else {
                        *st.skipped_effects
                            .entry("meta_effect:unparseable".into())
                            .or_default() += 1;
                    }
                } else {
                    *st.skipped_effects
                        .entry("meta_effect:unresolved-param".into())
                        .or_default() += 1;
                }
            }
        }
        // State-scope iterators over the whole map (state facts
        // snapshot supplies the ids; deterministic pick for random).
        "every_state" | "random_state" | "every_owned_state_or_default" => {
            let Val::Container(_) = m.val else { return };
            let ids: Vec<i64> = match &cfg.state_facts {
                Some(facts) => facts.buildings.keys().copied().collect(),
                None => st.owned_states.iter().copied().collect(),
            };
            let picked: Vec<i64> = if kl.starts_with("every") {
                ids
            } else {
                ids.first().copied().into_iter().collect()
            };
            for id in picked {
                let prev = st.ambient_state.replace(id);
                let mut limit_ok = true;
                let hm = HotM::new(doc, &m);
                for f in hm.kids() {
                    if f.key.map_or(false, |k| k.eq_ignore_ascii_case("limit")) {
                        if let Some(facts) = &cfg.state_facts {
                            if let Some(sf) = facts.buildings.get(&id) {
                                for cond in f.kids() {
                                    match eval_state_member(sf, facts, id, &cond) {
                                        Some(true) => {}
                                        _ => {
                                            limit_ok = false;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if limit_ok {
                    for f in doc.members(m.idx).collect::<Vec<_>>() {
                        let ctl = f.key.as_deref().map(|k| {
                            let k = k.to_ascii_lowercase();
                            k == "limit" || k == "tooltip" || k == "prioritize"
                                || k == "random_select_amount" || k == "display_individual_scopes"
                        });
                        if ctl.unwrap_or(false) {
                            continue;
                        }
                        exec_member(st, doc, &f, cfg);
                    }
                }
                st.ambient_state = prev;
            }
        }
        // honesty ledger: unmodeled effects vs scope blocks
        _ => {
            // the engine's own keyword surface decides: a registered
            // keyword is an effect we do not (yet) model
            let registered = cfg
                .effects
                .by_name(cw_script::KeywordKind::Effect, &kl)
                .is_some()
                || cfg
                    .effects
                    .by_name(cw_script::KeywordKind::Trigger, &kl)
                    .is_some();
            if registered {
                *st.skipped_effects.entry(kl).or_default() += 1;
                return;
            }
            // state-id scope block (`323 = {…}`) — MINIMAL state
            // execution: `set_state_flag` members are recorded
            // (BUL ships 6; the rest stays in the scope ledger)
            if key.chars().all(|c| c.is_ascii_digit()) {
                *st.scope_blocks.entry("state".into()).or_default() += 1;
                if let Val::Container(_) = m.val {
                    if let Ok(sid) = key.parse::<i64>() {
                        for f in doc.members(m.idx) {
                            if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("set_state_flag")).unwrap_or(false)
                            {
                                if let Some(flag) = as_text(&f.val) {
                                    st.state_flags
                                        .entry(sid)
                                        .or_default()
                                        .insert(flag.to_ascii_lowercase());
                                }
                            }
                        }
                    }
                }
                return;
            }
            // tag scope block (`ITA = {…}` / lowercase variants)
            if key.len() == 3 && key.chars().all(|c| c.is_ascii_alphabetic()) {
                *st.scope_blocks.entry("tag".into()).or_default() += 1;
                return;
            }
            // character scope block (`SOV_lev_trotsky = {…}`).
            // NOTE: scripted-effect names with a tag prefix
            // (ita_set_up_…_effect) are indistinguishable
            // syntactically and land here too — both are honestly
            // "not executed".
            if key.contains('_')
                && key.split('_').next().map_or(false, |p| {
                    p.len() == 3 && p.chars().all(|c| c.is_ascii_alphabetic())
                })
            {
                *st.scope_blocks.entry("character".into()).or_default() += 1;
                return;
            }
            // unknown / scripted / legacy (set_convoys is modeled;
            // starting_train_buffer etc. are legacy effects)
            *st.skipped_effects.entry(kl).or_default() += 1;
        }
    }
}

/// Evaluate ONE trigger member (`has_dlc = "…"`,
/// `has_start_date < 1939.1.1`, `NOT = {…}`, `or = {…}`, …).
/// `None` = unmodeled trigger (recorded, parent block honestly
/// skipped).
/// Hot-path member view: BORROWED key + direct doc accessors —
/// zero allocation per trigger member (the owned-Member path
/// allocated a String key + a decoded Val per member; the profile
/// showed the evaluator at 86% of runtime).
#[derive(Clone, Copy)]
pub struct HotM<'a> {
    doc: &'a Doc,
    pub idx: u32,
    pub key: Option<&'a str>,
    pub op: u16,
}

impl<'a> HotM<'a> {
    pub fn new(doc: &'a Doc, m: &'a cw_parser::reader::Member) -> HotM<'a> {
        HotM { doc, idx: m.idx, key: m.key.as_deref(), op: m.op.lexeme() }
    }
    pub fn text(&self) -> Option<&'a str> {
        self.doc.val_str(self.idx)
    }
    pub fn num(&self) -> Option<f64> {
        self.doc.val_num(self.idx)
    }
    pub fn boolean(&self) -> Option<bool> {
        self.doc.val_bool(self.idx)
    }
    pub fn int(&self) -> Option<i64> {
        self.doc.val_int(self.idx)
    }
    pub fn is_container(&self) -> bool {
        self.doc.is_container(self.idx)
    }
    pub fn doc(&self) -> &'a Doc {
        self.doc
    }
    /// The children as HotM views (borrowed iteration).
    pub fn kids(&self) -> impl Iterator<Item = HotM<'a>> {
        let doc = self.doc;
        doc.members_ro(self.idx).map(move |r| HotM { doc, idx: r.idx, key: r.key, op: r.op })
    }
}

/// Variable-value resolution for a hot member (rare — may be a
/// `var:` reference; the owned Val decode is acceptable here).
fn var_value_idx(st: &CountryState, m: &HotM<'_>) -> Option<f64> {
    var_value(st, &m.doc().decode(m.idx))
}

/// The READ-ONLY trigger core (no honesty-ledger writes — usable
/// against PEER states; the ledger wrapper below re
pub(crate) fn eval_one_ro(
    st: &CountryState,
    doc: &Doc,
    m: HotM<'_>,
    cfg: &ExecConfig,
) -> Option<bool> {
    // borrowed key + lazy lowercase (allocation only for rare
    // uppercase keys — the 95%-lowercase shipped surface allocates
    // nothing)
    let Some(key) = m.key else { return Some(true) };
    let klbuf;
    let kl: &str = if key.bytes().all(|b| b.is_ascii_lowercase()) {
        key
    } else {
        klbuf = key.to_ascii_lowercase();
        &klbuf
    };
    match kl {
        // ---- S7 country-identity / relation triggers (session-34
        // census top-30; docs from the engine's own registry) ----
        "original_tag" | "tag" => {
            // engine docs: original_tag = "original tag is (for civil
            // wars checks)"; tag = the scope's tag
            let want = m.text()?;
            Some(st.tag.eq_ignore_ascii_case(&want))
        }
        "has_cosmetic_tag" => {
            // engine doc: has_cosmetic_tag = INS1
            let want = m.text()?;
            Some(st.cosmetic_tag.as_deref().map_or(false, |c| c.eq_ignore_ascii_case(&want)))
        }
        "has_government" => {
            // engine doc: does country government (ruling party)
            // belong to ideology group. Ideology-group membership is
            // an S7 ideology-db lookup (open); direct ideology names
            // compare exactly (the dominant shipped form).
            let want = m.text()?;
            Some(
                st.politics
                    .as_ref()
                    .map_or(false, |p| p.ruling_party.eq_ignore_ascii_case(&want)),
            )
        }
        "has_idea" => Some(st.ideas.iter().any(|i| {
            m.text().map_or(false, |w| i.eq_ignore_ascii_case(w))
        })),
        "has_tech" => {
            let want = m.text()?;
            Some(st.technologies.get(want).copied().unwrap_or(0) > 0)
        }
        "has_country_flag" => {
            let want = m.text()?;
            Some(st.country_flags.contains(&want.to_ascii_lowercase()))
        }
        "has_global_flag" => {
            // the engine's global flag store is world-level; our
            // model records set_global_flag per country — check the
            // country's own set (the reward/focus surface mostly
            // sets and checks its own globals)
            let want = m.text()?;
            Some(st.global_flags.contains(&want.to_ascii_lowercase()))
        }
        "has_civil_war" => {
            // false at a fresh start and until the civil-war
            // machinery spins up in-play (session-43 start-state
            // evidence: no revolutionary_tag ships anywhere)
            Some(false)
        }
        "owns_state" | "controls_state" => {
            // two shipped forms: `owns_state = <id>` and
            // `owns_state = { state = <id> }` (1936: controller ==
            // owner)
            let id = if m.is_container() {
                m.kids()
                    .find(|f| f.key.map_or(false, |k| k.eq_ignore_ascii_case("state")))
                    .and_then(|f| f.int())?
            } else {
                m.int()?
            };
            Some(st.owned_states.contains(&id))
        }
        "country_exists" => {
            // tag against the world's registry snapshot (the runner
            // threads the tag set through ExecConfig)
            let want = m.text()?;
            Some(cfg.known_tags.contains(&want.to_ascii_uppercase()))
        }
        // `exists = yes` (the current country) or `exists = TAG`.
        "exists" => {
            if let Some(b) = m.boolean() {
                Some(b)
            } else {
                let want = m.text()?;
                Some(cfg.known_tags.contains(&want.to_ascii_uppercase()))
            }
        }
        "date" => {
            // `date > 1938.1.1` — the CURRENT game date (the tick
            // runtime threads it; the bulk/setup pass uses the
            // bookmark date — session-46 runtime)
            let d = m.text().and_then(GameDate::parse)?;
            let now = cfg.current_date.unwrap_or(cfg.start_date);
            Some(match cw_parser::reader::Op::from_lexeme(m.op) {
                cw_parser::reader::Op::LessThan => now < d,
                cw_parser::reader::Op::GreaterThan => now > d,
                cw_parser::reader::Op::Equal => now == d,
                _ => false,
            })
        }
        "has_completed_focus" => {
            let want = m.text()?;
            Some(st.completed_focuses.iter().any(|f| f.eq_ignore_ascii_case(&want)))
        }
        "has_war" => {
            // yes/no form; wars_with non-empty
            Some(st.wars_with.is_empty() != m.boolean().unwrap_or(true))
        }
        "has_war_with" => {
            let want = m.text()?;
            Some(st.wars_with.contains(&want.to_ascii_uppercase()))
        }
        "is_faction_leader" => Some(st.faction.is_some() == m.boolean().unwrap_or(true)),
        "has_dlc" => {
            let name = m.text()?;
            Some(cfg.dlcs.contains(name))
        }
        // Arms Against Tyranny shortcut (`has_aat = yes`)
        "has_aat" => {
            m.boolean().map(|b| b && cfg.dlcs.contains("Arms Against Tyranny"))
        }
        // start-date comparison (`has_start_date < 1939.1.1`)
        "has_start_date" => {
            let d = m.text().and_then(GameDate::parse)?;
            match cw_parser::reader::Op::from_lexeme(m.op) {
                cw_parser::reader::Op::LessThan => Some(cfg.start_date < d),
                cw_parser::reader::Op::GreaterThan => Some(cfg.start_date > d),
                cw_parser::reader::Op::Equal => Some(cfg.start_date == d),
                _ => None, // ledgered by the evaluating wrapper
            }
        }
        // game rule (historical focus; default ON)
        "is_historical_focus_on" => Some(cfg.historical_focus),
        // per-country order-dependent state
        "has_character" => {
            let id = m.text()?;
            Some(st.roster.iter().any(|r| r == &id))
        }
        "has_guaranteed" => {
            let tag = m.text()?;
            Some(st.guarantees.contains(tag))
        }
        // scoped-variable triggers (resolver sub_1009300c0; save
        // storage empirically confirmed — see effects above)
        "has_variable" => {
            let name = m.text()?;
            Some(st.variables.contains_key(&vkey(&name)))
        }
        "has_temp_variable" => {
            let name = m.text()?;
            Some(st.temp_variables.contains_key(&vkey(&name)))
        }
        "check_variable" | "check_temp_variable" => {
            let true = m.is_container() else { return None };
            // engine grammar (var_args): `var = X` + `value = N` (the
            // long pair) or the shorthand `X = N` (name = operand,
            // FIRST such member in document order); left = the
            // VARIABLE's stored value, right = the operand (which
            // may itself be a var ref — var_value resolves refs)
            let mut compare = String::from("less_than"); // engine default
            let mut min: Option<f64> = None;
            let mut max: Option<f64> = None;
            let mut long_name: Option<&str> = None;
            let mut long_right: Option<f64> = None;
            let mut short: Option<(&str, f64)> = None;
            for f in m.kids() {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("compare") {
                    compare = doc.val_str(f.idx)?.to_ascii_lowercase();
                } else if k.eq_ignore_ascii_case("min") {
                    min = var_value_idx(st, &f);
                } else if k.eq_ignore_ascii_case("max") {
                    max = var_value_idx(st, &f);
                } else if k.eq_ignore_ascii_case("var") {
                    long_name = f.text();
                } else if k.eq_ignore_ascii_case("value") || k.eq_ignore_ascii_case("which") {
                    long_right = var_value_idx(st, &f);
                } else if !VAR_CONTROL_KEYS.contains(&k.to_ascii_lowercase().as_str())
                    && short.is_none()
                {
                    if let Some(v) = var_value_idx(st, &f) {
                        short = Some((k, v));
                    }
                }
            }
            let (aname, right): (&str, f64) = match (long_name, long_right) {
                (Some(n), Some(r)) => (n, r),
                _ => match short {
                    Some((n, r)) => (n, r),
                    None => return None,
                },
            };
            let aname = vkey(aname);
            // unset variables read 0 (engine semantics; the 170k-skip
            // census class was missing-variable reads)
            let left = if kl == "check_temp_variable" {
                st.temp_variables.get(&aname).copied()
            } else {
                st.variables
                    .get(&aname)
                    .or_else(|| st.temp_variables.get(&aname))
                    .copied()
            }
            .unwrap_or(0.0);
            let cmp = match compare.as_str() {
                "less_than" => left < right,
                "greater_than" => left > right,
                "equals" | "equal" => left == right,
                "not_equals" | "not_equals_or_no_variable" => left != right,
                "greater_than_or_equals" => left >= right,
                "less_than_or_equals" => left <= right,
                _ => return None,
            };
            let window = match (min, max) {
                (Some(lo), Some(hi)) => left >= lo && left <= hi,
                (Some(lo), None) => left >= lo,
                (None, Some(hi)) => left <= hi,
                _ => true,
            };
            Some(cmp && window)
        }
        "not" => match m.is_container() {
            true => Some(!eval_trigger_ro(st, doc, m.idx, cfg)?),
            _ => Some(true),
        },
        "and" => match m.is_container() {
            true => eval_trigger_ro(st, doc, m.idx, cfg),
            _ => Some(true),
        },
        "or" => match m.is_container() {
            true => {
                // OR semantics: any member true wins; unknown member
                // only matters if nothing matched
                let mut any = false;
                let mut unknown = false;
                for f in m.kids() {
                    match eval_one_ro(st, doc, f, cfg) {
                        Some(true) => any = true,
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                if any {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        "always" => Some(m.boolean().unwrap_or(true)),
        // ROOT/THIS/PREV scope links — country-context: the
        // evaluating country's own state
        "root" | "this" | "prev" => match m.is_container() {
            true => {
                let mut result = true;
                for im in m.kids() {
                    result &= eval_one_ro(st, doc, im, cfg)?;
                }
                Some(result)
            }
            _ => Some(true),
        },
        // ---- session-48 peer/relation batch ----
        "is_subject" => {
            let yes = m.boolean().unwrap_or(true);
            Some(st.overlord.is_some() == yes)
        }
        "is_subject_of" => {
            let want = m.text()?;
            Some(st.overlord.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&want)))
        }
        "has_event_target" => {
            let want = m.text()?;
            Some(st.event_targets.contains_key(&want.to_ascii_lowercase()))
        }
        "has_defensive_war" => {
            let yes = m.boolean().unwrap_or(true);
            Some(!st.defensive_wars.is_empty() == yes)
        }
        // container form: { trait = X } / { ideology = Y } — the
        // country-leader trait surface
        "has_country_leader" => match m.is_container() {
            true => {
                let mut want_trait = None;
                let mut want_ideo = None;
                for f in m.kids() {
                    match f.key {
                        Some(k) if k.eq_ignore_ascii_case("trait") => want_trait = f.text(),
                        Some(k) if k.eq_ignore_ascii_case("ideology") => want_ideo = f.text(),
                        _ => {}
                    }
                }
                let trait_ok = want_trait
                    .map(|t| st.leader_traits.iter().any(|x| x.eq_ignore_ascii_case(&t)))
                    .unwrap_or(true);
                let ideo_ok = want_ideo
                    .map(|i| {
                        st.politics
                            .as_ref()
                            .map(|p| p.ruling_party.eq_ignore_ascii_case(&i))
                            .unwrap_or(false)
                    })
                    .unwrap_or(true);
                Some(trait_ok && ideo_ok)
            }
            _ => {
                let want = m.text()?;
                Some(
                    st.created_leaders.iter().any(|l| {
                        l.name
                            .as_deref()
                            .map_or(false, |n| n.eq_ignore_ascii_case(&want))
                    }) || st.roster.iter().any(|r| r.eq_ignore_ascii_case(&want)),
                )
            }
        },
        // transparent wrappers (triggers.rs parity): evaluate the
        // wrapped members
        "hidden_trigger" | "custom_trigger_tooltip" | "hidden_append_to_tooltip" => {
            match m.is_container() {
                true => eval_trigger_ro(st, doc, m.idx, cfg),
                _ => Some(true),
            }
        }
        // trigger-form `if = { limit = {…} … }` — the conditional
        // trigger (limit first; the body's members AND)
        "if" => match m.is_container() {
            true => {
                let mut limit = None;
                let mut body: Vec<_> = Vec::new();
                for f in m.kids() {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "limit" => limit = Some(f.idx),
                        Some(ref k) if k == "else" || k == "else_if" => {}
                        _ => body.push(f),
                    }
                }
                let gate = match limit {
                    Some(l) => eval_trigger_ro(st, doc, l, cfg)?,
                    None => true,
                };
                if gate {
                    let mut r = true;
                    for f in body {
                        r &= eval_one_ro(st, doc, f, cfg)?;
                    }
                    Some(r)
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        // any_other_country / any_country / any_enemy_country — the
        // peer iterators (inner triggers evaluated against each
        // peer; peers absent → None)
        "any_other_country" | "any_country" | "any_enemy_country" => match m.is_container() {
            true => {
                let Some(peers) = &cfg.peers else { return None };
                let mut any = false;
                let mut unknown = false;
                for (tag, peer) in peers.iter() {
                    if kl == "any_other_country" && *tag == st.tag {
                        continue;
                    }
                    if kl == "any_enemy_country" && !st.wars_with.contains(tag) {
                        continue;
                    }
                    match eval_trigger_ro(peer, doc, m.idx, cfg) {
                        Some(true) => {
                            any = true;
                            break;
                        }
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                // any_country includes SELF
                if kl == "any_country" && eval_trigger_ro(st, doc, m.idx, cfg) == Some(true) {
                    any = true;
                }
                if any {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        // ideology-popularity comparison triggers (session-38
        // triggers.rs parity): `communism > 0.4` checks that
        // ideology's popularity
        "democratic" | "communism" | "fascism" | "neutrality" => {
            let have = st
                .popularities
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&kl))
                .map(|(_, v)| *v)
                .unwrap_or(0.0)
                + st
                    .popularity_deltas
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&kl))
                    .map(|(_, v)| *v)
                    .unwrap_or(0.0);
            let want = m.num()?;
            Some(match cw_parser::reader::Op::from_lexeme(m.op) {
                cw_parser::reader::Op::GreaterThan => have > want,
                cw_parser::reader::Op::LessThan => have < want,
                cw_parser::reader::Op::Equal => (have - want).abs() < 1e-9,
                _ => have > want,
            })
        },
        // is_major — the set_major flag (the industry-based
        // promotion is the engine's implicit rule, unmodeled)
        "is_major" => {
            let yes = m.boolean().unwrap_or(true);
            Some(st.major.unwrap_or(false) == yes)
        },
        // has_idea_with_trait = { trait = X } — via the idea-trait
        // index (cfg; built from common/ideas)
        "has_idea_with_trait" => match m.is_container() {
            true => {
                let mut want = None;
                for f in m.kids() {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "trait" => want = f.text(),
                        _ => {}
                    }
                }
                let Some(want) = want else { return None };
                let Some(ideas) = cfg.idea_trait_index.get(&want.to_ascii_lowercase()) else {
                    return None;
                };
                Some(st.ideas.iter().any(|i| ideas.iter().any(|n| n.eq_ignore_ascii_case(i))))
            }
            // value form: `has_idea_with_trait = fascist_demagogue`
            _ => {
                let want = m.text()?;
                let Some(ideas) = cfg.idea_trait_index.get(&want.to_ascii_lowercase()) else {
                    return None;
                };
                Some(st.ideas.iter().any(|i| ideas.iter().any(|n| n.eq_ignore_ascii_case(i))))
            }
        },
        // has_full_control_of_state (country form: value = STATE ID;
        // session-42 semantics)
        "has_full_control_of_state" => {
            let id = if m.is_container() {
                m.kids()
                    .find(|f| f.key.map_or(false, |k| k.eq_ignore_ascii_case("state")))
                    .and_then(|f| f.int())?
            } else {
                m.int()?
            };
            Some(st.owned_states.contains(&id))
        }
        // has_capitulated — start-state semantics (session 43/44:
        // false until the surrender machinery runs in-play; ITA-ETH
        // unresolved at 1936)
        "has_capitulated" => {
            let yes = m.boolean().unwrap_or(true);
            Some(false == yes)
        }
        // any_owned_state = {…} — iterator over the country's owned
        // states; the state-scope inner members (building-level
        // compares: `air_base > 3`) evaluate against the state
        // facts (cfg); non-state members → honest None
        "any_owned_state" => match m.is_container() {
            true => {
                let Some(facts) = &cfg.state_facts else { return None };
                let mut any = false;
                let mut unknown = false;
                for id in &st.owned_states {
                    let Some(sf) = facts.buildings.get(id) else { continue };
                    let mut r = true;
                    let mut unk = false;
                    for f in m.kids() {
                        match eval_state_member(sf, facts, *id, &f) {
                            Some(true) => {}
                            Some(false) => r = false,
                            None => {
                                unk = true;
                                r = false;
                            }
                        }
                    }
                    if r && !unk {
                        any = true;
                        break;
                    }
                    if unk {
                        unknown = true;
                    }
                }
                if any {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        // has_navy_size = { value > N } — the ship count
        "has_navy_size" => match m.is_container() {
            true => {
                let mut want = None;
                let mut op = cw_parser::reader::Op::from_lexeme(m.op);
                for f in m.kids() {
                    if f.key.map_or(false, |k| k.eq_ignore_ascii_case("value")) {
                        want = f.num();
                        let fop = cw_parser::reader::Op::from_lexeme(f.op);
                        if fop != cw_parser::reader::Op::Equal {
                            op = fop;
                        }
                    }
                }
                let Some(want) = want else { return None };
                let have = st.navy_size as f64;
                Some(match op {
                    cw_parser::reader::Op::GreaterThan => have > want,
                    cw_parser::reader::Op::LessThan => have < want,
                    _ => (have - want).abs() < 1e-9,
                })
            }
            _ => None,
        },
        // ---- S7 coverage batch (fidelity/script-vm) ----
        // `count_triggers = { amount = N <trigger> … }`: true when at
        // least N sub-triggers hold (documentation/triggers).
        "count_triggers" => match m.is_container() {
            true => {
                let mut amount = 1i64;
                let mut count = 0i64;
                let mut unknown = false;
                for f in m.kids() {
                    if f.key.map_or(false, |k| k.eq_ignore_ascii_case("amount")) {
                        amount = f.int().unwrap_or(1);
                        continue;
                    }
                    match eval_one_ro(st, doc, f, cfg) {
                        Some(true) => count += 1,
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                if count >= amount {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        // `any_of = { array = A value = v <trigger> }` (array loop; the
        // shorthand form is OR over the members).
        "any_of" => match m.is_container() {
            true => {
                let mut array = None;
                let mut value_name = "value".to_string();
                let mut index_name = "index".to_string();
                let mut body: Vec<HotM<'_>> = Vec::new();
                for f in m.kids() {
                    match f.key.map(|k| k.to_ascii_lowercase()).as_deref() {
                        Some("array") => array = f.text(),
                        Some("value") => value_name = f.text().map(|s| s.to_string()).unwrap_or(value_name),
                        Some("index") => index_name = f.text().map(|s| s.to_string()).unwrap_or(index_name),
                        Some("tooltip") => {}
                        _ => body.push(f),
                    }
                }
                match array {
                    Some(array) => {
                        let elems = st.array(&array);
                        let mut any = false;
                        let mut unknown = false;
                        for (i, elem) in elems.iter().enumerate() {
                            let mut tmp = st.clone();
                            tmp.temp_variables.insert(vkey(&value_name), *elem);
                            tmp.temp_variables.insert(vkey(&index_name), i as f64);
                            let mut all_true = true;
                            for b in &body {
                                match eval_one_ro(&tmp, doc, *b, cfg) {
                                    Some(true) => {}
                                    Some(false) => {
                                        all_true = false;
                                        break;
                                    }
                                    None => {
                                        unknown = true;
                                        all_true = false;
                                        break;
                                    }
                                }
                            }
                            if all_true {
                                any = true;
                                break;
                            }
                        }
                        if any {
                            Some(true)
                        } else if unknown {
                            None
                        } else {
                            Some(false)
                        }
                    }
                    None => {
                        let mut any = false;
                        let mut unknown = false;
                        for b in body {
                            match eval_one_ro(st, doc, b, cfg) {
                                Some(true) => any = true,
                                Some(false) => {}
                                None => unknown = true,
                            }
                        }
                        if any {
                            Some(true)
                        } else if unknown {
                            None
                        } else {
                            Some(false)
                        }
                    }
                }
            }
            _ => Some(true),
        },
        // `is_guaranteed_by = TAG` (reverse guarantee index).
        "is_guaranteed_by" => {
            let want = m.text()?;
            let me = st.tag.to_ascii_uppercase();
            match &cfg.peers {
                Some(peers) => Some(
                    peers
                        .get(&want.to_ascii_uppercase())
                        .map_or(false, |p| p.guarantees.contains(&me)),
                ),
                None => None,
            }
        }
        // `is_claimed_by = TAG` (state scope approximated by the
        // country's claimed-state set intersecting our owned states).
        "is_claimed_by" => {
            let want = m.text()?.to_ascii_uppercase();
            match &cfg.peers {
                Some(peers) => {
                    let claims = peers.get(&want).map(|p| &p.claims_by).cloned().unwrap_or_default();
                    let claimed: std::collections::BTreeSet<i64> =
                        claims.values().flatten().copied().collect();
                    Some(claimed.iter().any(|sid| st.owned_states.contains(sid)))
                }
                None => None,
            }
        }
        // `any_country_with_original_tag = { original_tag_to_check = X … }`
        "any_country_with_original_tag" => match m.is_container() {
            true => {
                let Some(peers) = &cfg.peers else { return None };
                let mut want = None;
                let mut body: Vec<HotM<'_>> = Vec::new();
                for f in m.kids() {
                    match f.key.map(|k| k.to_ascii_lowercase()).as_deref() {
                        Some("original_tag_to_check") | Some("tag") => want = f.text(),
                        Some("tooltip") => {}
                        _ => body.push(f),
                    }
                }
                let Some(want) = want else { return None };
                let mut any = false;
                let mut unknown = false;
                for (tag, peer) in peers.iter() {
                    if !tag.eq_ignore_ascii_case(&want) {
                        continue;
                    }
                    let mut all_true = true;
                    for b in &body {
                        match eval_one_ro(peer, doc, *b, cfg) {
                            Some(true) => {}
                            Some(false) => {
                                all_true = false;
                                break;
                            }
                            None => {
                                unknown = true;
                                all_true = false;
                                break;
                            }
                        }
                    }
                    if all_true {
                        any = true;
                        break;
                    }
                }
                if any {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        // `all_other_country = { … }` / `all_country = { … }`: AND over
        // the peer snapshot (self excluded for all_other_country).
        "all_other_country" | "all_country" => match m.is_container() {
            true => {
                let Some(peers) = &cfg.peers else { return None };
                let mut result = true;
                let mut unknown = false;
                for (tag, peer) in peers.iter() {
                    if kl == "all_other_country" && *tag == st.tag.to_ascii_uppercase() {
                        continue;
                    }
                    for b in m.kids() {
                        match eval_one_ro(peer, doc, b, cfg) {
                            Some(true) => {}
                            Some(false) => {
                                result = false;
                                break;
                            }
                            None => {
                                unknown = true;
                                result = false;
                                break;
                            }
                        }
                    }
                    if !result {
                        break;
                    }
                }
                if result {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(true),
        },
        // `has_event_target = NAME` (current or global event targets).
        "has_event_target" => {
            let want = m.text()?;
            let local = st.event_targets.keys().any(|k| k.eq_ignore_ascii_case(&want));
            let global = cfg.peers.as_ref().map_or(false, |peers| {
                peers.values().any(|p| {
                    p.global_event_targets.keys().any(|k| k.eq_ignore_ascii_case(&want))
                })
            });
            Some(local || global)
        }
        // numeric comparisons against the executed state.
        "command_power" => {
            let want = m.num()?;
            Some(cmp_f64(st.command_power, want, m.op))
        }
        "fuel_ratio" => {
            let want = m.num()?;
            Some(cmp_f64(st.fuel_ratio.unwrap_or(0.0), want, m.op))
        }
        "has_army_experience" => {
            let want = m.num()?;
            let have = st.experience.get("army").copied().unwrap_or(0.0);
            Some(cmp_f64(have, want, m.op))
        }
        "political_power_growth" => {
            let want = m.num()?;
            Some(cmp_f64(st.political_power_growth, want, m.op))
        }
        "has_political_power" => {
            let want = m.num()?;
            Some(cmp_f64(st.political_power, want, m.op))
        }
        // `has_opinion_modifier = { target = X modifier = Y }` or
        // scalar (any target).
        "has_opinion_modifier" => match m.is_container() {
            true => {
                let mut target = None;
                let mut modifier = None;
                for f in m.kids() {
                    match f.key.map(|k| k.to_ascii_lowercase()).as_deref() {
                        Some("target") => target = f.text(),
                        Some("modifier") => modifier = f.text(),
                        _ => {}
                    }
                }
                let (Some(target), Some(modifier)) = (target, modifier) else { return None };
                Some(
                    st.opinion_modifiers
                        .get(&target.to_ascii_uppercase())
                        .map_or(false, |s| s.iter().any(|x| x.eq_ignore_ascii_case(&modifier))),
                )
            }
            _ => {
                let want = m.text()?;
                Some(
                    st.opinion_modifiers
                        .values()
                        .any(|s| s.iter().any(|x| x.eq_ignore_ascii_case(&want))),
                )
            }
        },
        // `has_opinion = { target = TAG value > N }`.
        "has_opinion" => match m.is_container() {
            true => {
                let mut target = None;
                let mut want = None;
                let mut op = cw_parser::reader::Op::Equal;
                for f in m.kids() {
                    match f.key.map(|k| k.to_ascii_lowercase()).as_deref() {
                        Some("target") => target = f.text(),
                        Some("value") => {
                            want = f.num();
                            op = cw_parser::reader::Op::from_lexeme(f.op);
                        }
                        _ => {}
                    }
                }
                let (Some(target), Some(want)) = (target, want) else { return None };
                let have = st.opinions.get(&target.to_ascii_uppercase()).copied().unwrap_or(0.0);
                Some(cmp_f64(have, want, op.lexeme()))
            }
            _ => None,
        },
        "has_non_aggression_pact_with" => {
            let want = m.text()?;
            Some(st.non_aggression_pacts.contains(&want.to_ascii_uppercase()))
        }
        "is_government_in_exile" => {
            let want = m.boolean().unwrap_or(true);
            Some(st.government_in_exile == want)
        }
        // `has_character_flag = { flag = X }` or scalar flag.
        "has_character_flag" => {
            let want = match m.is_container() {
                true => {
                    let mut flag = None;
                    for f in m.kids() {
                        if f.key.map_or(false, |k| k.eq_ignore_ascii_case("flag")) {
                            flag = f.text();
                        }
                    }
                    flag?
                }
                false => m.text()?,
            };
            Some(
                st.character_flags
                    .values()
                    .any(|s| s.iter().any(|x| x.eq_ignore_ascii_case(&want))),
            )
        }
        "has_decision" => {
            let want = m.text()?;
            Some(st.decisions.iter().any(|d| d.eq_ignore_ascii_case(&want)))
        }
        // `is_in_array = { array = A value = V }` / `{ A = V }`.
        "is_in_array" => match m.is_container() {
            true => {
                let mut array: Option<String> = None;
                let mut value: Option<f64> = None;
                for f in m.kids() {
                    match f.key.map(|k| k.to_ascii_lowercase()).as_deref() {
                        Some("array") => array = f.text().map(|s| s.to_string()),
                        Some("value") => value = f.num(),
                        Some(_) if array.is_none() => {
                            array = f.key.map(|k| k.to_string());
                            value = f.num();
                        }
                        _ => {}
                    }
                }
                let (Some(array), Some(value)) = (array, value) else { return None };
                Some(st.array(&array).iter().any(|v| (*v - value).abs() < 1e-9))
            }
            _ => None,
        },
        "has_trait" => {
            let want = m.text()?;
            Some(st.leader_traits.iter().any(|t| t.eq_ignore_ascii_case(&want)))
        }
        _ => {
            // TAG-SCOPE blocks (`GER = { has_war_with = … }`): a
            // 3-char uppercase key with a container value, evaluated
            // against the PEER snapshot (session-47 peers thread).
            // The shipped inner surface (census): NOT/or/has_war_with/
            // has_government/exists/has_completed_focus/
            // is_in_faction_with/has_country_flag/original_tag/
            // has_tech/controls_state — the state-local family.
            if m.is_container() {
                // EVENT-TARGET scope link (`event_target:NAME = {…}`):
                // resolve through the saved-target store to a country.
                let target_name = key
                    .strip_prefix("event_target:")
                    .or_else(|| key.strip_prefix("EVENT_TARGET:"))
                    .unwrap_or(key)
                    .to_ascii_lowercase();
                if let Some(target) = st.event_targets.get(&target_name) {
                    let target_u = target.to_ascii_uppercase();
                    let mut result = true;
                    if target_u == st.tag.to_ascii_uppercase() {
                        for im in m.kids() {
                            result &= eval_one_ro(st, doc, im, cfg)?;
                        }
                        return Some(result);
                    }
                    if let Some(peers) = &cfg.peers {
                        if let Some(peer) = peers.get(&target_u) {
                            for im in m.kids() {
                                result &= eval_one_ro(peer, doc, im, cfg)?;
                            }
                            return Some(result);
                        }
                    }
                    return None;
                }
                if let Some(peers) = &cfg.peers {
                    // tag keys arrive in ANY case (script convention is
                    // lowercase `sov = {…}`; the peers map is uppercase)
                    let mut peer = peers.get(key);
                    if peer.is_none() {
                        peer = peers.get(&key.to_ascii_uppercase());
                    }
                    if let Some(peer) = peer {
                        let mut result = true;
                        for im in m.kids() {
                            result &= eval_one_ro(peer, doc, im, cfg)?;
                        }
                        return Some(result);
                    }
                }
                // NUMERIC state-scope keys (`16 = { is_core_of = … }`):
                // if the country owns the state, evaluate the inner
                // triggers against the country (approximation — the
                // state-scoped facts read the owner's defaults; not
                // owned → false)
                if let Ok(id) = key.parse::<i64>() {
                    if st.owned_states.contains(&id) {
                        let mut result = true;
                        for im in m.kids() {
                            result &= eval_one_ro(st, doc, im, cfg)?;
                        }
                        return Some(result);
                    }
                    return Some(false);
                }
            }
            None
        }
    }
}

/// The per-state facts the state-scope trigger family needs
/// (`air_base > 3`, `is_core_of = TAG`) — the runner refreshes the
/// snapshot per tick day (states' buildings change with
/// construction).
#[derive(Clone, Debug, Default)]
pub struct StateFacts {
    /// state id → building name → level (the states' `buildings`).
    pub buildings: BTreeMap<i64, BTreeMap<String, i64>>,
    /// state id → core tags.
    pub cores: BTreeMap<i64, Vec<String>>,
}

/// One state-scope trigger member against a state's facts.
fn eval_state_member(
    sf: &BTreeMap<String, i64>,
    facts: &StateFacts,
    state_id: i64,
    m: &HotM<'_>,
) -> Option<bool> {
    let Some(key) = m.key else { return Some(true) };
    let klbuf;
    let kl: &str = if key.bytes().all(|b| b.is_ascii_lowercase()) {
        key
    } else {
        klbuf = key.to_ascii_lowercase();
        &klbuf
    };
    match kl {
        "is_core_of" | "owns_state" | "controls_state" => {
            let want = m.text()?;
            Some(
                facts
                    .cores
                    .get(&state_id)
                    .map_or(false, |cs| cs.iter().any(|c| c.eq_ignore_ascii_case(&want))),
            )
        }
        _ => {
            // building-level compare: `air_base > 3`
            if let Some(level) = sf.get(kl) {
                let want = m.num()?;
                return Some(match cw_parser::reader::Op::from_lexeme(m.op) {
                    cw_parser::reader::Op::GreaterThan => (*level as f64) > want,
                    cw_parser::reader::Op::LessThan => (*level as f64) < want,
                    cw_parser::reader::Op::Equal => (*level as f64) == want,
                    _ => (*level as f64) > want,
                });
            }
            None
        }
    }
}

/// The evaluating-country view: records unmodeled triggers in the
/// honesty ledger, then delegates to the read-only core. ledger, then delegates to the read-only core.
pub(crate) fn eval_one(
    st: &mut CountryState,
    doc: &Doc,
    m: &cw_parser::reader::Member,
    cfg: &ExecConfig,
) -> Option<bool> {
    eval_one_hot(st, doc, HotM::new(doc, m), cfg)
}

/// Evaluate a `limit = {…}` trigger container: AND over its members
/// (empty = unconditional). The COMPLETE trigger surface used by
/// shipped country histories (measured across all 350 files):
/// `has_dlc`, `has_aat`, `has_start_date`, `is_historical_focus_on`,
/// `NOT`, `and`, `or`, `always`.
/// Evaluate a trigger block (public: the focus/event runtimes'
/// gates — focus `available`, event `allowed`/`trigger`, MTTH and
/// ai_will_do modifier gates).
pub fn eval_trigger_public(
    st: &mut CountryState,
    doc: &Doc,
    idx: u32,
    cfg: &ExecConfig,
) -> Option<bool> {
    eval_trigger(st, doc, idx, cfg)
}

/// Execute every member of an effect container (public: the
/// focus/event runtimes — completion_reward, select_effect,
/// event immediate and option bodies). Handles the SIBLING
/// if/else_if/else chain form (else_if/else as siblings of the
/// `if`, not nested inside it — shipped in focus rewards).
pub fn exec_effects(st: &mut CountryState, doc: &Doc, idx: u32, cfg: &ExecConfig) {
    exec_effects_with_filter(st, doc, idx, cfg, &[])
}

/// The effect-block walker with the sibling if/else chain handling
/// and an optional control-key skip list (event option bodies skip
/// their metadata members).
pub fn exec_effects_with_filter(
    st: &mut CountryState,
    doc: &Doc,
    idx: u32,
    cfg: &ExecConfig,
    skip: &[&str],
) {
    let members: Vec<_> = doc
        .members(idx)
        .filter(|m| {
            !m.key
                .as_deref()
                .map(|k| skip.contains(&k.to_ascii_lowercase().as_str()))
                .unwrap_or(false)
        })
        .collect();
    let mut i = 0;
    while i < members.len() {
        let m = &members[i];
        let kl = m.key.as_deref().map(|k| k.to_ascii_lowercase());
        if kl.as_deref() == Some("if") && matches!(m.val, Val::Container(_)) {
            // gather the sibling chain: else_if… else…
            let mut chosen: Option<u32> = None;
            let mut matched = false;
            let limit = doc
                .members(m.idx)
                .find(|f| f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("limit")))
                .map(|f| f.idx);
            let gate = match limit {
                Some(l) => eval_trigger_public(st, doc, l, cfg),
                None => Some(true), // no limit = unconditional
            };
            if gate == Some(true) {
                matched = true;
                chosen = Some(m.idx);
            }
            let mut j = i + 1;
            while j < members.len() {
                let s = &members[j];
                let skl = s.key.as_deref().map(|k| k.to_ascii_lowercase());
                match skl.as_deref() {
                    Some("else_if") if matches!(s.val, Val::Container(_)) => {
                        if !matched {
                            let mut this = true;
                            for f in doc.members(s.idx).collect::<Vec<_>>() {
                                if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("limit")) {
                                    match eval_trigger_public(st, doc, f.idx, cfg) {
                                        Some(v) => this &= v,
                                        None => {
                                            this = false;
                                            break;
                                        }
                                    }
                                }
                            }
                            if this {
                                matched = true;
                                chosen = Some(s.idx);
                            }
                        }
                        j += 1;
                    }
                    Some("else") if matches!(s.val, Val::Container(_)) => {
                        if !matched {
                            chosen = Some(s.idx);
                        }
                        j += 1;
                        break;
                    }
                    _ => break,
                }
            }
            if let Some(body) = chosen {
                for f in doc.members(body).collect::<Vec<_>>() {
                    let is_control = f.key.as_deref().map(|k| {
                        let fk = k.to_ascii_lowercase();
                        fk == "limit" || fk == "else" || fk == "else_if"
                    });
                    if is_control.unwrap_or(false) {
                        continue;
                    }
                    exec_member(st, doc, &f, cfg);
                }
            }
            i = j;
            continue;
        }
        exec_member(st, doc, m, cfg);
        i += 1;
    }
}

/// Execute ONE member of an effect block by arena index (the event
/// option filter keeps control keys out of the executor). Kept as a
/// public entry point for out-of-crate callers.
#[allow(dead_code)]
pub fn exec_effects_member(st: &mut CountryState, doc: &Doc, idx: u32, cfg: &ExecConfig) {
    if let Some(m) = member_at(doc, idx) {
        exec_member(st, doc, &m, cfg);
    }
}

/// Rebuild the reader-API [`Member`](cw_parser::reader::Member) for
/// one arena node (by index) — the runtime keeps raw member indices
/// (WeightModifier gates) and needs the member view to evaluate.
pub fn member_at(doc: &Doc, idx: u32) -> Option<cw_parser::reader::Member> {
    let n = doc.nodes.get(idx as usize)?;
    Some(cw_parser::reader::Member {
        key: doc.key_name(n),
        op: cw_parser::reader::Op::from_lexeme(n.op),
        idx,
        val: doc.decode(idx),
    })
}

/// Evaluate a set of RAW trigger members (the weight-modifier
/// gates: every listed member must pass; `None` on any unmodeled
/// one — honest skip).
pub fn eval_trigger_members(
    st: &mut CountryState,
    doc: &Doc,
    members: &[(String, u32)],
    cfg: &ExecConfig,
) -> Option<bool> {
    let mut result = true;
    for (_, idx) in members {
        let m = member_at(doc, *idx)?;
        result &= eval_one(st, doc, &m, cfg)?;
    }
    Some(result)
}

fn eval_trigger(st: &mut CountryState, doc: &Doc, idx: u32, cfg: &ExecConfig) -> Option<bool> {
    // the borrowed path: zero allocations per block (the owned-Member
    // collect allocated a String key per member on EVERY gate eval)
    let mut result = true;
    let mut n = 0usize;
    for rm in doc.members_ro(idx) {
        n += 1;
        result &= eval_one_hot(st, doc, HotM { doc, idx: rm.idx, key: rm.key, op: rm.op }, cfg)?;
    }
    if n == 0 {
        return Some(true);
    }
    Some(result)
}

/// The ledger-aware hot entry: records unmodeled LEAF triggers
/// (key cloned ONLY on the rare None path), delegates to the
/// read-only core.
fn eval_one_hot(
    st: &mut CountryState,
    doc: &Doc,
    m: HotM<'_>,
    cfg: &ExecConfig,
) -> Option<bool> {
    let r = eval_one_ro(st, doc, m, cfg);
    if r.is_none() {
        if let Some(k) = m.key {
            let kl = k.to_ascii_lowercase();
            if !matches!(
                kl.as_str(),
                "or" | "and" | "not" | "if" | "else" | "else_if"
                    | "hidden_trigger" | "custom_trigger_tooltip"
                    | "hidden_append_to_tooltip" | "any_other_country"
                    | "always"
            ) {
                *st.skipped_triggers.entry(kl).or_default() += 1;
            }
        }
    }
    r
}

/// The read-only trigger-block core (peer evaluation).
fn eval_trigger_ro(st: &CountryState, doc: &Doc, idx: u32, cfg: &ExecConfig) -> Option<bool> {
    let members: Vec<_> = doc.members(idx).collect();
    if members.is_empty() {
        return Some(true);
    }
    let mut result = true;
    for m in &members {
        result &= eval_one_ro(st, doc, HotM::new(doc, m), cfg)?;
    }
    Some(result)
}

/// Execute an `if = { limit = {…} <effects…> else_if = { limit = {…}
/// … } else = {…} }` block (chain semantics: first matching branch
/// wins; `else` only when no branch matched).
fn exec_if(st: &mut CountryState, doc: &Doc, idx: u32, cfg: &ExecConfig) {
    let mut cond: Option<bool> = Some(true); // no limit = unconditional
    let members: Vec<_> = doc.members(idx).collect();
    for m in &members {
        match m.key.as_deref().map(|k| k.to_ascii_lowercase()) {
            Some(k) if k == "limit" => cond = eval_trigger(st, doc, m.idx, cfg),
            _ => {}
        }
    }
    let branch = match cond {
        Some(true) => Some(idx), // the if body itself
        Some(false) => {
            // else_if chain: first matching limit wins, then `else`
            let mut chosen = None;
            for m in &members {
                let Some(k) = m.key.as_deref().map(|k| k.to_ascii_lowercase()) else { continue };
                if k != "else_if" {
                    continue;
                }
                let Val::Container(_) = m.val else { continue };
                let mut this = true;
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("limit")).unwrap_or(false)
                    {
                        match eval_trigger(st, doc, f.idx, cfg) {
                            Some(v) => this &= v,
                            None => {
                                this = false;
                                break;
                            }
                        }
                    }
                }
                if this {
                    chosen = Some(m.idx);
                    break;
                }
            }
            if chosen.is_none() {
                // fall back to `else`
                members
                    .iter()
                    .find(|m| m.key.as_deref().map(|k| k.eq_ignore_ascii_case("else")).unwrap_or(false))
                    .filter(|m| matches!(m.val, Val::Container(_)))
                    .map(|m| m.idx)
            } else {
                chosen
            }
        }
        None => None, // unknown trigger — honestly skipped (recorded)
    };
    if let Some(body) = branch {
        // `else_if` bodies contain their own limit — skip it
        let body_members: Vec<_> = doc.members(body).collect();
        for m in body_members {
            let is_control = m.key.as_deref().map(|k| {
                let kl = k.to_ascii_lowercase();
                kl == "limit" || kl == "else" || kl == "else_if"
            });
            if is_control.unwrap_or(false) {
                continue;
            }
            exec_member(st, doc, &m, cfg);
        }
    }
}

/// S7 coverage batch tests (fidelity/script-vm) — synthetic docs for
/// the newly modeled effect/trigger surface. Semantics from the shipped
/// `documentation/effects_documentation.md` /
/// `triggers_documentation.html`; the deterministic RNG model is
/// pinned where the engine would draw from its seeded RNG.
#[cfg(test)]
mod s7_coverage_tests {
    use super::*;

    fn snippet(text: &str) -> (Doc, u32) {
        let data = format!("root = {{ {text} }}").into_bytes();
        let parsed = cw_parser::text::parse(&data, 0).unwrap();
        let doc = Doc {
            path: "inline".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        let idx = doc.members(0).next().map(|m| m.idx).expect("snippet container");
        (doc, idx)
    }

    fn run_effects(st: &mut CountryState, text: &str) {
        let (doc, idx) = snippet(text);
        exec_effects(st, &doc, idx, &ExecConfig::default());
    }

    fn eval(st: &mut CountryState, text: &str) -> Option<bool> {
        let (doc, idx) = snippet(text);
        eval_trigger_public(st, &doc, idx, &ExecConfig::default())
    }

    #[test]
    fn effects_flags_manpower_and_records() {
        let mut st = CountryState { tag: "GER".into(), ..Default::default() };
        st.country_flags.insert("old_flag".into());
        run_effects(
            &mut st,
            r#"
            clr_country_flag = old_flag
            add_manpower = 500
            create_equipment_variant = { name = "T1" type = infantry_equipment_1 }
            activate_mission = my_mission
            set_rule = { can_not_declare_war = yes desc = why }
            add_ai_strategy = { type = befriend id = BUL value = 200 }
            create_ship = { type = ship_hull_submarine_1 name = "U-1" }
            add_offsite_building = { type = industrial_complex level = 2 }
            "#,
        );
        assert!(st.country_flags.is_empty(), "flag cleared");
        assert_eq!(st.manpower, 500.0);
        assert_eq!(st.equipment_variants, vec!["T1"]);
        assert_eq!(st.activated_missions, vec!["my_mission"]);
        assert_eq!(st.rules.get("can_not_declare_war"), Some(&true));
        assert!(!st.rules.contains_key("desc"), "desc is metadata, not a rule");
        assert_eq!(st.ai_strategies, vec![("befriend".into(), "BUL".into(), 200.0)]);
        assert_eq!(st.created_ships, vec!["U-1"]);
        assert_eq!(st.offsite_buildings, vec![("industrial_complex".into(), 2)]);
    }

    #[test]
    fn effects_opinion_event_target_and_character() {
        let mut st = CountryState { tag: "GER".into(), ..Default::default() };
        run_effects(
            &mut st,
            r#"
            add_opinion_modifier = { target = SOV modifier = faction_traitor }
            add_relation_modifier = { target = POL modifier = border_friction }
            add_opinion = { target = SOV value = 30 }
            save_event_target_as = my_target
            save_global_event_target_as = glob
            set_character_flag = { character = GER_hitler flag = myflag }
            add_trait = { trait = brilliant_strategist }
            release = POL
            annex_country = { target = AUS transfer_troops = yes }
            set_nationality = { character = GER_hitler target_country = POL }
            "#,
        );
        assert!(st.opinion_modifiers["SOV"].contains("faction_traitor"));
        assert!(st.relation_modifiers["POL"].contains("border_friction"));
        assert_eq!(st.opinions["SOV"], 30.0);
        assert_eq!(st.event_targets["my_target"], "GER");
        assert_eq!(st.global_event_targets["glob"], "GER");
        assert!(st.character_flags["GER_hitler"].contains("myflag"));
        assert!(st.leader_traits.contains("brilliant_strategist"));
        assert!(st.released.contains("POL"));
        assert!(st.annexed.contains("AUS"));
        assert_eq!(st.nationality_changes["GER_hitler"], "POL");
    }

    #[test]
    fn effects_random_is_deterministic() {
        let mut st = CountryState { tag: "GER".into(), ..Default::default() };
        run_effects(&mut st, "random = { chance = 100 add_political_power = 5 }");
        assert_eq!(st.political_power, 5.0);
        run_effects(&mut st, "random = { chance = 0 add_political_power = 100 }");
        assert_eq!(st.political_power, 5.0);
        run_effects(&mut st, "random_list = { 10 = { add_political_power = 7 } }");
        assert_eq!(st.political_power, 12.0);
        // the model is deterministic across runs
        let mut a = CountryState { tag: "GER".into(), ..Default::default() };
        let mut b = CountryState { tag: "GER".into(), ..Default::default() };
        let script =
            "random_list = { 50 = { add_stability = 0.1 } 50 = { add_stability = 0.2 } }";
        run_effects(&mut a, script);
        run_effects(&mut b, script);
        assert_eq!(a.stability, b.stability);
    }

    #[test]
    fn effects_for_each_loop_and_meta() {
        let mut st = CountryState { tag: "GER".into(), ..Default::default() };
        run_effects(
            &mut st,
            r#"
            add_to_array = { array = arr value = 1 }
            add_to_array = { array = arr value = 2 }
            add_to_array = { array = arr value = 3 }
            for_each_loop = {
                array = arr
                value = v
                add_to_variable = { total = v }
            }
            "#,
        );
        assert_eq!(st.variables["total"], 6.0, "loop summed 1+2+3");

        run_effects(
            &mut st,
            r#"
            meta_effect = {
                text = { add_political_power = [POW] }
                POW = 42
            }
            "#,
        );
        assert_eq!(st.political_power, 42.0, "meta_effect substituted [POW]");
    }

    #[test]
    fn trigger_coverage_synthetic() {
        let mut st = CountryState { tag: "GER".into(), ..Default::default() };
        st.command_power = 3.0;
        st.fuel_ratio = Some(0.5);
        st.political_power_growth = 1.5;
        st.experience.insert("army".into(), 12.0);
        st.non_aggression_pacts.insert("SOV".into());
        st.government_in_exile = true;
        st.character_flags.entry("GER_hitler".into()).or_default().insert("myflag".into());
        st.decisions.push("d1".into());
        st.leader_traits.insert("brilliant_strategist".into());
        st.event_targets.insert("my_target".into(), "GER".into());
        st.opinion_modifiers.entry("SOV".into()).or_default().insert("faction_traitor".into());
        st.variables.insert("arr^num".into(), 3.0);
        st.variables.insert("arr^0".into(), 1.0);
        st.variables.insert("arr^1".into(), 2.0);
        st.variables.insert("arr^2".into(), 3.0);

        assert_eq!(
            eval(&mut st, "count_triggers = { amount = 1 original_tag = GER original_tag = FRA }"),
            Some(true)
        );
        assert_eq!(
            eval(&mut st, "count_triggers = { amount = 2 original_tag = GER original_tag = FRA }"),
            Some(false)
        );
        assert_eq!(eval(&mut st, "has_event_target = my_target"), Some(true));
        assert_eq!(eval(&mut st, "has_event_target = nope"), Some(false));
        assert_eq!(eval(&mut st, "has_non_aggression_pact_with = SOV"), Some(true));
        assert_eq!(eval(&mut st, "is_government_in_exile = yes"), Some(true));
        assert_eq!(eval(&mut st, "has_character_flag = myflag"), Some(true));
        assert_eq!(eval(&mut st, "has_decision = d1"), Some(true));
        assert_eq!(eval(&mut st, "is_in_array = { array = arr value = 2 }"), Some(true));
        assert_eq!(eval(&mut st, "is_in_array = { array = arr value = 9 }"), Some(false));
        assert_eq!(eval(&mut st, "has_trait = brilliant_strategist"), Some(true));
        assert_eq!(eval(&mut st, "command_power > 1"), Some(true));
        assert_eq!(eval(&mut st, "command_power < 1"), Some(false));
        assert_eq!(eval(&mut st, "fuel_ratio > 0.4"), Some(true));
        assert_eq!(eval(&mut st, "political_power_growth > 1"), Some(true));
        assert_eq!(eval(&mut st, "has_army_experience > 10"), Some(true));
        assert_eq!(
            eval(&mut st, "has_opinion_modifier = { target = SOV modifier = faction_traitor }"),
            Some(true)
        );
    }
}
