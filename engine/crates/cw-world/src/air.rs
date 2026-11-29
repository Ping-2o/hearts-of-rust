//! Air warfare engine (M3): 1936 air OOB spawning, air-to-air dogfights,
//! air superiority, CAS ground support & fighter disruption, and strategic bombing.
//!
//! All constants are grounded in shipped `common/defines/00_defines.lua`
//! (`NAir`, `NMilitary`, `NBuildings`) and `common/units/equipment/*_airframe.txt`:
//! * `NBuildings::AIRBASE_CAPACITY_MULT = 200` (`00_defines.lua:741`)
//! * `NMilitary::LAND_AIR_COMBAT_STR_DAMAGE_MODIFIER = 0.08` (`00_defines.lua:879`)
//! * `NMilitary::LAND_AIR_COMBAT_ORG_DAMAGE_MODIFIER = 0.10` (`00_defines.lua:880`)
//! * `NMilitary::ENEMY_AIR_SUPERIORITY_IMPACT = -0.35` (`00_defines.lua:922`, `0x10342ca48`)
//! * `NMilitary::AIR_SUPPORT_BASE = 0.25` (`00_defines.lua:983`)
//! * `NAir::AIR_WING_MAX_SIZE = 1000`, `AIR_WING_AVERAGE_SIZE = 100` (`00_defines.lua:1241-1242`)
//! * `NAir::AIR_WING_BOMB_DAMAGE_FACTOR = 2` (`00_defines.lua:1243`)
//! * `NAir::BIGGEST_AGILITY_FACTOR_DIFF = 4.0` (`00_defines.lua:1245`)
//! * `NAir::BIGGEST_SPEED_FACTOR_DIFF = 3.5` (`00_defines.lua:1246`)
//! * `NAir::COMBAT_DAMAGE_STATS_MULTILPIER = 0.2` (`00_defines.lua:1248`)
//! * `NAir::COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION = 0.45` (`00_defines.lua:1249`)
//! * `NAir::COMBAT_BETTER_SPEED_DAMAGE_INCREASE = 0.65` (`00_defines.lua:1250`)
//! * `NAir::AIR_REGION_SUPERIORITY_PIXEL_SCALE = 0.04` (`00_defines.lua:1256`)
//! * `NAir::COMBAT_MULTIPLANE_CAP = 3.0` (`00_defines.lua:1257`)
//! * `NAir::COMBAT_DAMAGE_SCALE = 1` (`00_defines.lua:1258`)
//! * `NAir::AIR_COMBAT_FINAL_DAMAGE_SCALE = 0.015` (`00_defines.lua:1322`)
//! * `NAir::DISRUPTION_FACTOR = 4.0`, `ESCORT_FACTOR = 2.0` (`00_defines.lua:1366, 1372`)

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{Oob, OobKind, World};

/// Unique runtime identifier for an active air wing.
pub type WingId = u32;

/// Standard operational air wing size (`NAir::AIR_WING_AVERAGE_SIZE = 100`, `00_defines.lua:1242`).
pub const AIR_WING_MAX_SIZE: u32 = 100;

/// Absolute hard cap on planes in one wing (`NAir::AIR_WING_MAX_SIZE = 1000`, `00_defines.lua:1241`).
pub const AIR_WING_HARD_CAP: u32 = 1000;

/// `NBuildings::AIRBASE_CAPACITY_MULT = 200` (`00_defines.lua:741`).
pub const AIR_BASE_CAPACITY_PER_LEVEL: u32 = 200;

/// `NAir::AIR_REGION_SUPERIORITY_PIXEL_SCALE = 0.04` (`00_defines.lua:1256`).
pub const AIR_REGION_SUPERIORITY_PIXEL_SCALE: f32 = 0.04;

/// `NAir::COMBAT_DAMAGE_SCALE = 1` (`00_defines.lua:1258`).
pub const COMBAT_DAMAGE_SCALE: f32 = 1.0;

/// `NAir::COMBAT_DAMAGE_STATS_MULTILPIER = 0.2` (`00_defines.lua:1248`).
pub const COMBAT_DAMAGE_STATS_MULTIPLIER: f32 = 0.2;

/// `NAir::COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION = 0.45` (`00_defines.lua:1249`).
pub const COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION: f32 = 0.45;

/// `NAir::BIGGEST_AGILITY_FACTOR_DIFF = 4.0` (`00_defines.lua:1245`).
pub const BIGGEST_AGILITY_FACTOR_DIFF: f32 = 4.0;

/// `NAir::COMBAT_BETTER_SPEED_DAMAGE_INCREASE = 0.65` (`00_defines.lua:1250`).
pub const COMBAT_BETTER_SPEED_DAMAGE_INCREASE: f32 = 0.65;

/// `NAir::BIGGEST_SPEED_FACTOR_DIFF = 3.5` (`00_defines.lua:1246`).
pub const BIGGEST_SPEED_FACTOR_DIFF: f32 = 3.5;

/// `NAir::COMBAT_MULTIPLANE_CAP = 3.0` (`00_defines.lua:1257`).
pub const COMBAT_MULTIPLANE_CAP: f32 = 3.0;

/// `NAir::AIR_COMBAT_FINAL_DAMAGE_SCALE = 0.015` (`00_defines.lua:1322`).
pub const AIR_COMBAT_FINAL_DAMAGE_SCALE: f32 = 0.015;

/// `NAir::DISRUPTION_FACTOR = 4.0` (`00_defines.lua:1366`).
pub const DISRUPTION_FACTOR: f32 = 4.0;

/// `NAir::ESCORT_FACTOR = 2.0` (`00_defines.lua:1372`).
pub const ESCORT_FACTOR: f32 = 2.0;

/// `NAir::AIR_WING_BOMB_DAMAGE_FACTOR = 2` (`00_defines.lua:1243`).
pub const AIR_WING_BOMB_DAMAGE_FACTOR: f32 = 2.0;

/// `NMilitary::ENEMY_AIR_SUPERIORITY_IMPACT = -0.35` (`00_defines.lua:922`, `0x10342ca48`).
pub const AIR_SUPERIORITY_DEFENSE_PENALTY: f32 = -0.35;

/// `NMilitary::AIR_SUPPORT_BASE = 0.25` (`00_defines.lua:983`).
pub const CAS_DAMAGE_FACTOR: f32 = 0.25;

/// `NMilitary::LAND_AIR_COMBAT_STR_DAMAGE_MODIFIER = 0.08` (`00_defines.lua:879`).
pub const LAND_AIR_COMBAT_STR_DAMAGE_MODIFIER: f32 = 0.08;

