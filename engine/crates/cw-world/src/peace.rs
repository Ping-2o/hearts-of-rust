//! Full turn-based Peace Conferences (HOI4 Clausewitz model).
//!
//! Constants grounded in shipped `common/defines/00_defines.lua`:
//! * `PEACE_ACTION_MAX_COST = 9999.0` (`00_defines.lua:208`)
//! * `PEACE_SCORE_SCALE_FACTOR = 1.35` (`00_defines.lua:183`)
//! * `CORE_STATE_COST_MULT = 0.50` (core states cost 50% less war score)

use crate::diplomacy::VictoryPointMap;
use crate::{CountryState, World};
use std::collections::{HashMap, HashSet};

/// Maximum war score cost of a single peace conference action (`00_defines.lua:208`).
pub const PEACE_ACTION_MAX_COST: f32 = 9999.0;
/// Minimum war score cost of a single state demand.
pub const MIN_STATE_PEACE_COST: f32 = 10.0;
/// Base war score cost of demanding one state before VPs, industry, and manpower.
pub const BASE_STATE_PEACE_COST: f32 = 20.0;
/// Extra cost per victory point inside the state.
pub const VP_PEACE_COST_WEIGHT: f32 = 5.0;
/// Extra cost per civilian, military, or naval factory inside the state.
pub const FACTORY_PEACE_COST_WEIGHT: f32 = 10.0;
/// Extra cost per 1,000,000 population inside the state.
pub const MANPOWER_PEACE_COST_WEIGHT: f32 = 5.0;
/// Discount factor for states cored by the demanding winner (`50%` cheaper).
pub const CORE_STATE_COST_MULT: f32 = 0.50;
/// Discount factor for puppeting a defeated country relative to annexing its remaining states.
pub const PUPPET_COST_FACTOR: f32 = 0.50;
/// Minimum cost to puppet a defeated nation.
pub const MIN_PUPPET_COST: f32 = 50.0;

/// One victorious participant's war score budget in a [`PeaceConference`].
#[derive(Clone, Debug, PartialEq)]
pub struct WarScoreEntry {
    pub tag: String,
    pub total_score: f32,
    pub remaining_score: f32,
    pub passed: bool,
}

impl WarScoreEntry {
    pub fn new(tag: impl Into<String>, total_score: f32) -> Self {
        let s = total_score.max(0.0);
        Self {
            tag: tag.into(),
            total_score: s,
            remaining_score: s,
            passed: false,
        }
    }
}

/// An accepted demand made by a winner during a [`PeaceConference`].
#[derive(Clone, Debug, PartialEq)]
pub enum PeaceDemand {
    TakeState {
        winner: String,
        state_id: u32,
        cost: f32,
    },
    Puppet {
        winner: String,
        loser: String,
        cost: f32,
    },
    Liberate {
        winner: String,
        tag: String,
        state_id: u32,
        cost: f32,
    },
}

impl PeaceDemand {
    pub fn winner(&self) -> &str {
        match self {
            PeaceDemand::TakeState { winner, .. }
            | PeaceDemand::Puppet { winner, .. }
            | PeaceDemand::Liberate { winner, .. } => winner,
        }
    }

    pub fn cost(&self) -> f32 {
        match self {
            PeaceDemand::TakeState { cost, .. }
            | PeaceDemand::Puppet { cost, .. }
            | PeaceDemand::Liberate { cost, .. } => *cost,
        }
    }
}

/// Active or completed turn-based peace conference for a defeated coalition.
#[derive(Clone, Debug, PartialEq)]
pub struct PeaceConference {
    pub id: u32,
    pub war_id: u32,
    pub winners: Vec<WarScoreEntry>,
    pub losers: Vec<String>,
    pub contested_states: Vec<u32>,
    pub demands: Vec<PeaceDemand>,
    pub turn: u32,
    pub finished: bool,
}

