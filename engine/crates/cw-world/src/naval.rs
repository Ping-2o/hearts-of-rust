//! Naval warfare, task forces, screening efficiency, convoy raiding/escort,
//! sea pathfinding, and amphibious invasions.
//!
//! Grounded in HOI4's shipped `common/defines/00_defines.lua` (`NNavy`),
//! `common/units/*.txt`, `common/units/equipment/ship_hull_*.txt`, and
//! `history/units/*_1936_naval*.txt`:
//!
//! * `NNavy::SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CAPITALS = 3.0` (`00_defines.lua:1987`)
//! * `NNavy::CAPITAL_RATIO_FOR_FULL_SCREENING_FOR_CARRIERS = 1.0` (`00_defines.lua:1989`)
//! * `NNavy::SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CONVOYS = 0.5` (`00_defines.lua:1988`)
//! * `NNavy::COMBAT_BASE_HIT_CHANCE = 0.1` (`00_defines.lua:1528`)
//! * `NNavy::COMBAT_DAMAGE_RANDOMNESS = 0.5` (`00_defines.lua:1536`)
//! * `NNavy::COMBAT_TORPEDO_CRITICAL_CHANCE = 0.1` (`00_defines.lua:1537`)
//! * `NNavy::COMBAT_TORPEDO_CRITICAL_DAMAGE_MULT = 2.0` (`00_defines.lua:1538`)
//! * `NNavy::COMBAT_DAMAGE_TO_STR_FACTOR = 0.6` (`00_defines.lua:1540`)
//! * `NNavy::COMBAT_DAMAGE_TO_ORG_FACTOR = 1.0` (`00_defines.lua:1541`)
//! * `NNavy::CONVOY_ATTACK_BASE_FACTOR = 0.15` (`00_defines.lua:1597`)
//! * `NNavy::NAVAL_INVASION_PREPARE_DAYS = 60` (`00_defines.lua:1600`; per-division
//!   planning at 168h / 7 days capped at 60 days = 1440h)
//! * `NNavy::DEPTH_CHARGES_HIT_CHANCE_MULT = 1.1` (`00_defines.lua:2018`)
//! * `NNavy::DEPTH_CHARGES_DAMAGE_MULT = 0.7` (`00_defines.lua:2019`)

use std::cmp::Ordering;
use std::collections::{BTreeSet, BinaryHeap, HashMap, HashSet};

use cw_map::{Adjacency, EdgeKind, PathCostConfig, ProvinceType};

use crate::{Oob, OobKind, World};

/// Unique runtime identifier for a naval task force.
pub type TaskForceId = u32;

/// Unique runtime identifier for an individual warship.
pub type ShipId = u32;

/// `NNavy::SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CAPITALS` (`00_defines.lua:1987`).
pub const SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CAPITALS: f32 = 3.0;

/// `NNavy::CAPITAL_RATIO_FOR_FULL_SCREENING_FOR_CARRIERS` (`00_defines.lua:1989`).
pub const CAPITAL_RATIO_FOR_FULL_SCREENING_FOR_CARRIERS: f32 = 1.0;

/// `NNavy::SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CONVOYS` (`00_defines.lua:1988`).
pub const SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CONVOYS: f32 = 0.5;

/// Hours of preparation required per invading division (7 days = 168 hours).
pub const NAVAL_INVASION_PREPARE_HOURS: f32 = 168.0;

/// Maximum naval invasion preparation cap (`NNavy::NAVAL_INVASION_PREPARE_DAYS = 60` -> 1440h).
pub const NAVAL_INVASION_MAX_PREP_HOURS: f32 = 1440.0;

/// Minimum naval supremacy ratio (`0.50` = 50%) needed across sea zones to launch an invasion.
pub const NAVAL_INVASION_SUPREMACY_THRESHOLD: f32 = 0.50;

/// `NNavy::COMBAT_BASE_HIT_CHANCE` (`00_defines.lua:1528`).
pub const COMBAT_BASE_HIT_CHANCE: f32 = 0.10;

/// `NNavy::COMBAT_DAMAGE_TO_STR_FACTOR` (`00_defines.lua:1540`).
pub const COMBAT_DAMAGE_TO_STR_FACTOR: f32 = 0.60;

/// `NNavy::COMBAT_DAMAGE_TO_ORG_FACTOR` (`00_defines.lua:1541`).
pub const COMBAT_DAMAGE_TO_ORG_FACTOR: f32 = 1.00;

/// `NNavy::COMBAT_TORPEDO_CRITICAL_CHANCE` (`00_defines.lua:1537`).
pub const COMBAT_TORPEDO_CRITICAL_CHANCE: f32 = 0.10;

/// `NNavy::COMBAT_TORPEDO_CRITICAL_DAMAGE_MULT` (`00_defines.lua:1538`).
pub const COMBAT_TORPEDO_CRITICAL_DAMAGE_MULT: f32 = 2.0;

/// `NNavy::DEPTH_CHARGES_HIT_CHANCE_MULT` (`00_defines.lua:2018`).
pub const DEPTH_CHARGES_HIT_CHANCE_MULT: f32 = 1.1;

/// `NNavy::DEPTH_CHARGES_DAMAGE_MULT` (`00_defines.lua:2019`).
pub const DEPTH_CHARGES_DAMAGE_MULT: f32 = 0.7;

/// `NNavy::CONVOY_ATTACK_BASE_FACTOR` (`00_defines.lua:1597`).
pub const CONVOY_ATTACK_BASE_FACTOR: f32 = 0.15;

/// `NNavy::AGGRESSION_HEAVY_GUN_EFFICIENCY_ON_LIGHT_SHIPS` (`00_defines.lua:1729`).
pub const HEAVY_GUN_VS_SCREEN_EFFICIENCY: f32 = 0.25;

/// `NNavy::AGGRESSION_TORPEDO_EFFICIENCY_ON_LIGHT_SHIPS` (`00_defines.lua:1730`).
pub const TORPEDO_VS_SCREEN_EFFICIENCY: f32 = 0.10;

/// Ship hull classification matching HOI4's 7 core naval subunit definitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShipClass {
    Submarine,
    Destroyer,
    LightCruiser,
    HeavyCruiser,
    Battlecruiser,
    Battleship,
    Carrier,
}

impl ShipClass {
    /// All 7 ship classes in display order.
    pub const ALL: [ShipClass; 7] = [
        ShipClass::Submarine,
        ShipClass::Destroyer,
        ShipClass::LightCruiser,
        ShipClass::HeavyCruiser,
        ShipClass::Battlecruiser,
        ShipClass::Battleship,
        ShipClass::Carrier,
    ];

    /// Parse a HOI4 OOB `definition = ...` string into a [`ShipClass`].
    pub fn from_definition(def: &str) -> Self {
        match def.trim().to_ascii_lowercase().as_str() {
            "submarine" => ShipClass::Submarine,
            "destroyer" => ShipClass::Destroyer,
            "light_cruiser" => ShipClass::LightCruiser,
            "heavy_cruiser" => ShipClass::HeavyCruiser,
            "battle_cruiser" | "battlecruiser" => ShipClass::Battlecruiser,
            "battleship" | "sh_battleship" | "super_heavy_battleship" => ShipClass::Battleship,
            "carrier" => ShipClass::Carrier,
            _ => ShipClass::Destroyer,
        }
    }

    /// True for screen-line warships (`Destroyer`, `LightCruiser`).
    #[inline]
    pub fn is_screen(self) -> bool {
        matches!(self, ShipClass::Destroyer | ShipClass::LightCruiser)
    }

    /// True for capital-line warships (`HeavyCruiser`, `Battlecruiser`, `Battleship`, `Carrier`).
    #[inline]
    pub fn is_capital(self) -> bool {
        matches!(
            self,
            ShipClass::HeavyCruiser
                | ShipClass::Battlecruiser
                | ShipClass::Battleship
                | ShipClass::Carrier
        )
    }

    /// True for non-carrier capital ships (which screen carriers 1:1).
    #[inline]
    pub fn is_battleline_capital(self) -> bool {
        matches!(
            self,
            ShipClass::HeavyCruiser | ShipClass::Battlecruiser | ShipClass::Battleship
        )
    }

    #[inline]
    pub fn is_carrier(self) -> bool {
        matches!(self, ShipClass::Carrier)
    }

    #[inline]
    pub fn is_submarine(self) -> bool {
        matches!(self, ShipClass::Submarine)
    }

    /// Base `max_organisation` from `common/units/<ship>.txt`.
    pub fn max_org(self) -> f32 {
        match self {
            ShipClass::Submarine => 30.0,
            ShipClass::Destroyer => 35.0,
            ShipClass::LightCruiser | ShipClass::HeavyCruiser | ShipClass::Carrier => 40.0,
            ShipClass::Battlecruiser | ShipClass::Battleship => 50.0,
        }
    }