/// `NMilitary::LAND_AIR_COMBAT_ORG_DAMAGE_MODIFIER = 0.10` (`00_defines.lua:880`).
pub const LAND_AIR_COMBAT_ORG_DAMAGE_MODIFIER: f32 = 0.10;

/// Active air mission assigned to an [`AirWing`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AirMission {
    #[default]
    None,
    AirSuperiority,
    Interception,
    CloseAirSupport,
    StrategicBombing,
    NavalStrike,
}

impl AirMission {
    /// Human-readable short label for UI and tooltips.
    pub fn label(self) -> &'static str {
        match self {
            AirMission::None => "Standby",
            AirMission::AirSuperiority => "Air Superiority",
            AirMission::Interception => "Interception",
            AirMission::CloseAirSupport => "Close Air Support",
            AirMission::StrategicBombing => "Strategic Bombing",
            AirMission::NavalStrike => "Naval Strike",
        }
    }
}

/// Primary operational role of an aircraft airframe / equipment archetype.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaneRole {
    Fighter,
    Cas,
    TacticalBomber,
    StrategicBomber,
    NavalBomber,
    HeavyFighter,
}

impl PlaneRole {
    /// Air superiority projection weight (`x_plane_airframes.txt`: heavy fighters = 1.25).
    pub fn superiority_weight(self) -> f32 {
        match self {
            PlaneRole::Fighter => 1.0,
            PlaneRole::HeavyFighter => 1.25,
            PlaneRole::Cas | PlaneRole::TacticalBomber => 0.5,
            PlaneRole::StrategicBomber | PlaneRole::NavalBomber => 0.25,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PlaneRole::Fighter => "Fighter",
            PlaneRole::Cas => "CAS",
            PlaneRole::TacticalBomber => "Tactical Bomber",
            PlaneRole::StrategicBomber => "Strategic Bomber",
            PlaneRole::NavalBomber => "Naval Bomber",
            PlaneRole::HeavyFighter => "Heavy Fighter",
        }
    }
}

/// Per-aircraft combat & range statistics from `common/units/equipment/*_airframe.txt`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaneStats {
    pub air_attack: f32,
    pub air_defense: f32,
    pub agility: f32,
    pub air_ground_attack: f32,
    pub air_bombing: f32,
    pub naval_strike_attack: f32,
    pub range_km: f32,
    pub speed_kmh: f32,
}

impl PlaneStats {
    /// Canonical 1936-era stats for a [`PlaneRole`] from `single/twin/quad_engine_airframe.txt`.
    pub fn for_role_1936(role: PlaneRole) -> Self {
        match role {
            PlaneRole::Fighter => PlaneStats {
                air_attack: 9.0,
                air_defense: 8.0,
                agility: 45.0,
                air_ground_attack: 0.0,
                air_bombing: 0.0,
                naval_strike_attack: 1.0,
                range_km: 570.0,
                speed_kmh: 330.0,
            },
            PlaneRole::Cas => PlaneStats {
                air_attack: 6.0,
                air_defense: 14.0,
                agility: 35.0,
                air_ground_attack: 8.0,
                air_bombing: 0.0,
                naval_strike_attack: 3.0,
                range_km: 700.0,
                speed_kmh: 390.0,
            },
            PlaneRole::TacticalBomber => PlaneStats {
                air_attack: 5.0,
                air_defense: 15.0,
                agility: 16.0,
                air_ground_attack: 3.0,
                air_bombing: 10.0,
                naval_strike_attack: 4.0,
                range_km: 1400.0,
                speed_kmh: 250.0,
            },
            PlaneRole::StrategicBomber => PlaneStats {
                air_attack: 50.0,
                air_defense: 25.0,
                agility: 5.0,
                air_ground_attack: 0.0,
                air_bombing: 30.0,
                naval_strike_attack: 1.5,
                range_km: 2500.0,
                speed_kmh: 400.0,
            },
            PlaneRole::NavalBomber => PlaneStats {
                air_attack: 6.0,
                air_defense: 12.0,
                agility: 30.0,
                air_ground_attack: 0.0,
                air_bombing: 0.0,
                naval_strike_attack: 15.0,
                range_km: 850.0,
                speed_kmh: 230.0,
            },
            PlaneRole::HeavyFighter => PlaneStats {
                air_attack: 36.0,
                air_defense: 13.0,
                agility: 25.0,
                air_ground_attack: 0.0,
                air_bombing: 0.0,
                naval_strike_attack: 3.0,
                range_km: 1300.0,
                speed_kmh: 500.0,
            },
        }
    }
}

