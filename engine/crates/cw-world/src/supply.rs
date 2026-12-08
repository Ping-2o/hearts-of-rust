//! HOI4 No Step Back (NSB) supply network, railways, encirclement, and fuel simulation.
//!
//! All defines and formulas are grounded in shipped game files
//! (`common/defines/00_defines.lua`, `common/buildings/00_buildings.txt`,
//! `common/units/*.txt`, `map/supply_nodes.txt`, `map/railways.txt`) and verified
//! against the macOS x86_64 Mach-O binary (`hoi4.bndb` / `view_1`, SHA-256 `5911cc…dea1`):
//!
//! * `NSupply::MAX_RAILWAY_LEVEL = 5` (`00_defines.lua:4097`)
//! * `NSupply::CAPITAL_SUPPLY_BASE = 5.0` (`00_defines.lua:4101`, global `0x103430548`)
//! * `NSupply::CAPITAL_SUPPLY_CIVILIAN_FACTORIES = 0.3` (`00_defines.lua:4102`)
//! * `NSupply::CAPITAL_SUPPLY_MILITARY_FACTORIES = 0.6` (`00_defines.lua:4103`)
//! * `NSupply::CAPITAL_SUPPLY_DOCKYARDS = 0.4` (`00_defines.lua:4104`)
//! * `NSupply::NODE_INITIAL_SUPPLY_FLOW = 2.8` (`00_defines.lua:4114`)
//! * `NSupply::NODE_FLOW_BONUS_PER_RAIL_LEVEL = 0.34` (`00_defines.lua:4125`)
//! * `NSupply::SUPPLY_HUB_FULL_MOTORIZATION_BONUS = 2.2` (`00_defines.lua:4156`)
//! * `NSupply::SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST = 60.0` (`00_defines.lua:4158`)
//! * `NSupply::SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY = 1.6` (`00_defines.lua:4160`)
//! * `NSupply::RAILWAY_BASE_FLOW = 10.0` (`00_defines.lua:4164`, global `0x1034304d8`)
//! * `NSupply::RAILWAY_FLOW_PER_LEVEL = 5.0` (`00_defines.lua:4165`; L1 = 15, L5 = 35)
//! * `NSupply::NAVAL_BASE_FLOW = 5.0`, `NAVAL_FLOW_PER_LEVEL = 3.0` (`00_defines.lua:4171-4172`)
//! * `NSupply::INFRA_TO_SUPPLY = 0.3`, `VP_TO_SUPPLY_BASE = 0.2`, `VP_TO_SUPPLY_BONUS_CONVERSION = 0.05` (`00_defines.lua:4176-4178`)
//! * `NSupply::TRUCK_ATTRITION = 0.003` (`00_defines.lua:4197`)
//! * `NMilitary::SUPPLY_GRACE = 72` (`00_defines.lua:971`)
//! * `NMilitary::SUPPLY_ORG_MAX_CAP = 0.35` (`00_defines.lua:973`)
//! * `NMilitary::OUT_OF_SUPPLY_ATTRITION = 0.20` (`00_defines.lua:975`)
//! * `NMilitary::ENCIRCLED_PENALTY = -0.30` (`00_defines.lua:930`)
//! * `NMilitary::COMBAT_SUPPLY_LACK_DEFENDER_ATTACK = -0.35` (`00_defines.lua:1073`)
//! * `NCountry::STARTING_FUEL_RATIO = 0.25`, `BASE_FUEL_GAIN_PER_OIL = 2.0`,
//!   `BASE_FUEL_GAIN = 2.0`, `BASE_FUEL_CAPACITY = 50000` (`00_defines.lua:453-456`)
//! * `synthetic_refinery.fuel_gain_from_states = 2.0` / hr (`00_buildings.txt:271`)
//! * `fuel_silo.max_fuel_building = 100.0k` (`00_buildings.txt:292`)

use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::path::Path;

use cw_map::{load_railways, Adjacency, EdgeKind};

use crate::recruit::find_template;
use crate::units::Division;
use crate::{load_supply_nodes, par_map_indexed, sorted_txt, text_doc, ProvinceKind, State, World};

// ---------------------------------------------------------------------------
// Verified NSupply / NMilitary / NCountry defines
// ---------------------------------------------------------------------------

/// `NSupply::MAX_RAILWAY_LEVEL` (`00_defines.lua:4097`).
pub const MAX_RAILWAY_LEVEL: u8 = 5;
/// `NSupply::CAPITAL_SUPPLY_BASE` (`00_defines.lua:4101`, `0x103430548`).
pub const CAPITAL_SUPPLY_BASE: f32 = 5.0;
/// `NSupply::CAPITAL_SUPPLY_CIVILIAN_FACTORIES` (`00_defines.lua:4102`).
pub const CAPITAL_SUPPLY_CIVILIAN_FACTORIES: f32 = 0.3;
/// `NSupply::CAPITAL_SUPPLY_MILITARY_FACTORIES` (`00_defines.lua:4103`).
pub const CAPITAL_SUPPLY_MILITARY_FACTORIES: f32 = 0.6;
/// `NSupply::CAPITAL_SUPPLY_DOCKYARDS` (`00_defines.lua:4104`).
pub const CAPITAL_SUPPLY_DOCKYARDS: f32 = 0.4;

/// `NSupply::CAPITAL_INITIAL_SUPPLY_FLOW` (`00_defines.lua:4109`).
pub const CAPITAL_INITIAL_SUPPLY_FLOW: f32 = 5.0;
/// `NSupply::NODE_INITIAL_SUPPLY_FLOW` (`00_defines.lua:4114`).
pub const NODE_INITIAL_SUPPLY_FLOW: f32 = 2.8;
/// `NSupply::NAVAL_BASE_INITIAL_SUPPLY_FLOW` (`00_defines.lua:4119`).
pub const NAVAL_BASE_INITIAL_SUPPLY_FLOW: f32 = 3.3;
/// `NSupply::NODE_FLOW_BONUS_PER_RAIL_LEVEL` (`00_defines.lua:4125`).
pub const NODE_FLOW_BONUS_PER_RAIL_LEVEL: f32 = 0.34;

/// `NSupply::SUPPLY_HUB_FULL_MOTORIZATION_BONUS` (`00_defines.lua:4156`).
pub const SUPPLY_HUB_FULL_MOTORIZATION_BONUS: f32 = 2.2;
/// `NSupply::SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST` (`00_defines.lua:4158`).
pub const SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST: f32 = 60.0;
/// `NSupply::SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY` (`00_defines.lua:4160`).
pub const SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY: f32 = 1.6;

/// `NSupply::RAILWAY_BASE_FLOW` (`00_defines.lua:4164`, `0x1034304d8`).
/// Level 1 railway gives `10.0 + 1 * 5.0 = 15.0`; level 5 gives `35.0`.
pub const RAILWAY_BASE_FLOW: f32 = 10.0;
/// `NSupply::RAILWAY_FLOW_PER_LEVEL` (`00_defines.lua:4165`).
pub const RAILWAY_FLOW_PER_LEVEL: f32 = 5.0;
/// `NSupply::RAILWAY_MIN_FLOW` (`00_defines.lua:4167`).
pub const RAILWAY_MIN_FLOW: f32 = 5.0;

/// `NSupply::NAVAL_BASE_FLOW` (`00_defines.lua:4171`).
pub const NAVAL_BASE_FLOW: f32 = 5.0;
/// `NSupply::NAVAL_FLOW_PER_LEVEL` (`00_defines.lua:4172`).
pub const NAVAL_FLOW_PER_LEVEL: f32 = 3.0;

/// `NSupply::INFRA_TO_SUPPLY` (`00_defines.lua:4176`).
pub const INFRA_TO_SUPPLY: f32 = 0.3;
/// `NSupply::VP_TO_SUPPLY_BASE` (`00_defines.lua:4177`).
pub const VP_TO_SUPPLY_BASE: f32 = 0.2;
/// `NSupply::VP_TO_SUPPLY_BONUS_CONVERSION` (`00_defines.lua:4178`).
pub const VP_TO_SUPPLY_BONUS_CONVERSION: f32 = 0.05;
/// `NSupply::SUPPLY_BASE_MULT` (`00_defines.lua:4363`).
pub const SUPPLY_BASE_MULT: f32 = 0.2;
/// `NSupply::AVAILABLE_MANPOWER_STATE_SUPPLY` (`00_defines.lua:4438`).
pub const AVAILABLE_MANPOWER_STATE_SUPPLY: f32 = 0.18;

/// `NSupply::CAPITAL_STARTING_PENALTY_PER_PROVINCE` (`00_defines.lua:4293`).
pub const CAPITAL_STARTING_PENALTY_PER_PROVINCE: f32 = 0.5;
/// `NSupply::CAPITAL_ADDED_PENALTY_PER_PROVINCE` (`00_defines.lua:4294`).
pub const CAPITAL_ADDED_PENALTY_PER_PROVINCE: f32 = 1.2;
/// `NSupply::NODE_STARTING_PENALTY_PER_PROVINCE` (`00_defines.lua:4298`).
pub const NODE_STARTING_PENALTY_PER_PROVINCE: f32 = 0.50;
/// `NSupply::NODE_ADDED_PENALTY_PER_PROVINCE` (`00_defines.lua:4299`).
pub const NODE_ADDED_PENALTY_PER_PROVINCE: f32 = 0.70;
/// `NSupply::NAVAL_BASE_STARTING_PENALTY_PER_PROVINCE` (`00_defines.lua:4303`).
pub const NAVAL_BASE_STARTING_PENALTY_PER_PROVINCE: f32 = 0.84;
/// `NSupply::NAVAL_BASE_ADDED_PENALTY_PER_PROVINCE` (`00_defines.lua:4304`).
pub const NAVAL_BASE_ADDED_PENALTY_PER_PROVINCE: f32 = 1.1;

/// `NSupply::SUPPLY_FLOW_DROP_REDUCTION_AT_MAX_INFRA` (`00_defines.lua:4329`).
pub const SUPPLY_FLOW_DROP_REDUCTION_AT_MAX_INFRA: f32 = 0.30;
/// `NSupply::SUPPLY_FLOW_PENALTY_CROSSING_RIVERS` (`00_defines.lua:4330`).
pub const SUPPLY_FLOW_PENALTY_CROSSING_RIVERS: f32 = 0.20;
/// `NSupply::SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_K` (`00_defines.lua:4333`).
pub const SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_K: f32 = 1.3;
/// `NSupply::SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIDPOINT` (`00_defines.lua:4334`).
pub const SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIDPOINT: f32 = 2.3;
/// `NSupply::SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_SCALAR` (`00_defines.lua:4335`).
pub const SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_SCALAR: f32 = 0.9;
/// `NSupply::SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE` (`00_defines.lua:4336`).
pub const SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE: f32 = 0.25;
/// `NSupply::SUPPLY_FLOW_REDUCTION_THRESHOLD` (`00_defines.lua:4395`).
pub const SUPPLY_FLOW_REDUCTION_THRESHOLD: f32 = 0.1;