    /// Sprite suffix matching `GFX_navalcombat_ship_icon_<suffix>` in `interface/navalcombat.gfx`.
    pub fn sprite_suffix(self) -> &'static str {
        match self {
            ShipClass::Submarine => "submarine",
            ShipClass::Destroyer => "destroyer",
            ShipClass::LightCruiser => "light_cruiser",
            ShipClass::HeavyCruiser => "heavy_cruiser",
            ShipClass::Battlecruiser => "battle_cruiser",
            ShipClass::Battleship => "battleship",
            ShipClass::Carrier => "carrier",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ShipClass::Submarine => "Submarine",
            ShipClass::Destroyer => "Destroyer",
            ShipClass::LightCruiser => "Light Cruiser",
            ShipClass::HeavyCruiser => "Heavy Cruiser",
            ShipClass::Battlecruiser => "Battlecruiser",
            ShipClass::Battleship => "Battleship",
            ShipClass::Carrier => "Carrier",
        }
    }
}

/// Active naval mission assigned to a [`TaskForce`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NavalMission {
    #[default]
    Hold,
    Patrol,
    StrikeForce,
    ConvoyRaiding,
    ConvoyEscort,
    NavalInvasionSupport,
}

impl NavalMission {
    pub fn display_name(self) -> &'static str {
        match self {
            NavalMission::Hold => "Hold",
            NavalMission::Patrol => "Patrol",
            NavalMission::StrikeForce => "Strike Force",
            NavalMission::ConvoyRaiding => "Convoy Raiding",
            NavalMission::ConvoyEscort => "Convoy Escort",
            NavalMission::NavalInvasionSupport => "Naval Invasion Support",
        }
    }

    /// Mission weight for regional naval supremacy (`Hold` projects 0 supremacy).
    pub fn supremacy_weight(self) -> f32 {
        match self {
            NavalMission::Hold => 0.0,
            NavalMission::Patrol => 1.0,
            NavalMission::StrikeForce => 1.0,
            NavalMission::NavalInvasionSupport => 1.0,
            NavalMission::ConvoyEscort => 0.75,
            NavalMission::ConvoyRaiding => 0.50,
        }
    }
}

/// One active warship inside a [`TaskForce`] or [`NavalBattle`].
#[derive(Clone, Debug, PartialEq)]
pub struct Ship {
    pub id: ShipId,
    pub name: String,
    pub class: ShipClass,
    pub hp: f32,
    pub max_hp: f32,
    pub org: f32,
    pub heavy_attack: f32,
    pub light_attack: f32,
    pub torpedo: f32,
    pub sub_attack: f32,
    pub armor: f32,
    pub speed: f32,
    pub manpower: u32,
}

impl Ship {
    /// Construct a ship with 1936 baseline stats grounded in `common/units/*.txt`,
    /// `common/units/equipment/ship_hull_*.txt`, and `modules/00_ship_modules.txt`.
    pub fn new(id: ShipId, name: impl Into<String>, class: ShipClass) -> Self {
        let (max_hp, heavy_attack, light_attack, torpedo, sub_attack, armor, speed, manpower) =
            match class {
                ShipClass::Submarine => (10.0, 0.0, 0.0, 18.0, 0.0, 0.0, 14.0, 200),
                ShipClass::Destroyer => (35.0, 0.0, 2.5, 18.0, 12.0, 0.0, 34.0, 300),
                ShipClass::LightCruiser => (110.0, 0.0, 14.0, 12.0, 4.0, 6.0, 30.0, 700),
                ShipClass::HeavyCruiser => (140.0, 14.0, 6.0, 8.0, 0.0, 10.0, 29.0, 900),
                ShipClass::Battlecruiser => (350.0, 28.0, 8.0, 0.0, 0.0, 22.0, 28.0, 3500),
                ShipClass::Battleship => (400.0, 36.0, 10.0, 0.0, 0.0, 32.0, 22.0, 5000),
                ShipClass::Carrier => (250.0, 0.0, 4.0, 24.0, 4.0, 4.0, 26.0, 4500),
            };
        Self {
            id,
            name: name.into(),
            class,
            hp: max_hp,
            max_hp,
            org: class.max_org(),
            heavy_attack,
            light_attack,
            torpedo,
            sub_attack,
            armor,
            speed,
            manpower,
        }
    }

    #[inline]
    pub fn is_alive(&self) -> bool {
        self.hp > 0.0
    }

    #[inline]
    pub fn hp_ratio(&self) -> f32 {
        if self.max_hp <= 0.0 {
            0.0
        } else {
            (self.hp / self.max_hp).clamp(0.0, 1.0)
        }
    }

    #[inline]
    pub fn org_ratio(&self) -> f32 {
        let max_org = self.class.max_org();
        if max_org <= 0.0 {
            0.0
        } else {
            (self.org / max_org).clamp(0.0, 1.0)
        }
    }
}

/// A named naval task force operating on the campaign map.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskForce {
    pub id: TaskForceId,
    pub owner: String,
    pub name: String,
    pub location_prov: u32,
    pub mission: NavalMission,
    pub assigned_regions: Vec<u32>,
    pub ships: Vec<Ship>,
    pub path: Vec<u32>,
}

impl TaskForce {
    pub fn total_manpower(&self) -> u32 {
        self.ships
            .iter()
            .filter(|s| s.is_alive())
            .map(|s| s.manpower)
            .sum()
    }

    pub fn screening_efficiency(&self) -> f32 {
        compute_screening_efficiency(&self.ships)
    }

    pub fn avg_hp_ratio(&self) -> f32 {
        let alive: Vec<&Ship> = self.ships.iter().filter(|s| s.is_alive()).collect();
        if alive.is_empty() {
            return 0.0;
        }
        alive.iter().map(|s| s.hp_ratio()).sum::<f32>() / alive.len() as f32
    }

    pub fn avg_org_ratio(&self) -> f32 {
        let alive: Vec<&Ship> = self.ships.iter().filter(|s| s.is_alive()).collect();
        if alive.is_empty() {
            return 0.0;
        }
        alive.iter().map(|s| s.org_ratio()).sum::<f32>() / alive.len() as f32
    }

    pub fn supremacy_power(&self) -> f32 {
        let weight = self.mission.supremacy_weight();
        if weight <= 0.0 {
            return 0.0;
        }
        self.ships
            .iter()
            .filter(|s| s.is_alive())
            .map(|s| {
                let base = (s.manpower as f32).max(100.0);
                base * (0.25 + 0.75 * s.hp_ratio()) * weight
            })
            .sum()
    }
}

/// An ongoing hourly naval battle in a sea province.
#[derive(Clone, Debug, PartialEq)]
pub struct NavalBattle {
    pub id: u32,
    pub sea_province: u32,
    pub attacker_tag: String,
    pub defender_tag: String,
    pub attacker_ships: Vec<Ship>,
    pub defender_ships: Vec<Ship>,
    pub attacker_screening: f32,
    pub defender_screening: f32,
    pub sunk_attacker: Vec<String>,
    pub sunk_defender: Vec<String>,
    pub hours_elapsed: u32,
}

/// A planned or in-transit amphibious naval invasion.
#[derive(Clone, Debug, PartialEq)]
pub struct NavalInvasionPlan {
    pub id: u32,
    pub owner: String,
    pub origin_port: u32,
    pub target_coastal_prov: u32,
    pub sea_path: Vec<u32>,
    pub div_ids: Vec<u32>,
    pub prep_hours: f32,
    pub required_prep_hours: f32,
    pub launched: bool,
    pub transit_idx: usize,
}

/// Emitted when an amphibious invasion completes its sea transit and lands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvasionLanding {
    pub owner: String,
    pub div_ids: Vec<u32>,
    pub target_prov: u32,
}

/// Emitted when convoy raiders sink enemy merchant convoys in a sea region.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvoyRaidEvent {
    pub raider_tag: String,
    pub victim_tag: String,
    pub region_id: u32,
    pub convoys_sunk: u32,
}

/// Summary returned by [`NavalManager::step_naval_hour`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NavalHourReport {
    pub battles_started: Vec<u32>,
    pub battles_finished: Vec<u32>,
    pub ships_sunk: Vec<(String, String)>,
    pub convoy_raids: Vec<ConvoyRaidEvent>,
    pub convoys_sunk_total: u32,
    pub landings: Vec<InvasionLanding>,
}

/// Capital screening efficiency: `screens / (capitals * 3.0)` clamped to `0.0..=1.0`
/// (`NNavy::SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CAPITALS = 3.0`).
pub fn compute_screening_efficiency(ships: &[Ship]) -> f32 {
    let screens = ships
        .iter()
        .filter(|s| s.is_alive() && s.class.is_screen())
        .count();
    let capitals = ships
        .iter()
        .filter(|s| s.is_alive() && s.class.is_capital())
        .count();
    if capitals == 0 {
        return 1.0;
    }
    (screens as f32 / (capitals as f32 * SCREEN_RATIO_FOR_FULL_SCREENING_FOR_CAPITALS))
        .clamp(0.0, 1.0)
}

