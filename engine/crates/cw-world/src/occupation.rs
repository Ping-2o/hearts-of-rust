//! Occupation, resistance, compliance, garrison suppression, and sabotage.
//!
//! Constants grounded in shipped `common/defines/00_defines.lua` and
//! `common/occupation_laws/occupation_laws.txt`:
//! * `RESISTANCE_TARGET_BASE = 35.0` (`00_defines.lua:517`)
//! * `RESISTANCE_TARGET_MODIFIER_PER_COMPLIANCE = -0.5` (`00_defines.lua:522`)
//! * `RESISTANCE_TARGET_MODIFIER_IS_AT_PEACE = -10.0` (`00_defines.lua:524`)
//! * `RESISTANCE_GROWTH_BASE = 0.2`, `RESISTANCE_DECAY_BASE = 0.1` (`00_defines.lua:546,558`)
//! * `COMPLIANCE_GROWTH_BASE = 0.075` (`00_defines.lua:562`)
//! * `COMPLIANCE_DECAY_AT_MAX_COMPLIANCE = -0.083` (`00_defines.lua:569`)
//! * `RESISTANCE_SABOTAGE_THRESHOLD = 25.0` (`00_defines.lua:377` `RESISTANCE_IMPORTANT_LEVEL = 0.25`)
//! * `RESISTANCE_ACTIVITY_CHANCE_AT_MAX_RESISTANCE = 0.312` (`00_defines.lua:574`)
//! * `COMPLIANCE_FACTOR_ON_STATE_CONTROLLER_CHANGE = -0.5` (`00_defines.lua:514`)

use crate::World;
use std::collections::HashMap;

/// Base resistance target percentage (`00_defines.lua:517`).
pub const RESISTANCE_TARGET_BASE: f32 = 35.0;
/// Resistance target change per 1% compliance (`00_defines.lua:522`).
pub const RESISTANCE_TARGET_PER_COMPLIANCE: f32 = -0.5;
/// Resistance target change while controller is at peace (`00_defines.lua:524`).
pub const RESISTANCE_TARGET_AT_PEACE: f32 = -10.0;
/// Daily resistance growth toward target (`00_defines.lua:558`).
pub const RESISTANCE_GROWTH_BASE: f32 = 0.2;
/// Daily resistance decay toward target (`00_defines.lua:546`).
pub const RESISTANCE_DECAY_BASE: f32 = 0.1;
/// Base daily compliance gain in percentage points (`00_defines.lua:562`).
pub const COMPLIANCE_GROWTH_BASE: f32 = 0.075;
/// Compliance natural decay at 100% compliance (`00_defines.lua:569`).
pub const COMPLIANCE_DECAY_AT_MAX: f32 = -0.083;
/// Resistance percentage threshold at which sabotage events can trigger (`00_defines.lua:377`).
pub const RESISTANCE_SABOTAGE_THRESHOLD: f32 = 25.0;
/// Daily sabotage chance at 100% resistance before garrison mitigation (`00_defines.lua:574`).
pub const RESISTANCE_ACTIVITY_CHANCE_AT_MAX: f32 = 0.312;

/// Shipped occupation policy laws (`common/occupation_laws/occupation_laws.txt`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OccupationLaw {
    NoGarrison,
    #[default]
    CivilianOversight,
    LocalPoliceForce,
    SecretPolice,
    MilitaryGovernor,
    MartialLaw,
    BrutalOppression,
}

impl OccupationLaw {
    pub const ALL: [OccupationLaw; 7] = [
        OccupationLaw::NoGarrison,
        OccupationLaw::CivilianOversight,
        OccupationLaw::LocalPoliceForce,
        OccupationLaw::SecretPolice,
        OccupationLaw::MilitaryGovernor,
        OccupationLaw::MartialLaw,
        OccupationLaw::BrutalOppression,
    ];

    /// Resistance target modifier in percentage points (`occupation_laws.txt`).
    #[inline]
    pub const fn resistance_target_modifier(self) -> f32 {
        match self {
            OccupationLaw::NoGarrison => 40.0,
            OccupationLaw::CivilianOversight => 0.0,
            OccupationLaw::LocalPoliceForce => -15.0,
            OccupationLaw::SecretPolice => -30.0,
            OccupationLaw::MilitaryGovernor => -35.0,
            OccupationLaw::MartialLaw => -60.0,
            OccupationLaw::BrutalOppression => -75.0,
        }
    }

