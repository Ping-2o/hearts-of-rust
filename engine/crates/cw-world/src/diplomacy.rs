//! Diplomacy, wars, wargoal justification, victory points, capitulation, and peace.
//!
//! Engine constants verified against shipped `common/defines/00_defines.lua`,
//! `common/wargoals/00_invasion.txt`, `common/modifiers/00_static_modifiers.txt`,
//! and Binary Ninja (`hoi4.bndb`, `view_1` Mach-O x86_64):
//! * `NDiplomacy::BASE_GENERATE_WARGOAL_DAILY_PP = 0.2` (`00_defines.lua:113`, `0x102ea25b6`)
//! * `NDiplomacy::WARGOAL_VERSUS_MAJOR_AT_WAR_REDUCTION = -0.75` (`00_defines.lua:114`)
//! * `NDiplomacy::WARGOAL_WORLD_TENSION_REDUCTION = -0.5` (`00_defines.lua:115`)
//! * `NDiplomacy::WARGOAL_JUSTIFY_TENSION_FROM_PRODUCTION = 30.0` (`00_defines.lua:116`, `0x102ea2ae6`)
//! * `NDiplomacy::MIN_WARGOAL_JUSTIFY_COST = 2.0` (10 days min; `00_defines.lua:117`)
//! * `NDiplomacy::WARGOAL_PER_JUSTIFY_AND_WAR_COST_FACTOR = 1.5` (`00_defines.lua:118`)
//! * `NDiplomacy::TENSION_CB_WAR = 10`, `TENSION_NO_CB_WAR = 14` (`00_defines.lua:143-144`)
//! * `NCountry::BASE_SURRENDER_LIMIT = 0.8` (`00_defines.lua:393`, `0x102eb4d81`)
//! * `NCountry::SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES = 0.7` (`00_defines.lua:394`)
//! * `NCountry::MIN_SURRENDER_LIMIT = 0.2` (`00_defines.lua:395`)
//! * `war_support_bad_modifier.surrender_limit = -0.3` (`00_static_modifiers.txt:353`)

use crate::{par_map_indexed, ro_text, sorted_txt, text_doc, GameDate, World};
use cw_parser::model::Doc;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// `NDiplomacy.BASE_GENERATE_WARGOAL_DAILY_PP` (`common/defines/00_defines.lua:113`).
pub const BASE_GENERATE_WARGOAL_DAILY_PP: f64 = 0.2;
/// `NDiplomacy.WARGOAL_VERSUS_MAJOR_AT_WAR_REDUCTION` (`common/defines/00_defines.lua:114`).
pub const WARGOAL_VERSUS_MAJOR_AT_WAR_REDUCTION: f64 = -0.75;
/// `NDiplomacy.WARGOAL_WORLD_TENSION_REDUCTION` (`common/defines/00_defines.lua:115`).
pub const WARGOAL_WORLD_TENSION_REDUCTION: f64 = -0.5;
/// `NDiplomacy.WARGOAL_JUSTIFY_TENSION_FROM_PRODUCTION` (`common/defines/00_defines.lua:116`).
pub const WARGOAL_JUSTIFY_TENSION_FROM_PRODUCTION: f64 = 30.0;
/// `NDiplomacy.MIN_WARGOAL_JUSTIFY_COST` (`common/defines/00_defines.lua:117`: 2.0 / 0.2 = 10 days).
pub const MIN_WARGOAL_JUSTIFY_COST: f64 = 2.0;
/// Minimum wargoal justification duration in days (`MIN_WARGOAL_JUSTIFY_COST / BASE_GENERATE_WARGOAL_DAILY_PP`).
pub const MIN_WARGOAL_JUSTIFY_DAYS: u32 = 10;
/// `NDiplomacy.WARGOAL_PER_JUSTIFY_AND_WAR_COST_FACTOR` (`common/defines/00_defines.lua:118`).
pub const WARGOAL_PER_JUSTIFY_AND_WAR_COST_FACTOR: f64 = 1.5;
/// `take_state` base + 1-state justification time (`common/wargoals/00_invasion.txt:19-20`: 200 + 50).
pub const BASE_WARGOAL_GENERATE_DAYS: u32 = 250;
/// `take_claimed_state` / `take_core_state` base justification time (`common/wargoals/00_invasion.txt:91,117`).
pub const CLAIMED_WARGOAL_GENERATE_DAYS: u32 = 125;
/// `NDiplomacy.TENSION_CB_WAR` (`common/defines/00_defines.lua:144`).
pub const TENSION_CB_WAR: f32 = 10.0;
/// `NDiplomacy.TENSION_NO_CB_WAR` (`common/defines/00_defines.lua:143`).
pub const TENSION_NO_CB_WAR: f32 = 14.0;
/// `NCountry.BASE_SURRENDER_LIMIT` (`common/defines/00_defines.lua:393`).
pub const SURRENDER_LIMIT_BASE: f32 = 0.80;
/// `NCountry.SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES` (`common/defines/00_defines.lua:394`).
pub const SURRENDER_LIMIT_MULT_NO_CORES: f32 = 0.70;
/// `NCountry.MIN_SURRENDER_LIMIT` (`common/defines/00_defines.lua:395`).
pub const MIN_SURRENDER_LIMIT: f32 = 0.20;
/// `war_support_bad_modifier.surrender_limit` (`common/modifiers/00_static_modifiers.txt:353`).
pub const WAR_SUPPORT_BAD_SURRENDER_LIMIT: f32 = -0.30;

const DEFAULT_1936_MAJORS: &[&str] = &["GER", "ENG", "FRA", "ITA", "SOV", "USA", "JAP"];

/// Victory point totals loaded from `history/states/*.txt`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VictoryPointMap {
    /// Province id -> victory point value (1936 start).
    pub prov_vp: HashMap<u32, u32>,
    /// State id -> sum of province victory points in that state.
    pub state_vp: HashMap<u32, u32>,
}