impl PeaceConference {
    /// Create a new peace conference collecting all states owned by `losers`.
    /// Winners are sorted descending by `total_score` (tie-broken by tag).
    pub fn new(
        id: u32,
        war_id: u32,
        mut winners: Vec<WarScoreEntry>,
        losers: Vec<String>,
        world: &World,
    ) -> Self {
        winners.sort_by(|a, b| {
            b.total_score
                .partial_cmp(&a.total_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.tag.cmp(&b.tag))
        });

        let loser_set: HashSet<&str> = losers.iter().map(String::as_str).collect();
        let mut contested_states: Vec<u32> = world
            .states
            .values()
            .filter_map(|st| {
                let owner = st.owner.as_deref()?;
                if st.id > 0 && loser_set.contains(owner) {
                    Some(st.id as u32)
                } else {
                    None
                }
            })
            .collect();
        contested_states.sort_unstable();

        let finished = winners.is_empty() || contested_states.is_empty();
        Self {
            id,
            war_id,
            winners,
            losers,
            contested_states,
            demands: Vec::new(),
            turn: 1,
            finished,
        }
    }

    /// Compute the war score cost to take or liberate `state_id`.
    /// Core states are `50%` cheaper (`CORE_STATE_COST_MULT = 0.5`).
    pub fn state_cost(
        world: &World,
        vps: &VictoryPointMap,
        state_id: u32,
        is_core: bool,
    ) -> f32 {
        let Some(st) = world.states.get(&(state_id as i64)) else {
            return if is_core {
                MIN_STATE_PEACE_COST
            } else {
                BASE_STATE_PEACE_COST
            };
        };
        let vp = vps.state_total_vp(state_id) as f32;
        let factories = (st.buildings.get("industrial_complex").copied().unwrap_or(0)
            + st.buildings.get("arms_factory").copied().unwrap_or(0)
            + st.buildings.get("dockyard").copied().unwrap_or(0))
        .max(0) as f32;
        let manpower_m = (st.manpower.max(0) as f32) / 1_000_000.0;

        let raw = BASE_STATE_PEACE_COST
            + vp * VP_PEACE_COST_WEIGHT
            + factories * FACTORY_PEACE_COST_WEIGHT
            + manpower_m * MANPOWER_PEACE_COST_WEIGHT;
        let scaled = if is_core {
            raw * CORE_STATE_COST_MULT
        } else {
            raw
        };
        scaled.clamp(MIN_STATE_PEACE_COST, PEACE_ACTION_MAX_COST)
    }

    /// Compute the war score cost to puppet `loser` (50% of its remaining unclaimed states).
    pub fn puppet_cost(&self, world: &World, vps: &VictoryPointMap, loser: &str) -> f32 {
        let mut sum = 0.0f32;
        for &sid in &self.contested_states {
            if self.is_state_claimed(sid, world) {
                continue;
            }
            if world
                .states
                .get(&(sid as i64))
                .and_then(|s| s.owner.as_deref())
                == Some(loser)
            {
                sum += Self::state_cost(world, vps, sid, false);
            }
        }
        (sum * PUPPET_COST_FACTOR).clamp(MIN_PUPPET_COST, PEACE_ACTION_MAX_COST)
    }

    /// Return `true` if `state_id` is already claimed by a `TakeState`, `Liberate`, or `Puppet`
    /// demand on its owner.
    pub fn is_state_claimed(&self, state_id: u32, world: &World) -> bool {
        let owner = world
            .states
            .get(&(state_id as i64))
            .and_then(|s| s.owner.as_deref());
        self.demands.iter().any(|d| match d {
            PeaceDemand::TakeState { state_id: sid, .. }
            | PeaceDemand::Liberate { state_id: sid, .. } => *sid == state_id,
            PeaceDemand::Puppet { loser, .. } => owner == Some(loser.as_str()),
        })
    }

    /// Return `true` if `loser` has already been puppeted in this conference.
    pub fn is_loser_puppeted(&self, loser: &str) -> bool {
        self.demands
            .iter()
            .any(|d| matches!(d, PeaceDemand::Puppet { loser: l, .. } if l == loser))
    }

    /// List all contested state IDs that have not yet been claimed.
    pub fn unclaimed_states(&self, world: &World) -> Vec<u32> {
        self.contested_states
            .iter()
            .copied()
            .filter(|&sid| !self.is_state_claimed(sid, world))
            .collect()
    }

