//! The focus-execution and event-firing runtime (S7×S9, the tick's
//! per-country focus/event passes) — a direct port of the session-46
//! decompiles:
//!
//! **Focus (`analysis/decomp/focus/FOCUS_EXECUTION.md`):**
//! * daily tick `"nationalfocus.daily"` (sub_1012d69e0, from
//!   CCountry::DailyUpdate): current focus → available-gate →
//!   paused; else `progress += FOCUS_PROGRESS_PEACE/WAR` (both 1
//!   day/day shipped); completion when `progress ≥ cost_days`;
//!   completion = AddCompletedFocus + **completion_reward executed**
//!   (focus+0x468 via CEffectList::Execute) + current cleared,
//!   progress = 0.
//! * `cost_days = script cost × NFocus.FOCUS_POINT_DAYS (7)` —
//!   converted at load (sub_1012cdb70); Rhineland cost 5 = 35 days.
//! * idle: progress banks, clamped to
//!   `NFocus.MAX_SAVED_FOCUS_PROGRESS (10)` (paused).
//! * selection: `CCountry::SetNationalFocus` → CFocusState::SetFocus
//!   (progress = 0, select_effect executed); the AI's choice comes
//!   from the daily ai_will_do weights (CStrategicAI::
//!   UpdateFocusWeights, session 41).
//! * bypass conditions met → CompleteFocus instantly
//!   (CBypassNationalFocusCommand → sub_1012d8240).
//!
//! **Events (`analysis/decomp/events/EVENT_FIRING.md`):**
//! * `CEventManager::AddEventsToFire` (0x1005c1f90): per country
//!   every `NCountry.EVENT_PROCESS_OFFSET (20)` days —
//!   is_triggered_only skipped, fire_only_once vs the has-fired
//!   registry, allowed/trigger gate, then
//!   **`roll = dice % 1e6 < chance_ppm`** with the event-scope RNG
//!   (counter×0xb5297a4d + seed cascade, counter++ per roll).
//! * MTTH (sub_1007af670, verbatim): running mean ×= each passing
//!   modifier (`mean = add + mean×factor`), then
//!   **`ppm = clamp(days × 1e6 / mean_days, 1, 1e6)`**; mean ≤ 0 →
//!   always.
//! * `PerformEvent` (0x1005c0ba0): immediate block executed, the
//!   option picked by the **ai_chance weighted `dice % 100` walk**
//!   (options filtered by their trigger; weights < 1% of the total
//!   never chosen), fire_only_once marked, `days = N` queue
//!   (delay in hours = days×24 off the game clock, popped by the
//!   next-day `country.queued_events` flush with the trigger
//!   re-checked).
//!
//! Model choices (honestly ledgered): the per-country roll stagger
//! is modeled as `days % 20 == 0` (the engine's per-country
//! accumulated counters are not save-serialized); the dice cascade
//! follows the evidence's op sequence but its final SIMD tail
//! (data_102e216f0/1700) is UNPINNED — our rolls are deterministic
//! per (campaign seed, tag, counter) but not bit-identical to the
//! engine's.

use crate::exec::{
    eval_trigger_members, eval_trigger_public, exec_effects, CountryState, ExecConfig,
};
use crate::weight::WeightBlock;
use crate::{EventDb, FocusDb, GameDate, World};
use cw_parser::model::Doc;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Lazy decision catalog with parsed documents for `PlayerCommand::TakeDecision`.
pub struct DecisionRuntimeDb {
    pub decisions: BTreeMap<String, (crate::typed::Decision, usize)>,
    pub docs: Vec<Doc>,
}

/// The loaded typed databases the research/production passes need
/// (owned by the runtime; loaded once).
pub struct RuntimeDbs {
    pub techs: crate::typed::TechDb,
    pub tech_docs: Vec<Doc>,
    pub equipment: BTreeMap<String, crate::typed::EquipmentDef>,
    /// tech → its parent techs (who leads_to it) — precomputed for
    /// the AI pick's reachability check.
    pub tech_parents: BTreeMap<String, Vec<String>>,
    /// The buildings database (construction cost = base_cost per
    /// level).
    pub buildings: BTreeMap<String, crate::typed::Building>,
    /// The ideas catalog (`common/ideas/*.txt`), used by both the
    /// trait index and `PlayerCommand::SetLawOrAdvisor`.
    pub ideas: crate::typed::IdeaDb,
    /// Lazy-loaded decision catalog + parsed docs for `TakeDecision`.
    pub decisions_cache: Option<DecisionRuntimeDb>,
}

/// Summary of player-visible outcomes produced during a single daily tick.
#[derive(Clone, Debug, Default)]
pub struct DayTickReport {
    pub player_events: Vec<crate::commands::PendingEvent>,
    pub player_focus_completed: Option<String>,
    pub player_techs_completed: Vec<String>,
}

/// `NFocus.FOCUS_POINT_DAYS` (shipped: 7 — "Each point takes a
/// week").
pub const FOCUS_POINT_DAYS: f64 = 7.0;
/// `NFocus.FOCUS_PROGRESS_PEACE` (shipped: 1 day/day).
pub const FOCUS_PROGRESS_PEACE: f64 = 1.0;
/// `NFocus.FOCUS_PROGRESS_WAR` (shipped: 1 day/day).
pub const FOCUS_PROGRESS_WAR: f64 = 1.0;
/// `NFocus.MAX_SAVED_FOCUS_PROGRESS` (shipped: 10).
pub const MAX_SAVED_FOCUS_PROGRESS: f64 = 10.0;

/// Daily focus points: the base peace/war rate plus the
/// `daily_focus_progress` modifier.
///
/// The engine's modifier stack is not modelled yet, so a script-set
/// country variable of that name is honoured as the modifier surface
/// (0 = plain 1/day, the shipped behaviour).
pub fn focus_daily_progress(st: &CountryState, at_war: bool) -> f64 {
    let base = if at_war { FOCUS_PROGRESS_WAR } else { FOCUS_PROGRESS_PEACE };
    let bonus = st.variables.get("daily_focus_progress").copied().unwrap_or(0.0);
    (base + bonus).max(0.0)
}

/// Cost in focus points: script `cost` × [`FOCUS_POINT_DAYS`], with the
/// `focus_cost` modifier applied as a percentage (same variable-surface
/// caveat as [`focus_daily_progress`]).
pub fn focus_cost_days(st: &CountryState, cost: Option<i64>) -> f64 {
    let base = cost.unwrap_or(10).max(0) as f64 * FOCUS_POINT_DAYS;
    let pct = st.variables.get("focus_cost").copied().unwrap_or(0.0);
    (base * (1.0 + pct / 100.0)).max(0.0)
}
/// `NCountry.EVENT_PROCESS_OFFSET` (shipped: 20 — "Events are
/// checked every X day per country or state").
pub const EVENT_PROCESS_OFFSET: i64 = 20;

// ---- research defines (NTechnology, shipped 00_defines.lua) ----
/// `BASE_TECH_COST` — "Base cost for a tech, multiplied with tech
/// cost and ahead of time penalties".
pub const BASE_TECH_COST: f64 = 110.0;
/// `BASE_RESEARCH_POINTS_SAVED` — the empty-slot bank cap.
pub const BASE_RESEARCH_POINTS_SAVED: f64 = 30.0;
/// `BASE_YEAR_AHEAD_PENALTY_FACTOR` — penalty points per year ahead.
pub const BASE_YEAR_AHEAD_PENALTY_FACTOR: f64 = 2.0;
/// `MIN_RESEARCH_SPEED`.
pub const MIN_RESEARCH_SPEED: f64 = 0.1;
/// `MAX_TECH_SHARING_BONUS` — the add_tech_bonus Σ cap.
pub const MAX_TECH_SHARING_BONUS: f64 = 0.5;