impl VictoryPointMap {
    /// Parse `victory_points = { <prov> <vp> }` across all `history/states/*.txt`
    /// files in parallel using `std::thread::scope`.
    pub fn load(game_dir: &Path) -> Result<Self, String> {
        let states_dir = game_dir.join("history/states");
        if !states_dir.is_dir() {
            return Err(format!(
                "history/states directory not found: {}",
                states_dir.display()
            ));
        }
        let files = sorted_txt(&states_dir);
        let parsed = par_map_indexed(&files, |_i, file| -> Result<Option<(u32, Vec<(u32, u32)>)>, String> {
            let doc = text_doc(file).map_err(|e| e.0)?;
            let Some(item) = doc.members_ro(0).find(|m| m.key.is_some()) else {
                return Ok(None);
            };
            if !doc.is_container(item.idx) {
                return Ok(None);
            }
            let mut state_id: Option<u32> = None;
            let mut hist_idx: Option<u32> = None;
            for m in doc.members_ro(item.idx) {
                match m.key {
                    Some("id") => {
                        if let Some(id) = doc.val_int(m.idx) {
                            if id > 0 {
                                state_id = Some(id as u32);
                            }
                        }
                    }
                    Some("history") => hist_idx = Some(m.idx),
                    _ => {}
                }
            }
            let (Some(sid), Some(h)) = (state_id, hist_idx) else {
                return Ok(None);
            };
            let mut pairs = Vec::new();
            for m in doc.members_ro(h) {
                if m.key == Some("victory_points") && doc.is_container(m.idx) {
                    let mut nums = Vec::new();
                    for v in doc.members_ro(m.idx) {
                        if v.key.is_none() {
                            if let Some(n) = doc.val_int(v.idx) {
                                nums.push(n);
                            }
                        }
                    }
                    for chunk in nums.chunks_exact(2) {
                        if chunk[0] > 0 && chunk[1] > 0 {
                            pairs.push((chunk[0] as u32, chunk[1] as u32));
                        }
                    }
                }
            }
            Ok(Some((sid, pairs)))
        })?;

        let mut prov_vp: HashMap<u32, u32> = HashMap::new();
        let mut state_vp: HashMap<u32, u32> = HashMap::new();
        for (sid, pairs) in parsed.into_iter().flatten() {
            if pairs.is_empty() {
                continue;
            }
            let mut local: HashMap<u32, u32> = HashMap::new();
            for (pid, vp) in pairs {
                local.insert(pid, vp);
            }
            let sum: u32 = local.values().copied().sum();
            if sum > 0 {
                state_vp.insert(sid, sum);
            }
            for (pid, vp) in local {
                prov_vp.insert(pid, vp);
            }
        }
        Ok(Self { prov_vp, state_vp })
    }

    /// Return the victory point value of a province (0 if none).
    pub fn province_vp(&self, prov_id: u32) -> u32 {
        self.prov_vp.get(&prov_id).copied().unwrap_or(0)
    }

    /// Return the summed victory point value of a state (0 if none).
    pub fn state_total_vp(&self, state_id: u32) -> u32 {
        self.state_vp.get(&state_id).copied().unwrap_or(0)
    }
}

/// Unique identifier for a [`War`].
pub type WarId = u32;

/// An active or concluded war between attacker and defender coalitions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct War {
    pub id: WarId,
    pub name: String,
    pub attackers: Vec<String>,
    pub defenders: Vec<String>,
    pub start_day: u32,
    pub active: bool,
}

/// An in-progress or completed wargoal justification from `from` against `target`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WargoalJustification {
    pub from: String,
    pub target: String,
    pub days_elapsed: u32,
    pub days_required: u32,
    pub ready: bool,
}

/// Outcome of a war peace / annexation settlement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeaceReport {
    pub war_id: WarId,
    pub winner: String,
    pub loser: String,
    pub annexed_states: Vec<u32>,
}

/// A settlement whose annexation is deferred until the player's peace
/// conference closes (so the loser is not annexed out from under the UI).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingPeace {
    pub war_id: WarId,
    pub winner: String,
    pub loser: String,
    /// States the loser owned when the war resolved (the conference's menu).
    pub state_ids: Vec<u32>,
    /// Whether the player was the loser (never auto-annex without a game-over).
    pub player_is_loser: bool,
}

/// World-level diplomatic state: wars, justifications, capitulations, and world tension (0..=100).
#[derive(Clone, Debug, Default)]
pub struct DiplomacyState {
    pub wars: Vec<War>,
    pub justifications: Vec<WargoalJustification>,
    pub capitulated: HashSet<String>,
    pub next_war_id: WarId,
    pub world_tension: f32,
    /// Settlements waiting on the peace conference before states transfer.
    pub pending_peace: Vec<PendingPeace>,
    /// Set when the player lost a war: the GUI must show game over before
    /// any annexation is applied.
    pub pending_player_game_over: Option<String>,
}

impl DiplomacyState {
    /// Construct a fresh diplomatic state seeded from `world`, including historical
    /// 1936 starting wars (from executed `CountryState::wars_with` and/or shipped
    /// `history/countries/*.txt` `declare_war_on` blocks — notably Italy `ITA` vs
    /// Ethiopia `ETH`).
    pub fn from_world(world: &World) -> Self {
        let mut state = Self {
            wars: Vec::new(),
            justifications: Vec::new(),
            capitulated: HashSet::new(),
            next_war_id: 1,
            world_tension: 0.0,
            pending_peace: Vec::new(),
            pending_player_game_over: None,
        };

        // 1. Seed wars already evaluated into CountryState::wars_with.
        let mut seeded_pairs: Vec<(String, String)> = Vec::new();
        for (tag, country) in &world.countries {
            if let Some(cs) = country.state.as_ref() {
                for foe in &cs.wars_with {
                    seeded_pairs.push((tag.clone(), foe.clone()));
                }
            }
        }

        // 2. If countries were not executed yet (e.g. `World::load_for_gui`), scan
        //    non-date-keyed 1936 `declare_war_on` blocks from `history/countries/*.txt`.
        if seeded_pairs.is_empty() && !world.game_dir.as_os_str().is_empty() {
            seeded_pairs.extend(scan_1936_declare_wars(&world.game_dir, world));
        }

        for (att, def) in seeded_pairs {
            if att == def || state.are_at_war(&att, &def) {
                continue;
            }
            if !world.countries.is_empty()
                && (!world.countries.contains_key(&att) || !world.countries.contains_key(&def))
            {
                continue;
            }
            state.push_war(world, &att, &def, 0);
        }

        // 3. Guarantee historical 1936 Italo-Ethiopian War whenever both ITA and ETH
        //    are present in an unexecuted or 1936-history world and not already seeded.
        if world.countries.contains_key("ITA")
            && world.countries.contains_key("ETH")
            && !state.are_at_war("ITA", "ETH")
        {
            let ita_unexecuted = world
                .countries
                .get("ITA")
                .map(|c| c.state.is_none())
                .unwrap_or(false);
            if ita_unexecuted {
                state.push_war(world, "ITA", "ETH", 0);
            }
        }

        if !state.wars.is_empty() {
            // Historical 1936 starting tension (~2% from the Italo-Ethiopian War).
            state.world_tension = (state.wars.len() as f32 * 2.0).min(100.0);
        }
        state
    }

    fn alloc_war_id(&mut self) -> WarId {
        let id = self.next_war_id.max(1);
        self.next_war_id = id + 1;
        id
    }

    fn push_war(&mut self, world: &World, attacker: &str, defender: &str, start_day: u32) -> WarId {
        let id = self.alloc_war_id();
        let name = war_display_name(world, attacker, defender);
        self.wars.push(War {
            id,
            name,
            attackers: vec![attacker.to_string()],
            defenders: vec![defender.to_string()],
            start_day,
            active: true,
        });
        id
    }