/// Carrier screening efficiency: `battleline_capitals / (carriers * 1.0)` clamped to `0.0..=1.0`
/// (`NNavy::CAPITAL_RATIO_FOR_FULL_SCREENING_FOR_CARRIERS = 1.0`).
pub fn compute_carrier_screening(ships: &[Ship]) -> f32 {
    let battleline = ships
        .iter()
        .filter(|s| s.is_alive() && s.class.is_battleline_capital())
        .count();
    let carriers = ships
        .iter()
        .filter(|s| s.is_alive() && s.class.is_carrier())
        .count();
    if carriers == 0 {
        return 1.0;
    }
    (battleline as f32 / (carriers as f32 * CAPITAL_RATIO_FOR_FULL_SCREENING_FOR_CARRIERS))
        .clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug)]
struct SeaNode {
    f_score: f32,
    g_score: f32,
    prov: u32,
}

impl PartialEq for SeaNode {
    fn eq(&self, other: &Self) -> bool {
        self.prov == other.prov
            && self.f_score.to_bits() == other.f_score.to_bits()
            && self.g_score.to_bits() == other.g_score.to_bits()
    }
}

impl Eq for SeaNode {}

impl Ord for SeaNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f_score
            .total_cmp(&self.f_score)
            .then_with(|| self.g_score.total_cmp(&other.g_score))
            .then_with(|| other.prov.cmp(&self.prov))
    }
}

impl PartialOrd for SeaNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A* pathfinder over sea provinces (`ProvinceType::Sea`).
///
/// Intermediate hops strictly traverse `ProvinceType::Sea` provinces (never
/// `Land` or `Lake`). Both `start` and `goal` may be either sea provinces or
/// coastal port/beach land provinces adjacent to sea provinces, while direct
/// `Land -> Land` hops are disallowed.
pub fn find_sea_path(
    adj: &Adjacency,
    centroids: &[(f32, f32)],
    start: u32,
    goal: u32,
) -> Option<Vec<u32>> {
    if start == goal {
        return Some(vec![start]);
    }
    let has_kinds = !adj.province_kinds.is_empty();
    let is_sea = |p: u32| -> bool {
        if has_kinds {
            matches!(adj.province_kinds.get(&p), Some(ProvinceType::Sea))
        } else {
            true
        }
    };

    let heuristic = |p: u32| -> f32 { PathCostConfig::distance_px(centroids, p, goal) };

    let mut open = BinaryHeap::new();
    let mut g_score: HashMap<u32, f32> = HashMap::new();
    let mut came_from: HashMap<u32, u32> = HashMap::new();
    let mut closed: HashSet<u32> = HashSet::new();

    g_score.insert(start, 0.0);
    open.push(SeaNode {
        f_score: heuristic(start),
        g_score: 0.0,
        prov: start,
    });

    while let Some(cur) = open.pop() {
        if cur.prov == goal {
            let mut path = vec![goal];
            let mut p = goal;
            while let Some(&prev) = came_from.get(&p) {
                path.push(prev);
                p = prev;
            }
            path.reverse();
            return Some(path);
        }
        if !closed.insert(cur.prov) {
            continue;
        }
        let cur_is_sea = is_sea(cur.prov);
        for &(next, kind) in adj.neighbors_of(cur.prov) {
            if kind == EdgeKind::Impassable || closed.contains(&next) {
                continue;
            }
            let next_is_sea = is_sea(next);
            // Allow entering any sea province, or reaching a coastal goal FROM a sea province.
            if !next_is_sea && !(next == goal && cur_is_sea) {
                continue;
            }
            let step_cost = PathCostConfig::distance_px(centroids, cur.prov, next).max(1.0);
            let tentative_g = cur.g_score + step_cost;
            let best_g = g_score.get(&next).copied().unwrap_or(f32::INFINITY);
            if tentative_g < best_g {
                came_from.insert(next, cur.prov);
                g_score.insert(next, tentative_g);
                open.push(SeaNode {
                    f_score: tentative_g + heuristic(next),
                    g_score: tentative_g,
                    prov: next,
                });
            }
        }
    }
    None
}

/// Priority rank for choosing one canonical 1936 naval OOB per country
/// (avoids double-spawning MTG + Legacy pairs while handling `ENG_1936_Naval`).
fn naval_oob_priority(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with("_mtg") {
        0
    } else if lower.ends_with("_naval") {
        1
    } else if lower.ends_with("_legacy") {
        2
    } else {
        3
    }
}

/// Resolve a country's canonical 1936 naval OOB from `world.countries` + `world.oobs`.
fn resolve_1936_naval_oob<'a>(world: &'a World, tag: &str) -> Option<&'a Oob> {
    // 1. Check explicit `set_naval_oob` refs from country history (excluding 1939).
    if let Some(country) = world.countries.get(tag) {
        let mut refs: Vec<&Oob> = Vec::new();
        for r in &country.oobs {
            if r.kind != OobKind::Naval {
                continue;
            }
            let r_low = r.name.to_ascii_lowercase();
            if r_low.contains("1939") {
                continue;
            }
            if let Some(oob) = world.oobs.get(&r.name).or_else(|| {
                world
                    .oobs
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&r.name))
                    .map(|(_, v)| v)
            }) {
                if !oob.fleets.is_empty() {
                    refs.push(oob);
                }
            }
        }
        if !refs.is_empty() {
            refs.sort_by(|a, b| {
                naval_oob_priority(&a.name)
                    .cmp(&naval_oob_priority(&b.name))
                    .then_with(|| a.name.cmp(&b.name))
            });
            return refs.into_iter().next();
        }
    }

    // 2. Scan `world.oobs` for `<TAG>_*1936*naval*` (case-insensitive to match `ENG_1936_Naval`).
    let prefix = format!("{}_", tag.to_ascii_lowercase());
    let mut candidates: Vec<&Oob> = world
        .oobs
        .iter()
        .filter(|(name, oob)| {
            if oob.fleets.is_empty() {
                return false;
            }
            let lower = name.to_ascii_lowercase();
            lower.starts_with(&prefix)
                && lower.contains("1936")
                && lower.contains("naval")
                && !lower.contains("1939")
                && !lower.contains("civil_war")
                && !lower.contains("revolt")
                && !lower.contains("uprising")
        })
        .map(|(_, oob)| oob)
        .collect();
    candidates.sort_by(|a, b| {
        naval_oob_priority(&a.name)
            .cmp(&naval_oob_priority(&b.name))
            .then_with(|| a.name.len().cmp(&b.name.len()))
            .then_with(|| a.name.cmp(&b.name))
    });
    candidates.into_iter().next()
}

/// Manages all live naval task forces, active naval battles, and amphibious invasions.
#[derive(Clone, Debug)]
pub struct NavalManager {
    pub task_forces: Vec<TaskForce>,
    pub battles: Vec<NavalBattle>,
    pub invasions: Vec<NavalInvasionPlan>,
    pub next_tf_id: TaskForceId,
    pub next_ship_id: ShipId,
    pub next_battle_id: u32,
    pub next_inv_id: u32,
    pub rng_seed: u64,
}

impl Default for NavalManager {
    fn default() -> Self {
        Self::new(1936_0101)
    }
}

impl NavalManager {
    pub fn new(rng_seed: u64) -> Self {
        Self {
            task_forces: Vec::new(),
            battles: Vec::new(),
            invasions: Vec::new(),
            next_tf_id: 1,
            next_ship_id: 1,
            next_battle_id: 1,
            next_inv_id: 1,
            rng_seed: if rng_seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { rng_seed },
        }
    }

    /// Spawn all 1936 naval task forces and warships from `world.oobs` fleets.
    pub fn spawn_from_world(world: &World) -> Self {
        let mut mgr = Self::default();

        // Active countries: tags owning at least one state, falling back to all registered tags.
        let mut active_tags: BTreeSet<String> = world
            .states
            .values()
            .filter_map(|s| s.owner.clone())
            .collect();
        if active_tags.is_empty() {
            for tag in world.countries.keys() {
                active_tags.insert(tag.clone());
            }
        }
        // Also support synthetic test worlds that populate `world.oobs` without `countries`/`states`.
        if active_tags.is_empty() {
            for (name, oob) in &world.oobs {
                if !oob.fleets.is_empty() {
                    if let Some(tag) = name.split('_').next() {
                        active_tags.insert(tag.to_string());
                    }
                }
            }
        }

        for tag in active_tags {
            let Some(oob) = resolve_1936_naval_oob(world, &tag) else {
                continue;
            };
            for fleet in &oob.fleets {
                let fallback_base = fleet
                    .naval_base
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(0);
                for oob_tf in &fleet.task_forces {
                    let loc = oob_tf
                        .location
                        .and_then(|v| u32::try_from(v).ok())
                        .unwrap_or(fallback_base);
                    let tf_name = oob_tf
                        .name
                        .clone()
                        .or_else(|| fleet.name.clone())
                        .unwrap_or_else(|| format!("{tag} Task Force {}", mgr.next_tf_id));

                    let mut ships = Vec::with_capacity(oob_tf.ships.len());
                    for oob_ship in &oob_tf.ships {
                        let class = oob_ship
                            .definition
                            .as_deref()
                            .map(ShipClass::from_definition)
                            .unwrap_or(ShipClass::Destroyer);
                        let ship_name = oob_ship
                            .name
                            .clone()
                            .unwrap_or_else(|| format!("{} #{}", class.display_name(), mgr.next_ship_id));
                        let ship_id = mgr.next_ship_id;
                        mgr.next_ship_id += 1;
                        ships.push(Ship::new(ship_id, ship_name, class));
                    }

                    if ships.is_empty() {
                        continue;
                    }
                    let tf_id = mgr.next_tf_id;
                    mgr.next_tf_id += 1;
                    mgr.task_forces.push(TaskForce {
                        id: tf_id,
                        owner: tag.clone(),
                        name: tf_name,
                        location_prov: loc,
                        mission: NavalMission::Hold,
                        assigned_regions: Vec::new(),
                        ships,
                        path: Vec::new(),
                    });
                }
            }
        }

        mgr
    }