    /// Daily compliance gain modifier in percentage points (`occupation_laws.txt`).
    #[inline]
    pub const fn compliance_gain_modifier(self) -> f32 {
        match self {
            OccupationLaw::NoGarrison => 0.0,
            OccupationLaw::CivilianOversight => 0.0,
            OccupationLaw::LocalPoliceForce => -0.025,
            OccupationLaw::SecretPolice => -0.040,
            OccupationLaw::MilitaryGovernor => -0.045,
            OccupationLaw::MartialLaw => -0.055,
            OccupationLaw::BrutalOppression => -0.110,
        }
    }

    /// Whether the law disables positive compliance gain (`no_compliance_gain = 1`).
    #[inline]
    pub const fn blocks_compliance_gain(self) -> bool {
        matches!(self, OccupationLaw::NoGarrison)
    }

    /// Multiplier applied to required garrison size (`1.0 + required_garrison_factor`).
    #[inline]
    pub const fn garrison_requirement_mult(self) -> f32 {
        match self {
            OccupationLaw::NoGarrison => 0.0,
            OccupationLaw::CivilianOversight => 0.75,
            OccupationLaw::LocalPoliceForce => 0.65,
            OccupationLaw::SecretPolice => 0.85,
            OccupationLaw::MilitaryGovernor => 1.0,
            OccupationLaw::MartialLaw => 1.0,
            OccupationLaw::BrutalOppression => 1.25,
        }
    }

    /// Extra local factory yield bonus from the law (`local_factories`).
    #[inline]
    pub const fn local_factories_bonus(self) -> f32 {
        match self {
            OccupationLaw::SecretPolice => 0.05,
            _ => 0.0,
        }
    }

    /// Extra local resource yield bonus from the law (`local_resources`).
    #[inline]
    pub const fn local_resources_bonus(self) -> f32 {
        match self {
            OccupationLaw::SecretPolice => 0.05,
            OccupationLaw::MilitaryGovernor
            | OccupationLaw::MartialLaw
            | OccupationLaw::BrutalOppression => 0.10,
            _ => 0.0,
        }
    }

    #[inline]
    pub const fn display_name(self) -> &'static str {
        match self {
            OccupationLaw::NoGarrison => "No Garrison",
            OccupationLaw::CivilianOversight => "Civilian Oversight",
            OccupationLaw::LocalPoliceForce => "Local Police Force",
            OccupationLaw::SecretPolice => "Secret Police",
            OccupationLaw::MilitaryGovernor => "Military Governor",
            OccupationLaw::MartialLaw => "Martial Law",
            OccupationLaw::BrutalOppression => "Brutal Oppression",
        }
    }
}

/// Live occupation tracking for one non-core occupied state.
#[derive(Clone, Debug, PartialEq)]
pub struct StateOccupation {
    pub state_id: u32,
    pub controller: String,
    pub owner: String,
    /// Resistance percentage in `0.0..=100.0`.
    pub resistance: f32,
    /// Compliance percentage in `0.0..=100.0`.
    pub compliance: f32,
    pub law: OccupationLaw,
    /// Garrison manpower & equipment fulfillment ratio in `0.0..=1.0`.
    pub garrison_fulfillment: f32,
}

/// Effective economic and manpower extraction factors from an occupied non-core state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OccupiedYield {
    /// Factory yield multiplier (`0.25 + 0.65 * compliance_ratio` + law bonus).
    pub factory_factor: f32,
    /// Recruitable manpower factor (`0.02 + 0.18 * compliance_ratio`).
    pub manpower_factor: f32,
    /// Resource extraction factor (`0.35 + 0.65 * compliance_ratio` + law bonus).
    pub resource_factor: f32,
}

/// Sabotage incident triggered by high resistance (`resistance >= 25.0`).
#[derive(Clone, Debug, PartialEq)]
pub struct SabotageEvent {
    pub state_id: u32,
    pub controller: String,
    pub resistance: f32,
    pub building_damaged: &'static str,
    pub garrison_casualties: u32,
}

/// Tracks occupation, resistance, compliance, and sabotage across all non-core occupied states.
#[derive(Clone, Debug, Default)]
pub struct OccupationManager {
    pub states: HashMap<u32, StateOccupation>,
}