    /// Return `true` if `a` and `b` are on opposing sides of any active war.
    pub fn are_at_war(&self, a: &str, b: &str) -> bool {
        if a == b {
            return false;
        }
        self.wars.iter().any(|w| {
            w.active
                && ((w.attackers.iter().any(|t| t == a) && w.defenders.iter().any(|t| t == b))
                    || (w.defenders.iter().any(|t| t == a) && w.attackers.iter().any(|t| t == b)))
        })
    }

    /// Sorted list of all active enemy country tags of `tag`.
    pub fn enemies_of(&self, tag: &str) -> Vec<String> {
        let mut set = BTreeSet::new();
        for w in self.wars.iter().filter(|w| w.active) {
            if w.attackers.iter().any(|t| t == tag) {
                for d in &w.defenders {
                    if d != tag {
                        set.insert(d.clone());
                    }
                }
            } else if w.defenders.iter().any(|t| t == tag) {
                for a in &w.attackers {
                    if a != tag {
                        set.insert(a.clone());
                    }
                }
            }
        }
        set.into_iter().collect()
    }

    /// Sorted list of all co-belligerent allies fighting alongside `tag` in active wars.
    pub fn allies_in_war(&self, tag: &str) -> Vec<String> {
        let mut set = BTreeSet::new();
        for w in self.wars.iter().filter(|w| w.active) {
            if w.attackers.iter().any(|t| t == tag) {
                for a in &w.attackers {
                    if a != tag {
                        set.insert(a.clone());
                    }
                }
            } else if w.defenders.iter().any(|t| t == tag) {
                for d in &w.defenders {
                    if d != tag {
                        set.insert(d.clone());
                    }
                }
            }
        }
        set.into_iter().collect()
    }

    /// Active or ready wargoal justification from `from` against `target`, if any.
    pub fn justification_for(&self, from: &str, target: &str) -> Option<&WargoalJustification> {
        self.justifications
            .iter()
            .find(|j| j.from == from && j.target == target)
    }

    /// Return `true` if `from` has a completed wargoal against `target`.
    pub fn has_ready_wargoal(&self, world: &World, from: &str, target: &str) -> bool {
        if self
            .justifications
            .iter()
            .any(|j| j.from == from && j.target == target && j.ready)
        {
            return true;
        }
        world
            .countries
            .get(from)
            .and_then(|c| c.state.as_ref())
            .is_some_and(|cs| cs.wargoals.contains_key(target))
    }

    /// Compute `(days_required, initial_pp_cost)` for `from` justifying a wargoal against `target`,
    /// grounded in `common/defines/00_defines.lua` and `common/wargoals/00_invasion.txt`.
    pub fn compute_justify_days_and_pp(
        &self,
        world: &World,
        from: &str,
        target: &str,
    ) -> (u32, f64) {
        let has_claim_or_core = world.states.values().any(|st| {
            st.owner.as_deref() == Some(target)
                && (st.cores.iter().any(|c| c == from)
                    || world
                        .countries
                        .get(from)
                        .and_then(|c| c.state.as_ref())
                        .is_some_and(|cs| cs.state_claims.contains(&st.id)))
        });
        let base_days = if has_claim_or_core {
            CLAIMED_WARGOAL_GENERATE_DAYS as f64
        } else {
            BASE_WARGOAL_GENERATE_DAYS as f64
        };

        // Linear world-tension discount: up to -50% at 100% WT (`WARGOAL_WORLD_TENSION_REDUCTION`).
        let wt_frac = (self.world_tension / 100.0).clamp(0.0, 1.0) as f64;
        let mut factor = 1.0 + WARGOAL_WORLD_TENSION_REDUCTION * wt_frac;

        let ideology = country_ideology(world, from);
        match ideology {
            "fascism" => {
                let at_war_with_major = self
                    .enemies_of(from)
                    .iter()
                    .any(|e| is_major_country(world, e));
                if at_war_with_major {
                    factor *= 1.0 + WARGOAL_VERSUS_MAJOR_AT_WAR_REDUCTION;
                } else {
                    factor *= 0.85;
                }
            }
            "communism" => {
                factor *= 0.90;
            }
            _ => {}
        }

        // Additional simultaneous justification penalty (`WARGOAL_PER_JUSTIFY_AND_WAR_COST_FACTOR`).
        let concurrent = self
            .justifications
            .iter()
            .filter(|j| j.from == from && !j.ready)
            .count();
        if concurrent > 0 {
            factor *= 1.0 + (WARGOAL_PER_JUSTIFY_AND_WAR_COST_FACTOR - 1.0) * concurrent as f64;
        }

        let days = (base_days * factor.max(0.10))
            .round()
            .max(MIN_WARGOAL_JUSTIFY_DAYS as f64) as u32;
        let pp_cost = (days as f64 * BASE_GENERATE_WARGOAL_DAILY_PP)
            .max(MIN_WARGOAL_JUSTIFY_COST)
            .round();
        (days, pp_cost)
    }

    /// Begin justifying a wargoal from `from` against `target`.
    /// Validates tags, checks not already at war or justifying, deducts initial PP,
    /// and computes `days_required` based on world tension and ideology.
    pub fn start_justify_wargoal(
        &mut self,
        world: &mut World,
        from: &str,
        target: &str,
    ) -> Result<(), String> {
        if from.is_empty() || target.is_empty() {
            return Err("Country tag cannot be empty".into());
        }
        if from == target {
            return Err(format!("Cannot justify wargoal against self ({from})"));
        }
        if !world.countries.is_empty() {
            if !world.countries.contains_key(from) {
                return Err(format!("Unknown country tag: {from}"));
            }
            if !world.countries.contains_key(target) {
                return Err(format!("Unknown target country tag: {target}"));
            }
        }
        if self.are_at_war(from, target) {
            return Err(format!("{from} is already at war with {target}"));
        }
        if self
            .justifications
            .iter()
            .any(|j| j.from == from && j.target == target)
        {
            return Err(format!(
                "{from} already has a wargoal justification against {target}"
            ));
        }

        let (days_required, pp_cost) = self.compute_justify_days_and_pp(world, from, target);
        if let Some(cs) = world
            .countries
            .get_mut(from)
            .and_then(|c| c.state.as_mut())
        {
            if cs.political_power + 1e-9 < pp_cost {
                return Err(format!(
                    "Insufficient political power: need {pp_cost:.0}, have {:.0}",
                    cs.political_power
                ));
            }
            cs.political_power -= pp_cost;
        }

        self.justifications.push(WargoalJustification {
            from: from.to_string(),
            target: target.to_string(),
            days_elapsed: 0,
            days_required,
            ready: false,
        });
        // Small tension rise scaled from `WARGOAL_JUSTIFY_TENSION_FROM_PRODUCTION` (30.0 / 30 = +1%).
        let tension_delta = (WARGOAL_JUSTIFY_TENSION_FROM_PRODUCTION as f32 / 30.0).max(0.5);
        self.world_tension = (self.world_tension + tension_delta).min(100.0);
        Ok(())
    }