    /// Deterministic xorshift64* float in `[0.0, 1.0)`.
    fn next_rand_f32(&mut self) -> f32 {
        let mut x = self.rng_seed;
        if x == 0 {
            x = 0x9E37_79B9_7F4A_7C15;
        }
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_seed = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((v >> 40) as f32) / ((1u32 << 24) as f32)
    }

    /// Regional naval supremacy for `tag` in `region_id` (`0.0..=1.0`).
    ///
    /// Weighted by ship manpower, hull health, and active mission weight across
    /// all task forces operating in `region_id` (task forces on `Hold` contribute 0).
    pub fn naval_supremacy(
        &self,
        region_id: u32,
        tag: &str,
        is_hostile: impl Fn(&str, &str) -> bool,
    ) -> f32 {
        let mut friendly_power = 0.0f32;
        let mut hostile_power = 0.0f32;

        for tf in &self.task_forces {
            if tf.mission == NavalMission::Hold {
                continue;
            }
            let in_region = tf.assigned_regions.contains(&region_id)
                || (tf.assigned_regions.is_empty() && tf.location_prov == region_id);
            if !in_region {
                continue;
            }
            let power = tf.supremacy_power();
            if power <= 0.0 {
                continue;
            }
            if tf.owner == tag {
                friendly_power += power;
            } else if is_hostile(tag, &tf.owner) {
                hostile_power += power;
            }
        }

        if friendly_power <= 0.0 {
            0.0
        } else if hostile_power <= 0.0 {
            1.0
        } else {
            (friendly_power / (friendly_power + hostile_power)).clamp(0.0, 1.0)
        }
    }

    /// Assign a [`NavalMission`] and target sea region(s) to a task force.
    pub fn assign_mission(
        &mut self,
        tf_id: TaskForceId,
        mission: NavalMission,
        regions: Vec<u32>,
    ) {
        if let Some(tf) = self.task_forces.iter_mut().find(|t| t.id == tf_id) {
            tf.mission = mission;
            tf.assigned_regions = regions;
        }
    }

    /// Queue a new amphibious naval invasion plan.
    ///
    /// Preparation time scales at `168.0` hours (7 days) per division, capped at
    /// `NAVAL_INVASION_MAX_PREP_HOURS` (`1440.0` hours = 60 days).
    pub fn plan_naval_invasion(
        &mut self,
        owner: &str,
        origin_port: u32,
        target_coastal_prov: u32,
        sea_path: Vec<u32>,
        div_ids: Vec<u32>,
    ) -> u32 {
        let id = self.next_inv_id;
        self.next_inv_id += 1;
        let required_prep_hours = (NAVAL_INVASION_PREPARE_HOURS
            * div_ids.len().max(1) as f32)
            .min(NAVAL_INVASION_MAX_PREP_HOURS);
        self.invasions.push(NavalInvasionPlan {
            id,
            owner: owner.to_string(),
            origin_port,
            target_coastal_prov,
            sea_path,
            div_ids,
            prep_hours: 0.0,
            required_prep_hours,
            launched: false,
            transit_idx: 0,
        });
        id
    }

    /// GUI/entry-point wrapper around [`Self::plan_naval_invasion`] that computes
    /// the sea route itself from the origin port to the target coastal province.
    /// Returns `None` when no sea route exists (landlocked/inland target) or no
    /// divisions were assigned. This is what a naval panel needs to launch an
    /// overseas invasion without knowing the internal sea-path representation.
    pub fn plan_invasion_to(
        &mut self,
        owner: &str,
        origin_port: u32,
        target_coastal_prov: u32,
        div_ids: Vec<u32>,
        adj: &Adjacency,
        centroids: &[(f32, f32)],
    ) -> Option<u32> {
        if div_ids.is_empty() {
            return None;
        }
        let sea_path = find_sea_path(adj, centroids, origin_port, target_coastal_prov)?;
        Some(self.plan_naval_invasion(
            owner,
            origin_port,
            target_coastal_prov,
            sea_path,
            div_ids,
        ))
    }

    /// Remove an active battle on manual disengage.
    pub fn disengage_battle(&mut self, battle_id: u32) -> bool {
        let before = self.battles.len();
        self.battles.retain(|b| b.id != battle_id);
        self.battles.len() < before
    }

    /// Advance all naval systems by one simulation hour:
    /// 1. Advance moving task forces along `path`.
    /// 2. Detect hostile fleets meeting in the same sea province or assigned region.
    /// 3. Resolve hourly naval combat (screening, guns, torpedoes, depth charges, sinking).
    /// 4. Resolve convoy raiding vs convoy escort, deducting sunk convoys from `world.countries`.
    /// 5. Advance amphibious invasion preparation & transit, returning [`InvasionLanding`]s.
    pub fn step_naval_hour(
        &mut self,
        world: &mut World,
        is_hostile: impl Fn(&str, &str) -> bool,
    ) -> NavalHourReport {
        let mut report = NavalHourReport::default();

        // 1. Advance non-engaged task forces one hop along their sea path.
        let engaged_ships: HashSet<ShipId> = self
            .battles
            .iter()
            .flat_map(|b| b.attacker_ships.iter().chain(b.defender_ships.iter()))
            .map(|s| s.id)
            .collect();
        for tf in &mut self.task_forces {
            if tf.path.is_empty() || tf.ships.iter().any(|s| engaged_ships.contains(&s.id)) {
                continue;
            }
            let next_prov = tf.path.remove(0);
            tf.location_prov = next_prov;
        }

        // 2. Detect new hostile naval engagements.
        self.detect_new_battles(&is_hostile, &mut report);

        // 3. Resolve hourly combat across all active naval battles.
        self.resolve_naval_battles(&mut report);

        // 4. Resolve convoy raiding vs convoy escort.
        self.resolve_convoy_raiding(world, &is_hostile, &mut report);

        // 5. Advance naval invasion plans (prep -> supremacy check -> transit -> landing).
        self.step_invasions(world, &is_hostile, &mut report);

        report
    }