    /// Submit a demand for a winner, deducting its war score cost.
    pub fn submit_demand(&mut self, demand: PeaceDemand) -> Result<(), String> {
        if self.finished {
            return Err("Peace conference is already finished".into());
        }
        let cost = demand.cost();
        if cost < 0.0 || !cost.is_finite() {
            return Err(format!("Invalid demand cost: {cost}"));
        }

        // Validate target availability before mutating winner score.
        match &demand {
            PeaceDemand::TakeState { state_id, .. }
            | PeaceDemand::Liberate { state_id, .. } => {
                if !self.contested_states.contains(state_id) {
                    return Err(format!(
                        "State {state_id} is not contested in peace conference {}",
                        self.id
                    ));
                }
                let already = self.demands.iter().any(|d| {
                    matches!(
                        d,
                        PeaceDemand::TakeState { state_id: sid, .. }
                            | PeaceDemand::Liberate { state_id: sid, .. }
                            if sid == state_id
                    )
                });
                if already {
                    return Err(format!("State {state_id} has already been claimed"));
                }
            }
            PeaceDemand::Puppet { loser, .. } => {
                if !self.losers.iter().any(|l| l == loser) {
                    return Err(format!(
                        "{loser} is not a defeated participant in conference {}",
                        self.id
                    ));
                }
                if self.is_loser_puppeted(loser) {
                    return Err(format!("{loser} has already been puppeted"));
                }
            }
        }

        let winner_tag = demand.winner().to_string();
        let entry = self
            .winners
            .iter_mut()
            .find(|w| w.tag == winner_tag)
            .ok_or_else(|| format!("{winner_tag} is not a winner in conference {}", self.id))?;
        if entry.passed {
            return Err(format!("{winner_tag} has already passed"));
        }
        if entry.remaining_score + 1e-3 < cost {
            return Err(format!(
                "{winner_tag} lacks war score ({:.1} < {:.1})",
                entry.remaining_score, cost
            ));
        }

        entry.remaining_score = (entry.remaining_score - cost).max(0.0);
        self.demands.push(demand);
        Ok(())
    }

    /// Mark `winner_tag` as having passed in this peace conference.
    /// Sets `self.finished = true` and returns `true` when all winners have passed.
    pub fn pass_turn(&mut self, winner_tag: &str) -> Result<bool, String> {
        let entry = self
            .winners
            .iter_mut()
            .find(|w| w.tag == winner_tag)
            .ok_or_else(|| format!("{winner_tag} is not a winner in conference {}", self.id))?;
        entry.passed = true;
        if self.winners.iter().all(|w| w.passed) {
            self.finished = true;
            return Ok(true);
        }
        Ok(false)
    }