    /// Declare war from `attacker` against `defender`.
    /// Creates a new [`War`] (or joins an existing active coalition war), bumps
    /// `world_tension`, updates `CountryState` war sets, and clears any used justification.
    pub fn declare_war(
        &mut self,
        world: &mut World,
        attacker: &str,
        defender: &str,
    ) -> Result<WarId, String> {
        if attacker.is_empty() || defender.is_empty() {
            return Err("Country tag cannot be empty".into());
        }
        if attacker == defender {
            return Err(format!("Cannot declare war on self ({attacker})"));
        }
        if !world.countries.is_empty() {
            if !world.countries.contains_key(attacker) {
                return Err(format!("Unknown attacker tag: {attacker}"));
            }
            if !world.countries.contains_key(defender) {
                return Err(format!("Unknown defender tag: {defender}"));
            }
        }
        if self.are_at_war(attacker, defender) {
            return Err(format!("{attacker} is already at war with {defender}"));
        }

        let had_cb = self.has_ready_wargoal(world, attacker, defender);
        self.justifications
            .retain(|j| !(j.from == attacker && j.target == defender));
        if let Some(cs) = world
            .countries
            .get_mut(attacker)
            .and_then(|c| c.state.as_mut())
        {
            cs.wargoals.remove(defender);
            cs.wars_with.insert(defender.to_string());
        }
        if let Some(cs) = world
            .countries
            .get_mut(defender)
            .and_then(|c| c.state.as_mut())
        {
            cs.defensive_wars.insert(attacker.to_string());
        }

        let tension_bump = if had_cb {
            TENSION_CB_WAR
        } else {
            TENSION_NO_CB_WAR
        };
        self.world_tension = (self.world_tension + tension_bump).min(100.0);

        // Join an existing active war if attacker is already fighting one of defender's faction allies.
        if let Some(war) = self.wars.iter_mut().find(|w| {
            w.active
                && w.attackers.iter().any(|t| t == attacker)
                && w.defenders
                    .iter()
                    .any(|d| same_faction(world, d, defender))
        }) {
            if !war.defenders.iter().any(|d| d == defender) {
                war.defenders.push(defender.to_string());
            }
            return Ok(war.id);
        }

        let war_id = self.push_war(world, attacker, defender, 0);
        Ok(war_id)
    }

    /// Call `ally` into active war `war_id` on the same side as `caller`.
    pub fn call_ally(
        &mut self,
        world: &World,
        war_id: WarId,
        caller: &str,
        ally: &str,
    ) -> Result<(), String> {
        if caller == ally {
            return Err(format!("Cannot call self ({caller}) as ally"));
        }
        if !world.countries.is_empty() && !world.countries.contains_key(ally) {
            return Err(format!("Unknown ally tag: {ally}"));
        }
        let war = self
            .wars
            .iter_mut()
            .find(|w| w.id == war_id && w.active)
            .ok_or_else(|| format!("Active war {war_id} not found"))?;

        let caller_attacker = war.attackers.iter().any(|t| t == caller);
        let caller_defender = war.defenders.iter().any(|t| t == caller);
        if !caller_attacker && !caller_defender {
            return Err(format!("{caller} is not a belligerent in war {war_id}"));
        }
        if war.attackers.iter().any(|t| t == ally) || war.defenders.iter().any(|t| t == ally) {
            return Err(format!("{ally} is already in war {war_id}"));
        }

        let is_eligible = same_faction(world, caller, ally)
            || is_subject_or_overlord(world, caller, ally)
            || (caller_defender && has_guarantee(world, ally, caller));
        if !is_eligible {
            return Err(format!(
                "{ally} is not an eligible ally, subject, or guarantor of {caller}"
            ));
        }

        if caller_attacker {
            war.attackers.push(ally.to_string());
        } else {
            war.defenders.push(ally.to_string());
        }
        Ok(())
    }

    /// Effective surrender threshold for `tag` in `MIN_SURRENDER_LIMIT..=0.99`,
    /// based on `SURRENDER_LIMIT_BASE` (0.80) adjusted by `war_support`
    /// (`war_support_bad_modifier`: up to -0.30 below 50% war support) and
    /// `SURRENDER_LIMIT_MULT_NO_CORES` (0.70 when owning no core states).
    pub fn surrender_limit(&self, world: &World, tag: &str) -> f32 {
        let mut limit = SURRENDER_LIMIT_BASE;
        let ws = world
            .countries
            .get(tag)
            .and_then(|c| c.state.as_ref())
            .and_then(|cs| cs.war_support)
            .unwrap_or(0.50)
            .clamp(0.0, 1.0) as f32;
        if ws < 0.50 {
            let scale = (0.50 - ws) / 0.50;
            limit += WAR_SUPPORT_BAD_SURRENDER_LIMIT * scale;
        }
        let owns_any = world
            .states
            .values()
            .any(|st| st.owner.as_deref() == Some(tag));
        let owns_core = world
            .states
            .values()
            .any(|st| st.owner.as_deref() == Some(tag) && st.cores.iter().any(|c| c == tag));
        if owns_any && !owns_core {
            limit *= SURRENDER_LIMIT_MULT_NO_CORES;
        }
        limit.clamp(MIN_SURRENDER_LIMIT, 0.99)
    }