/// Engine distance falloff for supply flow (the `SUPPLY_FLOW_DIST_LOGISTICS_*`
/// family, `00_defines.lua:4333-4336`):
/// `max(MIN_PENALTY_SCALE, 1 - SCALAR * sigmoid(K * (distance - MIDPOINT)))`.
///
/// This is the documented logistics curve only; how it is combined with the
/// per-province penalties (`CAPITAL_*` / `NODE_*` / `NAVAL_BASE_*`) lives in
/// the not-yet-decompiled supply propagation function.
#[inline]
pub fn logistics_distance_falloff(distance: f32) -> f32 {
    let sigmoid = 1.0
        / (1.0
            + (-SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_K
                * (distance - SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIDPOINT))
                .exp());
    (1.0 - SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_SCALAR * sigmoid)
        .max(SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE)
}

/// `NSupply::TRUCK_ATTRITION` (`00_defines.lua:4197`).
pub const TRUCK_ATTRITION: f32 = 0.003;
/// `NSupply::TRUCK_ATTRITION_FACTOR` (`00_defines.lua:4198`).
pub const TRUCK_ATTRITION_FACTOR: f32 = 0.65;

/// `NMilitary::SUPPLY_GRACE` (`00_defines.lua:971`) — default 72 hours (3 days).
pub const SUPPLY_GRACE_HOURS: f32 = 72.0;
/// `NMilitary::SUPPLY_ORG_MAX_CAP` (`00_defines.lua:973`) — max org ratio when fully unsupplied.
pub const SUPPLY_ORG_MAX_CAP: f32 = 0.35;
/// `NMilitary::OUT_OF_SUPPLY_ATTRITION` (`00_defines.lua:975`).
pub const OUT_OF_SUPPLY_ATTRITION: f32 = 0.20;
/// `NMilitary::ENCIRCLED_PENALTY` (`00_defines.lua:930`).
pub const ENCIRCLED_PENALTY: f32 = -0.30;
/// Out-of-supply combat penalty (`NMilitary::COMBAT_SUPPLY_LACK_*`, `00_defines.lua:1071-1074`).
pub const LOW_SUPPLY_COMBAT_PENALTY: f32 = -0.35;
/// Supply ratio threshold below which division grace drains.
pub const SUPPLY_GRACE_DRAIN_THRESHOLD: f32 = 0.80;

/// `NCountry::STARTING_FUEL_RATIO` (`00_defines.lua:453`).
pub const STARTING_FUEL_RATIO: f32 = 0.25;
/// `NCountry::BASE_FUEL_GAIN_PER_OIL` (`00_defines.lua:454`) — hourly per excess oil.
pub const BASE_FUEL_GAIN_PER_OIL: f32 = 2.0;
/// `NCountry::BASE_FUEL_GAIN` (`00_defines.lua:455`) — base hourly fuel gain.
pub const BASE_FUEL_GAIN: f32 = 2.0;
/// `NCountry::BASE_FUEL_CAPACITY` (`00_defines.lua:456`).
pub const BASE_FUEL_CAPACITY: f32 = 50_000.0;
/// `synthetic_refinery` hourly fuel gain (`common/buildings/00_buildings.txt:271`).
pub const SYNTHETIC_REFINERY_FUEL_GAIN_PER_HOUR: f32 = 2.0;
/// `fuel_silo` storage capacity (`common/buildings/00_buildings.txt:292`, `100.0k`).
pub const FUEL_SILO_CAPACITY: f32 = 100_000.0;

// ---------------------------------------------------------------------------
// Data structures
// ---------------------------------------------------------------------------

/// Supply hub motorization tier (HOI4 NSB: horse-drawn, motorized, fully motorized).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum MotorizationLevel {
    #[default]
    Horse,
    Truck,
    DoubleTruck,
}

impl MotorizationLevel {
    /// Maximum supply distribution radius in province hops (`1` / `2` / `3`).
    pub fn radius_hops(self) -> u8 {
        match self {
            MotorizationLevel::Horse => 1,
            MotorizationLevel::Truck => 2,
            MotorizationLevel::DoubleTruck => 3,
        }
    }

    /// Extra supply range flow bonus (`NSupply::SUPPLY_HUB_FULL_MOTORIZATION_BONUS = 2.2`).
    pub fn flow_bonus(self) -> f32 {
        match self {
            MotorizationLevel::Horse => 0.0,
            MotorizationLevel::Truck => {
                SUPPLY_HUB_FULL_MOTORIZATION_BONUS / SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY
            }
            MotorizationLevel::DoubleTruck => SUPPLY_HUB_FULL_MOTORIZATION_BONUS,
        }
    }

    /// Truck pool requirement for this motorization level (`0` / `30` / `60`).
    pub fn truck_requirement(self) -> u32 {
        match self {
            MotorizationLevel::Horse => 0,
            MotorizationLevel::Truck => (SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST * 0.5) as u32,
            MotorizationLevel::DoubleTruck => SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST as u32,
        }
    }
}

/// One supply hub on the map (built supply node, capital, and/or naval base).
#[derive(Clone, Debug, PartialEq)]
pub struct SupplyHub {
    pub province: u32,
    pub is_capital: bool,
    pub is_naval_base: bool,
    pub motorization: MotorizationLevel,
    /// Bottleneck railway level (`1..=5`) connecting this hub to its country's capital (`0` if disconnected).
    pub connected_level: u8,
    /// Effective supply throughput capacity of this hub.
    pub flow_capacity: f32,
}

/// One railway chain connecting a sequence of adjacent provinces (`map/railways.txt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailwayEdge {
    pub level: u8,
    pub provinces: Vec<u32>,
}

/// Computed supply status for a single province.
#[derive(Clone, Debug, PartialEq)]
pub struct ProvinceSupply {
    pub province: u32,
    pub supply_available: f32,
    pub supply_demand: f32,
    pub supply_ratio: f32,
    pub is_encircled: bool,
}

/// Daily supply & fuel impact summary for one active land division.
#[derive(Clone, Debug, PartialEq)]
pub struct DivisionSupplyStatus {
    pub div_id: u32,
    pub supply_ratio: f32,
    pub grace_hours: f32,
    pub attrition_rate: f32,
    pub org_cap: f32,
    pub combat_penalty: f32,
    pub fuel_ratio: f32,
}

/// National fuel stockpile and daily balance.
#[derive(Clone, Debug, PartialEq)]
pub struct FuelState {
    pub stockpile: f32,
    pub capacity: f32,
    pub daily_gain: f32,
    pub daily_burn: f32,
    /// Days until stockpile hits zero when `daily_burn > daily_gain`, else `None`.
    pub days_left: Option<u32>,
}

/// Full world supply network, railway graph, province supply map, fuel ledger, and division grace.
#[derive(Clone, Debug, Default)]
pub struct SupplyNetwork {
    pub hubs: HashMap<u32, SupplyHub>,
    pub railways: Vec<RailwayEdge>,
    pub province_supply: HashMap<u32, ProvinceSupply>,
    pub fuel: HashMap<String, FuelState>,
    /// Per-division remaining supply grace in hours (default [`SUPPLY_GRACE_HOURS`] = `72.0`).
    pub grace_hours: HashMap<u32, f32>,
    /// Province-level naval base levels parsed from `history/states/*.txt`.
    pub naval_base_levels: HashMap<u32, u8>,
    /// Province-level Victory Points parsed from `history/states/*.txt`.
    pub province_vps: HashMap<u32, u32>,
}

// ---------------------------------------------------------------------------
// Supply & fuel formulas
// ---------------------------------------------------------------------------

/// Supply throughput capacity for a railway bottleneck level `L` (`1..=5`).
///
/// Exact `NSupply` formula (`00_defines.lua:4164-4165`):
/// `RAILWAY_BASE_FLOW (10.0) + L * RAILWAY_FLOW_PER_LEVEL (5.0)`
/// → L1 = `15.0`, L2 = `20.0`, L3 = `25.0`, L4 = `30.0`, L5 = `35.0`.
#[inline]
pub fn railway_flow_capacity(level: u8) -> f32 {
    if level == 0 {
        0.0
    } else {
        RAILWAY_BASE_FLOW + (level.min(MAX_RAILWAY_LEVEL) as f32) * RAILWAY_FLOW_PER_LEVEL
    }
}

/// Supply throughput capacity for an overseas naval base of level `L`.
///
/// `NSupply::NAVAL_BASE_FLOW (5.0) + L * NAVAL_FLOW_PER_LEVEL (3.0)` (`00_defines.lua:4171-4172`).
#[inline]
pub fn naval_base_flow_capacity(level: u8) -> f32 {
    if level == 0 {
        0.0
    } else {
        NAVAL_BASE_FLOW + (level as f32) * NAVAL_FLOW_PER_LEVEL
    }
}

/// Capital supply capacity (`00_defines.lua:4100-4104`):
/// `CAPITAL_SUPPLY_BASE + civ * 0.3 + mil * 0.6 + dock * 0.4`.
#[inline]
pub fn capital_supply_capacity(civ_factories: i64, mil_factories: i64, dockyards: i64) -> f32 {
    CAPITAL_SUPPLY_BASE
        + civ_factories.max(0) as f32 * CAPITAL_SUPPLY_CIVILIAN_FACTORIES
        + mil_factories.max(0) as f32 * CAPITAL_SUPPLY_MILITARY_FACTORIES
        + dockyards.max(0) as f32 * CAPITAL_SUPPLY_DOCKYARDS
}

/// Per-battalion supply consumption from `common/units/*.txt`.
pub fn subunit_supply_consumption(unit_type: &str) -> f32 {
    match unit_type {
        "infantry" | "cavalry" | "camelry" | "bicycle_battalion" | "militia"
        | "irregular_infantry" | "penal_battalion" => 0.06,
        "mountaineers" | "marine" | "marines" | "paratrooper" | "paratroopers" => 0.05,
        "motorized" | "mot_recon" => 0.11,
        "mechanized" | "amphibious_mechanized" => 0.14,
        "armored_car" => 0.14,
        "artillery_brigade" | "mot_artillery_brigade" | "rocket_artillery_brigade"
        | "motorized_rocket_brigade" => 0.16,
        "anti_tank_brigade" | "mot_anti_tank_brigade" | "anti_air_brigade"
        | "mot_anti_air_brigade" => 0.10,
        "light_armor" | "light_tank_destroyer_brigade" => 0.22,
        "medium_armor" | "modern_armor" | "amphibious_armor" => 0.25,
        "heavy_armor" | "super_heavy_armor" => 0.30,
        "light_sp_artillery_brigade" | "medium_sp_artillery_brigade"
        | "heavy_sp_artillery_brigade" => 0.42,
        "artillery" | "rocket_artillery" => 0.16,
        "anti_tank" | "anti_air" => 0.08,
        "engineer" | "recon" | "signal_company" | "maintenance_company" | "military_police" => 0.02,
        "field_hospital" | "logistics_company" => 0.05,
        _ => 0.07,
    }
}