/// Classify a HOI4 OOB equipment identifier (legacy or BBA airframe) into
/// `(PlaneRole, PlaneStats)`. Returns `None` for non-combat entries (e.g.
/// `transport_plane_equipment_1`, `ace`, `add_equipment_production`).
pub fn classify_equipment(equipment: &str) -> Option<(PlaneRole, PlaneStats)> {
    let lower = equipment.to_ascii_lowercase();
    if lower.contains("transport")
        || lower.contains("scout")
        || lower.contains("missile")
        || lower == "ace"
        || lower.starts_with("add_equipment")
    {
        return None;
    }

    if lower.contains("heavy_fighter") || lower.contains("medium_plane_fighter") {
        let mut s = PlaneStats::for_role_1936(PlaneRole::HeavyFighter);
        if lower.ends_with("_2") {
            s.air_attack = 46.0;
            s.air_defense = 15.0;
            s.agility = 30.0;
            s.range_km = 1700.0;
            s.speed_kmh = 550.0;
        }
        return Some((PlaneRole::HeavyFighter, s));
    }

    if lower.contains("cas") {
        let mut s = PlaneStats::for_role_1936(PlaneRole::Cas);
        if lower.ends_with("_2") {
            s.air_attack = 10.0;
            s.air_defense = 16.0;
            s.agility = 39.0;
            s.air_ground_attack = 13.0;
            s.range_km = 1000.0;
            s.speed_kmh = 450.0;
        }
        return Some((PlaneRole::Cas, s));
    }

    if lower.contains("nav_bomber") || lower.contains("naval_bomber") {
        let mut s = PlaneStats::for_role_1936(PlaneRole::NavalBomber);
        if lower.ends_with("_2") {
            s.air_attack = 10.0;
            s.air_defense = 14.0;
            s.agility = 35.0;
            s.naval_strike_attack = 20.0;
            s.range_km = 930.0;
            s.speed_kmh = 300.0;
        }
        return Some((PlaneRole::NavalBomber, s));
    }

    if lower.contains("strat_bomber") || lower.contains("large_plane") {
        let mut s = PlaneStats::for_role_1936(PlaneRole::StrategicBomber);
        if lower.ends_with("_2") {
            s.air_attack = 100.0;
            s.air_defense = 35.0;
            s.agility = 7.0;
            s.air_bombing = 45.0;
            s.range_km = 3500.0;
            s.speed_kmh = 450.0;
        }
        return Some((PlaneRole::StrategicBomber, s));
    }

    if lower.contains("tac_bomber") || lower.contains("medium_plane") {
        let mut s = PlaneStats::for_role_1936(PlaneRole::TacticalBomber);
        if lower.ends_with("_1") {
            s.air_attack = 8.0;
            s.air_defense = 18.0;
            s.agility = 20.0;
            s.air_ground_attack = 6.0;
            s.air_bombing = 12.0;
            s.naval_strike_attack = 8.0;
            s.range_km = 2400.0;
            s.speed_kmh = 430.0;
        } else if lower.ends_with("_2") {
            s.air_attack = 13.0;
            s.air_defense = 21.0;
            s.agility = 25.0;
            s.air_ground_attack = 10.0;
            s.air_bombing = 14.0;
            s.naval_strike_attack = 12.0;
            s.range_km = 2500.0;
            s.speed_kmh = 440.0;
        }
        return Some((PlaneRole::TacticalBomber, s));
    }

    if lower.contains("fighter") || lower.contains("small_plane") {
        let mut s = PlaneStats::for_role_1936(PlaneRole::Fighter);
        if lower.ends_with("_1") {
            s.air_attack = 18.0;
            s.air_defense = 10.0;
            s.agility = 50.0;
            s.naval_strike_attack = 2.0;
            s.range_km = 700.0;
            s.speed_kmh = 500.0;
        } else if lower.ends_with("_2") {
            s.air_attack = 27.0;
            s.air_defense = 12.0;
            s.agility = 65.0;
            s.naval_strike_attack = 4.0;
            s.range_km = 1000.0;
            s.speed_kmh = 650.0;
        }
        return Some((PlaneRole::Fighter, s));
    }

    None
}

/// One live air wing stationed at a state airbase and optionally assigned to a strategic region.
#[derive(Clone, Debug, PartialEq)]
pub struct AirWing {
    pub id: WingId,
    pub owner: String,
    pub name: String,
    pub equipment: String,
    pub role: PlaneRole,
    pub count: u32,
    pub max_count: u32,
    pub base_state_id: u32,
    pub target_region: Option<u32>,
    pub mission: AirMission,
    pub stats: PlaneStats,
    pub experience: f32,
}

/// Latest resolved air warfare status for one strategic air region.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AirRegionStatus {
    pub region_id: u32,
    pub friendly_planes: u32,
    pub enemy_planes: u32,
    pub superiority_ratio: f32,
    pub friendly_losses: u32,
    pub enemy_losses: u32,
    pub cas_damage_pool: f32,
    pub strat_bombing_damage: f32,
}

/// Manager for all active air wings, province-to-strategic-region mapping, and air ticks.
#[derive(Clone, Debug)]
pub struct AirManager {
    pub wings: Vec<AirWing>,
    pub next_id: WingId,
    pub region_status: HashMap<u32, AirRegionStatus>,
    pub province_to_region: HashMap<u32, u32>,
    pub rng_seed: u64,
}

impl Default for AirManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Resolve a country's canonical 1936 air OOB from `world.oobs` without double-spawning
/// both `_air_legacy` and `_air_bba` (or `1939` OOBs).
fn resolve_1936_air_oob<'a>(world: &'a World, tag: &str) -> Option<&'a Oob> {
    // 1. Prefer `<TAG>_1936_air_legacy` (explicit legacy role equipment names).
    let legacy = format!("{tag}_1936_air_legacy");
    if let Some(oob) = world.oobs.get(&legacy) {
        if !oob.air_wings.is_empty() {
            return Some(oob);
        }
    }
    // 2. Fallback to `<TAG>_1936_air_bba`.
    let bba = format!("{tag}_1936_air_bba");
    if let Some(oob) = world.oobs.get(&bba) {
        if !oob.air_wings.is_empty() {
            return Some(oob);
        }
    }
    // 3. Explicit `set_air_oob` reference on `Country` (excluding 1939).
    if let Some(country) = world.countries.get(tag) {
        for r in &country.oobs {
            if r.kind != OobKind::Air || r.name.contains("1939") {
                continue;
            }
            if let Some(oob) = world.oobs.get(&r.name) {
                if !oob.air_wings.is_empty() {
                    return Some(oob);
                }
            }
        }
    }
    // 4. Any other `<TAG>_*1936*air*` OOB (excluding 1939 / civil war).
    let prefix = format!("{tag}_");
    let mut candidates: Vec<&Oob> = world
        .oobs
        .iter()
        .filter(|(name, oob)| {
            if oob.air_wings.is_empty() || !name.starts_with(&prefix) || !name.contains("1936") {
                return false;
            }
            let lower = name.to_ascii_lowercase();
            lower.contains("_air")
                && !lower.contains("1939")
                && !lower.contains("civil_war")
                && !lower.contains("revolt")
                && !lower.contains("uprising")
        })
        .map(|(_, oob)| oob)
        .collect();
    candidates.sort_by(|a, b| a.name.cmp(&b.name));
    candidates.into_iter().next()
}

fn mission_compatible(role: PlaneRole, stats: &PlaneStats, mission: AirMission) -> bool {
    match mission {
        AirMission::None => true,
        AirMission::AirSuperiority | AirMission::Interception => {
            matches!(role, PlaneRole::Fighter | PlaneRole::HeavyFighter) || stats.air_attack > 0.0
        }
        AirMission::CloseAirSupport => {
            matches!(role, PlaneRole::Cas | PlaneRole::TacticalBomber)
                || stats.air_ground_attack > 0.0
        }
        AirMission::StrategicBombing => {
            matches!(role, PlaneRole::StrategicBomber | PlaneRole::TacticalBomber)
                || stats.air_bombing > 0.0
        }
        AirMission::NavalStrike => {
            matches!(
                role,
                PlaneRole::NavalBomber | PlaneRole::Cas | PlaneRole::TacticalBomber
            ) || stats.naval_strike_attack > 0.0
        }
    }
}

/// Deterministic splitmix64 step advancing `seed` and returning a uniform `f32` in `[0.0, 1.0)`.
#[inline]
fn next_rng_f32(seed: &mut u64) -> f32 {
    *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *seed;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    // Top 24 bits -> [0.0, 1.0)
    ((z >> 40) as u32) as f32 / ((1u32 << 24) as f32)
}