    /// Compute `lost_core_vp / total_core_vp` for `tag` (falling back to
    /// `lost_core_provinces / total_core_provinces` if `total_core_vp == 0`),
    /// returning a ratio in `0.0..=1.0`.
    pub fn surrender_progress(
        &self,
        world: &World,
        vps: &VictoryPointMap,
        province_controllers: &HashMap<u32, String>,
        tag: &str,
    ) -> f32 {
        let owned_cores: Vec<&crate::State> = world
            .states
            .values()
            .filter(|st| st.owner.as_deref() == Some(tag) && st.cores.iter().any(|c| c == tag))
            .collect();
        let target_states: Vec<&crate::State> = if !owned_cores.is_empty() {
            owned_cores
        } else {
            world
                .states
                .values()
                .filter(|st| st.owner.as_deref() == Some(tag))
                .collect()
        };

        let mut total_vp: u64 = 0;
        let mut lost_vp: u64 = 0;
        let mut total_provs: u64 = 0;
        let mut lost_provs: u64 = 0;

        for st in target_states {
            for &pid in &st.provinces {
                if pid <= 0 {
                    continue;
                }
                let prov_id = pid as u32;
                let controller = province_controllers
                    .get(&prov_id)
                    .map(String::as_str)
                    .unwrap_or(tag);
                let lost = controller != tag;
                let vp = vps.province_vp(prov_id) as u64;
                total_vp += vp;
                total_provs += 1;
                if lost {
                    lost_vp += vp;
                    lost_provs += 1;
                }
            }
        }

        if total_vp > 0 {
            (lost_vp as f32 / total_vp as f32).clamp(0.0, 1.0)
        } else if total_provs > 0 {
            (lost_provs as f32 / total_provs as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Evaluate capitulations for all active belligerents and resolve peace
    /// whenever all major defenders (or all defenders, or symmetrically attackers)
    /// in an active war have capitulated.
    pub fn check_capitulations_and_peace(
        &mut self,
        world: &mut World,
        vps: &VictoryPointMap,
        province_controllers: &mut HashMap<u32, String>,
    ) -> Vec<PeaceReport> {
        self.check_capitulations_and_peace_deferring(world, vps, province_controllers, None)
    }

    /// Like [`Self::check_capitulations_and_peace`], but when `defer_tag` (the
    /// player) is a belligerent, the loser's states are queued in
    /// [`Self::pending_peace`] instead of being annexed immediately. The peace
    /// conference UI then transfers what it chooses, and the remainder is
    /// settled by [`Self::resolve_pending_peace`].
    pub fn check_capitulations_and_peace_deferring(
        &mut self,
        world: &mut World,
        vps: &VictoryPointMap,
        province_controllers: &mut HashMap<u32, String>,
        defer_tag: Option<&str>,
    ) -> Vec<PeaceReport> {
        let mut belligerents: BTreeSet<String> = BTreeSet::new();
        for w in self.wars.iter().filter(|w| w.active) {
            for t in &w.attackers {
                belligerents.insert(t.clone());
            }
            for t in &w.defenders {
                belligerents.insert(t.clone());
            }
        }

        for tag in belligerents {
            if self.capitulated.contains(&tag) {
                continue;
            }
            let prog = self.surrender_progress(world, vps, province_controllers, &tag);
            let limit = self.surrender_limit(world, &tag);
            if prog + 1e-5 >= limit {
                self.capitulated.insert(tag);
            }
        }

        let mut reports = Vec::new();
        let mut resolved_indices: Vec<(usize, String, Vec<String>)> = Vec::new();

        for (idx, war) in self.wars.iter().enumerate() {
            if !war.active || war.attackers.is_empty() || war.defenders.is_empty() {
                continue;
            }
            let def_defeated = side_defeated(world, &war.defenders, &self.capitulated);
            let att_defeated = side_defeated(world, &war.attackers, &self.capitulated);
            if def_defeated {
                let winner = primary_victor(&war.attackers, &self.capitulated);
                resolved_indices.push((idx, winner, war.defenders.clone()));
            } else if att_defeated {
                let winner = primary_victor(&war.defenders, &self.capitulated);
                resolved_indices.push((idx, winner, war.attackers.clone()));
            }
        }

        for (idx, winner, losers) in resolved_indices {
            let war_id = self.wars[idx].id;
            self.wars[idx].active = false;
            for loser in losers {
                self.capitulated.insert(loser.clone());
                let defer = defer_tag.is_some_and(|pt| pt == winner || pt == loser);
                if defer {
                    let mut state_ids: Vec<u32> = world
                        .states
                        .values()
                        .filter(|st| st.owner.as_deref() == Some(loser.as_str()))
                        .filter(|st| st.id > 0)
                        .map(|st| st.id as u32)
                        .collect();
                    state_ids.sort_unstable();
                    let player_is_loser = defer_tag == Some(loser.as_str());
                    self.pending_peace.push(PendingPeace {
                        war_id,
                        winner: winner.clone(),
                        loser: loser.clone(),
                        state_ids: state_ids.clone(),
                        player_is_loser,
                    });
                    // Report the contested states without transferring ownership yet.
                    reports.push(PeaceReport {
                        war_id,
                        winner: winner.clone(),
                        loser: loser.clone(),
                        annexed_states: state_ids,
                    });
                } else {
                    let report =
                        annex_loser_states(world, province_controllers, war_id, &winner, &loser);
                    reports.push(report);
                }
            }
            self.sync_world_war_sets(world);
        }

        reports
    }

    /// Settle deferred peaces after the player's peace conference has closed.
    /// States already transferred by the conference are skipped because
    /// [`annex_loser_states`] only takes what the loser still owns. A defeated
    /// player is never annexed here: it is flagged for a game-over screen instead.
    pub fn resolve_pending_peace(
        &mut self,
        world: &mut World,
        province_controllers: &mut HashMap<u32, String>,
    ) -> Vec<PeaceReport> {
        let pending = std::mem::take(&mut self.pending_peace);
        let mut reports = Vec::new();
        for p in pending {
            if p.player_is_loser {
                self.pending_player_game_over = Some(p.loser);
                continue;
            }
            // A conference that puppeted the loser must not have its states annexed.
            let puppeted = world
                .countries
                .get(&p.loser)
                .and_then(|c| c.state.as_ref())
                .and_then(|s| s.overlord.as_ref())
                .is_some();
            if puppeted {
                continue;
            }
            reports.push(annex_loser_states(
                world,
                province_controllers,
                p.war_id,
                &p.winner,
                &p.loser,
            ));
        }
        reports
    }

    /// Manually resolve peace / annexation against a capitulated enemy in an active war.
    pub fn offer_peace(
        &mut self,
        world: &mut World,
        winner: &str,
        loser: &str,
        province_controllers: &mut HashMap<u32, String>,
    ) -> Result<PeaceReport, String> {
        if !self.are_at_war(winner, loser) {
            return Err(format!("{winner} is not at war with {loser}"));
        }
        if !self.capitulated.contains(loser) {
            return Err(format!("{loser} has not capitulated yet"));
        }
        let war_idx = self
            .wars
            .iter()
            .position(|w| {
                w.active
                    && ((w.attackers.iter().any(|t| t == winner)
                        && w.defenders.iter().any(|t| t == loser))
                        || (w.defenders.iter().any(|t| t == winner)
                            && w.attackers.iter().any(|t| t == loser)))
            })
            .ok_or_else(|| format!("No active war found between {winner} and {loser}"))?;

        let war_id = self.wars[war_idx].id;
        let report = annex_loser_states(world, province_controllers, war_id, winner, loser);

        // If all opponents on loser's side are now capitulated, close the war.
        let loser_is_def = self.wars[war_idx].defenders.iter().any(|t| t == loser);
        let side = if loser_is_def {
            &self.wars[war_idx].defenders
        } else {
            &self.wars[war_idx].attackers
        };
        if side_defeated(world, side, &self.capitulated) {
            self.wars[war_idx].active = false;
        }
        self.sync_world_war_sets(world);
        Ok(report)
    }

    /// Advance diplomacy by one in-game day: increment wargoal justifications and
    /// check capitulations and peace settlements.
    pub fn tick_day(
        &mut self,
        world: &mut World,
        vps: &VictoryPointMap,
        province_controllers: &mut HashMap<u32, String>,
    ) -> Vec<PeaceReport> {
        self.tick_day_deferring_player(world, vps, province_controllers, None)
    }

    /// Advance one day, deferring annexation while `player_tag` is a belligerent
    /// so the peace conference can run before states change hands.
    pub fn tick_day_deferring_player(
        &mut self,
        world: &mut World,
        vps: &VictoryPointMap,
        province_controllers: &mut HashMap<u32, String>,
        player_tag: Option<&str>,
    ) -> Vec<PeaceReport> {
        for j in &mut self.justifications {
            if !j.ready {
                j.days_elapsed = j.days_elapsed.saturating_add(1);
                if j.days_elapsed >= j.days_required {
                    j.ready = true;
                }
            }
        }
        self.check_capitulations_and_peace_deferring(world, vps, province_controllers, player_tag)
    }

    fn sync_world_war_sets(&self, world: &mut World) {
        let mut att_wars: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut def_wars: HashMap<String, BTreeSet<String>> = HashMap::new();
        for w in self.wars.iter().filter(|w| w.active) {
            for a in &w.attackers {
                for d in &w.defenders {
                    att_wars.entry(a.clone()).or_default().insert(d.clone());
                    def_wars.entry(d.clone()).or_default().insert(a.clone());
                }
            }
        }
        for (tag, country) in &mut world.countries {
            if let Some(cs) = country.state.as_mut() {
                cs.wars_with = att_wars.remove(tag).unwrap_or_default();
                cs.defensive_wars = def_wars.remove(tag).unwrap_or_default();
            }
        }
    }
}

fn annex_loser_states(
    world: &mut World,
    province_controllers: &mut HashMap<u32, String>,
    war_id: WarId,
    winner: &str,
    loser: &str,
) -> PeaceReport {
    let mut annexed_states: Vec<u32> = Vec::new();
    let state_ids: Vec<i64> = world
        .states
        .values()
        .filter(|st| st.owner.as_deref() == Some(loser))
        .map(|st| st.id)
        .collect();

    for sid in state_ids {
        if let Some(st) = world.states.get_mut(&sid) {
            st.owner = Some(winner.to_string());
            for &pid in &st.provinces {
                if pid > 0 {
                    province_controllers.insert(pid as u32, winner.to_string());
                }
            }
            if sid > 0 {
                annexed_states.push(sid as u32);
            }
        }
        if let Some(cs) = world
            .countries
            .get_mut(loser)
            .and_then(|c| c.state.as_mut())
        {
            cs.owned_states.remove(&sid);
        }
        if let Some(cs) = world
            .countries
            .get_mut(winner)
            .and_then(|c| c.state.as_mut())
        {
            cs.owned_states.insert(sid);
        }
    }

    annexed_states.sort_unstable();
    PeaceReport {
        war_id,
        winner: winner.to_string(),
        loser: loser.to_string(),
        annexed_states,
    }
}

fn side_defeated(world: &World, side: &[String], capitulated: &HashSet<String>) -> bool {
    if side.is_empty() {
        return false;
    }
    let majors: Vec<&String> = side.iter().filter(|t| is_major_country(world, t)).collect();
    if !majors.is_empty() {
        majors.iter().all(|t| capitulated.contains(t.as_str()))
    } else {
        side.iter().all(|t| capitulated.contains(t.as_str()))
    }
}

fn primary_victor(side: &[String], capitulated: &HashSet<String>) -> String {
    side.iter()
        .find(|t| !capitulated.contains(t.as_str()))
        .or_else(|| side.first())
        .cloned()
        .unwrap_or_default()
}

fn country_ideology<'a>(world: &'a World, tag: &str) -> &'a str {
    world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|cs| cs.politics.as_ref())
        .map(|p| p.ruling_party.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("neutrality")
}

fn is_major_country(world: &World, tag: &str) -> bool {
    if let Some(major) = world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|cs| cs.major)
    {
        return major;
    }
    if DEFAULT_1936_MAJORS.contains(&tag) {
        return true;
    }
    let factories: i64 = world
        .states
        .values()
        .filter(|st| st.owner.as_deref() == Some(tag))
        .map(|st| {
            st.buildings.get("industrial_complex").copied().unwrap_or(0)
                + st.buildings.get("arms_factory").copied().unwrap_or(0)
                + st.buildings.get("dockyard").copied().unwrap_or(0)
        })
        .sum();
    factories >= 35
}