    fn detect_new_battles(
        &mut self,
        is_hostile: &impl Fn(&str, &str) -> bool,
        report: &mut NavalHourReport,
    ) {
        let engaged_ships: HashSet<ShipId> = self
            .battles
            .iter()
            .flat_map(|b| b.attacker_ships.iter().chain(b.defender_ships.iter()))
            .map(|s| s.id)
            .collect();

        // Map active zone -> list of task force indices operating there.
        let mut zone_tfs: HashMap<u32, Vec<usize>> = HashMap::new();
        for (idx, tf) in self.task_forces.iter().enumerate() {
            if tf.ships.is_empty() || tf.ships.iter().any(|s| engaged_ships.contains(&s.id)) {
                continue;
            }
            if tf.mission == NavalMission::Hold {
                continue;
            }
            if tf.assigned_regions.is_empty() {
                zone_tfs.entry(tf.location_prov).or_default().push(idx);
            } else {
                for &r in &tf.assigned_regions {
                    zone_tfs.entry(r).or_default().push(idx);
                }
            }
        }

        let mut zones: Vec<u32> = zone_tfs.keys().copied().collect();
        zones.sort_unstable();

        let mut newly_engaged: HashSet<usize> = HashSet::new();
        for zone in zones {
            let Some(indices) = zone_tfs.get(&zone) else {
                continue;
            };
            // Find the first pair of hostile task forces in this zone.
            let mut pair: Option<(usize, usize)> = None;
            'search: for i in 0..indices.len() {
                let a = indices[i];
                if newly_engaged.contains(&a) {
                    continue;
                }
                for &b in &indices[i + 1..] {
                    if newly_engaged.contains(&b) {
                        continue;
                    }
                    let tag_a = &self.task_forces[a].owner;
                    let tag_b = &self.task_forces[b].owner;
                    if tag_a != tag_b && is_hostile(tag_a, tag_b) {
                        let already_active = self.battles.iter().any(|bt| {
                            bt.sea_province == zone
                                && ((bt.attacker_tag == *tag_a && bt.defender_tag == *tag_b)
                                    || (bt.attacker_tag == *tag_b && bt.defender_tag == *tag_a))
                        });
                        if !already_active {
                            pair = Some((a, b));
                            break 'search;
                        }
                    }
                }
            }

            if let Some((a, b)) = pair {
                newly_engaged.insert(a);
                newly_engaged.insert(b);
                let atk_tag = self.task_forces[a].owner.clone();
                let def_tag = self.task_forces[b].owner.clone();
                let atk_ships: Vec<Ship> = self.task_forces[a]
                    .ships
                    .iter()
                    .filter(|s| s.is_alive())
                    .cloned()
                    .collect();
                let def_ships: Vec<Ship> = self.task_forces[b]
                    .ships
                    .iter()
                    .filter(|s| s.is_alive())
                    .cloned()
                    .collect();
                let atk_scr = compute_screening_efficiency(&atk_ships);
                let def_scr = compute_screening_efficiency(&def_ships);
                let bid = self.next_battle_id;
                self.next_battle_id += 1;
                self.battles.push(NavalBattle {
                    id: bid,
                    sea_province: zone,
                    attacker_tag: atk_tag,
                    defender_tag: def_tag,
                    attacker_ships: atk_ships,
                    defender_ships: def_ships,
                    attacker_screening: atk_scr,
                    defender_screening: def_scr,
                    sunk_attacker: Vec::new(),
                    sunk_defender: Vec::new(),
                    hours_elapsed: 0,
                });
                report.battles_started.push(bid);
            }
        }
    }

    /// Compute simultaneous incoming `(hp_dmg, org_dmg)` dealt by `shooters` to `targets`.
    fn compute_side_damage(
        &mut self,
        shooters: &[Ship],
        targets: &[Ship],
        target_screening: f32,
    ) -> Vec<(f32, f32)> {
        let mut dmg = vec![(0.0f32, 0.0f32); targets.len()];
        if shooters.is_empty() || targets.is_empty() {
            return dmg;
        }

        let screen_idxs: Vec<usize> = targets
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_alive() && s.class.is_screen())
            .map(|(i, _)| i)
            .collect();
        let capital_idxs: Vec<usize> = targets
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_alive() && s.class.is_capital())
            .map(|(i, _)| i)
            .collect();
        let sub_idxs: Vec<usize> = targets
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_alive() && s.class.is_submarine())
            .map(|(i, _)| i)
            .collect();

        for shooter in shooters {
            if !shooter.is_alive() {
                continue;
            }
            let org_factor = (0.35 + 0.65 * shooter.org_ratio()).clamp(0.2, 1.0);

            // 1. Light guns -> hit screens first, else capitals (with armor mitigation).
            if shooter.light_attack > 0.0 {
                let pool = if !screen_idxs.is_empty() {
                    &screen_idxs
                } else {
                    &capital_idxs
                };
                if !pool.is_empty() {
                    let pick = pool[(self.next_rand_f32() * pool.len() as f32) as usize % pool.len()];
                    let target = &targets[pick];
                    let hit_p = (COMBAT_BASE_HIT_CHANCE * 3.5
                        * (30.0 / target.speed.max(12.0)).clamp(0.6, 1.6))
                    .clamp(0.08, 0.65);
                    if self.next_rand_f32() < hit_p {
                        let armor_mult = if target.armor > 10.0 {
                            (10.0 / target.armor).clamp(0.15, 1.0)
                        } else {
                            1.0
                        };
                        let rand_mult = 0.75 + 0.50 * self.next_rand_f32();
                        let raw = shooter.light_attack * org_factor * armor_mult * rand_mult;
                        dmg[pick].0 += raw * COMBAT_DAMAGE_TO_STR_FACTOR;
                        dmg[pick].1 += raw * COMBAT_DAMAGE_TO_ORG_FACTOR;
                    }
                }
            }

            // 2. Heavy guns -> hit capitals first, else screens at reduced efficiency (0.25x).
            if shooter.heavy_attack > 0.0 {
                let (pool, eff) = if !capital_idxs.is_empty() {
                    (&capital_idxs, 1.0)
                } else {
                    (&screen_idxs, HEAVY_GUN_VS_SCREEN_EFFICIENCY)
                };
                if !pool.is_empty() {
                    let pick = pool[(self.next_rand_f32() * pool.len() as f32) as usize % pool.len()];
                    let target = &targets[pick];
                    let hit_p = (COMBAT_BASE_HIT_CHANCE * 3.0
                        * (24.0 / target.speed.max(12.0)).clamp(0.45, 1.5))
                    .clamp(0.06, 0.55);
                    if self.next_rand_f32() < hit_p {
                        let armor_mult = if target.armor > 25.0 {
                            (25.0 / target.armor).clamp(0.35, 1.0)
                        } else {
                            1.0
                        };
                        let rand_mult = 0.75 + 0.50 * self.next_rand_f32();
                        let raw = shooter.heavy_attack * org_factor * eff * armor_mult * rand_mult;
                        dmg[pick].0 += raw * COMBAT_DAMAGE_TO_STR_FACTOR;
                        dmg[pick].1 += raw * COMBAT_DAMAGE_TO_ORG_FACTOR;
                    }
                }
            }

            // 3. Torpedoes (and carrier air strikes) -> pierce unscreened capitals!
            if shooter.torpedo > 0.0 {
                let pierce_prob = if shooter.class.is_carrier() {
                    1.0
                } else {
                    (1.0 - target_screening).clamp(0.0, 1.0)
                };
                let target_capital = !capital_idxs.is_empty() && self.next_rand_f32() < pierce_prob;
                let (pool, eff) = if target_capital {
                    (&capital_idxs, 1.0)
                } else if !screen_idxs.is_empty() {
                    let e = if shooter.class.is_carrier() {
                        0.75
                    } else {
                        TORPEDO_VS_SCREEN_EFFICIENCY
                    };
                    (&screen_idxs, e)
                } else {
                    (&capital_idxs, pierce_prob)
                };
                if !pool.is_empty() && eff > 0.0 {
                    let pick = pool[(self.next_rand_f32() * pool.len() as f32) as usize % pool.len()];
                    let target = &targets[pick];
                    let hit_p = (COMBAT_BASE_HIT_CHANCE * 2.5
                        * (25.0 / target.speed.max(12.0)).clamp(0.4, 1.4))
                    .clamp(0.05, 0.50);
                    if self.next_rand_f32() < hit_p {
                        let crit = if self.next_rand_f32() < COMBAT_TORPEDO_CRITICAL_CHANCE {
                            COMBAT_TORPEDO_CRITICAL_DAMAGE_MULT
                        } else {
                            1.0
                        };
                        let rand_mult = 0.75 + 0.50 * self.next_rand_f32();
                        let raw = shooter.torpedo * org_factor * eff * crit * rand_mult;
                        dmg[pick].0 += raw * COMBAT_DAMAGE_TO_STR_FACTOR;
                        dmg[pick].1 += raw * COMBAT_DAMAGE_TO_ORG_FACTOR;
                    }
                }
            }

            // 4. Depth charges -> hit enemy submarines.
            if shooter.sub_attack > 0.0 && !sub_idxs.is_empty() {
                let pick =
                    sub_idxs[(self.next_rand_f32() * sub_idxs.len() as f32) as usize % sub_idxs.len()];
                let hit_p = (COMBAT_BASE_HIT_CHANCE * 2.5 * DEPTH_CHARGES_HIT_CHANCE_MULT)
                    .clamp(0.10, 0.55);
                if self.next_rand_f32() < hit_p {
                    let rand_mult = 0.75 + 0.50 * self.next_rand_f32();
                    let raw = shooter.sub_attack * org_factor * DEPTH_CHARGES_DAMAGE_MULT * rand_mult;
                    dmg[pick].0 += raw * COMBAT_DAMAGE_TO_STR_FACTOR;
                    dmg[pick].1 += raw * COMBAT_DAMAGE_TO_ORG_FACTOR;
                }
            }
        }

        dmg
    }

    fn resolve_naval_battles(&mut self, report: &mut NavalHourReport) {
        let mut battles = std::mem::take(&mut self.battles);
        let mut remaining = Vec::with_capacity(battles.len());
        let mut synced_hp_org: HashMap<ShipId, (f32, f32)> = HashMap::new();
        let mut sunk_ids: HashSet<ShipId> = HashSet::new();

        for mut battle in battles.drain(..) {
            battle.attacker_screening = compute_screening_efficiency(&battle.attacker_ships);
            battle.defender_screening = compute_screening_efficiency(&battle.defender_ships);

            let dmg_to_def = self.compute_side_damage(
                &battle.attacker_ships,
                &battle.defender_ships,
                battle.defender_screening,
            );
            let dmg_to_atk = self.compute_side_damage(
                &battle.defender_ships,
                &battle.attacker_ships,
                battle.attacker_screening,
            );

            // Apply damage & collect sinks on attacker side.
            for (ship, (hp_d, org_d)) in battle.attacker_ships.iter_mut().zip(dmg_to_atk) {
                ship.hp = (ship.hp - hp_d).max(0.0);
                ship.org = (ship.org - org_d).max(0.0);
                if ship.hp <= 0.0 {
                    battle.sunk_attacker.push(ship.name.clone());
                    report
                        .ships_sunk
                        .push((battle.attacker_tag.clone(), ship.name.clone()));
                    sunk_ids.insert(ship.id);
                } else {
                    synced_hp_org.insert(ship.id, (ship.hp, ship.org));
                }
            }
            battle.attacker_ships.retain(|s| s.is_alive());

            // Apply damage & collect sinks on defender side.
            for (ship, (hp_d, org_d)) in battle.defender_ships.iter_mut().zip(dmg_to_def) {
                ship.hp = (ship.hp - hp_d).max(0.0);
                ship.org = (ship.org - org_d).max(0.0);
                if ship.hp <= 0.0 {
                    battle.sunk_defender.push(ship.name.clone());
                    report
                        .ships_sunk
                        .push((battle.defender_tag.clone(), ship.name.clone()));
                    sunk_ids.insert(ship.id);
                } else {
                    synced_hp_org.insert(ship.id, (ship.hp, ship.org));
                }
            }
            battle.defender_ships.retain(|s| s.is_alive());

            battle.attacker_screening = compute_screening_efficiency(&battle.attacker_ships);
            battle.defender_screening = compute_screening_efficiency(&battle.defender_ships);
            battle.hours_elapsed += 1;

            let atk_routed = battle.attacker_ships.is_empty()
                || battle.attacker_ships.iter().all(|s| s.org <= 0.0);
            let def_routed = battle.defender_ships.is_empty()
                || battle.defender_ships.iter().all(|s| s.org <= 0.0);

            if atk_routed || def_routed {
                report.battles_finished.push(battle.id);
            } else {
                remaining.push(battle);
            }
        }

        self.battles = remaining;

        // Sync surviving ship HP/org and purge sunk ships from owning task forces.
        if !synced_hp_org.is_empty() || !sunk_ids.is_empty() {
            for tf in &mut self.task_forces {
                tf.ships.retain(|s| !sunk_ids.contains(&s.id));
                for ship in &mut tf.ships {
                    if let Some(&(hp, org)) = synced_hp_org.get(&ship.id) {
                        ship.hp = hp;
                        ship.org = org;
                    }
                }
            }
        }
    }

    fn resolve_convoy_raiding(
        &mut self,
        world: &mut World,
        is_hostile: &impl Fn(&str, &str) -> bool,
        report: &mut NavalHourReport,
    ) {
        // Aggregate raider power by (region, owner) and escort power by (region, owner).
        let mut raiders: HashMap<(u32, String), f32> = HashMap::new();
        let mut escorts: HashMap<(u32, String), f32> = HashMap::new();

        for tf in &self.task_forces {
            if tf.ships.is_empty() {
                continue;
            }
            let regions: Vec<u32> = if tf.assigned_regions.is_empty() {
                vec![tf.location_prov]
            } else {
                tf.assigned_regions.clone()
            };
            match tf.mission {
                NavalMission::ConvoyRaiding => {
                    let power: f32 = tf
                        .ships
                        .iter()
                        .filter(|s| s.is_alive())
                        .map(|s| {
                            let sub_bonus = if s.class.is_submarine() { 1.5 } else { 1.0 };
                            (s.torpedo * 0.6 + s.light_attack * 0.4 + s.heavy_attack * 0.3 + 4.0)
                                * sub_bonus
                                * s.hp_ratio()
                        })
                        .sum();
                    if power > 0.0 {
                        for r in regions {
                            *raiders.entry((r, tf.owner.clone())).or_insert(0.0) += power;
                        }
                    }
                }
                NavalMission::ConvoyEscort => {
                    let power: f32 = tf
                        .ships
                        .iter()
                        .filter(|s| s.is_alive())
                        .map(|s| (s.sub_attack * 1.4 + s.light_attack * 0.6 + 6.0) * s.hp_ratio())
                        .sum();
                    if power > 0.0 {
                        for r in regions {
                            *escorts.entry((r, tf.owner.clone())).or_insert(0.0) += power;
                        }
                    }
                }
                _ => {}
            }
        }

        if raiders.is_empty() {
            return;
        }

        let mut raid_keys: Vec<(u32, String)> = raiders.keys().cloned().collect();
        raid_keys.sort();

        let victim_tags: Vec<String> = world
            .countries
            .iter()
            .filter_map(|(tag, c)| {
                let convoys = c.state.as_ref().and_then(|st| st.convoys).unwrap_or(0);
                if convoys > 0 {
                    Some(tag.clone())
                } else {
                    None
                }
            })
            .collect();

        for (region_id, raider_tag) in raid_keys {
            let raider_power = raiders[&(region_id, raider_tag.clone())];
            for victim_tag in &victim_tags {
                if victim_tag == &raider_tag || !is_hostile(&raider_tag, victim_tag) {
                    continue;
                }
                let escort_power = escorts
                    .get(&(region_id, victim_tag.clone()))
                    .copied()
                    .unwrap_or(0.0);
                let escort_mitigation =
                    (escort_power / (raider_power + escort_power + 1.0)).clamp(0.0, 0.95);
                let eff_raiding = raider_power * (1.0 - escort_mitigation);

                // Hourly intercept probability scaled by CONVOY_ATTACK_BASE_FACTOR.
                let intercept_chance =
                    (CONVOY_ATTACK_BASE_FACTOR * (eff_raiding / 18.0)).clamp(0.0, 0.85);
                if self.next_rand_f32() < intercept_chance {
                    let max_sunk = ((eff_raiding / 14.0).ceil() as i64).clamp(1, 6);
                    let roll_sunk =
                        1 + ((self.next_rand_f32() * max_sunk as f32) as i64).min(max_sunk - 1);
                    if let Some(st) = world
                        .countries
                        .get_mut(victim_tag)
                        .and_then(|c| c.state.as_mut())
                    {
                        let avail = st.convoys.unwrap_or(0).max(0);
                        let actual = roll_sunk.min(avail) as u32;
                        if actual > 0 {
                            st.convoys = Some(avail - actual as i64);
                            report.convoys_sunk_total += actual;
                            report.convoy_raids.push(ConvoyRaidEvent {
                                raider_tag: raider_tag.clone(),
                                victim_tag: victim_tag.clone(),
                                region_id,
                                convoys_sunk: actual,
                            });
                        }
                    }
                }
            }
        }
    }

    fn step_invasions(
        &mut self,
        world: &World,
        is_hostile: &impl Fn(&str, &str) -> bool,
        report: &mut NavalHourReport,
    ) {
        // Precompute province -> strategic region lookup if regions are loaded.
        let mut prov_to_region: HashMap<u32, u32> = HashMap::new();
        for (&reg_id, reg) in &world.strategic_regions {
            if let Ok(rid) = u32::try_from(reg_id) {
                for &pid in &reg.provinces {
                    if let Ok(p) = u32::try_from(pid) {
                        prov_to_region.entry(p).or_insert(rid);
                    }
                }
            }
        }

        let mut plans = std::mem::take(&mut self.invasions);
        let mut remaining = Vec::with_capacity(plans.len());

        for mut plan in plans.drain(..) {
            if !plan.launched {
                plan.prep_hours = (plan.prep_hours + 1.0).min(plan.required_prep_hours);
                if plan.prep_hours >= plan.required_prep_hours {
                    // Check naval supremacy (>= 50%) along every zone on the invasion route.
                    let zones: Vec<u32> = if plan.sea_path.is_empty() {
                        vec![plan.origin_port]
                    } else {
                        plan.sea_path.clone()
                    };
                    let has_supremacy = zones.iter().all(|&prov| {
                        let direct = self.naval_supremacy(prov, &plan.owner, is_hostile);
                        let by_region = prov_to_region
                            .get(&prov)
                            .map(|&rid| self.naval_supremacy(rid, &plan.owner, is_hostile))
                            .unwrap_or(0.0);
                        direct.max(by_region) >= NAVAL_INVASION_SUPREMACY_THRESHOLD
                    });
                    if has_supremacy {
                        plan.launched = true;
                        plan.transit_idx = 0;
                    }
                }
                remaining.push(plan);
            } else {
                // Advance one sea hop per hour until reaching the target coastal province.
                plan.transit_idx += 1;
                if plan.transit_idx >= plan.sea_path.len() {
                    report.landings.push(InvasionLanding {
                        owner: plan.owner,
                        div_ids: plan.div_ids,
                        target_prov: plan.target_coastal_prov,
                    });
                } else {
                    remaining.push(plan);
                }
            }
        }

        self.invasions = remaining;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState};

    fn make_world_with_convoys(pairs: &[(&str, i64)]) -> World {
        let mut world = World::default();
        for &(tag, convoys) in pairs {
            world.countries.insert(
                tag.to_string(),
                Country {
                    tag: tag.to_string(),
                    name: tag.to_string(),
                    state: Some(CountryState {
                        convoys: Some(convoys),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            );
        }
        world
    }

    #[test]
    fn screening_efficiency_three_to_one_capital_ratio() {
        let bb = Ship::new(1, "HMS Hood", ShipClass::Battleship);
        let d1 = Ship::new(2, "HMS Hardy", ShipClass::Destroyer);
        let d2 = Ship::new(3, "HMS Hunter", ShipClass::Destroyer);
        let d3 = Ship::new(4, "HMS Hotspur", ShipClass::Destroyer);
        let cl = Ship::new(5, "HMS Ajax", ShipClass::LightCruiser);
        let cv = Ship::new(6, "HMS Ark Royal", ShipClass::Carrier);

        // No capitals -> full 1.0 screening.
        assert!((compute_screening_efficiency(&[d1.clone()]) - 1.0).abs() < 1e-6);

        // 0 screens for 1 capital -> 0.0.
        assert!((compute_screening_efficiency(&[bb.clone()]) - 0.0).abs() < 1e-6);

        // 1 screen for 1 capital -> 1/3.
        assert!((compute_screening_efficiency(&[bb.clone(), d1.clone()]) - (1.0 / 3.0)).abs() < 1e-5);

        // 3 screens for 1 capital -> 1.0 (full screening).
        assert!(
            (compute_screening_efficiency(&[bb.clone(), d1.clone(), d2.clone(), d3.clone()]) - 1.0)
                .abs()
                < 1e-6
        );

        // 4 screens for 1 capital -> clamped at 1.0.
        assert!(
            (compute_screening_efficiency(&[
                bb.clone(),
                d1.clone(),
                d2.clone(),
                d3.clone(),
                cl.clone()
            ]) - 1.0)
                .abs()
                < 1e-6
        );

        // 3 screens for 2 capitals (BB + CV) -> 3 / 6 = 0.50; carrier screen 1 BB / 1 CV = 1.0.
        let fleet = [bb, cv, d1, d2, d3];
        assert!((compute_screening_efficiency(&fleet) - 0.5).abs() < 1e-6);
        assert!((compute_carrier_screening(&fleet) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn naval_battle_battleship_and_destroyers_vs_subs_and_cruisers() {
        let mut world = make_world_with_convoys(&[("ENG", 500), ("GER", 200)]);
        let mut mgr = NavalManager::new(42);

        // Royal Navy: 1 Battleship + 4 Destroyers (full 100% screening, strong heavy guns + depth charges)
        let eng_ships = vec![
            Ship::new(1, "HMS Nelson", ShipClass::Battleship),
            Ship::new(2, "HMS Kelly", ShipClass::Destroyer),
            Ship::new(3, "HMS Cossack", ShipClass::Destroyer),
            Ship::new(4, "HMS Maori", ShipClass::Destroyer),
            Ship::new(5, "HMS Zulu", ShipClass::Destroyer),
        ];
        // Kriegsmarine raiders: 1 Heavy Cruiser + 4 Submarines (unscreened capital!)
        let ger_ships = vec![
            Ship::new(10, "Admiral Graf Spee", ShipClass::HeavyCruiser),
            Ship::new(11, "U-47", ShipClass::Submarine),
            Ship::new(12, "U-48", ShipClass::Submarine),
            Ship::new(13, "U-99", ShipClass::Submarine),
            Ship::new(14, "U-100", ShipClass::Submarine),
        ];

        mgr.task_forces.push(TaskForce {
            id: 1,
            owner: "ENG".into(),
            name: "Home Fleet".into(),
            location_prov: 1001,
            mission: NavalMission::Patrol,
            assigned_regions: vec![18],
            ships: eng_ships,
            path: Vec::new(),
        });
        mgr.task_forces.push(TaskForce {
            id: 2,
            owner: "GER".into(),
            name: "Atlantic Raiders".into(),
            location_prov: 1001,
            mission: NavalMission::Patrol,
            assigned_regions: vec![18],
            ships: ger_ships,
            path: Vec::new(),
        });
        mgr.next_tf_id = 3;
        mgr.next_ship_id = 20;

        let hostile = |a: &str, b: &str| a != b;
        let mut total_started = 0usize;
        let mut total_finished = 0usize;
        let mut ger_sunk = 0usize;

        for _ in 0..80 {
            let rep = mgr.step_naval_hour(&mut world, hostile);
            total_started += rep.battles_started.len();
            total_finished += rep.battles_finished.len();
            for (tag, _) in &rep.ships_sunk {
                if tag == "GER" {
                    ger_sunk += 1;
                }
            }
            if total_finished > 0 {
                break;
            }
        }

        assert_eq!(total_started, 1, "hostile fleets in region 18 must engage");
        assert!(total_finished >= 1, "battle must resolve within 80 hours");
        assert!(
            ger_sunk >= 2,
            "destroyers + battleship must sink hostile subs/cruiser (sunk={ger_sunk})"
        );
        // Sunk ships must be removed from owning TaskForce as well.
        let ger_remaining = mgr.task_forces[1].ships.len();
        assert!(
            ger_remaining < 5,
            "sunk German ships must be purged from TaskForce (remaining={ger_remaining})"
        );
        // Fully screened HMS Nelson must survive!
        assert!(
            mgr.task_forces[0]
                .ships
                .iter()
                .any(|s| s.name == "HMS Nelson" && s.is_alive()),
            "screened battleship HMS Nelson should survive the engagement"
        );
    }

    #[test]
    fn convoy_raiding_drains_convoys_and_escort_mitigates() {
        let hostile = |a: &str, b: &str| a != b;

        // Case A: Unescorted German U-boat wolfpack raiding British convoys in region 42.
        let mut world_unescorted = make_world_with_convoys(&[("ENG", 300), ("GER", 100)]);
        let mut mgr_unescorted = NavalManager::new(777);
        mgr_unescorted.task_forces.push(TaskForce {
            id: 1,
            owner: "GER".into(),
            name: "Wolfpack I".into(),
            location_prov: 42,
            mission: NavalMission::ConvoyRaiding,
            assigned_regions: vec![42],
            ships: (1..=8)
                .map(|i| Ship::new(i, format!("U-{i}"), ShipClass::Submarine))
                .collect(),
            path: Vec::new(),
        });

        let mut total_sunk_unescorted = 0u32;
        for _ in 0..72 {
            let rep = mgr_unescorted.step_naval_hour(&mut world_unescorted, hostile);
            total_sunk_unescorted += rep.convoys_sunk_total;
        }
        let eng_convoys_after = world_unescorted.countries["ENG"]
            .state
            .as_ref()
            .unwrap()
            .convoys
            .unwrap();
        assert!(
            total_sunk_unescorted > 0 && eng_convoys_after < 300,
            "unescorted convoy raiding must sink British convoys (sunk={total_sunk_unescorted}, left={eng_convoys_after})"
        );
        assert_eq!(300 - eng_convoys_after as u32, total_sunk_unescorted);

        // Case B: Heavy British destroyer escort in same region suppresses convoy losses.
        let mut world_escorted = make_world_with_convoys(&[("ENG", 300), ("GER", 100)]);
        let mut mgr_escorted = NavalManager::new(777);
        mgr_escorted.task_forces.push(TaskForce {
            id: 1,
            owner: "GER".into(),
            name: "Wolfpack I".into(),
            location_prov: 42,
            mission: NavalMission::ConvoyRaiding,
            assigned_regions: vec![42],
            ships: (1..=8)
                .map(|i| Ship::new(i, format!("U-{i}"), ShipClass::Submarine))
                .collect(),
            path: Vec::new(),
        });
        mgr_escorted.task_forces.push(TaskForce {
            id: 2,
            owner: "ENG".into(),
            name: "Western Approaches Escort".into(),
            location_prov: 42,
            mission: NavalMission::ConvoyEscort,
            assigned_regions: vec![42],
            ships: (20..=36)
                .map(|i| Ship::new(i, format!("HMS Escort {i}"), ShipClass::Destroyer))
                .collect(),
            path: Vec::new(),
        });

        let mut total_sunk_escorted = 0u32;
        for _ in 0..72 {
            let rep = mgr_escorted.step_naval_hour(&mut world_escorted, hostile);
            total_sunk_escorted += rep.convoys_sunk_total;
        }
        assert!(
            total_sunk_escorted < total_sunk_unescorted,
            "convoy escorts must reduce convoy losses (escorted={total_sunk_escorted} vs unescorted={total_sunk_unescorted})"
        );
    }

    #[test]
    fn amphibious_invasion_blocked_below_50_supremacy_then_lands_above_50() {
        let mut world = make_world_with_convoys(&[("GER", 200), ("ENG", 500)]);
        let mut mgr = NavalManager::new(1234);
        let hostile = |a: &str, b: &str| a != b;

        // Royal Navy battleship patrolling English Channel (zone 18) -> GER has 0% supremacy.
        mgr.task_forces.push(TaskForce {
            id: 1,
            owner: "ENG".into(),
            name: "Channel Force".into(),
            location_prov: 18,
            mission: NavalMission::Patrol,
            assigned_regions: vec![18],
            ships: vec![Ship::new(1, "HMS Revenge", ShipClass::Battleship)],
            path: Vec::new(),
        });
        // Small Kriegsmarine destroyer force (300 manpower vs 5000 -> ~5.6% supremacy, < 50%).
        mgr.task_forces.push(TaskForce {
            id: 2,
            owner: "GER".into(),
            name: "Vorhut".into(),
            location_prov: 18,
            mission: NavalMission::NavalInvasionSupport,
            assigned_regions: vec![18],
            ships: vec![Ship::new(2, "Z1 Leberecht Maass", ShipClass::Destroyer)],
            path: Vec::new(),
        });

        let inv_id = mgr.plan_naval_invasion("GER", 241, 6103, vec![18, 19], vec![101]);
        assert_eq!(inv_id, 1);
        assert_eq!(mgr.invasions[0].required_prep_hours, 168.0);

        // Keep supremacy < 50% by holding battles separate (supremacy checked directly):
        let sup_before = mgr.naval_supremacy(18, "GER", hostile);
        assert!(
            sup_before < 0.50,
            "GER supremacy should be < 50% initially, got {sup_before}"
        );

        // Advance past full 168h prep without fighting by clearing battles if spawned or using isolated zone 19.
        mgr.invasions[0].sea_path = vec![18];
        mgr.task_forces[0].assigned_regions = vec![18];
        mgr.task_forces[1].assigned_regions = vec![18];
        mgr.task_forces[1].mission = NavalMission::Hold; // stays in port -> 0% GER supremacy!

        for _ in 0..175 {
            let rep = mgr.step_naval_hour(&mut world, hostile);
            assert!(
                rep.landings.is_empty(),
                "invasion must NOT land while supremacy < 50%"
            );
        }
        assert!(
            !mgr.invasions[0].launched,
            "prepared invasion must remain blocked below 50% supremacy"
        );
        assert!(mgr.invasions[0].prep_hours >= 168.0);

        // Now Royal Navy withdraws to Hold and Kriegsmarine commits NavalInvasionSupport in zone 18 -> 100% supremacy!
        mgr.assign_mission(1, NavalMission::Hold, vec![]);
        mgr.assign_mission(2, NavalMission::NavalInvasionSupport, vec![18]);
        assert!(mgr.naval_supremacy(18, "GER", hostile) >= 0.50);

        let mut landings = Vec::new();
        for _ in 0..5 {
            let rep = mgr.step_naval_hour(&mut world, hostile);
            landings.extend(rep.landings);
        }

        assert_eq!(landings.len(), 1, "invasion must launch and land once >= 50% supremacy");
        assert_eq!(
            landings[0],
            InvasionLanding {
                owner: "GER".into(),
                div_ids: vec![101],
                target_prov: 6103,
            }
        );
        assert!(mgr.invasions.is_empty(), "completed invasion must be cleared");
    }

    #[test]
    fn sea_pathfinding_routes_around_land_and_connects_ports() {
        let mut adj = Adjacency::new();
        // Port 1 (Land) -- Sea 10 -- Sea 11 -- Port 2 (Land)
        // Direct land bridge Port 1 -- Land 50 -- Port 2 must NOT be used!
        adj.set_province_kind(1, ProvinceType::Land);
        adj.set_province_kind(2, ProvinceType::Land);
        adj.set_province_kind(50, ProvinceType::Land);
        adj.set_province_kind(60, ProvinceType::Land); // inland landlocked
        adj.set_province_kind(10, ProvinceType::Sea);
        adj.set_province_kind(11, ProvinceType::Sea);
        adj.set_province_kind(99, ProvinceType::Lake);

        adj.add_edge(1, 50, EdgeKind::Land);
        adj.add_edge(50, 2, EdgeKind::Land);
        adj.add_edge(50, 60, EdgeKind::Land);
        adj.add_edge(1, 10, EdgeKind::Land);
        adj.add_edge(10, 11, EdgeKind::Land);
        adj.add_edge(11, 2, EdgeKind::Land);
        adj.add_edge(10, 99, EdgeKind::Land);
        adj.add_edge(99, 11, EdgeKind::Land);

        let mut centroids = vec![(0.0, 0.0); 100];
        centroids[1] = (0.0, 0.0);
        centroids[50] = (5.0, 0.0); // shorter if land were allowed!
        centroids[2] = (10.0, 0.0);
        centroids[10] = (3.0, 10.0);
        centroids[11] = (7.0, 10.0);
        centroids[99] = (5.0, 10.0);
        centroids[60] = (5.0, -10.0);

        let path = find_sea_path(&adj, &centroids, 1, 2).expect("coastal ports must have sea path");
        assert_eq!(path, vec![1, 10, 11, 2], "must route through Sea provinces only, never Land/Lake");

        // Landlocked province has no sea route.
        assert!(find_sea_path(&adj, &centroids, 1, 60).is_none());
    }

    #[test]
    fn plan_invasion_to_computes_sea_route_and_rejects_inland_target() {
        let mut adj = Adjacency::new();
        adj.set_province_kind(1, ProvinceType::Land);
        adj.set_province_kind(2, ProvinceType::Land);
        adj.set_province_kind(60, ProvinceType::Land);
        adj.set_province_kind(10, ProvinceType::Sea);
        adj.set_province_kind(11, ProvinceType::Sea);
        adj.add_edge(1, 10, EdgeKind::Land);
        adj.add_edge(10, 11, EdgeKind::Land);
        adj.add_edge(11, 2, EdgeKind::Land);
        adj.add_edge(50, 60, EdgeKind::Land);
        let mut centroids = vec![(0.0, 0.0); 100];
        centroids[1] = (0.0, 0.0);
        centroids[2] = (10.0, 0.0);
        centroids[10] = (3.0, 10.0);
        centroids[11] = (7.0, 10.0);

        let mut mgr = NavalManager::new(7);
        let inv = mgr
            .plan_invasion_to("ITA", 1, 2, vec![11, 12], &adj, &centroids)
            .expect("coastal target must be plannable");
        assert_eq!(inv, 1);
        assert_eq!(mgr.invasions[0].sea_path, vec![1, 10, 11, 2]);
        assert_eq!(mgr.invasions[0].div_ids, vec![11, 12]);

        // Inland target: no sea route -> no plan queued.
        assert!(mgr
            .plan_invasion_to("ITA", 1, 60, vec![11], &adj, &centroids)
            .is_none());
        // Empty division list is rejected.
        assert!(mgr
            .plan_invasion_to("ITA", 1, 2, vec![], &adj, &centroids)
            .is_none());
        assert_eq!(mgr.invasions.len(), 1);
    }

    #[test]
    fn spawn_real_1936_naval_oobs_from_hoi4_dir() {
        let Some(dir) = std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()) else {
            return;
        };
        let world = World::load(std::path::Path::new(&dir)).expect("load HOI4 world");
        let mgr = NavalManager::spawn_from_world(&world);

        let total_tfs = mgr.task_forces.len();
        let total_ships: usize = mgr.task_forces.iter().map(|tf| tf.ships.len()).sum();
        let count_for = |tag: &str| -> usize {
            mgr.task_forces
                .iter()
                .filter(|tf| tf.owner == tag)
                .map(|tf| tf.ships.len())
                .sum()
        };

        let eng = count_for("ENG");
        let usa = count_for("USA");
        let jap = count_for("JAP");
        let ita = count_for("ITA");
        let fra = count_for("FRA");
        let ger = count_for("GER");
        let sov = count_for("SOV");

        eprintln!(
            "1936 Naval OOB spawn: {total_tfs} task forces, {total_ships} ships \
             (ENG={eng}, USA={usa}, JAP={jap}, ITA={ita}, FRA={fra}, GER={ger}, SOV={sov})"
        );

        assert!(total_tfs >= 50, "expected >=50 task forces worldwide, got {total_tfs}");
        assert!(total_ships >= 1000, "expected >=1000 ships worldwide, got {total_ships}");
        assert!(eng >= 150, "Royal Navy should have >=150 ships, got {eng}");
        assert!(usa >= 150, "US Navy should have >=150 ships, got {usa}");
        assert!(jap >= 100, "IJN should have >=100 ships, got {jap}");
        assert!(ger >= 30, "Kriegsmarine should have >=30 ships, got {ger}");
        assert!(ita >= 80, "Regia Marina should have >=80 ships, got {ita}");
        assert!(fra >= 80, "Marine Nationale should have >=80 ships, got {fra}");
        assert!(sov >= 50, "Soviet Navy should have >=50 ships, got {sov}");
    }
}