    /// Run one AI bidding turn for every non-player winner that has not yet passed.
    ///
    /// AI prioritizes:
    /// 1. Its own core states (50% cheaper + top priority bonus),
    /// 2. States in strategic regions adjacent/contiguous with territory it already owns or claimed,
    /// 3. High victory-point and high-industry states.
    ///
    /// Advances `self.turn` by 1 and marks `self.finished = true` when no unclaimed states
    /// remain or every winner has passed.
    pub fn run_ai_turn(
        &mut self,
        world: &World,
        vps: &VictoryPointMap,
        player_tag: Option<&str>,
    ) -> Vec<PeaceDemand> {
        if self.finished {
            return Vec::new();
        }

        // Precompute province -> strategic region map for regional adjacency scoring.
        let mut prov_region: HashMap<i64, i64> = HashMap::new();
        for (&rid, reg) in &world.strategic_regions {
            for &pid in &reg.provinces {
                prov_region.insert(pid, rid);
            }
        }
        let state_regions = |sid: u32| -> HashSet<i64> {
            let mut regs = HashSet::new();
            if let Some(st) = world.states.get(&(sid as i64)) {
                for &pid in &st.provinces {
                    if let Some(&rid) = prov_region.get(&pid) {
                        regs.insert(rid);
                    }
                }
            }
            regs
        };

        let mut submitted = Vec::new();
        let winner_tags: Vec<String> = self.winners.iter().map(|w| w.tag.clone()).collect();

        for wtag in winner_tags {
            if player_tag == Some(wtag.as_str()) {
                continue;
            }
            let Some(rem) = self
                .winners
                .iter()
                .find(|w| w.tag == wtag && !w.passed)
                .map(|w| w.remaining_score)
            else {
                continue;
            };

            // Regions currently held or already claimed by this winner.
            let mut held_regions: HashSet<i64> = HashSet::new();
            for st in world.states.values() {
                if st.owner.as_deref() == Some(wtag.as_str()) {
                    for &pid in &st.provinces {
                        if let Some(&rid) = prov_region.get(&pid) {
                            held_regions.insert(rid);
                        }
                    }
                }
            }
            for d in &self.demands {
                if let PeaceDemand::TakeState { winner, state_id, .. } = d {
                    if winner == &wtag {
                        held_regions.extend(state_regions(*state_id));
                    }
                }
            }

            let mut best: Option<(f32, u32, f32)> = None;
            for &sid in &self.contested_states {
                if self.is_state_claimed(sid, world) {
                    continue;
                }
                let is_core = world
                    .states
                    .get(&(sid as i64))
                    .map(|st| st.cores.iter().any(|c| c == &wtag))
                    .unwrap_or(false);
                let cost = Self::state_cost(world, vps, sid, is_core);
                if cost > rem + 1e-3 {
                    continue;
                }

                let vp = vps.state_total_vp(sid) as f32;
                let factories = world
                    .states
                    .get(&(sid as i64))
                    .map(|st| {
                        (st.buildings.get("industrial_complex").copied().unwrap_or(0)
                            + st.buildings.get("arms_factory").copied().unwrap_or(0)
                            + st.buildings.get("dockyard").copied().unwrap_or(0))
                        .max(0) as f32
                    })
                    .unwrap_or(0.0);
                let adjacent_region = state_regions(sid)
                    .iter()
                    .any(|rid| held_regions.contains(rid));

                let mut priority = vp * 10.0 + factories * 15.0;
                if is_core {
                    priority += 1000.0;
                }
                if adjacent_region {
                    priority += 250.0;
                }

                let replace = match best {
                    None => true,
                    Some((bp, bsid, _)) => {
                        priority > bp + 1e-4 || ((priority - bp).abs() <= 1e-4 && sid < bsid)
                    }
                };
                if replace {
                    best = Some((priority, sid, cost));
                }
            }

            if let Some((_, sid, cost)) = best {
                let demand = PeaceDemand::TakeState {
                    winner: wtag.clone(),
                    state_id: sid,
                    cost,
                };
                if self.submit_demand(demand.clone()).is_ok() {
                    submitted.push(demand);
                }
            } else if let Some(entry) = self.winners.iter_mut().find(|w| w.tag == wtag) {
                entry.passed = true;
            }
        }

        self.turn = self.turn.saturating_add(1);
        if self.winners.iter().all(|w| w.passed) || self.unclaimed_states(world).is_empty() {
            self.finished = true;
        }
        submitted
    }