impl AirManager {
    pub fn new() -> Self {
        AirManager {
            wings: Vec::new(),
            next_id: 1,
            region_status: HashMap::new(),
            province_to_region: HashMap::new(),
            rng_seed: 0x1936_A1B2_C3D4_E5F6,
        }
    }

    /// Spawn all 1936 historical air wings from `world.oobs` into their air base states
    /// and populate `province_to_region` from `world.strategic_regions`.
    pub fn spawn_from_world(world: &World) -> Self {
        let mut mgr = Self::new();

        // Map every province id -> strategic region id from `world.strategic_regions`.
        for (&region_id, region) in &world.strategic_regions {
            if region_id <= 0 {
                continue;
            }
            for &prov_id in &region.provinces {
                if prov_id > 0 {
                    mgr.province_to_region
                        .entry(prov_id as u32)
                        .or_insert(region_id as u32);
                }
            }
        }

        // Gather all candidate country tags deterministically (sorted).
        let mut tags: BTreeSet<String> = world.countries.keys().cloned().collect();
        if tags.is_empty() {
            for (name, oob) in &world.oobs {
                if !oob.air_wings.is_empty() {
                    if let Some(tag) = name.split('_').next() {
                        if tag.len() == 3 && tag.bytes().all(|b| b.is_ascii_uppercase()) {
                            tags.insert(tag.to_string());
                        }
                    }
                }
            }
        }

        for tag in tags {
            let Some(oob) = resolve_1936_air_oob(world, &tag) else {
                continue;
            };
            let mut per_tag_seq = 0u32;
            for block in &oob.air_wings {
                // Carrier air groups are keyed by ship name (parsed as location = 0).
                if block.location <= 0 {
                    continue;
                }
                if !world.states.is_empty() && !world.states.contains_key(&block.location) {
                    continue;
                }
                let base_state_id = block.location as u32;
                let mut block_idx = 0u32;
                for eq in &block.equipment {
                    if eq.amount <= 0 {
                        continue;
                    }
                    let Some((role, stats)) = classify_equipment(&eq.equipment) else {
                        continue;
                    };
                    let owner = eq
                        .owner
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&tag)
                        .to_string();
                    let count = (eq.amount as u32).min(AIR_WING_HARD_CAP);
                    let max_count = if count <= AIR_WING_MAX_SIZE {
                        AIR_WING_MAX_SIZE
                    } else {
                        ((count + AIR_WING_MAX_SIZE - 1) / AIR_WING_MAX_SIZE * AIR_WING_MAX_SIZE)
                            .min(AIR_WING_HARD_CAP)
                    };
                    per_tag_seq += 1;
                    block_idx += 1;
                    let name = match (&block.name, &eq.version_name) {
                        (Some(n), _) if block_idx == 1 && !n.is_empty() => n.clone(),
                        (Some(n), Some(v)) if !n.is_empty() => format!("{n} ({v})"),
                        (Some(n), None) if !n.is_empty() => format!("{n} #{block_idx}"),
                        (None, Some(v)) if !v.is_empty() => {
                            format!("{owner} {v} Wing #{per_tag_seq}")
                        }
                        _ => format!("{owner} {} Wing #{per_tag_seq}", role.label()),
                    };

                    let id = mgr.next_id;
                    mgr.next_id += 1;
                    mgr.wings.push(AirWing {
                        id,
                        owner,
                        name,
                        equipment: eq.equipment.clone(),
                        role,
                        count,
                        max_count,
                        base_state_id,
                        target_region: None,
                        mission: AirMission::None,
                        stats,
                        experience: 0.25,
                    });
                }
            }
        }