/// Per-battalion hourly fuel consumption from `common/units/equipment/*.txt`.
pub fn subunit_fuel_consumption(unit_type: &str) -> f32 {
    match unit_type {
        "motorized" | "mot_artillery_brigade" | "mot_anti_tank_brigade"
        | "mot_anti_air_brigade" | "mot_rocket_artillery_brigade" | "motorized_rocket_brigade"
        | "mot_recon" | "armored_car" | "armored_car_recon" => 1.2,
        "light_armor" | "light_sp_artillery_brigade" | "light_tank_destroyer_brigade"
        | "light_sp_anti_air_brigade" | "light_tank_recon" => 1.2,
        "mechanized" | "amphibious_mechanized" | "medium_armor" | "medium_sp_artillery_brigade"
        | "medium_tank_destroyer_brigade" | "medium_sp_anti_air_brigade" | "modern_armor"
        | "amphibious_armor" => 2.4,
        "heavy_armor" | "heavy_sp_artillery_brigade" | "heavy_tank_destroyer_brigade"
        | "heavy_sp_anti_air_brigade" | "super_heavy_armor" => 4.4,
        _ => 0.0,
    }
}

/// Supply demand of one land division (`~0.6..1.5` for standard HOI4 divisions).
pub fn division_supply_use(div: &Division, world: &World) -> f32 {
    let base = if let Some(tmpl) = find_template(world, &div.owner, &div.template) {
        let raw: f32 = tmpl
            .regiments
            .iter()
            .chain(tmpl.support.iter())
            .map(|s| subunit_supply_consumption(&s.unit_type))
            .sum();
        let has_logistics = tmpl
            .support
            .iter()
            .any(|s| s.unit_type == "logistics_company");
        let scaled = if has_logistics { raw * 0.90 } else { raw };
        scaled.max(0.2)
    } else if div.speed_kmh >= 8.0 {
        1.2
    } else if div.max_manpower > 0 {
        (div.max_manpower as f32 / 10_000.0).clamp(0.6, 1.5)
    } else {
        1.0
    };
    base * div.strength.clamp(0.1, 1.0)
}