fn faction_root<'a>(world: &'a World, tag: &'a str) -> Option<&'a str> {
    let cs = world.countries.get(tag)?.state.as_ref()?;
    if let Some(ref leader) = cs.faction_leader {
        if !leader.is_empty() {
            return Some(leader.as_str());
        }
    }
    if cs.faction.as_ref().is_some_and(|f| !f.is_empty()) {
        return Some(tag);
    }
    None
}

fn same_faction(world: &World, a: &str, b: &str) -> bool {
    match (faction_root(world, a), faction_root(world, b)) {
        (Some(ra), Some(rb)) => ra == rb,
        _ => false,
    }
}

fn is_subject_or_overlord(world: &World, a: &str, b: &str) -> bool {
    let a_over_b = world
        .countries
        .get(b)
        .and_then(|c| c.state.as_ref())
        .is_some_and(|cs| cs.overlord.as_deref() == Some(a))
        || world
            .countries
            .get(a)
            .and_then(|c| c.state.as_ref())
            .is_some_and(|cs| cs.subjects.contains_key(b));
    let b_over_a = world
        .countries
        .get(a)
        .and_then(|c| c.state.as_ref())
        .is_some_and(|cs| cs.overlord.as_deref() == Some(b))
        || world
            .countries
            .get(b)
            .and_then(|c| c.state.as_ref())
            .is_some_and(|cs| cs.subjects.contains_key(a));
    a_over_b || b_over_a
}

fn has_guarantee(world: &World, guarantor: &str, target: &str) -> bool {
    world
        .countries
        .get(guarantor)
        .and_then(|c| c.state.as_ref())
        .is_some_and(|cs| cs.guarantees.contains(target))
}