        mgr
    }

    /// Assign an air wing to a strategic region and mission.
    pub fn assign_wing(
        &mut self,
        wing_id: WingId,
        region_id: u32,
        mission: AirMission,
    ) -> Result<(), String> {
        let wing = self
            .wings
            .iter_mut()
            .find(|w| w.id == wing_id)
            .ok_or_else(|| format!("unknown air wing id {wing_id}"))?;
        if mission == AirMission::None {
            wing.target_region = None;
            wing.mission = AirMission::None;
            return Ok(());
        }
        if region_id == 0 {
            return Err("invalid target strategic region id 0".to_string());
        }
        if !mission_compatible(wing.role, &wing.stats, mission) {
            return Err(format!(
                "wing {} ({:?}) cannot perform mission {:?}",
                wing.id, wing.role, mission
            ));
        }
        wing.target_region = Some(region_id);
        wing.mission = mission;
        Ok(())
    }

    /// Rebase an air wing to another state's airbase, resetting active region assignment.
    pub fn rebase_wing(&mut self, wing_id: WingId, new_state_id: u32) {
        if let Some(wing) = self.wings.iter_mut().find(|w| w.id == wing_id) {
            wing.base_state_id = new_state_id;
            wing.target_region = None;
            wing.mission = AirMission::None;
        }
    }

    /// Airbase capacity (`air_base` level * `AIR_BASE_CAPACITY_PER_LEVEL = 200`).
    pub fn airbase_capacity(world: &World, state_id: u32) -> u32 {
        world
            .states
            .get(&(state_id as i64))
            .and_then(|s| s.buildings.get("air_base"))
            .copied()
            .unwrap_or(0)
            .max(0) as u32
            * AIR_BASE_CAPACITY_PER_LEVEL
    }

    /// All live wings owned by `tag`.
    pub fn wings_for_country(&self, tag: &str) -> Vec<&AirWing> {
        self.wings.iter().filter(|w| w.owner == tag).collect()
    }

    /// All wings currently assigned to strategic region `region_id`.
    pub fn wings_in_region(&self, region_id: u32) -> Vec<&AirWing> {
        self.wings
            .iter()
            .filter(|w| w.target_region == Some(region_id) && w.count > 0)
            .collect()
    }

    /// Resolve a state's strategic region ID via its member provinces.
    pub fn region_for_state(&self, world: &World, state_id: u32) -> Option<u32> {
        let st = world.states.get(&(state_id as i64))?;
        for &p in &st.provinces {
            if p > 0 {
                if let Some(&reg) = self.province_to_region.get(&(p as u32)) {
                    return Some(reg);
                }
            }
        }
        None
    }

    /// Resolve one air warfare tick across all regions with active missions:
    /// air-to-air dogfights (agility & speed scaled), air superiority ratio,
    /// disrupted CAS ground support pool, and strategic bombing damage.
    pub fn step_air_tick(
        &mut self,
        world: &mut World,
        is_hostile: impl Fn(&str, &str) -> bool,
    ) -> Vec<AirRegionStatus> {
        // Precompute per-airbase overcrowding efficiency from `world.states`.
        let mut stationed_per_state: HashMap<u32, u32> = HashMap::new();
        for w in &self.wings {
            if w.count > 0 {
                *stationed_per_state.entry(w.base_state_id).or_insert(0) += w.count;
            }
        }
        let state_efficiency = |state_id: u32| -> f32 {
            let cap = Self::airbase_capacity(world, state_id);
            if cap == 0 {
                return 1.0;
            }
            let stationed = stationed_per_state.get(&state_id).copied().unwrap_or(0);
            if stationed <= cap {
                1.0
            } else {
                (cap as f32 / stationed as f32).clamp(0.1, 1.0)
            }
        };

        // Group active wing indices by target strategic region (deterministic BTreeMap order).
        let mut by_region: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (idx, w) in self.wings.iter().enumerate() {
            if w.count > 0 && w.mission != AirMission::None {
                if let Some(reg) = w.target_region {
                    by_region.entry(reg).or_default().push(idx);
                }
            }
        }

        let mut results = Vec::with_capacity(by_region.len());
        self.region_status.clear();

        for (region_id, indices) in by_region {
            // Partition participating tags deterministically into Side A (friendly) and Side B (enemy).
            let mut tags: BTreeSet<String> = BTreeSet::new();
            for &i in &indices {
                tags.insert(self.wings[i].owner.clone());
            }
            let anchor_tag = tags.iter().next().cloned().unwrap_or_default();

            let mut side_a: Vec<usize> = Vec::new();
            let mut side_b: Vec<usize> = Vec::new();
            for &i in &indices {
                let tag = &self.wings[i].owner;
                if *tag == anchor_tag || !is_hostile(&anchor_tag, tag) {
                    side_a.push(i);
                } else {
                    side_b.push(i);
                }
            }

            // Snapshot wing counts/stats before simultaneous dogfight resolution.
            let mut losses_per_wing: HashMap<usize, u32> = HashMap::new();
            if !side_a.is_empty() && !side_b.is_empty() {
                let eff_a: Vec<f32> = side_a
                    .iter()
                    .map(|&i| state_efficiency(self.wings[i].base_state_id))
                    .collect();
                let eff_b: Vec<f32> = side_b
                    .iter()
                    .map(|&i| state_efficiency(self.wings[i].base_state_id))
                    .collect();

                let kills_on_b = resolve_dogfight_side(
                    &self.wings,
                    &side_a,
                    &eff_a,
                    &side_b,
                    &mut self.rng_seed,
                );
                let kills_on_a = resolve_dogfight_side(
                    &self.wings,
                    &side_b,
                    &eff_b,
                    &side_a,
                    &mut self.rng_seed,
                );
                for (w_idx, lost) in kills_on_a.into_iter().chain(kills_on_b.into_iter()) {
                    *losses_per_wing.entry(w_idx).or_insert(0) += lost;
                }
            }

            // Apply casualties & combat XP.
            let mut friendly_losses = 0u32;
            let mut enemy_losses = 0u32;
            for &i in &side_a {
                let lost = losses_per_wing
                    .get(&i)
                    .copied()
                    .unwrap_or(0)
                    .min(self.wings[i].count);
                self.wings[i].count -= lost;
                friendly_losses += lost;
                if !side_b.is_empty() && self.wings[i].count > 0 {
                    self.wings[i].experience = (self.wings[i].experience + 0.004).min(1.0);
                }
            }
            for &i in &side_b {
                let lost = losses_per_wing
                    .get(&i)
                    .copied()
                    .unwrap_or(0)
                    .min(self.wings[i].count);
                self.wings[i].count -= lost;
                enemy_losses += lost;
                if !side_a.is_empty() && self.wings[i].count > 0 {
                    self.wings[i].experience = (self.wings[i].experience + 0.004).min(1.0);
                }
            }

            // Compute post-dogfight plane counts and air superiority ratio.
            let friendly_planes: u32 = side_a.iter().map(|&i| self.wings[i].count).sum();
            let enemy_planes: u32 = side_b.iter().map(|&i| self.wings[i].count).sum();

            let sup_a: f32 = side_a
                .iter()
                .map(|&i| wing_superiority_power(&self.wings[i]) * state_efficiency(self.wings[i].base_state_id))
                .sum();
            let sup_b: f32 = side_b
                .iter()
                .map(|&i| wing_superiority_power(&self.wings[i]) * state_efficiency(self.wings[i].base_state_id))
                .sum();
            let superiority_ratio = if sup_a + sup_b > 0.0 {
                (sup_a / (sup_a + sup_b)).clamp(0.0, 1.0)
            } else {
                0.5
            };

            // Compute disrupted CAS damage pool and strategic bombing damage across both sides.
            let cas_a = compute_side_cas_pool(&self.wings, &side_a, &side_b, &state_efficiency);
            let cas_b = compute_side_cas_pool(&self.wings, &side_b, &side_a, &state_efficiency);
            let strat_a = compute_side_strat_bombing(&self.wings, &side_a, &side_b, &state_efficiency);
            let strat_b = compute_side_strat_bombing(&self.wings, &side_b, &side_a, &state_efficiency);

            let status = AirRegionStatus {
                region_id,
                friendly_planes,
                enemy_planes,
                superiority_ratio,
                friendly_losses,
                enemy_losses,
                cas_damage_pool: cas_a + cas_b,
                strat_bombing_damage: strat_a + strat_b,
            };
            self.region_status.insert(region_id, status.clone());
            results.push(status);
        }

        results
    }

    /// Return `(cas_damage_bonus, enemy_air_superiority_defense_penalty)` for ground combat
    /// fought by `tag` in `province`:
    /// * `cas_damage_bonus >= 0.0`: disrupted CAS support contribution from `tag`'s active
    ///   `CloseAirSupport` wings in the province's strategic region.
    /// * `enemy_air_superiority_defense_penalty <= 0.0` (in `-0.35..=0.0`): defense modifier
    ///   when hostile air forces hold >50% air superiority (`NMilitary::ENEMY_AIR_SUPERIORITY_IMPACT`).
    pub fn ground_combat_modifiers(&self, province: u32, tag: &str) -> (f32, f32) {
        let Some(&region_id) = self.province_to_region.get(&province) else {
            return (0.0, 0.0);
        };

        let mut own_indices: Vec<usize> = Vec::new();
        let mut other_indices: Vec<usize> = Vec::new();
        for (i, w) in self.wings.iter().enumerate() {
            if w.count == 0 || w.mission == AirMission::None || w.target_region != Some(region_id) {
                continue;
            }
            if w.owner == tag {
                own_indices.push(i);
            } else {
                other_indices.push(i);
            }
        }

        let own_sup: f32 = own_indices
            .iter()
            .map(|&i| wing_superiority_power(&self.wings[i]))
            .sum();
        let enemy_sup: f32 = other_indices
            .iter()
            .map(|&i| wing_superiority_power(&self.wings[i]))
            .sum();

        let enemy_sup_ratio = if own_sup + enemy_sup > 0.0 {
            (enemy_sup / (own_sup + enemy_sup)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Enemy air superiority defense penalty applies above 50% enemy air superiority,
        // scaling linearly to `AIR_SUPERIORITY_DEFENSE_PENALTY` (-0.35) at 100%.
        let enemy_advantage = ((enemy_sup_ratio - 0.5) * 2.0).clamp(0.0, 1.0);
        let defense_penalty = enemy_advantage * AIR_SUPERIORITY_DEFENSE_PENALTY;

        let cas_bonus = compute_side_cas_pool(&self.wings, &own_indices, &other_indices, &|_| 1.0)
            * CAS_DAMAGE_FACTOR;

        (cas_bonus, defense_penalty)
    }
}

/// Superiority projection power contributed by a single active wing.
fn wing_superiority_power(w: &AirWing) -> f32 {
    if w.count == 0 {
        return 0.0;
    }
    let mission_weight = match w.mission {
        AirMission::AirSuperiority => 1.0,
        AirMission::Interception => 0.6,
        AirMission::CloseAirSupport | AirMission::StrategicBombing | AirMission::NavalStrike => 0.1,
        AirMission::None => 0.0,
    };
    w.count as f32 * w.role.superiority_weight() * mission_weight
}

/// Agility damage multiplier for `att` attacking `def` (`NAir::BIGGEST_AGILITY_FACTOR_DIFF = 4.0`,
/// `NAir::COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION = 0.45`).
fn agility_damage_multiplier(att_agility: f32, def_agility: f32) -> f32 {
    let a = att_agility.max(1.0);
    let d = def_agility.max(1.0);
    let cap = (BIGGEST_AGILITY_FACTOR_DIFF - 1.0).max(0.01);
    if d > a {
        let diff = ((d / a) - 1.0).min(cap) / cap;
        (1.0 - diff * COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION).max(0.25)
    } else if a > d {
        let diff = ((a / d) - 1.0).min(cap) / cap;
        1.0 + diff * COMBAT_BETTER_AGILITY_DAMAGE_REDUCTION
    } else {
        1.0
    }
}

/// Speed advantage damage bonus for `att` attacking `def` (`NAir::BIGGEST_SPEED_FACTOR_DIFF = 3.5`,
/// `NAir::COMBAT_BETTER_SPEED_DAMAGE_INCREASE = 0.65`).
fn speed_damage_multiplier(att_speed: f32, def_speed: f32) -> f32 {
    let a = att_speed.max(1.0);
    let d = def_speed.max(1.0);
    if a <= d {
        return 1.0;
    }
    let cap = (BIGGEST_SPEED_FACTOR_DIFF - 1.0).max(0.01);
    let diff = ((a / d) - 1.0).min(cap) / cap;
    1.0 + diff * COMBAT_BETTER_SPEED_DAMAGE_INCREASE * 0.5
}

/// Resolve air-to-air fire from `attackers` against `defenders`, returning `(defender_wing_idx, planes_lost)`.
fn resolve_dogfight_side(
    wings: &[AirWing],
    attackers: &[usize],
    att_eff: &[f32],
    defenders: &[usize],
    rng_seed: &mut u64,
) -> Vec<(usize, u32)> {
    let total_def_planes: u32 = defenders.iter().map(|&i| wings[i].count).sum();
    if total_def_planes == 0 {
        return Vec::new();
    }

    // Accumulate fractional expected kills per defending wing.
    let mut expected_losses: Vec<(usize, f32)> = defenders.iter().map(|&i| (i, 0.0f32)).collect();

    for (&att_idx, &eff) in attackers.iter().zip(att_eff.iter()) {
        let att = &wings[att_idx];
        if att.count == 0 || att.stats.air_attack <= 0.0 {
            continue;
        }
        let mission_fire_mult = match att.mission {
            AirMission::AirSuperiority => 1.0,
            AirMission::Interception => 1.1,
            AirMission::CloseAirSupport
            | AirMission::StrategicBombing
            | AirMission::NavalStrike => 0.35,
            AirMission::None => 0.0,
        };
        if mission_fire_mult <= 0.0 {
            continue;
        }

        // Multiplane cap: at most COMBAT_MULTIPLANE_CAP * total_def_planes can fire simultaneously.
        let engaged = (att.count as f32).min(COMBAT_MULTIPLANE_CAP * total_def_planes as f32) * eff;
        let exp_mult = 0.85 + 0.30 * att.experience.clamp(0.0, 1.0);

        for (def_idx, loss_accum) in &mut expected_losses {
            let def = &wings[*def_idx];
            if def.count == 0 {
                continue;
            }
            let target_share = def.count as f32 / total_def_planes as f32;
            let agil_mult = agility_damage_multiplier(att.stats.agility, def.stats.agility);
            let spd_mult = speed_damage_multiplier(att.stats.speed_kmh, def.stats.speed_kmh);
            let intercept_bonus = if att.mission == AirMission::Interception
                && matches!(
                    def.mission,
                    AirMission::CloseAirSupport
                        | AirMission::StrategicBombing
                        | AirMission::NavalStrike
                ) {
                1.2
            } else {
                1.0
            };

            let raw = (engaged * target_share)
                * (att.stats.air_attack * COMBAT_DAMAGE_STATS_MULTIPLIER)
                * agil_mult
                * spd_mult
                * exp_mult
                * mission_fire_mult
                * intercept_bonus
                * COMBAT_DAMAGE_SCALE;

            let expected = (raw / def.stats.air_defense.max(1.0))
                * AIR_COMBAT_FINAL_DAMAGE_SCALE
                * 3.0;
            *loss_accum += expected;
        }
    }

    // Convert fractional expected losses into integer plane kills via deterministic PRNG.
    let mut out = Vec::with_capacity(expected_losses.len());
    for (def_idx, expected) in expected_losses {
        if expected <= 0.0 {
            continue;
        }
        let jitter = 0.90 + 0.20 * next_rng_f32(rng_seed);
        let scaled = expected * jitter;
        let whole = scaled.floor() as u32;
        let frac = scaled - whole as f32;
        let extra = u32::from(next_rng_f32(rng_seed) < frac);
        let lost = (whole + extra).min(wings[def_idx].count);
        if lost > 0 {
            out.push((def_idx, lost));
        }
    }
    out
}

/// Disruption ratio (`0.0..=0.90`) inflicted on `attacking_side` bombers/CAS by opposing fighters
/// (`NAir::DISRUPTION_FACTOR = 4.0`, `NAir::ESCORT_FACTOR = 2.0`).
fn compute_disruption_ratio(
    wings: &[AirWing],
    friendly: &[usize],
    enemy: &[usize],
    bomber_planes: f32,
) -> f32 {
    if bomber_planes <= 0.0 || enemy.is_empty() {
        return 0.0;
    }
    let enemy_disruption: f32 = enemy
        .iter()
        .map(|&i| {
            let w = &wings[i];
            let mult = match w.mission {
                AirMission::Interception => 1.25,
                AirMission::AirSuperiority => 1.0,
                _ => 0.0,
            };
            w.count as f32 * (w.stats.speed_kmh / 500.0).max(0.4) * DISRUPTION_FACTOR * mult
        })
        .sum();
    if enemy_disruption <= 0.0 {
        return 0.0;
    }
    let friendly_escort: f32 = friendly
        .iter()
        .map(|&i| {
            let w = &wings[i];
            if w.mission == AirMission::AirSuperiority {
                w.count as f32 * (w.stats.speed_kmh / 500.0).max(0.4) * ESCORT_FACTOR
            } else {
                0.0
            }
        })
        .sum();
    let net = (enemy_disruption - friendly_escort).max(0.0);
    (net / (net + bomber_planes * DISRUPTION_FACTOR)).clamp(0.0, 0.90)
}

/// Compute effective CAS ground support damage pool for `friendly` wings after enemy fighter disruption.
fn compute_side_cas_pool(
    wings: &[AirWing],
    friendly: &[usize],
    enemy: &[usize],
    state_eff: &impl Fn(u32) -> f32,
) -> f32 {
    let mut raw_cas = 0.0f32;
    let mut cas_planes = 0.0f32;
    for &i in friendly {
        let w = &wings[i];
        if w.count > 0 && w.mission == AirMission::CloseAirSupport && w.stats.air_ground_attack > 0.0
        {
            let eff = state_eff(w.base_state_id);
            let exp_mult = 0.85 + 0.30 * w.experience.clamp(0.0, 1.0);
            raw_cas += w.count as f32 * w.stats.air_ground_attack * eff * exp_mult;
            cas_planes += w.count as f32 * eff;
        }
    }
    if raw_cas <= 0.0 {
        return 0.0;
    }
    let disruption = compute_disruption_ratio(wings, friendly, enemy, cas_planes);
    raw_cas * (1.0 - disruption) * LAND_AIR_COMBAT_ORG_DAMAGE_MODIFIER
}

/// Compute effective strategic bombing damage for `friendly` wings after enemy fighter disruption.
fn compute_side_strat_bombing(
    wings: &[AirWing],
    friendly: &[usize],
    enemy: &[usize],
    state_eff: &impl Fn(u32) -> f32,
) -> f32 {
    let mut raw_bomb = 0.0f32;
    let mut bomber_planes = 0.0f32;
    for &i in friendly {
        let w = &wings[i];
        if w.count > 0 && w.mission == AirMission::StrategicBombing && w.stats.air_bombing > 0.0 {
            let eff = state_eff(w.base_state_id);
            raw_bomb += w.count as f32 * w.stats.air_bombing * eff;
            bomber_planes += w.count as f32 * eff;
        }
    }
    if raw_bomb <= 0.0 {
        return 0.0;
    }
    let disruption = compute_disruption_ratio(wings, friendly, enemy, bomber_planes);
    raw_bomb * (1.0 - disruption) * AIR_WING_BOMB_DAMAGE_FACTOR * 0.01
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_wing(
        id: WingId,
        owner: &str,
        role: PlaneRole,
        count: u32,
        stats: PlaneStats,
    ) -> AirWing {
        AirWing {
            id,
            owner: owner.to_string(),
            name: format!("{owner} Wing {id}"),
            equipment: "test_plane".to_string(),
            role,
            count,
            max_count: AIR_WING_MAX_SIZE,
            base_state_id: 64,
            target_region: None,
            mission: AirMission::None,
            stats,
            experience: 0.25,
        }
    }

    #[test]
    fn contested_fighter_dogfight_agility_advantage() {
        let mut world = World::default();
        let mut mgr = AirManager::new();

        let agile_stats = PlaneStats {
            air_attack: 18.0,
            air_defense: 10.0,
            agility: 80.0,
            air_ground_attack: 0.0,
            air_bombing: 0.0,
            naval_strike_attack: 1.0,
            range_km: 700.0,
            speed_kmh: 500.0,
        };
        let sluggish_stats = PlaneStats {
            agility: 25.0,
            ..agile_stats
        };

        mgr.wings.push(make_wing(1, "GER", PlaneRole::Fighter, 100, agile_stats));
        mgr.wings.push(make_wing(2, "FRA", PlaneRole::Fighter, 100, sluggish_stats));
        mgr.next_id = 3;

        mgr.assign_wing(1, 6, AirMission::AirSuperiority).unwrap();
        mgr.assign_wing(2, 6, AirMission::AirSuperiority).unwrap();

        let mut total_ger_losses = 0u32;
        let mut total_fra_losses = 0u32;
        for _ in 0..24 {
            let res = mgr.step_air_tick(&mut world, |a, b| a != b);
            assert_eq!(res.len(), 1);
            // Anchor tag in sorted order is "FRA" (side_a) vs "GER" (side_b).
            total_fra_losses += res[0].friendly_losses;
            total_ger_losses += res[0].enemy_losses;
        }

        assert!(total_fra_losses > 0, "sluggish wing must suffer losses");
        assert!(
            total_fra_losses > total_ger_losses,
            "agile fighters ({total_ger_losses} lost) must outperform sluggish fighters ({total_fra_losses} lost)"
        );
        let ger_count = mgr.wings[0].count;
        let fra_count = mgr.wings[1].count;
        assert!(ger_count > fra_count, "GER ({ger_count}) should retain more planes than FRA ({fra_count})");

        // Verify deterministic repeatability with same seed.
        let mut mgr2 = AirManager::new();
        mgr2.wings.push(make_wing(1, "GER", PlaneRole::Fighter, 100, agile_stats));
        mgr2.wings.push(make_wing(2, "FRA", PlaneRole::Fighter, 100, sluggish_stats));
        mgr2.assign_wing(1, 6, AirMission::AirSuperiority).unwrap();
        mgr2.assign_wing(2, 6, AirMission::AirSuperiority).unwrap();
        for _ in 0..24 {
            mgr2.step_air_tick(&mut world, |a, b| a != b);
        }
        assert_eq!(mgr2.wings[0].count, ger_count);
        assert_eq!(mgr2.wings[1].count, fra_count);
    }

    #[test]
    fn cas_ground_support_bonus_and_fighter_disruption() {
        let mut world = World::default();
        let mut mgr = AirManager::new();
        mgr.province_to_region.insert(6521, 6);

        let cas_stats = PlaneStats::for_role_1936(PlaneRole::Cas);
        mgr.wings.push(make_wing(1, "GER", PlaneRole::Cas, 80, cas_stats));
        mgr.assign_wing(1, 6, AirMission::CloseAirSupport).unwrap();

        let status_clear = mgr.step_air_tick(&mut world, |a, b| a != b);
        assert_eq!(status_clear.len(), 1);
        let clear_pool = status_clear[0].cas_damage_pool;
        let (clear_cas_bonus, clear_def_pen) = mgr.ground_combat_modifiers(6521, "GER");
        assert!(clear_pool > 0.0, "uncontested CAS must generate positive damage pool");
        assert!(clear_cas_bonus > 0.0, "uncontested CAS must grant ground combat bonus");
        assert_eq!(clear_def_pen, 0.0, "no enemy air superiority => 0 defense penalty");

        // Now add hostile interceptors in the same region: CAS pool & bonus must drop sharply.
        let mut fighter_stats = PlaneStats::for_role_1936(PlaneRole::Fighter);
        fighter_stats.speed_kmh = 500.0;
        mgr.wings.push(make_wing(2, "ENG", PlaneRole::Fighter, 120, fighter_stats));
        mgr.assign_wing(2, 6, AirMission::Interception).unwrap();

        let status_disrupted = mgr.step_air_tick(&mut world, |a, b| a != b);
        let disrupted_pool = status_disrupted[0].cas_damage_pool;
        let (disrupted_cas_bonus, _) = mgr.ground_combat_modifiers(6521, "GER");

        assert!(
            disrupted_pool < clear_pool * 0.7,
            "enemy interceptors must disrupt CAS ({disrupted_pool} vs clear {clear_pool})"
        );
        assert!(
            disrupted_cas_bonus < clear_cas_bonus * 0.7,
            "ground CAS bonus must reflect fighter disruption ({disrupted_cas_bonus} vs {clear_cas_bonus})"
        );
    }

    #[test]
    fn air_superiority_defense_penalty_and_rebase() {
        let mut mgr = AirManager::new();
        mgr.province_to_region.insert(100, 1);

        let f_stats = PlaneStats::for_role_1936(PlaneRole::Fighter);
        mgr.wings.push(make_wing(1, "GER", PlaneRole::Fighter, 100, f_stats));
        mgr.assign_wing(1, 1, AirMission::AirSuperiority).unwrap();

        // Full enemy air superiority against POL -> full -0.35 defense penalty.
        let (pol_cas, pol_pen) = mgr.ground_combat_modifiers(100, "POL");
        assert_eq!(pol_cas, 0.0);
        assert!(
            (pol_pen - AIR_SUPERIORITY_DEFENSE_PENALTY).abs() < 1e-4,
            "expected {AIR_SUPERIORITY_DEFENSE_PENALTY}, got {pol_pen}"
        );

        // Friendly GER has 100% superiority -> 0.0 defense penalty.
        let (_, ger_pen) = mgr.ground_combat_modifiers(100, "GER");
        assert_eq!(ger_pen, 0.0);

        // Equal opposing fighters -> 50/50 contested -> 0.0 penalty for both.
        mgr.wings.push(make_wing(2, "POL", PlaneRole::Fighter, 100, f_stats));
        mgr.assign_wing(2, 1, AirMission::AirSuperiority).unwrap();
        let (_, pol_even_pen) = mgr.ground_combat_modifiers(100, "POL");
        assert_eq!(pol_even_pen, 0.0);

        // Invalid mission assignment (Fighter on StrategicBombing) fails cleanly.
        assert!(mgr.assign_wing(1, 1, AirMission::StrategicBombing).is_err());

        // Rebase clears target_region & mission and moves base_state_id.
        mgr.rebase_wing(1, 52);
        assert_eq!(mgr.wings[0].base_state_id, 52);
        assert_eq!(mgr.wings[0].target_region, None);
        assert_eq!(mgr.wings[0].mission, AirMission::None);
    }

    #[test]
    fn spawn_1936_historical_air_oobs_from_game_data() {
        let Ok(dir) = std::env::var("HOI4_DIR") else {
            eprintln!("skipping: set HOI4_DIR to run 1936 air OOB spawn test");
            return;
        };
        let world = World::load(std::path::Path::new(&dir)).expect("World::load failed");
        let air = AirManager::spawn_from_world(&world);

        assert!(
            air.province_to_region.len() > 10_000,
            "expected >10,000 provinces mapped to strategic regions, got {}",
            air.province_to_region.len()
        );
        assert!(
            air.wings.len() >= 100,
            "expected >=100 spawned 1936 air wings, got {}",
            air.wings.len()
        );

        for major in ["GER", "ENG", "FRA", "SOV", "ITA", "USA", "JAP"] {
            let count = air.wings_for_country(major).len();
            let planes: u32 = air.wings_for_country(major).iter().map(|w| w.count).sum();
            assert!(
                count > 0 && planes > 0,
                "major {major} must spawn 1936 air wings (got {count} wings, {planes} planes)"
            );
        }

        // Verify Germany has historical fighters, CAS, tactical bombers, and naval bombers.
        let ger_wings = air.wings_for_country("GER");
        assert!(ger_wings.iter().any(|w| w.role == PlaneRole::Fighter));
        assert!(ger_wings.iter().any(|w| w.role == PlaneRole::Cas));
        assert!(ger_wings.iter().any(|w| w.role == PlaneRole::TacticalBomber));
        assert!(ger_wings.iter().any(|w| w.role == PlaneRole::NavalBomber));
        assert!(ger_wings.iter().all(|w| world.states.contains_key(&(w.base_state_id as i64))));

        eprintln!(
            "1936 air OOB spawn OK: {} total wings, {} total planes, {} provinces mapped",
            air.wings.len(),
            air.wings.iter().map(|w| w.count).sum::<u32>(),
            air.province_to_region.len()
        );
    }
}