/// Daily fuel burn of one land division (`24 * sum(battalion hourly burn)`).
pub fn division_fuel_burn_day(div: &Division, world: &World) -> f32 {
    let hourly = if let Some(tmpl) = find_template(world, &div.owner, &div.template) {
        let raw: f32 = tmpl
            .regiments
            .iter()
            .chain(tmpl.support.iter())
            .map(|s| subunit_fuel_consumption(&s.unit_type))
            .sum();
        let has_logistics = tmpl
            .support
            .iter()
            .any(|s| s.unit_type == "logistics_company");
        if has_logistics {
            raw * 0.95
        } else {
            raw
        }
    } else {
        let lower = div.template.to_ascii_lowercase();
        if lower.contains("armor") || lower.contains("panzer") || lower.contains("tank") {
            7.5
        } else if lower.contains("motor") || lower.contains("mech") || div.speed_kmh >= 8.0 {
            4.0
        } else {
            0.0
        }
    };
    hourly * 24.0 * div.strength.clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// State history scanner for province-level naval_base & victory_points
// ---------------------------------------------------------------------------

struct StateSupplyMeta {
    naval_bases: HashMap<u32, u8>,
    vps: HashMap<u32, u32>,
}

fn load_state_supply_meta(game_dir: &Path) -> StateSupplyMeta {
    let states_dir = game_dir.join("history/states");
    if !states_dir.is_dir() {
        return StateSupplyMeta {
            naval_bases: HashMap::new(),
            vps: HashMap::new(),
        };
    }
    let files = sorted_txt(&states_dir);
    let parsed = par_map_indexed(&files, |_i, file| -> Result<(Vec<(u32, u8)>, Vec<(u32, u32)>), ()> {
        let Ok(doc) = text_doc(file) else {
            return Ok((Vec::new(), Vec::new()));
        };
        let Some(item) = doc.members_ro(0).find(|m| m.key.is_some()) else {
            return Ok((Vec::new(), Vec::new()));
        };
        if !doc.is_container(item.idx) {
            return Ok((Vec::new(), Vec::new()));
        }
        let Some(hist) = doc
            .members_ro(item.idx)
            .find(|m| m.key == Some("history") && doc.is_container(m.idx))
        else {
            return Ok((Vec::new(), Vec::new()));
        };
        let mut bases = Vec::new();
        let mut vps = Vec::new();
        for m in doc.members_ro(hist.idx) {
            match m.key {
                Some("victory_points") if doc.is_container(m.idx) => {
                    let nums: Vec<i64> = doc
                        .members_ro(m.idx)
                        .filter(|v| v.key.is_none())
                        .filter_map(|v| doc.val_int(v.idx))
                        .collect();
                    for chunk in nums.chunks_exact(2) {
                        if chunk[0] > 0 && chunk[1] > 0 {
                            vps.push((chunk[0] as u32, chunk[1] as u32));
                        }
                    }
                }
                Some("buildings") if doc.is_container(m.idx) => {
                    for b in doc.members_ro(m.idx) {
                        let Some(k) = b.key else { continue };
                        if !doc.is_container(b.idx) {
                            continue;
                        }
                        if let Ok(prov_id) = k.parse::<u32>() {
                            for pb in doc.members_ro(b.idx) {
                                if pb.key == Some("naval_base") {
                                    if let Some(lvl) = doc.val_int(pb.idx) {
                                        if lvl > 0 {
                                            bases.push((prov_id, lvl.min(10) as u8));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok((bases, vps))
    })
    .unwrap_or_default();

    let mut naval_bases = HashMap::new();
    let mut vps = HashMap::new();
    for (bs, vs) in parsed {
        for (p, lvl) in bs {
            naval_bases
                .entry(p)
                .and_modify(|e: &mut u8| *e = (*e).max(lvl))
                .or_insert(lvl);
        }
        for (p, v) in vs {
            *vps.entry(p).or_insert(0) += v;
        }
    }
    StateSupplyMeta { naval_bases, vps }
}

// ---------------------------------------------------------------------------
// SupplyNetwork implementation
// ---------------------------------------------------------------------------

impl SupplyNetwork {
    /// Populate hubs from `world.supply_nodes` (or `map/supply_nodes.txt`),
    /// capitals, and naval bases; load railway chains from `map/railways.txt`;
    /// and seed per-country fuel states from `world`.
    pub fn from_world(world: &World) -> Self {
        let mut net = Self::default();
        let has_game_dir = !world.game_dir.as_os_str().is_empty();

        // 1. Province-level naval bases & VPs from history/states/*.txt
        if has_game_dir {
            let meta = load_state_supply_meta(&world.game_dir);
            net.naval_base_levels = meta.naval_bases;
            net.province_vps = meta.vps;
        }

        // 2. Supply nodes (map/supply_nodes.txt or world.supply_nodes)
        if !world.supply_nodes.is_empty() {
            for node in &world.supply_nodes {
                if node.province > 0 {
                    let prov = node.province as u32;
                    net.hubs.entry(prov).or_insert(SupplyHub {
                        province: prov,
                        is_capital: false,
                        is_naval_base: false,
                        motorization: MotorizationLevel::Horse,
                        connected_level: 0,
                        flow_capacity: 0.0,
                    });
                }
            }
        } else if has_game_dir {
            if let Ok(nodes) = load_supply_nodes(&world.game_dir.join("map/supply_nodes.txt")) {
                for node in nodes {
                    if node.province > 0 {
                        let prov = node.province as u32;
                        net.hubs.entry(prov).or_insert(SupplyHub {
                            province: prov,
                            is_capital: false,
                            is_naval_base: false,
                            motorization: MotorizationLevel::Horse,
                            connected_level: 0,
                            flow_capacity: 0.0,
                        });
                    }
                }
            }
        }

        // 3. Naval bases (from history/states province blocks + synthetic state buildings)
        for (&prov, &_lvl) in &net.naval_base_levels {
            net.hubs
                .entry(prov)
                .and_modify(|h| h.is_naval_base = true)
                .or_insert(SupplyHub {
                    province: prov,
                    is_capital: false,
                    is_naval_base: true,
                    motorization: MotorizationLevel::Horse,
                    connected_level: 0,
                    flow_capacity: 0.0,
                });
        }
        for state in world.states.values() {
            if let Some(&lvl) = state.buildings.get("naval_base") {
                if lvl > 0 {
                    let candidate = state
                        .provinces
                        .iter()
                        .copied()
                        .filter(|&p| p > 0)
                        .find(|&p| world.provinces.get(&p).is_some_and(|pr| pr.coastal))
                        .or_else(|| state.provinces.iter().copied().find(|&p| p > 0));
                    if let Some(p) = candidate {
                        let prov = p as u32;
                        net.naval_base_levels.entry(prov).or_insert(lvl.min(10) as u8);
                        net.hubs
                            .entry(prov)
                            .and_modify(|h| h.is_naval_base = true)
                            .or_insert(SupplyHub {
                                province: prov,
                                is_capital: false,
                                is_naval_base: true,
                                motorization: MotorizationLevel::Horse,
                                connected_level: 0,
                                flow_capacity: 0.0,
                            });
                    }
                }
            }
        }

        // 4. Country capitals (highest-VP province in capital state, fallback to hub / first land prov)
        for country in world.countries.values() {
            let Some(cap_state_id) = country.capital else {
                continue;
            };
            let Some(cap_state) = world.states.get(&cap_state_id) else {
                continue;
            };
            if let Some(cap_prov) = pick_capital_province(cap_state, world, &net.hubs, &net.province_vps, None) {
                let (civ, mil, dock) = count_owner_factories(world, &country.tag);
                let cap_flow = capital_supply_capacity(civ, mil, dock);
                net.hubs
                    .entry(cap_prov)
                    .and_modify(|h| {
                        h.is_capital = true;
                        h.connected_level = MAX_RAILWAY_LEVEL;
                        h.flow_capacity = cap_flow;
                    })
                    .or_insert(SupplyHub {
                        province: cap_prov,
                        is_capital: true,
                        is_naval_base: net.naval_base_levels.contains_key(&cap_prov),
                        motorization: MotorizationLevel::Horse,
                        connected_level: MAX_RAILWAY_LEVEL,
                        flow_capacity: cap_flow,
                    });
            }
        }

        // 5. Railway chains from map/railways.txt
        if has_game_dir {
            if let Ok(rails) = load_railways(&world.game_dir.join("map/railways.txt")) {
                net.railways = rails
                    .into_iter()
                    .map(|r| RailwayEdge {
                        level: (r.level.min(MAX_RAILWAY_LEVEL as u32)) as u8,
                        provinces: r.provinces,
                    })
                    .collect();
            }
        }

        // 6. Seed per-country fuel states
        for (tag, country) in &world.countries {
            let silos = count_owner_building(world, tag, "fuel_silo");
            let capacity = BASE_FUEL_CAPACITY + (silos as f32) * FUEL_SILO_CAPACITY;
            let start_ratio = country
                .state
                .as_ref()
                .and_then(|s| s.fuel_ratio)
                .unwrap_or(STARTING_FUEL_RATIO as f64)
                .clamp(0.0, 1.0) as f32;
            net.fuel.insert(
                tag.clone(),
                FuelState {
                    stockpile: capacity * start_ratio,
                    capacity,
                    daily_gain: 0.0,
                    daily_burn: 0.0,
                    days_left: None,
                },
            );
        }

        net
    }

    /// Change a supply hub's motorization level (`Horse` / `Truck` / `DoubleTruck`).
    pub fn set_hub_motorization(&mut self, hub_prov: u32, level: MotorizationLevel) {
        if let Some(hub) = self.hubs.get_mut(&hub_prov) {
            hub.motorization = level;
        }
    }

    /// Convenience lookup for a province's computed supply ratio (defaults to `1.0` if unknown).
    pub fn province_supply_ratio(&self, prov: u32) -> f32 {
        self.province_supply
            .get(&prov)
            .map(|p| p.supply_ratio)
            .unwrap_or(1.0)
    }

    /// Convenience lookup for whether a province is currently marked encircled.
    pub fn is_province_encircled(&self, prov: u32) -> bool {
        self.province_supply
            .get(&prov)
            .map(|p| p.is_encircled)
            .unwrap_or(false)
    }
}

fn pick_capital_province(
    state: &State,
    world: &World,
    hubs: &HashMap<u32, SupplyHub>,
    vps: &HashMap<u32, u32>,
    required_controller: Option<(&HashMap<u32, String>, &str)>,
) -> Option<u32> {
    let candidates: Vec<u32> = state
        .provinces
        .iter()
        .copied()
        .filter(|&p| p > 0)
        .filter(|&p| {
            world
                .provinces
                .get(&p)
                .map(|pr| pr.kind == ProvinceKind::Land)
                .unwrap_or(true)
        })
        .map(|p| p as u32)
        .filter(|&p| match required_controller {
            Some((ctrl, tag)) => ctrl.get(&p).map(String::as_str) == Some(tag),
            None => true,
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    // 1. Existing capital hub in this state
    if let Some(&p) = candidates
        .iter()
        .find(|&&p| hubs.get(&p).is_some_and(|h| h.is_capital))
    {
        return Some(p);
    }
    // 2. Highest Victory Point province in the state (e.g. Berlin 6521 = 50 VP)
    if let Some((&best_p, &best_vp)) = candidates
        .iter()
        .filter_map(|p| vps.get(p).map(|vp| (p, vp)))
        .max_by_key(|&(&p, &vp)| (vp, std::cmp::Reverse(p)))
    {
        if best_vp > 0 {
            return Some(best_p);
        }
    }
    // 3. Any supply hub in the state
    if let Some(&p) = candidates.iter().find(|&&p| hubs.contains_key(&p)) {
        return Some(p);
    }
    // 4. First land province
    Some(candidates[0])
}

fn count_owner_factories(world: &World, tag: &str) -> (i64, i64, i64) {
    let (mut civ, mut mil, mut dock) = (0i64, 0i64, 0i64);
    for st in world.states.values() {
        if st.owner.as_deref() == Some(tag) {
            civ += st.buildings.get("industrial_complex").copied().unwrap_or(0);
            mil += st.buildings.get("arms_factory").copied().unwrap_or(0);
            dock += st.buildings.get("dockyard").copied().unwrap_or(0);
        }
    }
    (civ, mil, dock)
}

fn count_owner_building(world: &World, tag: &str, building: &str) -> i64 {
    world
        .states
        .values()
        .filter(|st| st.owner.as_deref() == Some(tag))
        .map(|st| st.buildings.get(building).copied().unwrap_or(0).max(0))
        .sum()
}

/// Per-hop supply delivery decay used when distributing hub flow.
///
/// UNVERIFIED MODEL: the exact engine propagation (per-province penalties
/// `CAPITAL_*` / `NODE_*` / `NAVAL_BASE_*`, the logistics distance curve
/// [`logistics_distance_falloff`], river crossing and infra drop reduction,
/// `00_defines.lua:4293-4395`) has not been decompiled. This function keeps a
/// monotone hop decay with the documented directions: more motorization
/// extends effective reach, infrastructure reduces the drop, and the result is
/// bounded below. Only the constants it references are binary/shipped-data
/// verified.
fn hop_decay_factor(hops: u8, motorization: MotorizationLevel, state_infra: i64) -> f32 {
    let base = match hops {
        0 => 1.0,
        1 => 0.72,
        2 => 0.50,
        3 => 0.34,
        _ => 0.20,
    };
    let mot_boost = if hops == 0 {
        0.0
    } else {
        (motorization.flow_bonus() / SUPPLY_HUB_FULL_MOTORIZATION_BONUS) * 0.18
    };
    let infra_ratio = (state_infra.clamp(0, 5) as f32) / 5.0;
    let drop = (1.0 - (base + mot_boost)).max(0.0);
    (1.0 - drop * (1.0 - SUPPLY_FLOW_DROP_REDUCTION_AT_MAX_INFRA * infra_ratio)).clamp(0.15, 1.0)
}

fn build_railway_adjacency(railways: &[RailwayEdge]) -> HashMap<u32, Vec<(u32, u8)>> {
    let mut best_edge: HashMap<(u32, u32), u8> = HashMap::new();
    for rail in railways {
        let lvl = rail.level.min(MAX_RAILWAY_LEVEL);
        if lvl == 0 || rail.provinces.len() < 2 {
            continue;
        }
        for pair in rail.provinces.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a == b {
                continue;
            }
            let key = if a < b { (a, b) } else { (b, a) };
            best_edge
                .entry(key)
                .and_modify(|e| *e = (*e).max(lvl))
                .or_insert(lvl);
        }
    }
    let mut adj: HashMap<u32, Vec<(u32, u8)>> = HashMap::new();
    for ((a, b), lvl) in best_edge {
        adj.entry(a).or_default().push((b, lvl));
        adj.entry(b).or_default().push((a, lvl));
    }
    adj
}

/// Widest-path Dijkstra from `source` over railway edges restricted to provinces controlled by `tag`.
fn widest_railway_paths(
    source: u32,
    tag: &str,
    rail_adj: &HashMap<u32, Vec<(u32, u8)>>,
    province_controllers: &HashMap<u32, String>,
) -> HashMap<u32, u8> {
    let mut best: HashMap<u32, u8> = HashMap::new();
    let mut heap: BinaryHeap<(u8, u32)> = BinaryHeap::new();
    if province_controllers.get(&source).map(String::as_str) != Some(tag) {
        return best;
    }
    best.insert(source, MAX_RAILWAY_LEVEL);
    heap.push((MAX_RAILWAY_LEVEL, source));

    while let Some((lvl, u)) = heap.pop() {
        if lvl < *best.get(&u).unwrap_or(&0) {
            continue;
        }
        if let Some(edges) = rail_adj.get(&u) {
            for &(v, edge_lvl) in edges {
                if province_controllers.get(&v).map(String::as_str) != Some(tag) {
                    continue;
                }
                let cand = lvl.min(edge_lvl);
                if cand > *best.get(&v).unwrap_or(&0) {
                    best.insert(v, cand);
                    heap.push((cand, v));
                }
            }
        }
    }
    best
}

/// BFS over friendly-controlled land provinces (`EdgeKind != Impassable`, non-water) from `seeds`.
fn friendly_land_reachable(
    seeds: &[u32],
    tag: &str,
    adj: &Adjacency,
    province_controllers: &HashMap<u32, String>,
) -> HashSet<u32> {
    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    for &s in seeds {
        if province_controllers.get(&s).map(String::as_str) == Some(tag) && visited.insert(s) {
            queue.push_back(s);
        }
    }
    while let Some(u) = queue.pop_front() {
        for &(v, kind) in adj.neighbors_of(u) {
            if kind == EdgeKind::Impassable || adj.is_water(v) {
                continue;
            }
            if province_controllers.get(&v).map(String::as_str) == Some(tag) && visited.insert(v) {
                queue.push_back(v);
            }
        }
    }
    visited
}

impl SupplyNetwork {
    /// Recompute hub railway bottleneck capacities, province supply availability & demand,
    /// and encircled province detection for all countries.
    pub fn recompute_supply(
        &mut self,
        world: &World,
        adj: &Adjacency,
        province_controllers: &HashMap<u32, String>,
        divisions: &[Division],
    ) {
        // 1. Province -> state lookup & country factory totals (by live controller majority)
        let mut prov_to_state: HashMap<u32, &State> = HashMap::new();
        let mut country_factories: HashMap<String, (i64, i64, i64)> = HashMap::new();
        for st in world.states.values() {
            let mut ctrl_counts: HashMap<&str, usize> = HashMap::new();
            for &pid in &st.provinces {
                if pid > 0 {
                    let p = pid as u32;
                    prov_to_state.insert(p, st);
                    if let Some(c) = province_controllers.get(&p) {
                        *ctrl_counts.entry(c.as_str()).or_insert(0) += 1;
                    }
                }
            }
            let controller = ctrl_counts
                .into_iter()
                .max_by_key(|&(_, count)| count)
                .map(|(t, _)| t)
                .or(st.owner.as_deref());
            if let Some(tag) = controller {
                let entry = country_factories.entry(tag.to_string()).or_insert((0, 0, 0));
                entry.0 += st.buildings.get("industrial_complex").copied().unwrap_or(0).max(0);
                entry.1 += st.buildings.get("arms_factory").copied().unwrap_or(0).max(0);
                entry.2 += st.buildings.get("dockyard").copied().unwrap_or(0).max(0);
            }
        }

        // Collect all countries represented in controllers or world.countries
        let mut all_tags: HashSet<String> = province_controllers.values().cloned().collect();
        for tag in world.countries.keys() {
            all_tags.insert(tag.clone());
        }

        // 2. Reset hub flows and build railway graph
        for hub in self.hubs.values_mut() {
            hub.connected_level = 0;
            hub.flow_capacity = 0.0;
        }
        let rail_adj = build_railway_adjacency(&self.railways);

        // 3. Per-country widest-path railway Dijkstra + encirclement detection
        let mut encircled: HashSet<u32> = HashSet::new();
        let mut country_provs: HashMap<&str, Vec<u32>> = HashMap::new();
        for (&prov, tag) in province_controllers {
            country_provs.entry(tag.as_str()).or_default().push(prov);
        }

        for tag in &all_tags {
            let cap_prov = world
                .countries
                .get(tag)
                .and_then(|c| c.capital)
                .and_then(|sid| world.states.get(&sid))
                .and_then(|st| {
                    pick_capital_province(
                        st,
                        world,
                        &self.hubs,
                        &self.province_vps,
                        Some((province_controllers, tag)),
                    )
                })
                .or_else(|| {
                    self.hubs
                        .values()
                        .filter(|h| {
                            h.is_capital
                                && province_controllers.get(&h.province).map(String::as_str)
                                    == Some(tag.as_str())
                        })
                        .map(|h| h.province)
                        .min()
                });

            let (civ, mil, dock) = country_factories.get(tag).copied().unwrap_or((0, 0, 0));
            let cap_flow = capital_supply_capacity(civ, mil, dock);

            // Widest-path railway bottlenecks from capital
            let rail_levels = if let Some(cap) = cap_prov {
                widest_railway_paths(cap, tag, &rail_adj, province_controllers)
            } else {
                HashMap::new()
            };

            // Determine whether capital has access to any friendly port (for overseas naval supply)
            let capital_land_reach = if let Some(cap) = cap_prov {
                friendly_land_reachable(&[cap], tag, adj, province_controllers)
            } else {
                HashSet::new()
            };
            let capital_has_port = capital_land_reach
                .iter()
                .any(|p| self.hubs.get(p).is_some_and(|h| h.is_naval_base));

            // Assign hub connected_level and flow_capacity for all hubs controlled by `tag`
            let tag_hubs: Vec<u32> = self
                .hubs
                .keys()
                .copied()
                .filter(|p| province_controllers.get(p).map(String::as_str) == Some(tag.as_str()))
                .collect();

            for prov in tag_hubs {
                let port_lvl = self.naval_base_levels.get(&prov).copied().unwrap_or(1).max(1);
                if let Some(hub) = self.hubs.get_mut(&prov) {
                    if Some(prov) == cap_prov {
                        hub.connected_level = MAX_RAILWAY_LEVEL;
                        hub.flow_capacity = cap_flow;
                    } else if let Some(&lvl) = rail_levels.get(&prov) {
                        hub.connected_level = lvl;
                        hub.flow_capacity = railway_flow_capacity(lvl);
                    } else if hub.is_naval_base && capital_has_port {
                        hub.connected_level = 0;
                        hub.flow_capacity = naval_base_flow_capacity(port_lvl).min(cap_flow);
                    } else {
                        hub.connected_level = 0;
                        hub.flow_capacity = 0.0;
                    }
                }
            }

            // Detect encircled pockets: provinces with no friendly land path to capital or friendly port
            let mut non_encircled_seeds: Vec<u32> = Vec::new();
            if let Some(cap) = cap_prov {
                non_encircled_seeds.push(cap);
            }
            for (&prov, hub) in &self.hubs {
                if hub.is_naval_base
                    && province_controllers.get(&prov).map(String::as_str) == Some(tag.as_str())
                {
                    non_encircled_seeds.push(prov);
                }
            }
            let reachable = friendly_land_reachable(&non_encircled_seeds, tag, adj, province_controllers);
            if let Some(provs) = country_provs.get(tag.as_str()) {
                for &p in provs {
                    if !reachable.contains(&p) {
                        encircled.insert(p);
                    }
                }
            }
        }

        // 4. Sum division supply demand per province
        let mut prov_demand: HashMap<u32, f32> = HashMap::new();
        for div in divisions {
            let demand = division_supply_use(div, world);
            *prov_demand.entry(div.province).or_insert(0.0) += demand;
        }

        // 5. Local state base supply (infrastructure + VPs + population)
        let mut prov_available: HashMap<u32, f32> = HashMap::new();
        for (&prov, _tag) in province_controllers {
            let is_enc = encircled.contains(&prov);
            let local = compute_local_province_supply(
                prov,
                prov_to_state.get(&prov).copied(),
                &self.province_vps,
                is_enc,
            );
            prov_available.insert(prov, local);
        }
        // Also ensure any province with a division has an entry
        for div in divisions {
            prov_available.entry(div.province).or_insert(0.0);
        }

        // 6. Distribute active hub supply across friendly provinces within motorization radius
        for hub in self.hubs.values() {
            if hub.flow_capacity <= 0.0 {
                continue;
            }
            let Some(owner) = province_controllers.get(&hub.province) else {
                continue;
            };
            let max_hops = hub.motorization.radius_hops();
            let mut reached: Vec<(u32, u8)> = Vec::new();
            let mut visited: HashSet<u32> = HashSet::new();
            let mut queue: VecDeque<(u32, u8)> = VecDeque::new();
            visited.insert(hub.province);
            queue.push_back((hub.province, 0));

            while let Some((u, depth)) = queue.pop_front() {
                reached.push((u, depth));
                if depth >= max_hops {
                    continue;
                }
                for &(v, kind) in adj.neighbors_of(u) {
                    if kind == EdgeKind::Impassable || adj.is_water(v) {
                        continue;
                    }
                    if province_controllers.get(&v) == Some(owner) && visited.insert(v) {
                        queue.push_back((v, depth + 1));
                    }
                }
            }

            let total_hub_demand: f32 = reached
                .iter()
                .map(|(p, _)| prov_demand.get(p).copied().unwrap_or(0.0))
                .sum();

            for &(p, hops) in &reached {
                let infra = prov_to_state
                    .get(&p)
                    .and_then(|st| st.buildings.get("infrastructure").copied())
                    .unwrap_or(0);
                let decay = hop_decay_factor(hops, hub.motorization, infra);
                let contrib = if total_hub_demand > hub.flow_capacity && total_hub_demand > 0.0 {
                    let p_demand = prov_demand.get(&p).copied().unwrap_or(0.0);
                    (p_demand / total_hub_demand) * hub.flow_capacity * decay
                } else {
                    hub.flow_capacity * decay
                };
                *prov_available.entry(p).or_insert(0.0) += contrib;
            }
        }

        // 7. Assemble final ProvinceSupply map
        self.province_supply.clear();
        for (&prov, &avail) in &prov_available {
            let demand = prov_demand.get(&prov).copied().unwrap_or(0.0);
            let is_enc = encircled.contains(&prov);
            let ratio = if demand > 0.0 {
                (avail / demand).clamp(0.0, 1.0)
            } else if is_enc && avail <= 0.0 {
                0.0
            } else if avail > 0.0 {
                1.0
            } else {
                0.0
            };
            self.province_supply.insert(
                prov,
                ProvinceSupply {
                    province: prov,
                    supply_available: avail,
                    supply_demand: demand,
                    supply_ratio: ratio,
                    is_encircled: is_enc,
                },
            );
        }
    }
}

fn compute_local_province_supply(
    prov: u32,
    state: Option<&State>,
    vps: &HashMap<u32, u32>,
    is_encircled: bool,
) -> f32 {
    let vp = vps.get(&prov).copied().unwrap_or(0) as f32;
    if is_encircled {
        // Encircled pockets have no external supply flow; only major VP cities yield tiny foraging
        return if vp >= 10.0 {
            (VP_TO_SUPPLY_BASE + vp * VP_TO_SUPPLY_BONUS_CONVERSION) * SUPPLY_BASE_MULT
        } else {
            0.0
        };
    }
    let Some(st) = state else {
        return 0.0;
    };
    let infra = st.buildings.get("infrastructure").copied().unwrap_or(0).max(0) as f32;
    let n_provs = st.provinces.len().max(1) as f32;
    let infra_local = (infra * INFRA_TO_SUPPLY) / n_provs.sqrt();
    let vp_local = if vp > 0.0 {
        VP_TO_SUPPLY_BASE + vp * VP_TO_SUPPLY_BONUS_CONVERSION
    } else {
        0.0
    };
    let pop_local =
        (st.manpower.max(0) as f32 / 1_000_000.0) * AVAILABLE_MANPOWER_STATE_SUPPLY / n_provs.sqrt();
    (SUPPLY_BASE_MULT + infra_local + vp_local + pop_local).max(0.0)
}

impl SupplyNetwork {
    /// Advance supply & fuel simulation by one game day:
    /// * Updates national [`FuelState`] (oil + synthetic refineries vs armored/motorized burn)
    ///   and syncs `country.state.fuel_ratio`.
    /// * Drains or recovers each division's `grace_hours` (`72.0` h default) based on
    ///   `supply_ratio < 0.8`.
    /// * Applies out-of-supply attrition (equipment & strength losses), organization cap
    ///   (`NMilitary::SUPPLY_ORG_MAX_CAP = 0.35`), and combat penalties once grace is exhausted.
    pub fn step_supply_day(
        &mut self,
        world: &mut World,
        divisions: &mut [Division],
        country_oil: &HashMap<String, f32>,
    ) -> Vec<DivisionSupplyStatus> {
        // 1. Precompute per-division fuel burn & aggregate per country
        let mut div_burns: Vec<f32> = Vec::with_capacity(divisions.len());
        let mut country_burn: HashMap<String, f32> = HashMap::new();
        for div in divisions.iter() {
            let burn = division_fuel_burn_day(div, world);
            div_burns.push(burn);
            if burn > 0.0 {
                *country_burn.entry(div.owner.clone()).or_insert(0.0) += burn;
            }
        }

        // 2. Collect all countries to update fuel for
        let mut tags: HashSet<String> = self.fuel.keys().cloned().collect();
        for tag in world.countries.keys() {
            tags.insert(tag.clone());
        }
        for tag in country_oil.keys() {
            tags.insert(tag.clone());
        }
        for div in divisions.iter() {
            tags.insert(div.owner.clone());
        }

        // 3. Update FuelState and sync CountryState::fuel_ratio
        for tag in tags {
            let silos = count_owner_building(world, &tag, "fuel_silo");
            let refineries = count_owner_building(world, &tag, "synthetic_refinery");
            let capacity = BASE_FUEL_CAPACITY + (silos as f32) * FUEL_SILO_CAPACITY;
            let oil = country_oil.get(&tag).copied().unwrap_or(0.0).max(0.0);
            let daily_gain = (BASE_FUEL_GAIN
                + oil * BASE_FUEL_GAIN_PER_OIL
                + (refineries as f32) * SYNTHETIC_REFINERY_FUEL_GAIN_PER_HOUR)
                * 24.0;
            let daily_burn = country_burn.get(&tag).copied().unwrap_or(0.0).max(0.0);

            let start_ratio = world
                .countries
                .get(&tag)
                .and_then(|c| c.state.as_ref())
                .and_then(|s| s.fuel_ratio)
                .unwrap_or(STARTING_FUEL_RATIO as f64)
                .clamp(0.0, 1.0) as f32;

            let fuel_state = self.fuel.entry(tag.clone()).or_insert(FuelState {
                stockpile: capacity * start_ratio,
                capacity,
                daily_gain: 0.0,
                daily_burn: 0.0,
                days_left: None,
            });
            fuel_state.capacity = capacity;
            fuel_state.daily_gain = daily_gain;
            fuel_state.daily_burn = daily_burn;
            fuel_state.stockpile = (fuel_state.stockpile + daily_gain - daily_burn).clamp(0.0, capacity);
            fuel_state.days_left = if daily_burn > daily_gain {
                let net_drain = daily_burn - daily_gain;
                Some((fuel_state.stockpile / net_drain).floor().max(0.0) as u32)
            } else {
                None
            };

            let fuel_ratio = if capacity > 0.0 {
                (fuel_state.stockpile / capacity).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if let Some(country) = world.countries.get_mut(&tag) {
                if let Some(cs) = country.state.as_mut() {
                    cs.fuel_ratio = Some(fuel_ratio as f64);
                }
            }
        }

        // 4. Per-division supply grace, attrition, org cap, combat penalty & fuel delivery
        let mut statuses = Vec::with_capacity(divisions.len());
        for (idx, div) in divisions.iter_mut().enumerate() {
            let (supply_ratio, is_encircled) = self
                .province_supply
                .get(&div.province)
                .map(|ps| (ps.supply_ratio.clamp(0.0, 1.0), ps.is_encircled))
                .unwrap_or((1.0, false));

            let grace = self.grace_hours.entry(div.id).or_insert(SUPPLY_GRACE_HOURS);
            if supply_ratio < SUPPLY_GRACE_DRAIN_THRESHOLD {
                let deficit = ((SUPPLY_GRACE_DRAIN_THRESHOLD - supply_ratio)
                    / SUPPLY_GRACE_DRAIN_THRESHOLD)
                    .clamp(0.0, 1.0);
                *grace = (*grace - 24.0 * deficit).max(0.0);
            } else {
                *grace = (*grace + 24.0 * supply_ratio).min(SUPPLY_GRACE_HOURS);
            }
            let grace_now = *grace;

            let (attrition_rate, org_cap, combat_penalty) =
                if grace_now <= 0.0 && supply_ratio < SUPPLY_GRACE_DRAIN_THRESHOLD {
                    let lack = (1.0 - supply_ratio).clamp(0.0, 1.0);
                    let attrition = OUT_OF_SUPPLY_ATTRITION * lack;
                    div.equipment_fill = (div.equipment_fill - attrition * 0.10).max(0.05);
                    div.strength = (div.strength - attrition * 0.05).max(0.05);

                    let supply_frac = (supply_ratio / SUPPLY_GRACE_DRAIN_THRESHOLD).clamp(0.0, 1.0);
                    let org_cap_ratio =
                        SUPPLY_ORG_MAX_CAP + (1.0 - SUPPLY_ORG_MAX_CAP) * supply_frac;
                    let cap = div.max_org * org_cap_ratio;
                    div.org = div.org.min(cap);

                    let enc_pen = if is_encircled { ENCIRCLED_PENALTY } else { 0.0 };
                    let penalty = LOW_SUPPLY_COMBAT_PENALTY * lack + enc_pen;
                    (attrition, cap, penalty)
                } else {
                    let enc_pen = if is_encircled { ENCIRCLED_PENALTY } else { 0.0 };
                    (0.0, div.max_org, enc_pen)
                };

            let div_burn = div_burns[idx];
            let fuel_ratio = if div_burn <= 0.0 {
                1.0
            } else if let Some(fs) = self.fuel.get(&div.owner) {
                let base_fuel = if fs.stockpile > 0.0 {
                    1.0
                } else if fs.daily_burn > 0.0 {
                    (fs.daily_gain / fs.daily_burn).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if grace_now <= 0.0 && supply_ratio < SUPPLY_GRACE_DRAIN_THRESHOLD {
                    (base_fuel * supply_ratio).clamp(0.0, 1.0)
                } else {
                    base_fuel
                }
            } else {
                0.0
            };

            statuses.push(DivisionSupplyStatus {
                div_id: div.id,
                supply_ratio,
                grace_hours: grace_now,
                attrition_rate,
                org_cap,
                combat_penalty,
                fuel_ratio,
            });
        }

        statuses
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, State};
    use cw_map::ProvinceType;
    use std::collections::BTreeMap;

    fn make_div(id: u32, owner: &str, province: u32, template: &str, speed_kmh: f32) -> Division {
        Division {
            id,
            owner: owner.to_string(),
            name: format!("Div {id}"),
            template: template.to_string(),
            province,
            org: 60.0,
            max_org: 60.0,
            strength: 1.0,
            manpower: 10_000,
            max_manpower: 10_000,
            equipment_fill: 1.0,
            speed_kmh,
            experience: 0.0,
            path: Vec::new(),
            move_progress_hours: 0.0,
            move_required_hours: 0.0,
            in_combat: None,
            retreating: false,
        }
    }

    fn make_world_two_countries(civ: i64, mil: i64, dock: i64) -> World {
        let mut world = World::default();
        let mut buildings = BTreeMap::new();
        buildings.insert("industrial_complex".to_string(), civ);
        buildings.insert("arms_factory".to_string(), mil);
        buildings.insert("dockyard".to_string(), dock);
        buildings.insert("infrastructure".to_string(), 3);
        world.states.insert(
            1,
            State {
                id: 1,
                name: "STATE_1".to_string(),
                manpower: 1_000_000,
                category: "city".to_string(),
                owner: Some("GER".to_string()),
                cores: vec!["GER".to_string()],
                provinces: vec![1, 2, 3, 4, 5],
                buildings,
            },
        );
        world.countries.insert(
            "GER".to_string(),
            Country {
                tag: "GER".to_string(),
                name: "Germany".to_string(),
                capital: Some(1),
                state: Some(CountryState {
                    tag: "GER".to_string(),
                    fuel_ratio: Some(0.5),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        world.countries.insert(
            "SOV".to_string(),
            Country {
                tag: "SOV".to_string(),
                name: "Soviet Union".to_string(),
                capital: None,
                state: Some(CountryState {
                    tag: "SOV".to_string(),
                    fuel_ratio: Some(0.25),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        world
    }

    fn linear_adj(provs: &[u32]) -> Adjacency {
        let mut adj = Adjacency::new();
        for &p in provs {
            adj.set_province_kind(p, ProvinceType::Land);
        }
        for pair in provs.windows(2) {
            adj.add_edge(pair[0], pair[1], EdgeKind::Land);
        }
        adj
    }

    #[test]
    fn railway_bottleneck_level_1_vs_level_5() {
        let world = make_world_two_countries(20, 30, 5);
        // Capital at 1: 5.0 + 20*0.3 + 30*0.6 + 5*0.4 = 5 + 6 + 18 + 2 = 31.0
        let mut adj = Adjacency::new();
        for p in 1..=7 {
            adj.set_province_kind(p, ProvinceType::Land);
        }
        adj.add_edge(1, 2, EdgeKind::Land);
        adj.add_edge(2, 3, EdgeKind::Land);
        adj.add_edge(1, 4, EdgeKind::Land);
        adj.add_edge(4, 5, EdgeKind::Land);
        adj.add_edge(1, 6, EdgeKind::Land);
        adj.add_edge(6, 7, EdgeKind::Land);

        let mut net = SupplyNetwork::default();
        net.hubs.insert(
            1,
            SupplyHub {
                province: 1,
                is_capital: true,
                is_naval_base: false,
                motorization: MotorizationLevel::Horse,
                connected_level: 0,
                flow_capacity: 0.0,
            },
        );
        for hub_p in [3, 5, 7] {
            net.hubs.insert(
                hub_p,
                SupplyHub {
                    province: hub_p,
                    is_capital: false,
                    is_naval_base: false,
                    motorization: MotorizationLevel::Horse,
                    connected_level: 0,
                    flow_capacity: 0.0,
                },
            );
        }
        // Hub 3: L1 chain (1-2-3)
        net.railways.push(RailwayEdge { level: 1, provinces: vec![1, 2, 3] });
        // Hub 5: L5 chain (1-4-5)
        net.railways.push(RailwayEdge { level: 5, provinces: vec![1, 4, 5] });
        // Hub 7: L5 (1-6) then L2 bottleneck (6-7) -> bottleneck must be 2!
        net.railways.push(RailwayEdge { level: 5, provinces: vec![1, 6] });
        net.railways.push(RailwayEdge { level: 2, provinces: vec![6, 7] });

        let ctrls: HashMap<u32, String> = (1..=7).map(|p| (p, "GER".to_string())).collect();
        net.recompute_supply(&world, &adj, &ctrls, &[]);

        assert!((net.hubs[&1].flow_capacity - 31.0).abs() < 1e-4);
        assert_eq!(net.hubs[&3].connected_level, 1);
        assert!((net.hubs[&3].flow_capacity - 15.0).abs() < 1e-4);
        assert_eq!(net.hubs[&5].connected_level, 5);
        assert!((net.hubs[&5].flow_capacity - 35.0).abs() < 1e-4);
        assert_eq!(net.hubs[&7].connected_level, 2);
        assert!((net.hubs[&7].flow_capacity - 20.0).abs() < 1e-4);
    }

    #[test]
    fn enemy_cutting_railway_drops_hub_capacity() {
        let world = make_world_two_countries(10, 10, 0);
        let adj = linear_adj(&[1, 2, 3]);
        let mut net = SupplyNetwork::default();
        net.hubs.insert(
            1,
            SupplyHub {
                province: 1,
                is_capital: true,
                is_naval_base: false,
                motorization: MotorizationLevel::Horse,
                connected_level: 0,
                flow_capacity: 0.0,
            },
        );
        net.hubs.insert(
            3,
            SupplyHub {
                province: 3,
                is_capital: false,
                is_naval_base: false,
                motorization: MotorizationLevel::Horse,
                connected_level: 0,
                flow_capacity: 0.0,
            },
        );
        net.railways.push(RailwayEdge { level: 4, provinces: vec![1, 2, 3] });

        let mut ctrls: HashMap<u32, String> = (1..=3).map(|p| (p, "GER".to_string())).collect();
        let divs = vec![make_div(1, "GER", 3, "Infantry", 4.0)];
        net.recompute_supply(&world, &adj, &ctrls, &divs);
        assert_eq!(net.hubs[&3].connected_level, 4);
        assert!((net.hubs[&3].flow_capacity - 30.0).abs() < 1e-4);
        assert!((net.province_supply_ratio(3) - 1.0).abs() < 1e-4);

        // Enemy captures intermediate railway province 2 -> hub 3 loses railway link & is encircled!
        ctrls.insert(2, "SOV".to_string());
        net.recompute_supply(&world, &adj, &ctrls, &divs);
        assert_eq!(net.hubs[&3].connected_level, 0);
        assert_eq!(net.hubs[&3].flow_capacity, 0.0);
        assert!(net.is_province_encircled(3));
        assert!(net.province_supply_ratio(3) < 0.1);
    }

    #[test]
    fn motorization_extends_hub_reach() {
        let world = make_world_two_countries(10, 10, 0);
        let adj = linear_adj(&[1, 2, 3, 4, 5]);
        let mut net = SupplyNetwork::default();
        net.hubs.insert(
            1,
            SupplyHub {
                province: 1,
                is_capital: true,
                is_naval_base: false,
                motorization: MotorizationLevel::Horse,
                connected_level: 0,
                flow_capacity: 0.0,
            },
        );
        let ctrls: HashMap<u32, String> = (1..=5).map(|p| (p, "GER".to_string())).collect();

        // Horse (1 hop): province 3 (2 hops away) only gets tiny local supply
        net.recompute_supply(&world, &adj, &ctrls, &[]);
        let avail_p3_horse = net.province_supply[&3].supply_available;
        let avail_p4_horse = net.province_supply[&4].supply_available;

        // Truck (2 hops): province 3 now receives hub supply, province 4 still out of range
        net.set_hub_motorization(1, MotorizationLevel::Truck);
        net.recompute_supply(&world, &adj, &ctrls, &[]);
        let avail_p3_truck = net.province_supply[&3].supply_available;
        let avail_p4_truck = net.province_supply[&4].supply_available;
        assert!(avail_p3_truck > avail_p3_horse + 5.0);
        assert!((avail_p4_truck - avail_p4_horse).abs() < 1e-4);

        // DoubleTruck (3 hops): province 4 now receives hub supply too
        net.set_hub_motorization(1, MotorizationLevel::DoubleTruck);
        net.recompute_supply(&world, &adj, &ctrls, &[]);
        let avail_p4_double = net.province_supply[&4].supply_available;
        assert!(avail_p4_double > avail_p4_truck + 4.0);
    }

    #[test]
    fn encircled_division_exhausts_grace_and_suffers_penalties() {
        let mut world = make_world_two_countries(10, 10, 0);
        let adj = linear_adj(&[1, 2, 3, 4, 5]);
        let mut net = SupplyNetwork::default();
        net.hubs.insert(
            1,
            SupplyHub {
                province: 1,
                is_capital: true,
                is_naval_base: false,
                motorization: MotorizationLevel::DoubleTruck,
                connected_level: 0,
                flow_capacity: 0.0,
            },
        );
        // GER holds capital (1..=3) and pocket (5), while SOV cuts province 4
        let mut ctrls: HashMap<u32, String> = HashMap::from([
            (1, "GER".to_string()),
            (2, "GER".to_string()),
            (3, "GER".to_string()),
            (4, "SOV".to_string()),
            (5, "GER".to_string()),
        ]);
        let mut divs = vec![make_div(42, "GER", 5, "Infantry", 4.0)];
        let oil = HashMap::new();

        net.recompute_supply(&world, &adj, &ctrls, &divs);
        assert!(net.is_province_encircled(5));
        assert!(!net.is_province_encircled(1));
        assert_eq!(net.province_supply_ratio(5), 0.0);

        // Day 1: 72h -> 48h grace; no attrition yet, encircled combat penalty active
        let s1 = net.step_supply_day(&mut world, &mut divs, &oil);
        assert!((s1[0].grace_hours - 48.0).abs() < 1e-4);
        assert_eq!(s1[0].attrition_rate, 0.0);
        assert!((s1[0].combat_penalty - ENCIRCLED_PENALTY).abs() < 1e-4);
        assert!((divs[0].strength - 1.0).abs() < 1e-4);

        // Day 2: 48h -> 24h grace
        let s2 = net.step_supply_day(&mut world, &mut divs, &oil);
        assert!((s2[0].grace_hours - 24.0).abs() < 1e-4);
        assert_eq!(s2[0].attrition_rate, 0.0);

        // Day 3: 24h -> 0h grace exhausted -> attrition, org cap, equipment/strength loss, full combat penalty!
        let s3 = net.step_supply_day(&mut world, &mut divs, &oil);
        assert_eq!(s3[0].grace_hours, 0.0);
        assert!((s3[0].attrition_rate - OUT_OF_SUPPLY_ATTRITION).abs() < 1e-4);
        assert!(s3[0].org_cap < divs[0].max_org * 0.40);
        assert!(divs[0].org <= s3[0].org_cap + 1e-4);
        assert!(divs[0].equipment_fill < 1.0);
        assert!(divs[0].strength < 1.0);
        assert!(s3[0].combat_penalty < LOW_SUPPLY_COMBAT_PENALTY + ENCIRCLED_PENALTY + 1e-3);

        // Breakout: GER retakes province 4 & connects a hub at 5 -> no longer encircled, grace recovers!
        ctrls.insert(4, "GER".to_string());
        net.hubs.insert(
            5,
            SupplyHub {
                province: 5,
                is_capital: false,
                is_naval_base: false,
                motorization: MotorizationLevel::Horse,
                connected_level: 0,
                flow_capacity: 0.0,
            },
        );
        net.railways.push(RailwayEdge { level: 2, provinces: vec![1, 2, 3, 4, 5] });
        net.recompute_supply(&world, &adj, &ctrls, &divs);
        assert!(!net.is_province_encircled(5));
        assert!((net.province_supply_ratio(5) - 1.0).abs() < 1e-4);

        let s4 = net.step_supply_day(&mut world, &mut divs, &oil);
        assert!(s4[0].grace_hours > 0.0);
        assert_eq!(s4[0].attrition_rate, 0.0);
        assert_eq!(s4[0].combat_penalty, 0.0);
    }

    #[test]
    fn fuel_gain_vs_burn_and_country_state_sync() {
        let mut world = make_world_two_countries(10, 10, 0);
        // Add 2 synthetic refineries and 1 fuel silo to GER
        if let Some(st) = world.states.get_mut(&1) {
            st.buildings.insert("synthetic_refinery".to_string(), 2);
            st.buildings.insert("fuel_silo".to_string(), 1);
        }

        let mut net = SupplyNetwork::from_world(&world);
        // Expected GER capacity = 50_000 + 100_000 = 150_000; starting ratio 0.5 -> 75_000
        assert!((net.fuel["GER"].capacity - 150_000.0).abs() < 1e-2);
        assert!((net.fuel["GER"].stockpile - 75_000.0).abs() < 1e-2);

        // Phase 1: excess oil (10 oil) + 2 refineries, zero motorized divisions -> stockpile grows
        let mut divs: Vec<Division> = Vec::new();
        let mut oil = HashMap::from([("GER".to_string(), 10.0), ("SOV".to_string(), 0.0)]);
        net.step_supply_day(&mut world, &mut divs, &oil);
        // gain = (2 base + 10*2 oil + 2*2 ref) * 24 = 26 * 24 = 624.0/day
        assert!((net.fuel["GER"].daily_gain - 624.0).abs() < 1e-2);
        assert_eq!(net.fuel["GER"].daily_burn, 0.0);
        assert_eq!(net.fuel["GER"].days_left, None);
        assert!(net.fuel["GER"].stockpile > 75_000.0);
        let synced_ratio = world.countries["GER"].state.as_ref().unwrap().fuel_ratio.unwrap();
        assert!((synced_ratio - (net.fuel["GER"].stockpile / 150_000.0) as f64).abs() < 1e-5);

        // Phase 2: SOV has 0 oil, low stockpile (100 fuel), and 4 armored divisions -> drains to 0!
        net.fuel.get_mut("SOV").unwrap().stockpile = 100.0;
        oil.insert("SOV".to_string(), 0.0);
        let mut sov_divs = vec![
            make_div(10, "SOV", 1, "Panzer Division", 10.0),
            make_div(11, "SOV", 1, "Panzer Division", 10.0),
            make_div(12, "SOV", 1, "Panzer Division", 10.0),
            make_div(13, "SOV", 1, "Panzer Division", 10.0),
        ];
        // 4 synthetic armored divs burn 4 * 180 = 720/day vs 48/day base gain -> net -672/day!
        let statuses = net.step_supply_day(&mut world, &mut sov_divs, &oil);
        assert!(net.fuel["SOV"].daily_burn > net.fuel["SOV"].daily_gain);
        assert_eq!(net.fuel["SOV"].stockpile, 0.0);
        assert_eq!(net.fuel["SOV"].days_left, Some(0));
        assert!(statuses[0].fuel_ratio < 0.2);
        let sov_synced = world.countries["SOV"].state.as_ref().unwrap().fuel_ratio.unwrap();
        assert_eq!(sov_synced, 0.0);
    }

    #[test]
    fn railway_naval_and_capital_capacities_exact() {
        assert_eq!(railway_flow_capacity(0), 0.0);
        for (lvl, want) in [(1u8, 15.0f32), (2, 20.0), (3, 25.0), (4, 30.0), (5, 35.0)] {
            assert!((railway_flow_capacity(lvl) - want).abs() < 1e-5, "L{lvl}");
        }
        // Above MAX_RAILWAY_LEVEL the level is clamped.
        assert!((railway_flow_capacity(9) - 35.0).abs() < 1e-5);

        assert_eq!(naval_base_flow_capacity(0), 0.0);
        assert!((naval_base_flow_capacity(1) - 8.0).abs() < 1e-5);
        assert!((naval_base_flow_capacity(5) - 20.0).abs() < 1e-5);

        // 00_defines.lua:4283-4287: 5 + civ*0.3 + mil*0.6 + dock*0.4
        assert!((capital_supply_capacity(0, 0, 0) - 5.0).abs() < 1e-5);
        assert!((capital_supply_capacity(20, 30, 5) - 31.0).abs() < 1e-5);
        // Negative counts clamp to zero.
        assert!((capital_supply_capacity(-10, -2, -1) - 5.0).abs() < 1e-5);
    }

    #[test]
    fn logistics_distance_falloff_matches_shipped_curve() {
        // At the midpoint the sigmoid is exactly 0.5 -> 1 - 0.9*0.5 = 0.55.
        assert!((logistics_distance_falloff(SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIDPOINT) - 0.55)
            .abs()
            < 1e-6);
        // Monotone decreasing and clamped at the documented minimum.
        let mut prev = logistics_distance_falloff(0.0);
        assert!(prev > 0.9);
        for hop in 1..20 {
            let v = logistics_distance_falloff(hop as f32);
            assert!(v <= prev + 1e-6, "must not increase at {hop}");
            assert!(v >= SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE - 1e-6);
            prev = v;
        }
        assert_eq!(
            logistics_distance_falloff(50.0),
            SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE
        );
    }

    #[test]
    fn real_hoi4_supply_defines_match_constants() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let path = Path::new(&game_dir).join("common/defines/00_defines.lua");
        let Ok(src) = std::fs::read_to_string(&path) else {
            return;
        };
        let get = |name: &str| -> f64 {
            for line in src.lines() {
                let code = line.split("--").next().unwrap_or("").trim();
                if let Some((k, v)) = code.split_once('=') {
                    if k.trim() == name {
                        return v.trim().trim_end_matches(',').trim().parse().unwrap();
                    }
                }
            }
            panic!("define {name} not found");
        };
        let chk = |name: &str, v: f64| {
            let want = get(name);
            assert!((v - want).abs() < 1e-5, "{name}: {v} != {want}");
        };
        chk("MAX_RAILWAY_LEVEL", MAX_RAILWAY_LEVEL as f64);
        chk("CAPITAL_SUPPLY_BASE", CAPITAL_SUPPLY_BASE as f64);
        chk("CAPITAL_SUPPLY_CIVILIAN_FACTORIES", CAPITAL_SUPPLY_CIVILIAN_FACTORIES as f64);
        chk("CAPITAL_SUPPLY_MILITARY_FACTORIES", CAPITAL_SUPPLY_MILITARY_FACTORIES as f64);
        chk("CAPITAL_SUPPLY_DOCKYARDS", CAPITAL_SUPPLY_DOCKYARDS as f64);
        chk("NODE_INITIAL_SUPPLY_FLOW", NODE_INITIAL_SUPPLY_FLOW as f64);
        chk("NODE_FLOW_BONUS_PER_RAIL_LEVEL", NODE_FLOW_BONUS_PER_RAIL_LEVEL as f64);
        chk("RAILWAY_BASE_FLOW", RAILWAY_BASE_FLOW as f64);
        chk("RAILWAY_FLOW_PER_LEVEL", RAILWAY_FLOW_PER_LEVEL as f64);
        chk("RAILWAY_MIN_FLOW", RAILWAY_MIN_FLOW as f64);
        chk("NAVAL_BASE_FLOW", NAVAL_BASE_FLOW as f64);
        chk("NAVAL_FLOW_PER_LEVEL", NAVAL_FLOW_PER_LEVEL as f64);
        chk("INFRA_TO_SUPPLY", INFRA_TO_SUPPLY as f64);
        chk("VP_TO_SUPPLY_BASE", VP_TO_SUPPLY_BASE as f64);
        chk("VP_TO_SUPPLY_BONUS_CONVERSION", VP_TO_SUPPLY_BONUS_CONVERSION as f64);
        chk("SUPPLY_BASE_MULT", SUPPLY_BASE_MULT as f64);
        chk("AVAILABLE_MANPOWER_STATE_SUPPLY", AVAILABLE_MANPOWER_STATE_SUPPLY as f64);
        chk("SUPPLY_HUB_FULL_MOTORIZATION_BONUS", SUPPLY_HUB_FULL_MOTORIZATION_BONUS as f64);
        chk(
            "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST",
            SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST as f64,
        );
        chk(
            "SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY",
            SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY as f64,
        );
        chk("TRUCK_ATTRITION", TRUCK_ATTRITION as f64);
        chk("TRUCK_ATTRITION_FACTOR", TRUCK_ATTRITION_FACTOR as f64);
        chk("SUPPLY_GRACE", SUPPLY_GRACE_HOURS as f64);
        chk("SUPPLY_ORG_MAX_CAP", SUPPLY_ORG_MAX_CAP as f64);
        chk("OUT_OF_SUPPLY_ATTRITION", OUT_OF_SUPPLY_ATTRITION as f64);
        chk("ENCIRCLED_PENALTY", ENCIRCLED_PENALTY as f64);
        chk("COMBAT_SUPPLY_LACK_DEFENDER_ATTACK", LOW_SUPPLY_COMBAT_PENALTY as f64);
        chk("STARTING_FUEL_RATIO", STARTING_FUEL_RATIO as f64);
        chk("BASE_FUEL_GAIN_PER_OIL", BASE_FUEL_GAIN_PER_OIL as f64);
        chk("BASE_FUEL_GAIN", BASE_FUEL_GAIN as f64);
        chk("BASE_FUEL_CAPACITY", BASE_FUEL_CAPACITY as f64);
        chk("CAPITAL_STARTING_PENALTY_PER_PROVINCE", CAPITAL_STARTING_PENALTY_PER_PROVINCE as f64);
        chk("CAPITAL_ADDED_PENALTY_PER_PROVINCE", CAPITAL_ADDED_PENALTY_PER_PROVINCE as f64);
        chk("NODE_STARTING_PENALTY_PER_PROVINCE", NODE_STARTING_PENALTY_PER_PROVINCE as f64);
        chk("NODE_ADDED_PENALTY_PER_PROVINCE", NODE_ADDED_PENALTY_PER_PROVINCE as f64);
        chk(
            "NAVAL_BASE_STARTING_PENALTY_PER_PROVINCE",
            NAVAL_BASE_STARTING_PENALTY_PER_PROVINCE as f64,
        );
        chk(
            "NAVAL_BASE_ADDED_PENALTY_PER_PROVINCE",
            NAVAL_BASE_ADDED_PENALTY_PER_PROVINCE as f64,
        );
        chk(
            "SUPPLY_FLOW_DROP_REDUCTION_AT_MAX_INFRA",
            SUPPLY_FLOW_DROP_REDUCTION_AT_MAX_INFRA as f64,
        );
        chk("SUPPLY_FLOW_PENALTY_CROSSING_RIVERS", SUPPLY_FLOW_PENALTY_CROSSING_RIVERS as f64);
        chk("SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_K", SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_K as f64);
        chk(
            "SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIDPOINT",
            SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIDPOINT as f64,
        );
        chk(
            "SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_SCALAR",
            SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_SCALAR as f64,
        );
        chk(
            "SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE",
            SUPPLY_FLOW_DIST_LOGISTICS_FALLOFF_MIN_PENALTY_SCALE as f64,
        );
    }

    #[test]
    fn real_1936_germany_supply_hubs_and_railways() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            eprintln!("skipping real_1936_germany_supply_hubs_and_railways: HOI4_DIR not set");
            return;
        };
        let game_path = Path::new(&game_dir);
        let mut world = World::load_for_gui(game_path).expect("World::load_for_gui failed");
        let map_data =
            cw_map::MapData::load(&game_path.join("map"), true).expect("MapData::load failed");
        let graph = map_data.graph.as_ref().expect("province graph must be loaded");
        let adj = Adjacency::from_graph(graph, &map_data.defs, &map_data.adjacencies);

        let mut net = SupplyNetwork::from_world(&world);
        assert!(
            net.hubs.len() >= 727,
            "expected >= 727 global hubs, got {}",
            net.hubs.len()
        );
        // Derive the expected chain count from the shipped map data
        // instead of pinning a number that drifts with game patches.
        let parsed_railways = load_railways(&game_path.join("map/railways.txt"))
            .expect("map/railways.txt must parse");
        assert_eq!(
            net.railways.len(),
            parsed_railways.len(),
            "network must load every railway chain in map/railways.txt",
        );
        assert!(
            net.railways.len() >= 800,
            "sanity: expected a large railway network, got {}",
            net.railways.len(),
        );

        // Build 1936 province controller map from state owners + spawn 1936 divisions
        let unit_mgr = crate::units::UnitManager::spawn_from_world(&world);
        let mut divs = unit_mgr.divisions.clone();
        net.recompute_supply(&world, &adj, &unit_mgr.province_controllers, &divs);

        // Berlin (6521) is GER's capital hub with substantial factory-backed capacity
        let berlin = net.hubs.get(&6521).expect("Berlin (6521) must be a supply hub");
        assert!(berlin.is_capital, "Berlin (6521) must be marked capital");
        let berlin_cap = berlin.flow_capacity;
        assert!(
            berlin_cap > 30.0,
            "expected Berlin capital supply > 30.0, got {berlin_cap}",
        );

        // Count GER-controlled hubs and connected railway hubs
        let ger_hubs_total = net
            .hubs
            .values()
            .filter(|h| {
                unit_mgr
                    .province_controllers
                    .get(&h.province)
                    .map(String::as_str)
                    == Some("GER")
            })
            .count();
        let ger_connected = net
            .hubs
            .values()
            .filter(|h| {
                unit_mgr
                    .province_controllers
                    .get(&h.province)
                    .map(String::as_str)
                    == Some("GER")
                    && h.flow_capacity > 0.0
            })
            .count();
        let ger_rail_connected = net
            .hubs
            .values()
            .filter(|h| {
                unit_mgr
                    .province_controllers
                    .get(&h.province)
                    .map(String::as_str)
                    == Some("GER")
                    && h.connected_level >= 1
            })
            .count();
        assert!(
            ger_hubs_total >= 20,
            "expected >= 20 GER hubs in 1936, got {ger_hubs_total}",
        );
        assert!(
            ger_connected >= 15,
            "expected >= 15 GER supplied hubs in 1936, got {ger_connected} / {ger_hubs_total}",
        );
        assert!(
            ger_rail_connected >= 12,
            "expected >= 12 GER railway-connected hubs in 1936, got {ger_rail_connected}"
        );
        // Magdeburg (3522) is connected to Berlin by a L3 railway chain
        assert!(
            net.hubs.get(&3522).is_some_and(|h| h.connected_level >= 3),
            "Magdeburg (3522) should be connected at rail level >= 3: {:?}",
            net.hubs.get(&3522)
        );
        // Kiel (6389) is a GER naval base and not encircled
        assert!(net.hubs.get(&6389).is_some_and(|h| h.is_naval_base));
        assert!(!net.is_province_encircled(6389));

        // Step one day of supply & fuel
        let oil = HashMap::from([("GER".to_string(), 15.0)]);
        let statuses = net.step_supply_day(&mut world, &mut divs, &oil);
        let ger_divs: Vec<&DivisionSupplyStatus> = statuses
            .iter()
            .zip(divs.iter())
            .filter(|(_, d)| d.owner == "GER")
            .map(|(s, _)| s)
            .collect();
        assert!(!ger_divs.is_empty(), "expected 1936 GER divisions");
        let supplied_ger = ger_divs.iter().filter(|s| s.supply_ratio >= 0.8).count();
        assert!(
            supplied_ger * 2 >= ger_divs.len(),
            "expected majority of 1936 GER divisions supplied: {supplied_ger}/{}",
            ger_divs.len()
        );
        eprintln!(
            "1936 Supply Census: global_hubs={} global_railways={} GER_hubs={} GER_connected={} GER_rail={} Berlin_cap={:.1} GER_divs_supplied={}/{}",
            net.hubs.len(),
            net.railways.len(),
            ger_hubs_total,
            ger_connected,
            ger_rail_connected,
            berlin_cap,
            supplied_ger,
            ger_divs.len(),
        );
    }
}