impl OccupationManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronize tracked states against `world` and live `state_controllers`:
    /// tracks every state where `controller != owner && !is_core(controller)`.
    /// Also tracks annexed non-core states (`owner == controller && !is_core(controller)`
    /// if `include_annexed_non_cores`? Wait: prompt explicitly specifies:
    /// `controller != owner && !is_core(controller)` — let's check both cleanly!).
    ///
    /// Note: strictly tracks states with `controller != owner && !is_core(controller)` per
    /// active military occupation, removing states once liberated or cored.
    pub fn sync_from_world(
        &mut self,
        world: &World,
        state_controllers: &HashMap<u32, String>,
    ) {
        let mut active_ids = std::collections::HashSet::new();

        for (&sid_i64, st) in &world.states {
            if sid_i64 <= 0 {
                continue;
            }
            let sid = sid_i64 as u32;
            let Some(owner) = st.owner.as_deref() else {
                continue;
            };
            let controller = state_controllers
                .get(&sid)
                .map(String::as_str)
                .unwrap_or(owner);
            let is_core = st.cores.iter().any(|c| c == controller);
            if controller == owner || is_core {
                continue;
            }
            active_ids.insert(sid);
            match self.states.get_mut(&sid) {
                Some(occ) => {
                    if occ.controller != controller {
                        // `COMPLIANCE_FACTOR_ON_STATE_CONTROLLER_CHANGE = -0.5` (`00_defines.lua:514`).
                        occ.compliance *= 0.5;
                        occ.controller = controller.to_string();
                    }
                    occ.owner = owner.to_string();
                }
                None => {
                    self.states.insert(
                        sid,
                        StateOccupation {
                            state_id: sid,
                            controller: controller.to_string(),
                            owner: owner.to_string(),
                            resistance: 0.0,
                            compliance: 0.0,
                            law: OccupationLaw::CivilianOversight,
                            garrison_fulfillment: 1.0,
                        },
                    );
                }
            }
        }

        self.states.retain(|sid, _| active_ids.contains(sid));
    }

    /// Set the occupation law for a single tracked state. Returns `true` if found.
    pub fn set_law(&mut self, state_id: u32, law: OccupationLaw) -> bool {
        if let Some(st) = self.states.get_mut(&state_id) {
            st.law = law;
            true
        } else {
            false
        }
    }

    /// Set the occupation law for all states currently controlled by `controller`.
    pub fn set_country_law(&mut self, controller: &str, law: OccupationLaw) {
        for st in self.states.values_mut() {
            if st.controller == controller {
                st.law = law;
            }
        }
    }

    /// Compute the equilibrium resistance target (`0.0..=100.0`) for `occ`.
    pub fn resistance_target(occ: &StateOccupation, at_peace: bool) -> f32 {
        let fulfillment = occ.garrison_fulfillment.clamp(0.0, 1.0);
        let mut target = RESISTANCE_TARGET_BASE;
        if at_peace {
            target += RESISTANCE_TARGET_AT_PEACE;
        }
        target += RESISTANCE_TARGET_PER_COMPLIANCE * occ.compliance;

        let law_mod = occ.law.resistance_target_modifier();
        if law_mod < 0.0 {
            // Suppression scales with actual garrison fulfillment; missing garrison adds +10%.
            target += law_mod * fulfillment + (1.0 - fulfillment) * 10.0;
        } else {
            target += law_mod;
        }
        target.clamp(0.0, 100.0)
    }

    /// Occupied factory yield: `0.25 + 0.65 * compliance_ratio` (+ law bonus), clamped `0..=1`.
    pub fn factory_yield(occ: &StateOccupation) -> f32 {
        let c = (occ.compliance / 100.0).clamp(0.0, 1.0);
        (0.25 + 0.65 * c + occ.law.local_factories_bonus()).clamp(0.0, 1.0)
    }

    /// Occupied manpower yield: `0.02 + 0.18 * compliance_ratio`, clamped `0..=1`.
    pub fn manpower_yield(occ: &StateOccupation) -> f32 {
        let c = (occ.compliance / 100.0).clamp(0.0, 1.0);
        (0.02 + 0.18 * c).clamp(0.0, 1.0)
    }

    /// Full economic & manpower yield factors for an occupied state.
    pub fn state_yield(occ: &StateOccupation) -> OccupiedYield {
        let c = (occ.compliance / 100.0).clamp(0.0, 1.0);
        OccupiedYield {
            factory_factor: Self::factory_yield(occ),
            manpower_factor: Self::manpower_yield(occ),
            resource_factor: (0.35 + 0.65 * c + occ.law.local_resources_bonus()).clamp(0.0, 1.0),
        }
    }

    /// Advance occupation, resistance, compliance, and sabotage checks by one simulation day.
    ///
    /// * Syncs tracked non-core occupied states from `world` & `state_controllers`.
    /// * Moves resistance toward `resistance_target` (`+0.2`/day up, `-0.1`/day down).
    /// * Grows compliance (`+0.075`/day modified by occupation law, garrison shortfall, and natural decay).
    /// * Rolls deterministic sabotage events whenever `resistance >= 25.0`.
    pub fn tick_day<F>(
        &mut self,
        world: &World,
        state_controllers: &HashMap<u32, String>,
        is_at_peace: F,
        day_seed: u64,
    ) -> Vec<SabotageEvent>
    where
        F: Fn(&str) -> bool,
    {
        self.sync_from_world(world, state_controllers);

        let mut ids: Vec<u32> = self.states.keys().copied().collect();
        ids.sort_unstable();

        let mut events = Vec::new();
        for sid in ids {
            let Some(occ) = self.states.get_mut(&sid) else {
                continue;
            };
            let at_peace = is_at_peace(&occ.controller);
            let target = Self::resistance_target(occ, at_peace);

            // 1. Move resistance toward target.
            if occ.resistance < target {
                occ.resistance = (occ.resistance + RESISTANCE_GROWTH_BASE).min(target);
            } else if occ.resistance > target {
                occ.resistance = (occ.resistance - RESISTANCE_DECAY_BASE).max(target);
            }
            occ.resistance = occ.resistance.clamp(0.0, 100.0);

            // 2. Grow / decay compliance (`+0.075`/day modified by law & garrison).
            let fulfillment = occ.garrison_fulfillment.clamp(0.0, 1.0);
            let compliance_delta = if occ.law.blocks_compliance_gain() {
                COMPLIANCE_DECAY_AT_MAX * (occ.compliance / 100.0)
            } else {
                let law_gain = COMPLIANCE_GROWTH_BASE + occ.law.compliance_gain_modifier();
                let missing_garrison_pen = (1.0 - fulfillment) * -0.045;
                let natural_decay = COMPLIANCE_DECAY_AT_MAX * (occ.compliance / 100.0);
                law_gain + missing_garrison_pen + natural_decay
            };
            occ.compliance = (occ.compliance + compliance_delta).clamp(0.0, 100.0);

            // 3. Roll sabotage event if resistance >= 25%.
            if occ.resistance >= RESISTANCE_SABOTAGE_THRESHOLD {
                let roll = deterministic_unit_roll(day_seed, sid);
                let base_prob = RESISTANCE_ACTIVITY_CHANCE_AT_MAX * (occ.resistance / 100.0);
                let eff_prob = (base_prob * (1.0 - 0.5 * fulfillment)).clamp(0.02, 0.50);
                if roll < eff_prob {
                    let target_pick = splitmix64(day_seed ^ ((sid as u64) << 32) ^ 0x9e37_79b9) % 3;
                    let building_damaged = match target_pick {
                        0 => "infrastructure",
                        1 => "industrial_complex",
                        _ => "arms_factory",
                    };
                    let casualties = ((occ.resistance * 4.0) * (1.0 - 0.3 * fulfillment)).round() as u32;
                    events.push(SabotageEvent {
                        state_id: sid,
                        controller: occ.controller.clone(),
                        resistance: occ.resistance,
                        building_damaged,
                        garrison_casualties: casualties.max(10),
                    });
                }
            }
        }
        events
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[inline]
fn deterministic_unit_roll(day_seed: u64, state_id: u32) -> f32 {
    let h = splitmix64(day_seed.wrapping_mul(0x517c_c1b7_2722_0a95) ^ (state_id as u64));
    ((h >> 40) as f32) / ((1u64 << 24) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;

    fn sample_world() -> World {
        let mut world = World::default();
        // State 10 (Warsaw): owned by POL, cored only by POL.
        world.states.insert(
            10,
            State {
                id: 10,
                owner: Some("POL".into()),
                cores: vec!["POL".into()],
                ..Default::default()
            },
        );
        // State 85 (Danzig): owned by POL, cored by both POL and GER.
        world.states.insert(
            85,
            State {
                id: 85,
                owner: Some("POL".into()),
                cores: vec!["POL".into(), "GER".into()],
                ..Default::default()
            },
        );
        world
    }

    #[test]
    fn tracks_only_non_core_occupied_states() {
        let world = sample_world();
        let mut controllers = HashMap::new();
        controllers.insert(10, "GER".to_string()); // non-core occupied
        controllers.insert(85, "GER".to_string()); // core of GER -> NOT tracked

        let mut mgr = OccupationManager::new();
        mgr.sync_from_world(&world, &controllers);
        assert!(mgr.states.contains_key(&10));
        assert!(!mgr.states.contains_key(&85));

        // Liberating Warsaw removes it from occupation tracking.
        controllers.insert(10, "POL".to_string());
        mgr.sync_from_world(&world, &controllers);
        assert!(mgr.states.is_empty());
    }

    #[test]
    fn resistance_compliance_tick_yields_and_sabotage() {
        let world = sample_world();
        let mut controllers = HashMap::new();
        controllers.insert(10, "GER".to_string());

        let mut mgr = OccupationManager::new();
        mgr.sync_from_world(&world, &controllers);

        // CivilianOversight at war: resistance grows toward 35, compliance grows +0.075/day.
        for day in 1..=200 {
            mgr.tick_day(&world, &controllers, |_| false, day);
        }
        let st = mgr.states.get(&10).unwrap();
        assert!(st.compliance > 10.0, "expected compliance growth, got {}", st.compliance);
        assert!(st.resistance > 20.0, "expected resistance growth, got {}", st.resistance);

        // Yield formulas match 0.25 + 0.65*c and 0.02 + 0.18*c.
        let expected_fac = 0.25 + 0.65 * (st.compliance / 100.0);
        let expected_mp = 0.02 + 0.18 * (st.compliance / 100.0);
        assert!((OccupationManager::factory_yield(st) - expected_fac).abs() < 1e-5);
        assert!((OccupationManager::manpower_yield(st) - expected_mp).abs() < 1e-5);

        // Switching to NoGarrison drives resistance high and triggers sabotage events (>= 25%).
        mgr.set_law(10, OccupationLaw::NoGarrison);
        let mut sabotage_count = 0;
        for day in 201..=450 {
            let evs = mgr.tick_day(&world, &controllers, |_| false, day);
            for ev in &evs {
                assert!(ev.resistance >= RESISTANCE_SABOTAGE_THRESHOLD);
                assert_eq!(ev.state_id, 10);
            }
            sabotage_count += evs.len();
        }
        assert!(
            sabotage_count > 0,
            "expected sabotage events under high resistance (>= 25%)"
        );

        // Switching to MartialLaw with full garrison suppresses resistance down.
        let peak_res = mgr.states.get(&10).unwrap().resistance;
        mgr.set_law(10, OccupationLaw::MartialLaw);
        for day in 451..=650 {
            mgr.tick_day(&world, &controllers, |_| false, day);
        }
        let suppressed_res = mgr.states.get(&10).unwrap().resistance;
        assert!(
            suppressed_res < peak_res - 15.0,
            "expected MartialLaw to suppress resistance: peak={peak_res}, after={suppressed_res}"
        );
    }

    #[test]
    fn garrison_fulfillment_scales_suppression() {
        let occ_full = StateOccupation {
            state_id: 10,
            controller: "GER".into(),
            owner: "POL".into(),
            resistance: 0.0,
            compliance: 0.0,
            law: OccupationLaw::MartialLaw,
            garrison_fulfillment: 1.0,
        };
        let occ_empty = StateOccupation {
            garrison_fulfillment: 0.0,
            ..occ_full.clone()
        };
        let t_full = OccupationManager::resistance_target(&occ_full, false);
        let t_empty = OccupationManager::resistance_target(&occ_empty, false);
        assert_eq!(t_full, 0.0);
        assert!(t_empty >= 40.0, "unfilled garrison must fail to suppress: {t_empty}");
    }
}