    /// Execute all accepted demands on `world` and `province_controllers`:
    /// * Transfers state ownership & province control for `TakeState` and `Liberate`.
    /// * Marks puppeted nations (`overlord` & `subjects`) for `Puppet`.
    /// * Returns the deduplicated list of transferred state IDs.
    pub fn finalize(
        &mut self,
        world: &mut World,
        province_controllers: &mut HashMap<u32, String>,
    ) -> Vec<u32> {
        let mut transferred = Vec::new();
        let mut seen = HashSet::new();

        for demand in &self.demands {
            match demand {
                PeaceDemand::TakeState {
                    winner, state_id, ..
                } => {
                    if transfer_state(world, province_controllers, *state_id, winner, false)
                        && seen.insert(*state_id)
                    {
                        transferred.push(*state_id);
                    }
                }
                PeaceDemand::Liberate { tag, state_id, .. } => {
                    if transfer_state(world, province_controllers, *state_id, tag, true)
                        && seen.insert(*state_id)
                    {
                        transferred.push(*state_id);
                    }
                }
                PeaceDemand::Puppet { winner, loser, .. } => {
                    if let Some(c) = world.countries.get_mut(loser) {
                        let cs = c.state.get_or_insert_with(CountryState::default);
                        cs.overlord = Some(winner.clone());
                    }
                    if let Some(c) = world.countries.get_mut(winner) {
                        let cs = c.state.get_or_insert_with(CountryState::default);
                        cs.subjects
                            .insert(loser.clone(), ("autonomy_puppet".to_string(), Some(0.5)));
                    }
                    // Restore province control of the puppet's remaining owned states.
                    for st in world.states.values() {
                        if st.owner.as_deref() == Some(loser.as_str()) {
                            for &pid in &st.provinces {
                                if pid > 0 {
                                    province_controllers.insert(pid as u32, loser.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        self.finished = true;
        transferred
    }
}

fn transfer_state(
    world: &mut World,
    province_controllers: &mut HashMap<u32, String>,
    state_id: u32,
    new_owner: &str,
    add_core: bool,
) -> bool {
    let sid_i64 = state_id as i64;
    let Some(st) = world.states.get_mut(&sid_i64) else {
        return false;
    };
    let old_owner = st.owner.clone();
    st.owner = Some(new_owner.to_string());
    if add_core && !st.cores.iter().any(|c| c == new_owner) {
        st.cores.push(new_owner.to_string());
    }
    let provs = st.provinces.clone();

    if let Some(old) = old_owner {
        if let Some(cs) = world
            .countries
            .get_mut(&old)
            .and_then(|c| c.state.as_mut())
        {
            cs.owned_states.remove(&sid_i64);
        }
    }
    if let Some(cs) = world
        .countries
        .get_mut(new_owner)
        .and_then(|c| c.state.as_mut())
    {
        cs.owned_states.insert(sid_i64);
    }

    for pid in provs {
        if pid > 0 {
            province_controllers.insert(pid as u32, new_owner.to_string());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, State};
    use std::collections::BTreeMap;

    fn sample_conference_world() -> (World, VictoryPointMap) {
        let mut world = World::default();
        for (tag, name) in [
            ("GER", "Germany"),
            ("SOV", "Soviet Union"),
            ("POL", "Poland"),
            ("BLR", "Belarus"),
        ] {
            let mut c = Country {
                tag: tag.into(),
                name: name.into(),
                ..Default::default()
            };
            c.state = Some(CountryState {
                tag: tag.into(),
                ..Default::default()
            });
            world.countries.insert(tag.into(), c);
        }

        let mut b10 = BTreeMap::new();
        b10.insert("industrial_complex".into(), 4);
        b10.insert("arms_factory".into(), 2);

        // State 85 (Danzig): POL owned, GER core, 10 VP
        world.states.insert(
            85,
            State {
                id: 85,
                name: "STATE_85".into(),
                manpower: 1_000_000,
                owner: Some("POL".into()),
                cores: vec!["POL".into(), "GER".into()],
                provinces: vec![362, 363],
                ..Default::default()
            },
        );
        // State 10 (Warsaw): POL owned, high VP (30) & factories (6)
        world.states.insert(
            10,
            State {
                id: 10,
                name: "STATE_10".into(),
                manpower: 2_000_000,
                owner: Some("POL".into()),
                cores: vec!["POL".into()],
                provinces: vec![3544, 3545],
                buildings: b10,
                ..Default::default()
            },
        );
        // State 96 (Wilno): POL owned, SOV core, 5 VP
        world.states.insert(
            96,
            State {
                id: 96,
                name: "STATE_96".into(),
                manpower: 500_000,
                owner: Some("POL".into()),
                cores: vec!["POL".into(), "SOV".into(), "BLR".into()],
                provinces: vec![3320],
                ..Default::default()
            },
        );

        let mut pol_owned = std::collections::BTreeSet::new();
        pol_owned.extend([10, 85, 96]);
        world.countries.get_mut("POL").unwrap().state.as_mut().unwrap().owned_states = pol_owned;

        let mut vps = VictoryPointMap::default();
        vps.state_vp.insert(85, 10);
        vps.state_vp.insert(10, 30);
        vps.state_vp.insert(96, 5);

        (world, vps)
    }

    #[test]
    fn core_states_cost_half() {
        let (world, vps) = sample_conference_world();
        let non_core = PeaceConference::state_cost(&world, &vps, 10, false);
        let core = PeaceConference::state_cost(&world, &vps, 10, true);
        assert!((core - non_core * 0.5).abs() < 1e-4, "non_core={non_core}, core={core}");
        assert!(non_core > 100.0);
    }

    #[test]
    fn multi_turn_peace_conference_ai_and_finalize() {
        let (mut world, vps) = sample_conference_world();
        let mut conf = PeaceConference::new(
            1,
            7,
            vec![WarScoreEntry::new("GER", 500.0), WarScoreEntry::new("SOV", 400.0)],
            vec!["POL".into()],
            &world,
        );
        assert_eq!(conf.contested_states, vec![10, 85, 96]);
        assert_eq!(conf.turn, 1);
        assert!(!conf.finished);

        // Turn 1: Player GER takes core state 85 (Danzig) at 50% core discount.
        let cost_85 = PeaceConference::state_cost(&world, &vps, 85, true);
        conf.submit_demand(PeaceDemand::TakeState {
            winner: "GER".into(),
            state_id: 85,
            cost: cost_85,
        })
        .expect("GER take Danzig");

        // AI turn 1: SOV prioritizes its core state 96!
        let ai_t1 = conf.run_ai_turn(&world, &vps, Some("GER"));
        assert_eq!(ai_t1.len(), 1);
        assert!(matches!(
            &ai_t1[0],
            PeaceDemand::TakeState { winner, state_id: 96, .. } if winner == "SOV"
        ));
        assert_eq!(conf.turn, 2);
        assert!(!conf.finished);

        // Turn 2: GER passes, AI SOV takes remaining high-VP state 10 -> conference finishes!
        assert!(!conf.pass_turn("GER").unwrap());
        let ai_t2 = conf.run_ai_turn(&world, &vps, Some("GER"));
        assert_eq!(ai_t2.len(), 1);
        assert!(matches!(
            &ai_t2[0],
            PeaceDemand::TakeState { winner, state_id: 10, .. } if winner == "SOV"
        ));
        assert!(conf.finished);

        // Finalize applies ownership & province control.
        let mut prov_ctrl = HashMap::new();
        let transferred = conf.finalize(&mut world, &mut prov_ctrl);
        assert_eq!(transferred, vec![85, 96, 10]);
        assert_eq!(world.states[&85].owner.as_deref(), Some("GER"));
        assert_eq!(world.states[&96].owner.as_deref(), Some("SOV"));
        assert_eq!(world.states[&10].owner.as_deref(), Some("SOV"));
        assert_eq!(prov_ctrl.get(&362).map(String::as_str), Some("GER"));
        assert_eq!(prov_ctrl.get(&3544).map(String::as_str), Some("SOV"));
        assert_eq!(prov_ctrl.get(&3320).map(String::as_str), Some("SOV"));
    }

    #[test]
    fn finalize_handles_puppet_and_liberate() {
        let (mut world, vps) = sample_conference_world();
        let mut conf = PeaceConference::new(
            2,
            8,
            vec![WarScoreEntry::new("GER", 600.0)],
            vec!["POL".into()],
            &world,
        );
        let lib_cost = PeaceConference::state_cost(&world, &vps, 96, false);
        conf.submit_demand(PeaceDemand::Liberate {
            winner: "GER".into(),
            tag: "BLR".into(),
            state_id: 96,
            cost: lib_cost,
        })
        .unwrap();
        let pup_cost = conf.puppet_cost(&world, &vps, "POL");
        conf.submit_demand(PeaceDemand::Puppet {
            winner: "GER".into(),
            loser: "POL".into(),
            cost: pup_cost,
        })
        .unwrap();

        let mut prov_ctrl = HashMap::new();
        prov_ctrl.insert(3544, "GER".into());
        let transferred = conf.finalize(&mut world, &mut prov_ctrl);
        assert_eq!(transferred, vec![96]);
        assert_eq!(world.states[&96].owner.as_deref(), Some("BLR"));
        assert_eq!(prov_ctrl.get(&3320).map(String::as_str), Some("BLR"));
        // POL became puppet of GER and regained control of its remaining state 10.
        assert_eq!(
            world.countries["POL"].state.as_ref().unwrap().overlord.as_deref(),
            Some("GER")
        );
        assert!(world.countries["GER"]
            .state
            .as_ref()
            .unwrap()
            .subjects
            .contains_key("POL"));
        assert_eq!(prov_ctrl.get(&3544).map(String::as_str), Some("POL"));
    }
}