// ---- production defines (NProduction, shipped 00_defines.lua) ----
/// `BASE_FACTORY_SPEED_MIL` — "Base factory speed multiplier (how
/// much hoi3 style IC each factory gives)".
pub const BASE_FACTORY_SPEED_MIL: f64 = 3.5;
/// `BASE_FACTORY_START_EFFICIENCY_FACTOR` (%).
pub const BASE_FACTORY_START_EFFICIENCY: f64 = 0.10;
/// `BASE_FACTORY_MAX_EFFICIENCY_FACTOR` (%).
pub const BASE_FACTORY_MAX_EFFICIENCY: f64 = 0.50;
/// `BASE_FACTORY_EFFICIENCY_GAIN` (per day).
pub const BASE_FACTORY_EFFICIENCY_GAIN: f64 = 0.01;
/// `EFFICIENCY_LOSS_PER_UNUSED_DAY`.
pub const EFFICIENCY_LOSS_PER_UNUSED_DAY: f64 = 0.01;

/// One military production line (the save's `military_lines` entry
/// subset the runtime models).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProductionLine {
    pub equipment: String,
    pub requested_factories: i64,
    pub active_factories: i64,
    /// Average efficiency fraction ∈ [0.10, 0.50] (Q15 in the
    /// engine; the daily gain/decay per the NProduction defines).
    pub efficiency: f64,
    /// Progress toward the next unit (the save's `produced`).
    pub produced: f64,
    /// The last computed daily output (the save's `speed`).
    pub speed: f64,
    /// Per-unit cost = build_cost_ic (the save's `cost`).
    pub cost: f64,
}

// ---------------------------------------------------------------------------
// The event-scope RNG (counter×0xb5297a4d + seed → the shared cascade)
// ---------------------------------------------------------------------------

/// One country's event-scope RNG (scope+0xc counter / +0x10 seed).
#[derive(Clone, Debug, Default)]
pub struct ScopeRng {
    pub counter: i64,
    pub seed: i64,
}

impl ScopeRng {
    /// One roll: `h = counter×0xb5297a4d + seed` → the cascade →
    /// `(x & 0x7ffffffe) ^ (x >>> 8)`; counter += 1 (evidence §1).
    pub fn dice(&mut self) -> i64 {
        let h = (self.counter.wrapping_mul(0xb5297a4d)).wrapping_add(self.seed);
        self.counter = self.counter.wrapping_add(1);
        // cascade: >>8^ → +0x68e31da4 → <<8^ ×0x1b56c4e9 → >>8^
        // ×0x92d68ca2 → dice (evidence op sequence; the final SIMD
        // tail is unpinned — see the module docs)
        let x1 = ((h as u32 >> 8) as i64) ^ h;
        let x2 = x1.wrapping_add(0x68e31da4);
        let x3 = (x2 << 8 ^ x2).wrapping_mul(0x1b56c4e9);
        let x4 = ((x3 as u32 >> 8) as i64) ^ x3;
        let x5 = x4.wrapping_mul(0x92d68ca2);
        let j = x5 as i32;
        ((j & 0x7ffffffe) as i64) ^ ((j as u32 >> 8) as i64)
    }
}

// ---------------------------------------------------------------------------
// Weight evaluation (the shared MTTH/ai_will_do/ai_chance math)
// ---------------------------------------------------------------------------

/// Evaluate a weight block against a gate evaluator: running =
/// base; per passing modifier `running = add + running × factor`
/// (sub_1007af670 verbatim; `factor` defaults to 1, `add` to 0).
pub fn eval_weight<F: FnMut(&[(String, u32)]) -> bool>(w: &WeightBlock, mut gate: F) -> f64 {
    let mut running = w.base;
    for m in &w.modifiers {
        if gate(&m.triggers) {
            let add = m.add.unwrap_or(0.0);
            let f = m.factor.unwrap_or(1.0);
            running = add + running * f;
        }
    }
    running
}

/// The MTTH → parts-per-million chance (sub_1007af670 verbatim).
pub fn mtth_chance_ppm(mean_days: f64, days_since_check: i64) -> i64 {
    if mean_days <= 0.0 {
        return 1_000_000; // always (evidence: factor ≤ 0 path)
    }
    if mean_days < 1.00001 {
        // factor < 0x186a1 in fixed point = mean < ~1 day → the
        // "triggers every day" regime the loader validates away —
        // treat as always
        return 1_000_000;
    }
    let chance = (days_since_check as f64 * 1_000_000.0 / mean_days) as i64;
    if chance < 2 {
        return 1;
    }
    if chance < 1_000_000 {
        chance
    } else {
        1_000_000
    }
}

// ---------------------------------------------------------------------------
// The runtime
// ---------------------------------------------------------------------------

/// One queued event (the `days = N` queue — delay from the game
/// clock, evidence §2b).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEvent {
    /// Days counter (cw-sim civil days) when the event pops.
    pub due_day: i64,
    pub id: String,
    pub tag: String,
}

/// The focus/event runtime — owned by the tick runner.
pub struct SimRuntime {
    pub cfg: ExecConfig,
    focus_docs: Arc<Vec<Doc>>,
    event_docs: Vec<Doc>,
    focus_db: FocusDb,
    event_db: EventDb,
    /// The has-fired registry (`fire_only_once`; the save's global
    /// `fired_event_names`).
    pub fired: BTreeSet<String>,
    /// Per-country event-scope RNGs (seeded from the campaign seed
    /// + tag — model choice, see module docs).
    pub rngs: BTreeMap<String, ScopeRng>,
    /// The pending-event queue (country_event `days = N`).
    pub pending: Vec<PendingEvent>,
    /// Campaign seed (the save's `game_unique_seed` analog).
    pub campaign_seed: i64,
    /// Counters for the census.
    pub events_fired: usize,
    pub focuses_completed: usize,
    /// The typed dbs (tech/equipment) the research/production
    /// passes consume.
    pub dbs: RuntimeDbs,
    /// Cached per-country OOB equipment needs (the tag-prefix OOB
    /// scan is O(oobs) — run ONCE at construction; needs are
    /// static in this model).
    pub needs_cache: BTreeMap<String, Vec<String>>,
    /// Cached parsed ai_will_do blocks per focus id (the selection
    /// pass re-parses otherwise).
    pub focus_wills: BTreeMap<String, WeightBlock>,
    /// Cached parsed MTTH blocks per event id (the 20-day roll pass
    /// re-parses otherwise — the hottest weight parse site).
    pub event_mtth: BTreeMap<String, Option<WeightBlock>>,
    /// Cached parsed ai_will_do blocks per tech id (the research AI
    /// pick re-parses otherwise — same treatment as focus_wills).
    pub tech_wills: BTreeMap<String, WeightBlock>,
}