fn war_display_name(world: &World, attacker: &str, defender: &str) -> String {
    if attacker == "ITA" && defender == "ETH" {
        return "Italo-Ethiopian War".to_string();
    }
    let att_name = world
        .countries
        .get(attacker)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(attacker);
    let def_name = world
        .countries
        .get(defender)
        .map(|c| c.name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(defender);
    format!("{att_name}-{def_name} War")
}

/// Scan `history/countries/*.txt` for 1936-start `declare_war_on` blocks
/// (outside date-keyed blocks such as `1939.1.1 = { ... }`).
fn scan_1936_declare_wars(game_dir: &Path, world: &World) -> Vec<(String, String)> {
    let dir = game_dir.join("history/countries");
    if !dir.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for file in sorted_txt(&dir) {
        let Some(fname) = file.file_name().map(|s| s.to_string_lossy()) else {
            continue;
        };
        let Some((tag, _)) = fname.split_once(" - ") else {
            continue;
        };
        if !world.countries.is_empty() && !world.countries.contains_key(tag) {
            continue;
        }
        let Ok(doc) = text_doc(&file) else {
            continue;
        };
        collect_1936_declare_wars(&doc, 0, tag, &mut out);
    }
    out
}

fn collect_1936_declare_wars(
    doc: &Doc,
    node_idx: u32,
    attacker: &str,
    out: &mut Vec<(String, String)>,
) {
    for m in doc.members_ro(node_idx) {
        let Some(key) = m.key else { continue };
        // Skip date-keyed blocks (e.g. `1939.1.1 = { declare_war_on = { target = CHI } }`).
        if GameDate::parse(key).is_some() {
            continue;
        }
        if key.eq_ignore_ascii_case("declare_war_on") && doc.is_container(m.idx) {
            for field in doc.members_ro(m.idx) {
                if field
                    .key
                    .is_some_and(|k| k.eq_ignore_ascii_case("target"))
                {
                    if let Some(target) = ro_text(doc, field.idx) {
                        out.push((attacker.to_string(), target.to_ascii_uppercase()));
                    }
                }
            }
        } else if key.eq_ignore_ascii_case("if") && doc.is_container(m.idx) {
            collect_1936_declare_wars(doc, m.idx, attacker, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, PoliticsState, State};
    use std::path::PathBuf;

    fn make_country(tag: &str, name: &str, ideology: &str, pp: f64, ws: f64) -> Country {
        let mut cs = CountryState {
            tag: tag.to_string(),
            political_power: pp,
            war_support: Some(ws),
            politics: Some(PoliticsState {
                ruling_party: ideology.to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        if tag == "GER" || tag == "ENG" || tag == "FRA" {
            cs.major = Some(true);
        }
        Country {
            tag: tag.to_string(),
            name: name.to_string(),
            state: Some(cs),
            ..Default::default()
        }
    }

    fn synthetic_world() -> (World, VictoryPointMap, HashMap<u32, String>) {
        let mut world = World::default();
        world
            .countries
            .insert("GER".into(), make_country("GER", "Germany", "fascism", 150.0, 0.8));
        world
            .countries
            .insert("POL".into(), make_country("POL", "Poland", "neutrality", 100.0, 0.5));
        world
            .countries
            .insert("ITA".into(), make_country("ITA", "Italy", "fascism", 100.0, 0.6));

        // Link GER and ITA in the Axis faction.
        if let Some(cs) = world.countries.get_mut("GER").and_then(|c| c.state.as_mut()) {
            cs.faction = Some("Axis".into());
            cs.owned_states.insert(64);
        }
        if let Some(cs) = world.countries.get_mut("ITA").and_then(|c| c.state.as_mut()) {
            cs.faction_leader = Some("GER".into());
        }
        if let Some(cs) = world.countries.get_mut("POL").and_then(|c| c.state.as_mut()) {
            cs.owned_states.insert(10);
            cs.owned_states.insert(87);
        }

        world.states.insert(
            64,
            State {
                id: 64,
                name: "STATE_64".into(),
                owner: Some("GER".into()),
                cores: vec!["GER".into()],
                provinces: vec![6521, 3522],
                ..Default::default()
            },
        );
        world.states.insert(
            10,
            State {
                id: 10,
                name: "STATE_10".into(),
                owner: Some("POL".into()),
                cores: vec!["POL".into()],
                provinces: vec![3544, 402],
                ..Default::default()
            },
        );
        world.states.insert(
            87,
            State {
                id: 87,
                name: "STATE_87".into(),
                owner: Some("POL".into()),
                cores: vec!["POL".into()],
                provinces: vec![9508, 9509],
                ..Default::default()
            },
        );

        let mut vps = VictoryPointMap::default();
        vps.prov_vp.insert(6521, 50);
        vps.prov_vp.insert(3522, 5);
        vps.state_vp.insert(64, 55);
        // Poland total = 25 + 10 + 5 = 40 VP
        vps.prov_vp.insert(3544, 25);
        vps.prov_vp.insert(402, 10);
        vps.prov_vp.insert(9508, 5);
        vps.state_vp.insert(10, 35);
        vps.state_vp.insert(87, 5);

        let mut controllers = HashMap::new();
        for st in world.states.values() {
            let owner = st.owner.clone().unwrap_or_default();
            for &pid in &st.provinces {
                controllers.insert(pid as u32, owner.clone());
            }
        }
        (world, vps, controllers)
    }

    #[test]
    fn justify_declare_capture_capitulate_and_annex() {
        let (mut world, vps, mut controllers) = synthetic_world();
        let mut diplo = DiplomacyState::from_world(&world);
        assert!(diplo.wars.is_empty());

        // Self-justification rejected.
        assert!(diplo.start_justify_wargoal(&mut world, "GER", "GER").is_err());

        // Start justification GER -> POL.
        let pp_before = world.countries["GER"].state.as_ref().unwrap().political_power;
        diplo.start_justify_wargoal(&mut world, "GER", "POL").unwrap();
        let pp_after = world.countries["GER"].state.as_ref().unwrap().political_power;
        assert!(pp_after < pp_before, "expected PP deduction");

        let j = diplo.justification_for("GER", "POL").unwrap().clone();
        assert!((125..=250).contains(&j.days_required), "days={}", j.days_required);
        assert!(!j.ready);

        // Duplicate justification rejected.
        assert!(diplo.start_justify_wargoal(&mut world, "GER", "POL").is_err());

        // Advance days until ready.
        for _ in 0..j.days_required {
            let reports = diplo.tick_day(&mut world, &vps, &mut controllers);
            assert!(reports.is_empty());
        }
        assert!(diplo.has_ready_wargoal(&world, "GER", "POL"));

        // Declare war.
        let wt_before = diplo.world_tension;
        let war_id = diplo.declare_war(&mut world, "GER", "POL").unwrap();
        assert!(diplo.are_at_war("GER", "POL"));
        assert!(diplo.are_at_war("POL", "GER"));
        assert_eq!(diplo.enemies_of("GER"), vec!["POL".to_string()]);
        assert!(diplo.world_tension > wt_before);
        assert!(diplo.justification_for("GER", "POL").is_none());

        // Call Axis ally ITA into the war.
        diplo.call_ally(&world, war_id, "GER", "ITA").unwrap();
        assert_eq!(diplo.allies_in_war("GER"), vec!["ITA".to_string()]);
        assert!(diplo.are_at_war("ITA", "POL"));

        // Capture Warsaw (25 / 40 = 62.5% < 80%): no capitulation yet.
        controllers.insert(3544, "GER".into());
        let prog1 = diplo.surrender_progress(&world, &vps, &controllers, "POL");
        assert!((prog1 - 0.625).abs() < 1e-4, "prog1={prog1}");
        assert!(diplo.tick_day(&mut world, &vps, &mut controllers).is_empty());
        assert!(!diplo.capitulated.contains("POL"));

        // Capture second VP (35 / 40 = 87.5% >= 80%): Poland capitulates & is annexed!
        controllers.insert(402, "GER".into());
        let prog2 = diplo.surrender_progress(&world, &vps, &controllers, "POL");
        assert!((prog2 - 0.875).abs() < 1e-4, "prog2={prog2}");
        let reports = diplo.tick_day(&mut world, &vps, &mut controllers);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].war_id, war_id);
        assert_eq!(reports[0].winner, "GER");
        assert_eq!(reports[0].loser, "POL");
        assert_eq!(reports[0].annexed_states, vec![10, 87]);
        assert!(diplo.capitulated.contains("POL"));
        assert!(!diplo.are_at_war("GER", "POL"));
        assert_eq!(world.states[&10].owner.as_deref(), Some("GER"));
        assert_eq!(world.states[&87].owner.as_deref(), Some("GER"));
        assert_eq!(controllers.get(&9509).map(String::as_str), Some("GER"));
    }

    #[test]
    fn player_peace_is_deferred_until_conference_resolves() {
        let (mut world, vps, mut controllers) = synthetic_world();
        let mut diplo = DiplomacyState::from_world(&world);
        diplo.declare_war(&mut world, "GER", "POL").unwrap();
        world
            .countries
            .get_mut("POL")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .war_support = Some(0.0);
        controllers.insert(3544, "GER".into());

        let reports =
            diplo.tick_day_deferring_player(&mut world, &vps, &mut controllers, Some("GER"));
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].loser, "POL");
        assert!(!reports[0].annexed_states.is_empty());
        // Ownership must NOT move before the conference.
        assert_eq!(world.states[&10].owner.as_deref(), Some("POL"));
        assert_eq!(diplo.pending_peace.len(), 1);

        let settled = diplo.resolve_pending_peace(&mut world, &mut controllers);
        assert_eq!(settled.len(), 1);
        assert_eq!(world.states[&10].owner.as_deref(), Some("GER"));
        assert!(diplo.pending_peace.is_empty());
    }

    #[test]
    fn defeated_player_is_not_annexed_without_game_over() {
        let (mut world, vps, mut controllers) = synthetic_world();
        let mut diplo = DiplomacyState::from_world(&world);
        diplo.declare_war(&mut world, "GER", "POL").unwrap();
        world
            .countries
            .get_mut("POL")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .war_support = Some(0.0);
        controllers.insert(3544, "GER".into());

        let _ = diplo.tick_day_deferring_player(&mut world, &vps, &mut controllers, Some("POL"));
        assert_eq!(world.states[&10].owner.as_deref(), Some("POL"));
        let settled = diplo.resolve_pending_peace(&mut world, &mut controllers);
        assert!(settled.is_empty());
        assert_eq!(world.states[&10].owner.as_deref(), Some("POL"), "player never auto-annexed");
        assert_eq!(diplo.pending_player_game_over.as_deref(), Some("POL"));
    }

    #[test]
    fn low_war_support_lowers_surrender_limit() {
        let (mut world, vps, mut controllers) = synthetic_world();
        // Set POL war_support = 0.0 -> surrender limit drops from 0.80 to 0.50.
        world.countries.get_mut("POL").unwrap().state.as_mut().unwrap().war_support = Some(0.0);
        let mut diplo = DiplomacyState::from_world(&world);
        assert!((diplo.surrender_limit(&world, "POL") - 0.50).abs() < 1e-4);

        diplo.declare_war(&mut world, "GER", "POL").unwrap();
        // Capture 25/40 = 62.5% >= 50%: POL capitulates immediately!
        controllers.insert(3544, "GER".into());
        let reports = diplo.check_capitulations_and_peace(&mut world, &vps, &mut controllers);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].loser, "POL");
    }

    #[test]
    fn zero_vp_country_falls_back_to_province_count() {
        let (mut world, _, mut controllers) = synthetic_world();
        let empty_vps = VictoryPointMap::default();
        let mut diplo = DiplomacyState::from_world(&world);
        diplo.declare_war(&mut world, "GER", "POL").unwrap();

        // POL has 4 core provinces (3544, 402, 9508, 9509). Lose 3 => 0.75 < 0.80.
        controllers.insert(3544, "GER".into());
        controllers.insert(402, "GER".into());
        controllers.insert(9508, "GER".into());
        let p3 = diplo.surrender_progress(&world, &empty_vps, &controllers, "POL");
        assert!((p3 - 0.75).abs() < 1e-4);
        assert!(diplo.check_capitulations_and_peace(&mut world, &empty_vps, &mut controllers).is_empty());

        // Lose 4th => 1.0 >= 0.80 -> capitulates.
        controllers.insert(9509, "GER".into());
        let reports = diplo.check_capitulations_and_peace(&mut world, &empty_vps, &mut controllers);
        assert_eq!(reports.len(), 1);
    }

    #[test]
    fn real_game_vps_and_1936_ita_eth_war() {
        let Some(game_dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from) else {
            return;
        };
        if !game_dir.is_dir() {
            return;
        }
        let vps = VictoryPointMap::load(&game_dir).expect("VictoryPointMap::load failed");
        assert!(vps.prov_vp.len() > 500, "expected hundreds of VP provinces");
        assert_eq!(vps.province_vp(6521), 50, "Berlin VP");
        assert_eq!(vps.province_vp(9904), 40, "Rome VP");
        assert_eq!(vps.province_vp(5010), 5, "Addis Ababa VP");
        assert_eq!(vps.province_vp(3544), 25, "Warsaw VP");
        assert_eq!(vps.province_vp(11506), 50, "Paris VP");
        assert_eq!(vps.province_vp(6103), 50, "London VP");
        assert_eq!(vps.province_vp(6380), 50, "Moscow VP");

        let mut world = World::load_for_gui(&game_dir).expect("World::load_for_gui failed");
        let mut diplo = DiplomacyState::from_world(&world);
        assert!(diplo.are_at_war("ITA", "ETH"), "1936 ITA vs ETH war must be active");
        assert_eq!(diplo.enemies_of("ITA"), vec!["ETH".to_string()]);
        assert_eq!(diplo.enemies_of("ETH"), vec!["ITA".to_string()]);

        // Simulate Italy capturing all Ethiopian core provinces -> Ethiopia capitulates & peace fires.
        let mut controllers: HashMap<u32, String> = HashMap::new();
        for st in world.states.values() {
            let Some(owner) = st.owner.as_ref() else { continue };
            for &pid in &st.provinces {
                if pid > 0 {
                    controllers.insert(pid as u32, owner.clone());
                }
            }
        }
        for st in world.states.values() {
            if st.owner.as_deref() == Some("ETH") {
                for &pid in &st.provinces {
                    if pid > 0 {
                        controllers.insert(pid as u32, "ITA".into());
                    }
                }
            }
        }
        let reports = diplo.tick_day(&mut world, &vps, &mut controllers);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].winner, "ITA");
        assert_eq!(reports[0].loser, "ETH");
        assert!(reports[0].annexed_states.contains(&271));
        assert!(!diplo.are_at_war("ITA", "ETH"));
    }
}