impl SimRuntime {
    pub fn new(world: &World, cfg: &ExecConfig, campaign_seed: i64) -> Result<Self, crate::Error> {
        let has_game_dir = !world.game_dir.as_os_str().is_empty();
        let (focus_db, focus_docs) = if has_game_dir {
            crate::focus::load_focus_db_with_docs(&world.game_dir).map_err(crate::Error)?
        } else {
            // reuse whatever documents the world already carries
            (world.focus_db.clone(), world.focus_db.docs.clone())
        };
        let (event_db, event_docs) = if has_game_dir {
            crate::events::load_event_db_with_docs(&world.game_dir).map_err(crate::Error)?
        } else {
            (world.event_db.clone(), Vec::new())
        };
        let (techs, tech_docs) = if has_game_dir {
            crate::typed::load_technologies_with_docs(&world.game_dir.join("common/technologies"))
                .map_err(crate::Error)?
        } else {
            (BTreeMap::new(), Vec::new())
        };
        let equipment = if has_game_dir {
            crate::typed::load_equipment(&world.game_dir.join("common/units/equipment"))
                .map_err(crate::Error)?
        } else {
            BTreeMap::new()
        };
        // Load ideas once and derive idea_trait_index from it (0 extra disk reads).
        let ideas = if has_game_dir {
            crate::typed::load_ideas(&world.game_dir.join("common/ideas")).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let mut cfg = cfg.clone();
        let mut trait_index: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for list in ideas.values() {
            for idea in list {
                for t in &idea.traits {
                    trait_index
                        .entry(t.to_ascii_lowercase())
                        .or_default()
                        .insert(idea.name.clone());
                }
            }
        }
        cfg.idea_trait_index = trait_index;
        // the tech parent map (precomputed reachability) + buildings
        let mut tech_parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in techs.values() {
            for pp in &p.paths {
                if !pp.leads_to.is_empty() {
                    tech_parents.entry(pp.leads_to.clone()).or_default().push(p.id.clone());
                }
            }
        }
        let buildings = if has_game_dir {
            crate::typed::load_buildings(&world.game_dir.join("common/buildings"))
                .map_err(crate::Error)?
        } else {
            BTreeMap::new()
        };
        let mut rngs = BTreeMap::new();
        for tag in world.countries.keys() {
            // seed per (campaign, tag) — deterministic; the engine's
            // scope seed source is not serialized (model choice)
            let seed = campaign_seed
                .wrapping_mul(0x9e3779b9)
                .wrapping_add(tag_token(tag));
            rngs.insert(tag.clone(), ScopeRng { counter: 0, seed });
        }
        // the static caches (parsed weight blocks + OOB needs — all
        // construction-time work; the passes used to re-parse/re-scan
        // per day)
        let mut needs_cache = BTreeMap::new();
        for tag in world.countries.keys() {
            let mut needs: Vec<String> = Vec::new();
            let prefix = format!("{tag}_");
            for (name, oob) in &world.oobs {
                if !name.starts_with(&prefix) {
                    continue;
                }
                for tpl in &oob.templates {
                    for slot in tpl.regiments.iter().chain(tpl.support.iter()) {
                        if let Some(sub) = world.subunits.get(&slot.unit_type) {
                            needs.extend(sub.equipment.keys().cloned());
                        }
                    }
                }
            }
            needs_cache.insert(tag.clone(), needs);
        }
        let mut focus_wills = BTreeMap::new();
        for (id, f) in focus_db.trees.iter().flat_map(|t| t.focuses.iter().map(|f| (f.id.clone(), f)))
        {
            if let Some(w) = f.ai_will_do_idx {
                if let Some(doc) = focus_docs.get(f.doc_id) {
                    focus_wills.insert(id, WeightBlock::parse(doc, w));
                }
            }
        }
        for (id, f) in focus_db.shared.iter() {
            if let Some(w) = f.ai_will_do_idx {
                if let Some(doc) = focus_docs.get(f.doc_id) {
                    focus_wills.insert(id.clone(), WeightBlock::parse(doc, w));
                }
            }
        }
        let mut event_mtth = BTreeMap::new();
        for (id, ev) in &event_db.events {
            let block = ev
                .mtth_idx
                .and_then(|mi| event_docs.get(ev.doc_id).map(|doc| WeightBlock::parse(doc, mi)));
            event_mtth.insert(id.clone(), block);
        }
        // the tech AI pick's ai_will_do blocks (the pick used to
        // re-parse per tech per scan — the same construction-time
        // cache as focus_wills/event_mtth)
        let mut tech_wills = BTreeMap::new();
        for (id, tech) in &techs {
            if let Some(&wi) = tech.raw_blocks.get("ai_will_do") {
                if let Some(doc) = tech_docs.get(tech.doc_id) {
                    tech_wills.insert(id.clone(), WeightBlock::parse(doc, wi));
                }
            }
        }
        Ok(SimRuntime {
            cfg,
            focus_docs,
            event_docs,
            focus_db,
            event_db,
            fired: BTreeSet::new(),
            rngs,
            pending: Vec::new(),
            campaign_seed,
            events_fired: 0,
            focuses_completed: 0,
            dbs: RuntimeDbs {
                techs,
                tech_docs,
                equipment,
                tech_parents,
                buildings,
                ideas,
                decisions_cache: None,
            },
            needs_cache,
            focus_wills,
            event_mtth,
            tech_wills,
        })
    }

    pub fn focus_db(&self) -> &FocusDb {
        &self.focus_db
    }
    pub fn event_db(&self) -> &EventDb {
        &self.event_db
    }
    pub(crate) fn focus_doc(&self, doc_id: usize) -> &Doc {
        &self.focus_docs[doc_id]
    }
    pub(crate) fn event_doc(&self, doc_id: usize) -> &Doc {
        &self.event_docs[doc_id]
    }

    /// Register a parsed event script directly into the runtime (for synthetic
    /// tests and dynamic event injection without on-disk `events/`).
    pub fn register_event_script(&mut self, text: &[u8]) -> Result<Vec<String>, String> {
        let parsed = cw_parser::text::parse(text, 0)?;
        let doc_id = self.event_docs.len();
        let doc = Doc {
            path: format!("synthetic_event_{doc_id}"),
            data: text.to_vec(),
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::model::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        let mut added = Vec::new();
        for m in doc.members_ro(doc.root()) {
            let Some(kind) = m.key else { continue };
            if !matches!(kind, "country_event" | "news_event") || !doc.is_container(m.idx) {
                continue;
            }
            let mut ev = crate::GameEvent {
                kind: kind.to_string(),
                doc_id,
                block_idx: m.idx,
                ..Default::default()
            };
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                match k {
                    "id" => ev.id = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                    "is_triggered_only" => {
                        ev.is_triggered_only = crate::ro_flag_yes(&doc, f.idx).unwrap_or(false);
                    }
                    "fire_only_once" => {
                        ev.fire_only_once = crate::ro_flag_yes(&doc, f.idx).unwrap_or(false);
                    }
                    "hidden" => ev.hidden = crate::ro_flag_yes(&doc, f.idx).unwrap_or(false),
                    "major" => ev.major = crate::ro_flag_yes(&doc, f.idx).unwrap_or(false),
                    "allowed" if doc.is_container(f.idx) => ev.allowed_idx = Some(f.idx),
                    "trigger" if doc.is_container(f.idx) => ev.trigger_idx = Some(f.idx),
                    "mean_time_to_happen" if doc.is_container(f.idx) => ev.mtth_idx = Some(f.idx),
                    "immediate" if doc.is_container(f.idx) => ev.immediate_idx = Some(f.idx),
                    "option" if doc.is_container(f.idx) => ev.options.push(f.idx),
                    _ => {}
                }
            }
            if !ev.id.is_empty() {
                let mtth = ev.mtth_idx.map(|mi| WeightBlock::parse(&doc, mi));
                self.event_mtth.insert(ev.id.clone(), mtth);
                added.push(ev.id.clone());
                self.event_db.events.insert(ev.id.clone(), ev);
            }
        }
        self.event_docs.push(doc);
        Ok(added)
    }

    /// Lazily load `common/decisions/*.txt` (with parsed AST docs) for `TakeDecision`.
    pub(crate) fn ensure_decisions_loaded(&mut self, game_dir: &std::path::Path) -> Result<(), String> {
        if self.dbs.decisions_cache.is_some() {
            return Ok(());
        }
        let dir = game_dir.join("common/decisions");
        if !dir.is_dir() {
            self.dbs.decisions_cache = Some(DecisionRuntimeDb {
                decisions: BTreeMap::new(),
                docs: Vec::new(),
            });
            return Ok(());
        }
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| format!("read {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map_or(false, |x| x == "txt"))
            .filter(|p| !p.to_string_lossy().contains("categories"))
            .collect();
        files.sort();
        let mut decisions = BTreeMap::new();
        let mut docs = Vec::with_capacity(files.len());
        for path in files {
            let Ok(doc) = crate::text_doc(&path) else { continue };
            let doc_id = docs.len();
            for cat in doc.members_ro(doc.root()) {
                let Some(cat_name) = cat.key else { continue };
                if !doc.is_container(cat.idx) {
                    continue;
                }
                for dm in doc.members_ro(cat.idx) {
                    let Some(id) = dm.key else { continue };
                    if !doc.is_container(dm.idx) {
                        continue;
                    }
                    let mut d = crate::typed::Decision {
                        id: id.to_string(),
                        category: cat_name.to_string(),
                        ..Default::default()
                    };
                    for f in doc.members_ro(dm.idx) {
                        let Some(k) = f.key else { continue };
                        let kl = k.to_ascii_lowercase();
                        match kl.as_str() {
                            "icon" => d.icon = crate::ro_text(&doc, f.idx),
                            "priority" => d.priority = doc.val_int(f.idx),
                            "cost" => {
                                d.cost = crate::ro_text(&doc, f.idx)
                                    .and_then(|s| s.parse::<f64>().ok())
                                    .or_else(|| doc.val_int(f.idx).map(|i| i as f64));
                            }
                            "fire_only_once" => {
                                d.fire_only_once = crate::ro_flag_yes(&doc, f.idx).unwrap_or(false);
                            }
                            _ if doc.is_container(f.idx) => {
                                d.raw_blocks.insert(kl, f.idx);
                            }
                            _ => {}
                        }
                    }
                    decisions.insert(d.id.clone(), (d, doc_id));
                }
            }
            docs.push(doc);
        }
        self.dbs.decisions_cache = Some(DecisionRuntimeDb { decisions, docs });
        Ok(())
    }

    pub(crate) fn find_decision(&self, id: &str) -> Option<&(crate::typed::Decision, usize)> {
        self.dbs.decisions_cache.as_ref()?.decisions.get(id)
    }

    pub(crate) fn decision_doc(&self, doc_id: usize) -> &Doc {
        &self.dbs.decisions_cache.as_ref().unwrap().docs[doc_id]
    }

    /// The per-day focus + event passes (one country at a time, tag
    /// order — the engine runs countries in parallel; the observable
    /// order for a deterministic sim). All countries are AI-driven.
    pub fn tick_day(&mut self, world: &mut World, date: GameDate) {
        let _ = self.tick_day_for_player(world, date, None, None);
    }

    /// Same daily tick, with an optional human-controlled `player_tag`:
    /// - AI auto-pickers (focus, research, production) skip `player_tag`
    /// - Triggered non-hidden events for `player_tag` are returned in
    ///   [`DayTickReport::player_events`] instead of auto-picking via `ai_chance`
    /// - Completed construction levels are applied to `world.states`.
    /// - Decision timers/cooldowns and daily economy PP accrual run for `player_tag`.
    pub fn tick_day_for_player(
        &mut self,
        world: &mut World,
        date: GameDate,
        player_tag: Option<&str>,
        decisions_rt: Option<
            &mut std::collections::HashMap<String, crate::decisions_rt::DecisionRuntimeState>,
        >,
    ) -> DayTickReport {
        let mut report = DayTickReport::default();
        let day = cw_sim::days_from_civil(date.y, date.m as u32, date.d as u32);
        // the per-day cross-country snapshot (TAG-SCOPE gate
        // evaluation) + the state facts (state-scope triggers) —
        // the SAME builder `execute_command` installs per command
        world.install_scope_snapshot(&mut self.cfg);
        let tags: Vec<String> = world.countries.keys().cloned().collect();
        for tag in tags {
            let is_player = player_tag.map_or(false, |pt| pt == tag);
            // mem::take: the state MOVES out and back (zero clones —
            // the old code cloned every state every day)
            let Some(mut st) = world.countries.get_mut(&tag).and_then(|c| c.state.take()) else {
                continue;
            };
            let (military_factories, civilian_factories) =
                country_factory_counts(world, &st);
            let needed: Vec<String> = self
                .needs_cache
                .get(&tag)
                .cloned()
                .unwrap_or_default();
            if let Some(done_focus) = self.focus_pass(&mut st, &tag, day, is_player) {
                if is_player {
                    report.player_focus_completed = Some(done_focus);
                }
            }
            let done_techs = self.research_pass_inner(&mut st, day, is_player);
            if is_player && !done_techs.is_empty() {
                report.player_techs_completed.extend(done_techs);
            }
            let completions = self.production_pass_inner(
                &mut st,
                military_factories,
                civilian_factories,
                &needed,
                is_player,
            );
            for (state_id, building, levels) in completions {
                if let Some(ws) = world.states.get_mut(&state_id) {
                    *ws.buildings.entry(building).or_insert(0) += levels;
                }
            }
            Self::timed_idea_expiry(&mut st);
            if day % EVENT_PROCESS_OFFSET == 0 {
                self.event_roll_pass(&mut st, &tag, day);
            }
            self.queue_pass(&mut st, &tag, day, is_player, &mut report.player_events);
            // schedule any effects that queued events this pass
            let queued: Vec<(String, Option<i64>)> = std::mem::take(&mut st.queued_events);
            for (id, days) in queued {
                let due = day + days.unwrap_or(0);
                self.pending.push(PendingEvent { due_day: due, id, tag: tag.clone() });
            }
            world.countries.get_mut(&tag).unwrap().state = Some(st);
        }
        if let Some(pt) = player_tag {
            if let Some(dec_map) = decisions_rt {
                let rt = dec_map.entry(pt.to_ascii_uppercase()).or_default();
                crate::decisions_rt::tick_decisions_day(world, rt, pt);
            }
            let _ = crate::economy::apply_daily_economy(world, pt);
        }
        report
    }

    // -- focus ------------------------------------------------------------

    /// The `"nationalfocus.daily"` pass (evidence §3) + AI selection (skipped for player).
    /// Returns `Some(focus_id)` if a focus completed during this pass.
    fn focus_pass(
        &mut self,
        st: &mut CountryState,
        tag: &str,
        _day: i64,
        is_player: bool,
    ) -> Option<String> {
        match st.focus.clone() {
            Some(fid) => {
                // by reference (the daily pass used to clone the
                // Focus per country per day — lookup only here)
                let f = self.focus_db.focus(&fid);
                let Some(f) = f else {
                    // Synthetic focus (not in focus_db): progress 1/day against default 70d cost
                    let at_war = !st.wars_with.is_empty();
                    st.focus_progress += focus_daily_progress(st, at_war);
                    if st.focus_progress >= focus_cost_days(st, None) {
                        self.complete_focus(st, &fid);
                        return Some(fid);
                    }
                    return None;
                };
                let doc = &self.focus_docs[f.doc_id];
                // bypass FIRST (CBypassNationalFocusCommand semantics:
                // a focus whose bypass conditions hold completes
                // instantly — no time spent)
                if let Some(bi) = f.bypass_idx {
                    if matches!(eval_trigger_public(st, doc, bi, &self.cfg), Some(true)) {
                        self.complete_focus(st, &fid);
                        return Some(fid);
                    }
                }
                // gates: available → paused (evidence: the +0x2a8
                // trigger fails → paused; the visible gate second).
                // Tri-state: only an explicit false is invalid; an
                // unmodelled trigger (None) is passed-with-ledger (the
                // evaluator recorded it in `skipped_triggers`), never a
                // permanent freeze.
                let gate = f
                    .available_idx
                    .and_then(|av| eval_trigger_public(st, doc, av, &self.cfg));
                let invalid = matches!(gate, Some(false));
                let mut paused = false;
                if invalid {
                    // cancel_if_invalid: drop the focus; continue_if_invalid:
                    // keep progressing; default: pause in place.
                    if f.cancel_if_invalid == Some(true) {
                        st.focus = None;
                        st.focus_progress = 0.0;
                        return None;
                    }
                    paused = f.continue_if_invalid != Some(true);
                }
                if !paused {
                    let at_war = !st.wars_with.is_empty();
                    st.focus_progress += focus_daily_progress(st, at_war);
                }
                let cost_days = focus_cost_days(st, f.cost);
                if st.focus_progress >= cost_days {
                    self.complete_focus(st, &fid);
                    return Some(fid);
                }
                None
            }
            None => {
                // idle: bank (clamped) + paused — evidence §3 else-branch
                st.focus_bank += focus_daily_progress(st, false);
                if st.focus_bank > MAX_SAVED_FOCUS_PROGRESS {
                    st.focus_bank = MAX_SAVED_FOCUS_PROGRESS;
                }
                if is_player {
                    // Human player selects focuses manually via PlayerCommand::SelectFocus.
                    return None;
                }
                // AI selection (UpdateFocusWeights model): pick the
                // best-weighted candidate
                if let Some(fid) = self.select_focus(st, tag) {
                    st.focus = Some(fid.clone());
                    st.focus_progress = 0.0; // SetFocus fall-through (evidence §2)
                    st.focus_bank = 0.0;
                    // select_effect (focus+0x328 — OnSelected)
                    let f = self.focus_db.focus(&fid).unwrap();
                    let doc = &self.focus_docs[f.doc_id];
                    if let Some(se) = f.select_effect_idx {
                        exec_effects(st, doc, se, &self.cfg);
                    }
                }
                None
            }
        }
    }

    /// CompleteFocus (sub_1012d8240): record + reward + clear.
    fn complete_focus(&mut self, st: &mut CountryState, fid: &str) {
        st.completed_focuses.push(fid.to_string());
        if st.focus.as_deref() == Some(fid) {
            st.focus = None;
            st.focus_progress = 0.0; // daily path: keepBank = 0
        }
        self.focuses_completed += 1;
        let f = self.focus_db.focus(fid).cloned();
        if let Some(f) = f {
            let doc = &self.focus_docs[f.doc_id];
            if let Some(rw) = f.reward_idx {
                exec_effects(st, doc, rw, &self.cfg);
            }
        }
    }

    /// The country's focus tree (the `focus_tree` save member logic:
    /// the tree whose `country` selection names the tag).
    fn tree_for(&self, _st: &CountryState, tag: &str) -> Option<String> {
        for t in &self.focus_db.trees {
            if t.countries.iter().any(|c| c == tag) {
                return Some(t.id.clone());
            }
        }
        // shared/joint trees may apply; default: the generic pool
        self.focus_db
            .trees
            .iter()
            .filter(|t| t.id.contains("generic"))
            .map(|t| t.id.clone())
            .next()
    }

    /// AI focus selection: candidates = prerequisite-met,
    /// not-completed, mutually-exclusive-free, available-gated
    /// focuses of the country's tree + the tree's referenced shared
    /// blocks; score = ai_will_do; pick max (tie → tree order;
    /// all-zero → first candidate).
    fn select_focus(&self, st: &mut CountryState, tag: &str) -> Option<String> {
        let tree = self.tree_for(st, tag)?;
        let t = self.focus_db.trees.iter().find(|t| t.id == tree)?;
        let completed: BTreeSet<&String> = st.completed_focuses.iter().collect();
        let mut best: Option<(f64, String)> = None;
        let mut first_candidate: Option<String> = None;
        // ONE scratch clone for the whole selection (the gate/weight
        // evaluators need &mut for their ledgers — the throwaway
        // clone's ledger is discarded; the old code cloned the full
        // state PER CANDIDATE)
        let mut st2 = st.clone();
        // the tree's own focuses (by reference — no collection
        // clones), then the referenced shared blocks
        let shared: Vec<&crate::Focus> =
            t.shared_refs.iter().filter_map(|r| self.focus_db.shared.get(r)).collect();
        let all: Vec<&crate::Focus> = t.focuses.iter().chain(shared.iter().copied()).collect();
        for f in all {
            if completed.contains(&f.id) {
                continue;
            }
            if !prereqs_met(&f.prerequisites, &completed) {
                continue;
            }
            // mutually exclusive: none of the named focuses completed
            let mx_ok = f
                .mutually_exclusive
                .iter()
                .all(|m| !completed.contains(&m) && *m != f.id);
            if !mx_ok {
                continue;
            }
            // available gate (tri-state: only an explicit false blocks;
            // unknown triggers pass with the ledger)
            let doc = &self.focus_docs[f.doc_id];
            if let Some(av) = f.available_idx {
                if matches!(eval_trigger_public(&mut st2, doc, av, &self.cfg), Some(false)) {
                    continue;
                }
            }
            if first_candidate.is_none() {
                first_candidate = Some(f.id.clone());
            }
            // ai_will_do score (the PRE-PARSED cache; blocks used to
            // re-parse per candidate per day)
            let score = self.focus_wills.get(&f.id).map(|wb| {
                eval_weight(wb, |trigs| {
                    matches!(eval_trigger_members(&mut st2, doc, trigs, &self.cfg), Some(true))
                })
            });
            let score = score.filter(|s| *s > 0.0);
            match (score, &best) {
                (Some(s), None) => best = Some((s, f.id.clone())),
                (Some(s), Some((bs, _))) if s > *bs => best = Some((s, f.id.clone())),
                _ => {}
            }
        }
        best.map(|(_, id)| id).or(first_candidate)
    }

    // -- events -----------------------------------------------------------

    /// The `CEventManager::AddEventsToFire` pass (evidence §1):
    /// every EVENT_PROCESS_OFFSET days, per country. Fired events
    /// land on the NEXT day's queue flush (country+0x1048 →
    /// `country.queued_events`, evidence §4).
    ///
    /// Hot path (measured: 91% of a 1-year tick): iterates the
    /// event db BY REFERENCE — the db/docs/caches stay shared while
    /// the per-country rng and the pending queue mutate (the old
    /// shape cloned every eligible id + GameEvent per country per
    /// check; the BTreeMap iteration order — and thus the dice
    /// sequence — is unchanged).
    fn event_roll_pass(&mut self, st: &mut CountryState, tag: &str, day: i64) {
        let SimRuntime {
            rngs,
            event_db,
            event_docs,
            event_mtth,
            cfg,
            fired,
            pending,
            ..
        } = self;
        let Some(rng) = rngs.get_mut(tag) else { return };
        for ev in event_db.events.values() {
            if ev.is_triggered_only || !(ev.kind == "country_event" || ev.kind == "news_event") {
                continue;
            }
            if ev.fire_only_once && fired.contains(&ev.id) {
                continue;
            }
            let doc = &event_docs[ev.doc_id];
            // allowed + trigger gate (sub_1005bc0e0)
            let mut gate = true;
            if let Some(av) = ev.allowed_idx {
                gate &= matches!(eval_trigger_public(st, doc, av, cfg), Some(true));
            }
            if let Some(tr) = ev.trigger_idx {
                gate &= matches!(eval_trigger_public(st, doc, tr, cfg), Some(true));
            }
            if !gate {
                continue;
            }
            // MTTH → ppm (sub_1005bcf90 → sub_1007af670); the
            // PRE-PARSED cache (blocks used to re-parse per event
            // per country per check)
            let mean = match event_mtth.get(&ev.id) {
                Some(Some(wb)) => eval_weight(wb, |trigs| {
                    matches!(eval_trigger_members(st, doc, trigs, cfg), Some(true))
                }),
                Some(None) => 0.0, // no MTTH = "every day" regime → always
                None => 0.0,
            };
            let ppm = mtth_chance_ppm(mean, EVENT_PROCESS_OFFSET);
            let roll = rng.dice() % 1_000_000;
            if roll < ppm as i64 {
                // fired events append to country+0x1048; the NEXT
                // day's queue flush pops them (evidence §4)
                pending.push(PendingEvent {
                    due_day: day + 1,
                    id: ev.id.clone(),
                    tag: tag.to_string(),
                });
            }
        }
    }

    /// The `country.queued_events` flush (evidence §4) + effect-queue
    /// scheduling: pop due events, re-check the trigger,
    /// PerformEvent. For the human player, non-hidden events are pushed
    /// into `player_events` instead of auto-picking via `ai_chance`.
    fn queue_pass(
        &mut self,
        st: &mut CountryState,
        tag: &str,
        day: i64,
        is_player: bool,
        player_events: &mut Vec<crate::commands::PendingEvent>,
    ) {
        let due: Vec<String> = self
            .pending
            .iter()
            .filter(|p| p.tag == tag && p.due_day <= day)
            .map(|p| p.id.clone())
            .collect();
        self.pending.retain(|p| !(p.tag == tag && p.due_day <= day));
        for id in due {
            // re-check the trigger at pop time (evidence §4)
            let ev = self.event_db.events.get(&id).cloned();
            let Some(ev) = ev else { continue };
            let doc = &self.event_docs[ev.doc_id];
            if let Some(tr) = ev.trigger_idx {
                if !matches!(eval_trigger_public(st, doc, tr, &self.cfg), Some(true)) {
                    continue;
                }
            }
            if let Some(pe) = self.perform_event_inner(st, tag, &ev, is_player) {
                player_events.push(pe);
            }
        }
    }

    /// PerformEvent (evidence §2): immediate + option + fired mark (AI mode).
    pub fn perform_event(&mut self, st: &mut CountryState, tag: &str, ev: &crate::GameEvent) {
        let _ = self.perform_event_inner(st, tag, ev, false);
    }

    /// PerformEvent with player deferral: for `is_player && !ev.hidden`, runs
    /// `immediate`, marks `fire_only_once`, and returns a [`crate::commands::PendingEvent`]
    /// instead of auto-picking an option via `ai_chance`.
    fn perform_event_inner(
        &mut self,
        st: &mut CountryState,
        tag: &str,
        ev: &crate::GameEvent,
        is_player: bool,
    ) -> Option<crate::commands::PendingEvent> {
        if ev.fire_only_once && self.fired.contains(&ev.id) {
            return None;
        }
        let doc = &self.event_docs[ev.doc_id];
        if let Some(im) = ev.immediate_idx {
            exec_effects(st, doc, im, &self.cfg);
        }
        if ev.fire_only_once {
            self.fired.insert(ev.id.clone());
        }
        self.events_fired += 1;

        if is_player && !ev.hidden {
            let doc2 = &self.event_docs[ev.doc_id];
            let pe = crate::commands::extract_player_event(ev, doc2, st, &self.cfg, tag);
            return Some(pe);
        }

        // option selection (evidence §3): filter by each option's
        // trigger, weight by ai_chance, dice % 100 walk
        let doc2 = &self.event_docs[ev.doc_id];
        let rng = match self.rngs.get_mut(tag) {
            Some(r) => Some(r),
            None => self.rngs.get_mut(&st.tag),
        };
        let chosen = match rng {
            Some(rng) => pick_option(st, &self.cfg, doc2, &ev.options, rng),
            None => None,
        };
        if let Some(opt_idx) = chosen {
            // option bodies: the EFFECT members with the sibling
            // chain handling (control keys skipped: name/trigger/
            // ai_chance are metadata, not effects)
            crate::exec::exec_effects_with_filter(
                st,
                doc,
                opt_idx,
                &self.cfg,
                crate::commands::EVENT_OPTION_CONTROL_KEYS,
            );
        }
        None
    }

}
/// The ai_chance weighted option pick (evidence §3, verbatim):
/// options filtered by their trigger; surviving weights normalized
/// to integer percents; `dice % 100` walks the buckets (weights
/// under 1% of the total can never be chosen).
fn pick_option(
    st: &mut CountryState,
    cfg: &ExecConfig,
    doc: &Doc,
    options: &[u32],
    rng: &mut ScopeRng,
) -> Option<u32> {
    let mut valid: Vec<(u32, f64)> = Vec::new(); // (option idx, weight)
    for &o in options {
        let mut this = true;
        let mut chance = 1.0;
        for m in doc.members_ro(o) {
            let Some(k) = m.key else { continue };
            if k.eq_ignore_ascii_case("trigger") {
                this &= matches!(eval_trigger_public(st, doc, m.idx, cfg), Some(true));
            } else if k.eq_ignore_ascii_case("ai_chance") {
                let wb = WeightBlock::parse(doc, m.idx);
                chance = eval_weight(&wb, |trigs| {
                    matches!(eval_trigger_members(st, doc, trigs, cfg), Some(true))
                });
            }
        }
        if this {
            valid.push((o, chance));
        }
    }
    if valid.is_empty() {
        return None; // "No valid option" (evidence §3 error log)
    }
    let total: f64 = valid.iter().map(|(_, w)| w.max(0.0)).sum();
    if total <= 0.0 {
        return Some(valid[0].0); // first valid (evidence: total <= 0)
    }
    let roll = rng.dice() % 100;
    let mut acc = 0i64;
    for (idx, w) in &valid {
        if *w <= 0.0 {
            continue;
        }
        acc += (*w * 100.0 / total) as i64;
        if roll < acc {
            return Some(*idx);
        }
    }
    Some(valid[valid.len() - 1].0) // residual bucket
}

/// Prerequisites: AND-of-ORs (each block needs one completed).
fn prereqs_met(prereqs: &[Vec<String>], completed: &BTreeSet<&String>) -> bool {
    prereqs
        .iter()
        .all(|ors| ors.iter().any(|f| completed.contains(&f)))
}

// ---------------------------------------------------------------------------
// Research (tech.daily — RESEARCH_DAILY_MATH.md) + production
// (production.daily_serial — PRODUCTION_LINE_MATH.md)
// ---------------------------------------------------------------------------

impl SimRuntime {
    /// Timed-idea expiry: `add_timed_idea = { idea days = N }` —
    /// decrement daily; on expiry remove from ideas + the list.
    fn timed_idea_expiry(st: &mut CountryState) {
        let mut expired: Vec<String> = Vec::new();
        for (idea, days) in st.timed_ideas.iter_mut() {
            *days -= 1;
            if *days <= 0 {
                expired.push(idea.clone());
            }
        }
        if !expired.is_empty() {
            st.timed_ideas.retain(|(_, d)| *d > 0);
            for idea in &expired {
                st.ideas.retain(|i| !i.eq_ignore_ascii_case(idea));
            }
        }
    }

    /// The `"tech.daily"` pass (session-47 evidence): per slot, daily
    /// points = `max(MIN_RESEARCH_SPEED, (1 + Σbonuses)/(1 + penalty))`
    /// (sub_1015b98a0); completion when points ≥ 110 × research_cost
    /// (sub_1015c1a10); empty slots bank +1.0/day to the
    /// BASE_RESEARCH_POINTS_SAVED cap (sub_1015bdca0); the AI pick
    /// (CreateTechStrategies model: ai_will_do score, deterministic
    /// argmax — the engine's weighted-random roll is a model choice).
    pub fn research_pass(&mut self, st: &mut CountryState, day: i64) {
        let _ = self.research_pass_inner(st, day, false);
    }

    fn research_pass_inner(
        &mut self,
        st: &mut CountryState,
        day: i64,
        is_player: bool,
    ) -> Vec<String> {
        let slots = st.research_slots.unwrap_or(2).max(0) as usize;
        // ---- fill free slots (the AI pick — skipped for human player) ----
        let active: Vec<String> = st.research_slots_in_progress.keys().cloned().collect();
        if !is_player && active.len() < slots {
            let taken: BTreeSet<String> =
                st.research_slots_in_progress.keys().cloned().collect();
            let mut candidates: Vec<(f64, String)> = Vec::new();
            let mut first: Option<String> = None;
            for (name, tech) in &self.dbs.techs {
                if st.technologies.contains_key(name) || taken.contains(name) {
                    continue;
                }
                // reachable: no parent, or a parent tech researched
                // (paths: parent.tech leads_to → this)
                let parents = self.dbs.tech_parents.get(name);
                if let Some(parents) = parents {
                    if !parents.iter().any(|p| st.technologies.contains_key(p)) {
                        continue;
                    }
                }
                if first.is_none() {
                    first = Some(name.clone());
                }
                // ai_will_do score (the PRE-PARSED cache; blocks
                // used to re-parse per tech per scan)
                if let Some(wb) = self.tech_wills.get(name) {
                    let doc = &self.dbs.tech_docs[tech.doc_id];
                    let s = eval_weight(wb, |trigs| {
                        matches!(eval_trigger_members(st, doc, trigs, &self.cfg), Some(true))
                    });
                    if s > 0.0 {
                        candidates.push((s, name.clone()));
                    }
                }
            }
            candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
            let mut picks = candidates.into_iter().map(|(_, n)| n).collect::<Vec<_>>();
            if picks.is_empty() {
                if let Some(f) = first {
                    picks.push(f);
                }
            }
            for tech in picks.into_iter().take(slots - active.len()) {
                self.assign_research(st, &tech, day);
            }
        }
        // ---- daily accumulation + completion ----
        let techs_done: Vec<String> = {
            let mut done = Vec::new();
            for (tech, slot) in st.research_slots_in_progress.iter_mut() {
                slot.points += slot.points_factor;
                let cost = self
                    .dbs
                    .techs
                    .get(tech)
                    .map(|t| BASE_TECH_COST * t.research_cost.unwrap_or(1.0))
                    .unwrap_or(BASE_TECH_COST);
                if slot.points >= cost {
                    done.push(tech.clone());
                }
            }
            done
        };
        for tech in &techs_done {
            st.research_slots_in_progress.remove(tech);
            st.technologies.insert(tech.clone(), 1);
            // the serializer law: researched techs invested
            // exactly 110 × research_cost
            let cost = self
                .dbs
                .techs
                .get(tech)
                .map(|t| BASE_TECH_COST * t.research_cost.unwrap_or(1.0))
                .unwrap_or(BASE_TECH_COST);
            st.research_points.insert(tech.clone(), cost);
        }
        // ---- empty slots bank ----
        if st.research_slots_in_progress.len() < slots {
            st.research_bank = (st.research_bank + 1.0).min(BASE_RESEARCH_POINTS_SAVED);
        }
        techs_done
    }

    /// SetResearch (sub_1015ba8d0): compute points_factor = the
    /// daily-speed expression evaluated NOW, withdraw the bank
    /// (capped by days left), pay the head start.
    pub fn assign_research(&self, st: &mut CountryState, tech: &str, day: i64) {
        let factor = self.research_speed(st, tech, day);
        let cost = self
            .dbs
            .techs
            .get(tech)
            .map(|t| BASE_TECH_COST * t.research_cost.unwrap_or(1.0))
            .unwrap_or(BASE_TECH_COST);
        // bank withdrawal: min(bank, days_left); head start = days × rate
        let days_left = (cost / factor).ceil();
        let withdraw = st.research_bank.min(days_left);
        st.research_bank -= withdraw;
        let head_start = withdraw * factor;
        st.research_slots_in_progress.insert(
            tech.to_string(),
            crate::ResearchSlot {
                points_factor: factor,
                used_saved_points: withdraw, // bank-days (the save field)
                points: head_start,
            },
        );
    }

    /// The daily-speed expression (sub_1015b98a0):
    /// `max(MIN_RESEARCH_SPEED, (1 + Σbonuses)/(1 + penalty))`.
    fn research_speed_inner(&self, st: &CountryState, tech: &str, year: i64) -> f64 {
        let td = self.dbs.techs.get(tech);
        // Σ add_tech_bonus matching the tech's categories, capped
        // (sub_1015b6f20); empty categories = universal bonus
        let mut bonus_sum = 0.0;
        for b in &st.tech_bonuses {
            let matches = b.categories.is_empty()
                || td.map(|t| {
                    t.categories
                        .iter()
                        .any(|c| b.categories.iter().any(|bc| c.eq_ignore_ascii_case(bc)))
                })
                .unwrap_or(false);
            if matches {
                bonus_sum += b.bonus;
            }
        }
        let d = bonus_sum.min(MAX_TECH_SHARING_BONUS);
        // ahead-of-time penalty: BASE_YEAR_AHEAD_PENALTY_FACTOR per
        // year ahead (sub_1015d56b0 — the engine's day-precision
        // epoch bookkeeping is partially UNRESOLVED in the evidence;
        // the per-year law is the gameplay-observable form)
        let p = match td.and_then(|t| t.start_year) {
            Some(y) if y > year => BASE_YEAR_AHEAD_PENALTY_FACTOR * (y - year) as f64,
            _ => 0.0,
        };
        ((1.0 + d) / (1.0 + p)).max(MIN_RESEARCH_SPEED)
    }

    /// The daily-speed expression at the campaign day.
    pub fn research_speed(&self, st: &CountryState, tech: &str, day: i64) -> f64 {
        let year = cw_sim::civil_from_days(day).0;
        self.research_speed_inner(st, tech, year)
    }

    /// The `"production.daily_serial"` military-line pass
    /// (session-47 evidence): efficiency gain (clamped to the
    /// NProduction bounds), `speed = base × factories × avg_eff`,
    /// `units/day = speed / build_cost_ic`, produced += units,
    /// stockpile += whole units.
    ///
    /// Model choices (the AI production driver was located but NOT
    /// traced): lines are created lazily from the country's OOB
    /// equipment needs (the union of its division templates'
    /// subunit equipment — capped at 5 lines, the observed GER
    /// line count), factories distributed evenly.
    /// `BASE_FACTORY_SPEED` — "Base factory speed multiplier (how
    /// much hoi3 style IC each factory gives)" — the construction
    /// per-factory output (the engine's construction-line speed
    /// setter is UNVERIFIED in the evidence; the define-cited
    /// value is the model choice).
    pub const BASE_FACTORY_SPEED: f64 = 4.0;

    pub fn production_pass(
        &mut self,
        st: &mut CountryState,
        military_factories: i64,
        civilian_factories: i64,
        needed_equipment: &[String],
    ) -> Vec<(i64, String, i64)> {
        self.production_pass_inner(st, military_factories, civilian_factories, needed_equipment, false)
    }

    fn production_pass_inner(
        &mut self,
        st: &mut CountryState,
        military_factories: i64,
        civilian_factories: i64,
        needed_equipment: &[String],
        is_player: bool,
    ) -> Vec<(i64, String, i64)> {
        // ---- line creation (lazy, once — skipped for human player) ----
        if !is_player && st.production_lines.is_empty() && !needed_equipment.is_empty() {
            // the needs are EQUIPMENT ARCHETYPES (the subunit `need`
            // surface); the concrete line equipment = the newest
            // concrete of that archetype within the current year
            // (model choice — the AI driver is untraced)
            let mut needs: Vec<String> = needed_equipment.to_vec();
            needs.sort();
            needs.dedup();
            let mut concrete: Vec<String> = Vec::new();
            for arch in &needs {
                let pick = self
                    .dbs
                    .equipment
                    .values()
                    .filter(|e| e.archetype.as_deref() == Some(arch.as_str()))
                    .filter(|e| !e.is_archetype && e.build_cost_ic.is_some())
                    .max_by_key(|e| e.year.unwrap_or(0).min(1936))
                    .map(|e| e.name.clone());
                if let Some(p) = pick {
                    concrete.push(p);
                }
            }
            let needs: Vec<String> = concrete.into_iter().take(5).collect();
            let per = if needs.is_empty() { 0 } else { military_factories / needs.len() as i64 };
            let mut extra = military_factories - per * needs.len() as i64;
            for (i, eq) in needs.iter().enumerate() {
                let mut f = per;
                if i == 0 {
                    f += extra;
                    extra = 0;
                }
                let cost = self.dbs.equipment[eq].build_cost_ic.unwrap_or(1.0);
                st.production_lines.push(ProductionLine {
                    equipment: eq.clone(),
                    requested_factories: f,
                    active_factories: f,
                    efficiency: BASE_FACTORY_START_EFFICIENCY,
                    produced: 0.0,
                    speed: 0.0,
                    cost,
                });
            }
        }
        // ---- the daily tick (CEquipmentProductionLine::DailyUpdate) ----
        for line in st.production_lines.iter_mut() {
            if line.active_factories <= 0 {
                // unused factory slots decay
                line.efficiency =
                    (line.efficiency - EFFICIENCY_LOSS_PER_UNUSED_DAY).max(0.0);
                line.speed = 0.0;
                continue;
            }
            // efficiency gain (sub_10133d860), clamped to bounds
            line.efficiency = (line.efficiency + BASE_FACTORY_EFFICIENCY_GAIN)
                .min(BASE_FACTORY_MAX_EFFICIENCY)
                .max(BASE_FACTORY_START_EFFICIENCY);
            // speed = base × factories × avg_eff (sub_101342d80; the
            // production-speed modifier set and resource shortage
            // penalty are 1.0/0.0 in this model — ledgered)
            line.speed = BASE_FACTORY_SPEED_MIL * line.active_factories as f64 * line.efficiency;
            // units per day = speed / cost; produced += units
            if line.cost > 0.0 {
                line.produced += line.speed / line.cost;
            }
            while line.produced >= 1.0 {
                line.produced -= 1.0;
                *st.equipment_stockpile.entry(line.equipment.clone()).or_insert(0) += 1;
            }
        }

        // ---- construction lines (CBuildingProductionLine::
        // DailyUpdate, session-47 evidence) ----
        self.construction_pass(st, civilian_factories)
    }

    /// The construction pass: fill costs from the buildings db,
    /// distribute civilian factories evenly, progress daily,
    /// complete levels (returned for world application).
    fn construction_pass(
        &self,
        st: &mut CountryState,
        civilian_factories: i64,
    ) -> Vec<(i64, String, i64)> {
        let mut completions = Vec::new();
        if st.construction_lines.is_empty() {
            return completions;
        }
        // pre-pass: fill costs; drop unknown buildings (ledgered)
        for l in st.construction_lines.iter_mut() {
            if l.cost == 0.0 {
                if let Some(b) = self.dbs.buildings.get(&l.building) {
                    l.cost = b.base_cost.unwrap_or(6000.0);
                }
            }
        }
        st.construction_lines.retain(|l| l.cost > 0.0 || l.instant_build);
        let n = st.construction_lines.len().max(1) as i64;
        let per = (civilian_factories / n).max(0);
        let mut extra = civilian_factories - per * n;
        for (i, l) in st.construction_lines.iter_mut().enumerate() {
            let mut f = per;
            if i == 0 {
                f += extra;
                extra = 0;
            }
            // `BASE_FACTORY_SPEED` (4.0): per-factory construction
            // output — the define-cited model choice (the engine's
            // construction speed setter is UNVERIFIED in evidence)
            l.speed = Self::BASE_FACTORY_SPEED * f as f64;
            if l.instant_build {
                let lvl = l.level.max(1);
                completions.push((l.state, l.building.clone(), lvl));
                l.level = 0;
                continue;
            }
            l.progress += l.speed;
            let cost = l.cost.max(1.0);
            let done = (l.progress / cost).floor() as i64;
            if done > 0 {
                l.progress -= done as f64 * cost;
                let lvl = done.min(l.level.max(0));
                if lvl > 0 {
                    completions.push((l.state, l.building.clone(), lvl));
                    l.level -= lvl;
                }
            }
        }
        st.construction_lines.retain(|l| l.level > 0);
        completions
    }
}

/// Per-country factory counts from the world: military + civilian
/// (Σ arms_factory / industrial_complex over owned states). The OOB
/// equipment needs moved to the construction-time cache
/// (`SimRuntime::needs_cache`).
pub(crate) fn country_factory_counts(world: &World, st: &CountryState) -> (i64, i64) {
    let mut military = 0i64;
    let mut civilian = 0i64;
    for id in &st.owned_states {
        if let Some(s) = world.states.get(id) {
            military += s.buildings.get("arms_factory").copied().unwrap_or(0);
            civilian += s.buildings.get("industrial_complex").copied().unwrap_or(0);
        }
    }
    (military, civilian)
}
/// FNV-1a-32 of a tag (the engine's token value — deterministic
/// per-country seed contribution).
fn tag_token(tag: &str) -> i64 {
    let mut h: u32 = 2166136261;
    for b in tag.bytes() {
        h ^= b.to_ascii_lowercase() as u32;
        h = h.wrapping_mul(16777619);
    }
    h as i32 as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, Focus, FocusTree};

    fn doc_from(text: &str) -> Doc {
        let data = text.as_bytes().to_vec();
        let parsed = cw_parser::text::parse(&data, 0).expect("test doc parses");
        Doc {
            path: "<test>".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::model::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        }
    }

    fn gated_sim(focus: Focus) -> (SimRuntime, CountryState) {
        let doc = doc_from("available = { has_completed_focus = GER_missing }\n");
        let av = doc
            .members_ro(doc.root())
            .find(|m| m.key == Some("available"))
            .unwrap()
            .idx;
        let mut focus = focus;
        focus.available_idx = Some(av);
        focus.doc_id = 0;

        let mut world = World::default();
        world.focus_db.trees.push(FocusTree {
            id: "german_focus".into(),
            countries: vec!["GER".into()],
            focuses: vec![focus],
            ..Default::default()
        });
        world.focus_db.docs = Arc::new(vec![doc]);
        let st = CountryState {
            tag: "GER".into(),
            focus: Some("ger_invalid".into()),
            ..Default::default()
        };
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(st.clone()),
                ..Default::default()
            },
        );
        let mut sim = SimRuntime::new(&world, &ExecConfig::default(), 7).unwrap();
        world.install_scope_snapshot(&mut sim.cfg);
        (sim, st)
    }

    fn focus_with(flags: (Option<bool>, Option<bool>)) -> Focus {
        Focus {
            id: "ger_invalid".into(),
            cost: Some(10),
            cancel_if_invalid: flags.0,
            continue_if_invalid: flags.1,
            ..Default::default()
        }
    }

    #[test]
    fn cancel_if_invalid_drops_the_focus() {
        let (mut sim, mut st) = gated_sim(focus_with((Some(true), None)));
        assert_eq!(sim.focus_pass(&mut st, "GER", 0, true), None);
        assert!(st.focus.is_none());
        assert_eq!(st.focus_progress, 0.0);
    }

    #[test]
    fn continue_if_invalid_keeps_progressing() {
        let (mut sim, mut st) = gated_sim(focus_with((None, Some(true))));
        assert_eq!(sim.focus_pass(&mut st, "GER", 0, true), None);
        assert_eq!(st.focus.as_deref(), Some("ger_invalid"));
        assert_eq!(st.focus_progress, focus_daily_progress(&st, false));
    }

    #[test]
    fn default_invalid_pauses_without_freezing_or_dropping() {
        let (mut sim, mut st) = gated_sim(focus_with((None, None)));
        assert_eq!(sim.focus_pass(&mut st, "GER", 0, true), None);
        assert_eq!(st.focus.as_deref(), Some("ger_invalid"));
        assert_eq!(st.focus_progress, 0.0);
    }

    #[test]
    fn unknown_gate_passes_with_ledger() {
        let (mut sim, mut st) = gated_sim(Focus {
            id: "ger_invalid".into(),
            cost: Some(10),
            ..Default::default()
        });
        // replace the doc's gate with an unmodelled trigger
        let doc = doc_from("available = { some_unmodelled_trigger = yes }\n");
        let av = doc
            .members_ro(doc.root())
            .find(|m| m.key == Some("available"))
            .unwrap()
            .idx;
        sim.focus_db.trees[0].focuses[0].available_idx = Some(av);
        sim.focus_docs = Arc::new(vec![doc]);

        assert_eq!(sim.focus_pass(&mut st, "GER", 0, true), None);
        assert_eq!(st.focus.as_deref(), Some("ger_invalid"));
        // not frozen: progress advanced despite the unknown trigger
        assert_eq!(st.focus_progress, focus_daily_progress(&st, false));
        assert!(st.skipped_triggers.contains_key("some_unmodelled_trigger"));
    }
}
