//! Armies, generals, frontlines, and battleplan execution (Milestone 3, `m3/fronts-battleplans`).
//!
//! Grounded in shipped HOI4 defines (`common/defines/00_defines.lua`) and leader
//! skill tables (`common/unit_leader/00_*_skills.txt`):
//!
//! * `NMilitary::CORPS_COMMANDER_DIVISIONS_CAP = 24` (`00_defines.lua:844`)
//! * `NMilitary::FIELD_MARSHAL_ARMIES_CAP = 5` (`00_defines.lua:848`)
//! * `NMilitary::PLANNING_MAX = 0.3` (`00_defines.lua:1000`)
//! * `NMilitary::PLANNING_GAIN = 0.02` (`00_defines.lua:997`)
//! * `NMilitary::PLANNING_DECAY = 0.01` (`00_defines.lua:995`)
//! * `NMilitary::PLAYER_ORDER_PLANNING_DECAY = 0.03` (`00_defines.lua:996`)
//! * Corps commander attack/defense skill modifiers: `+0.025` (`+2.5%`) per level
//!   (`common/unit_leader/00_attack_skills.txt:131`, `00_defense_skills.txt:129`)
//! * Planning skill modifiers: `+0.05` planning speed & `+0.02` max planning per level
//!   (`common/unit_leader/00_planning_skills.txt:99-100`)
//! * Logistics skill modifier: `-0.025` supply consumption per level
//!   (`common/unit_leader/00_logistics_skills.txt:99`)

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use cw_map::{Adjacency, EdgeKind};

use crate::units::{Division, UnitManager};
use crate::World;

/// Unique identifier for a field army.
pub type ArmyId = u32;

/// Unique identifier for a frontline / battleplan order.
pub type FrontId = u32;

/// `NMilitary::CORPS_COMMANDER_DIVISIONS_CAP` (`00_defines.lua:844`).
pub const CORPS_COMMANDER_DIVISIONS_CAP: usize = 24;

/// `NMilitary::FIELD_MARSHAL_ARMIES_CAP` (`00_defines.lua:848`).
pub const FIELD_MARSHAL_ARMIES_CAP: usize = 5;

/// `NMilitary::PLANNING_MAX` (`00_defines.lua:1000`) — base 30% max planning bonus.
pub const MAX_PLANNING: f32 = 0.30;

/// `NMilitary::PLANNING_GAIN` (`00_defines.lua:997`) — +2% planning per idle day on a frontline.
pub const PLANNING_GAIN: f32 = 0.02;

/// `NMilitary::PLANNING_DECAY` (`00_defines.lua:995`) — -1% planning decay per day during battleplan execution.
pub const PLANNING_DECAY: f32 = 0.01;

/// `NMilitary::PLAYER_ORDER_PLANNING_DECAY` (`00_defines.lua:996`) — -3% decay per day under manual movement.
pub const PLANNING_DECAY_PLAYER_SPEED: f32 = 0.03;

/// Leader attack bonus per `attack_skill` level (`00_attack_skills.txt:131`).
pub const LEADER_ATTACK_BONUS_PER_SKILL: f32 = 0.025;

/// Leader defense bonus per `defense_skill` level (`00_defense_skills.txt:129`).
pub const LEADER_DEFENSE_BONUS_PER_SKILL: f32 = 0.025;

/// Leader planning speed multiplier bonus per `planning_skill` level (`00_planning_skills.txt:99`).
pub const LEADER_PLANNING_SPEED_PER_SKILL: f32 = 0.05;

/// Leader supply consumption reduction per `logistics_skill` level (`00_logistics_skills.txt:99`).
pub const LEADER_SUPPLY_REDUCTION_PER_SKILL: f32 = 0.025;

/// Distinct HOI4-inspired army emblem colors cycled deterministically on creation.
const ARMY_PALETTE: [[u8; 3]; 8] = [
    [66, 133, 244], // Steel Blue
    [219, 68, 55],  // Crimson
    [15, 157, 88],  // Field Green
    [244, 180, 0],  // Ochre Gold
    [171, 71, 188], // Royal Purple
    [0, 172, 193],  // Teal
    [255, 112, 67], // Amber Orange
    [121, 85, 72],  // Khaki Brown
];

/// Battleplan execution aggressiveness posture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BattleplanMode {
    /// Attack only with >= 1.5x local combat ratio and >= 60% org.
    Cautious,
    /// Attack with >= 1.15x local combat ratio and >= 40% org.
    #[default]
    Balanced,
    /// Attack aggressively at >= 0.85x local combat ratio and >= 20% org.
    Aggressive,
}

impl BattleplanMode {
    /// Cycle `Cautious -> Balanced -> Aggressive -> Cautious`.
    pub fn next(self) -> Self {
        match self {
            BattleplanMode::Cautious => BattleplanMode::Balanced,
            BattleplanMode::Balanced => BattleplanMode::Aggressive,
            BattleplanMode::Aggressive => BattleplanMode::Cautious,
        }
    }

    /// Short human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            BattleplanMode::Cautious => "Cautious",
            BattleplanMode::Balanced => "Balanced",
            BattleplanMode::Aggressive => "Aggressive",
        }
    }

    /// Minimum `attack_power / enemy_power` ratio to assault a defended province.
    pub fn min_strength_ratio(self) -> f32 {
        match self {
            BattleplanMode::Cautious => 1.50,
            BattleplanMode::Balanced => 1.15,
            BattleplanMode::Aggressive => 0.85,
        }
    }

    /// Minimum division organization ratio (`org / max_org`) to join an offensive order.
    pub fn min_org_ratio(self) -> f32 {
        match self {
            BattleplanMode::Cautious => 0.60,
            BattleplanMode::Balanced => 0.40,
            BattleplanMode::Aggressive => 0.20,
        }
    }
}

/// Battleplan order tool drawn on a frontline (`battleplantools_window` buttons).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OrderTool {
    /// Standard offensive line across the whole front (`btn_order_draw_offence`).
    #[default]
    OffensiveLine,
    /// Concentrated spearhead toward the strongest/nearest objective (`btn_order_draw_blitz`).
    Spearhead,
    /// Fallback line behind the front (`btn_order_draw_fallback`).
    FallbackLine,
    /// Garrison / area-defense coverage of owned tiles (`btn_area_defense`).
    GarrisonArea,
}

impl OrderTool {
    /// All tools in toolbar order.
    pub fn all() -> [OrderTool; 4] {
        [
            OrderTool::OffensiveLine,
            OrderTool::Spearhead,
            OrderTool::FallbackLine,
            OrderTool::GarrisonArea,
        ]
    }

    /// Short human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            OrderTool::OffensiveLine => "Offensive Line",
            OrderTool::Spearhead => "Spearhead",
            OrderTool::FallbackLine => "Fallback Line",
            OrderTool::GarrisonArea => "Garrison Area",
        }
    }

    /// Stable lowercase key used in `.gui` click IDs.
    pub fn key(self) -> &'static str {
        match self {
            OrderTool::OffensiveLine => "offence",
            OrderTool::Spearhead => "blitz",
            OrderTool::FallbackLine => "fallback",
            OrderTool::GarrisonArea => "garrison",
        }
    }

    /// Parse the lowercase key emitted by [`OrderTool::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "offence" | "offense" => Some(OrderTool::OffensiveLine),
            "blitz" | "spearhead" => Some(OrderTool::Spearhead),
            "fallback" => Some(OrderTool::FallbackLine),
            "garrison" | "area_defense" => Some(OrderTool::GarrisonArea),
            _ => None,
        }
    }

    /// Cycle to the next tool in toolbar order.
    pub fn next(self) -> Self {
        let all = Self::all();
        let idx = all.iter().position(|t| *t == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }
}

/// Standard cap for special-forces battalions (`special_forces_cap` header field).
pub const SPECIAL_FORCES_BATTALION_CAP: u32 = 24;

/// Military leader stats extracted from `world.characters` (`corps_commander` / `field_marshal`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GeneralStats {
    pub character_id: String,
    pub name: String,
    pub portrait: String,
    pub attack: u8,
    pub defense: u8,
    pub planning: u8,
    pub logistics: u8,
    pub traits: Vec<String>,
}

impl GeneralStats {
    /// Offensive combat modifier (`+2.5%` per attack skill level).
    pub fn attack_bonus(&self) -> f32 {
        f32::from(self.attack) * LEADER_ATTACK_BONUS_PER_SKILL
    }

    /// Defensive combat modifier (`+2.5%` per defense skill level).
    pub fn defense_bonus(&self) -> f32 {
        f32::from(self.defense) * LEADER_DEFENSE_BONUS_PER_SKILL
    }

    /// Planning speed multiplier (`1.0 + 0.05 * planning`).
    pub fn planning_speed_mult(&self) -> f32 {
        1.0 + f32::from(self.planning) * LEADER_PLANNING_SPEED_PER_SKILL
    }

    /// Supply consumption factor reduction (`-2.5%` per logistics skill level).
    pub fn supply_consumption_factor(&self) -> f32 {
        -(f32::from(self.logistics) * LEADER_SUPPLY_REDUCTION_PER_SKILL)
    }

    /// Sum of the four core combat/command skills (used for ranking generals).
    pub fn total_skill(&self) -> u16 {
        u16::from(self.attack)
            + u16::from(self.defense)
            + u16::from(self.planning)
            + u16::from(self.logistics)
    }
}

/// An active frontline and optional offensive battleplan assigned to an [`Army`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frontline {
    pub id: FrontId,
    pub army_id: ArmyId,
    pub target_tag: String,
    pub friendly_provinces: Vec<u32>,
    pub enemy_border_provinces: Vec<u32>,
    pub offensive_targets: Vec<u32>,
    pub executing: bool,
    pub mode: BattleplanMode,
    /// Currently selected battleplan order tool.
    pub order_tool: OrderTool,
}

/// One field army (up to [`CORPS_COMMANDER_DIVISIONS_CAP`] divisions) with optional general and frontline.
#[derive(Clone, Debug, PartialEq)]
pub struct Army {
    pub id: ArmyId,
    pub owner: String,
    pub name: String,
    pub color: [u8; 3],
    pub general: Option<GeneralStats>,
    pub divisions: Vec<u32>,
    pub frontline: Option<Frontline>,
    pub division_planning: HashMap<u32, f32>,
    /// Reinforcement priority (`0` low, `1` medium, `2` high).
    pub reinforce_priority: u8,
}

/// Manages all countries' armies, generals, frontlines, planning bonuses, and battleplan execution.
#[derive(Clone, Debug, PartialEq)]
pub struct FrontManager {
    pub armies: Vec<Army>,
    pub next_army_id: ArmyId,
    pub next_front_id: FrontId,
}

impl Default for FrontManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FrontManager {
    /// Create an empty [`FrontManager`] with 1-based army and front IDs.
    pub fn new() -> Self {
        Self {
            armies: Vec::new(),
            next_army_id: 1,
            next_front_id: 1,
        }
    }

    /// Group each country's 1936 divisions into armies of up to
    /// [`CORPS_COMMANDER_DIVISIONS_CAP`] (24) divisions and assign real generals
    /// extracted from `world.characters` (`corps_commander` / `field_marshal`).
    pub fn auto_organize_from_units(world: &World, units: &UnitManager) -> Self {
        let mut mgr = Self::new();

        let mut divs_by_owner: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for div in &units.divisions {
            divs_by_owner
                .entry(div.owner.clone())
                .or_default()
                .push(div.id);
        }

        for (tag, mut div_ids) in divs_by_owner {
            div_ids.sort_unstable();
            let mut generals = extract_country_generals(world, &tag).into_iter();
            for (idx, chunk) in div_ids.chunks(CORPS_COMMANDER_DIVISIONS_CAP).enumerate() {
                let army_name = ordinal_army_name(idx + 1);
                let army_id = mgr.create_army(&tag, army_name, chunk.to_vec());
                if let Some(gen) = generals.next() {
                    mgr.assign_general(army_id, gen);
                }
            }
        }

        mgr
    }

    /// Create a new army for `owner`, detaching `div_ids` from any previous army.
    pub fn create_army(&mut self, owner: &str, name: String, div_ids: Vec<u32>) -> ArmyId {
        let mut unique_divs = Vec::with_capacity(div_ids.len());
        let mut seen = HashSet::with_capacity(div_ids.len());
        for id in div_ids {
            if seen.insert(id) {
                unique_divs.push(id);
            }
        }

        if !seen.is_empty() {
            for existing in &mut self.armies {
                existing.divisions.retain(|d| !seen.contains(d));
                existing.division_planning.retain(|d, _| !seen.contains(d));
            }
        }

        let id = self.next_army_id;
        self.next_army_id += 1;
        let color = ARMY_PALETTE[((id - 1) as usize) % ARMY_PALETTE.len()];

        self.armies.push(Army {
            id,
            owner: owner.to_string(),
            name,
            color,
            general: None,
            divisions: unique_divs,
            frontline: None,
            division_planning: HashMap::new(),
            reinforce_priority: 1,
        });
        id
    }

    /// Assign (or replace) the commanding general of `army_id`.
    pub fn assign_general(&mut self, army_id: ArmyId, general: GeneralStats) {
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            army.general = Some(general);
        }
    }

    /// Create (or replace) a frontline for `army_id` facing `target_tag`, extracting
    /// all contiguous friendly border provinces adjacent to `target_tag`.
    ///
    /// Returns `Ok(friendly_provinces.len())` on success, or `Err` if the army does
    /// not exist or shares no passable land border with `target_tag`.
    pub fn create_frontline(
        &mut self,
        army_id: ArmyId,
        target_tag: &str,
        adj: &Adjacency,
        controllers: &HashMap<u32, String>,
    ) -> Result<usize, String> {
        let idx = self
            .armies
            .iter()
            .position(|a| a.id == army_id)
            .ok_or_else(|| format!("army {army_id} not found"))?;
        let owner = self.armies[idx].owner.clone();
        let prev_front: HashSet<u32> = self.armies[idx]
            .frontline
            .as_ref()
            .map(|f| f.friendly_provinces.iter().copied().collect())
            .unwrap_or_default();

        let (friendly_provinces, enemy_border_provinces) = extract_contiguous_border(
            &owner,
            target_tag,
            adj,
            controllers,
            &prev_front,
            &HashSet::new(),
        );
        if friendly_provinces.is_empty() {
            return Err(format!(
                "no passable land border between {owner} and {target_tag}"
            ));
        }

        let front_id = self.next_front_id;
        self.next_front_id += 1;
        let count = friendly_provinces.len();
        self.armies[idx].frontline = Some(Frontline {
            id: front_id,
            army_id,
            target_tag: target_tag.to_string(),
            friendly_provinces,
            enemy_border_provinces,
            offensive_targets: Vec::new(),
            executing: false,
            mode: BattleplanMode::Balanced,
            order_tool: OrderTool::OffensiveLine,
        });
        Ok(count)
    }

    /// Set the offensive line target provinces for `army_id`'s active frontline.
    pub fn set_offensive_line(&mut self, army_id: ArmyId, target_provinces: Vec<u32>) {
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            if let Some(front) = &mut army.frontline {
                let mut seen = HashSet::new();
                front.offensive_targets = target_provinces
                    .into_iter()
                    .filter(|p| seen.insert(*p))
                    .collect();
            }
        }
    }

    /// Toggle whether `army_id`'s battleplan is actively executing.
    pub fn toggle_execute(&mut self, army_id: ArmyId, executing: bool) {
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            if let Some(front) = &mut army.frontline {
                front.executing = executing;
            }
        }
    }

    /// Set the battleplan aggressiveness mode (`Cautious` / `Balanced` / `Aggressive`).
    pub fn set_mode(&mut self, army_id: ArmyId, mode: BattleplanMode) {
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            if let Some(front) = &mut army.frontline {
                front.mode = mode;
            }
        }
    }

    /// Select a battleplan order tool and derive its offensive targets through
    /// [`FrontManager::set_offensive_line`].
    ///
    /// * `OffensiveLine` targets every enemy border province (full push).
    /// * `Spearhead` targets the enemy border province nearest to any existing
    ///   objective (or the first enemy border province).
    /// * `FallbackLine` clears offensive targets and halts execution.
    /// * `GarrisonArea` targets the army's own frontline provinces (hold in place).
    ///
    /// Returns the number of target provinces applied (`0` if the army has no frontline).
    pub fn set_order_tool(&mut self, army_id: ArmyId, tool: OrderTool) -> usize {
        let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) else {
            return 0;
        };
        let Some(front) = &mut army.frontline else {
            return 0;
        };
        front.order_tool = tool;
        let targets: Vec<u32> = match tool {
            OrderTool::OffensiveLine => front.enemy_border_provinces.clone(),
            OrderTool::Spearhead => {
                let anchor: HashSet<u32> = front.offensive_targets.iter().copied().collect();
                let mut best: Option<(u32, u32)> = None;
                for &ep in &front.enemy_border_provinces {
                    let score = if anchor.is_empty() {
                        ep
                    } else {
                        anchor
                            .iter()
                            .map(|&a| a.abs_diff(ep))
                            .min()
                            .unwrap_or(u32::MAX)
                    };
                    if best.is_none_or(|(s, _)| score < s) {
                        best = Some((score, ep));
                    }
                }
                best.map(|(_, ep)| vec![ep]).unwrap_or_default()
            }
            OrderTool::FallbackLine => {
                front.executing = false;
                Vec::new()
            }
            OrderTool::GarrisonArea => front.friendly_provinces.clone(),
        };
        let n = targets.len();
        self.set_offensive_line(army_id, targets);
        n
    }

    /// Set reinforcement priority (`0` low, `1` medium, `2` high) for `army_id`.
    pub fn set_reinforce_priority(&mut self, army_id: ArmyId, priority: u8) -> bool {
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            army.reinforce_priority = priority.min(2);
            true
        } else {
            false
        }
    }

    /// Mark `div_id` as first in line for reinforcements inside `army_id`.
    pub fn prioritize_division(&mut self, army_id: ArmyId, div_id: u32) -> bool {
        let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) else {
            return false;
        };
        let Some(pos) = army.divisions.iter().position(|&d| d == div_id) else {
            return false;
        };
        let id = army.divisions.remove(pos);
        army.divisions.insert(0, id);
        true
    }

    /// Rename `army_id`, trimming whitespace and ignoring empty names.
    pub fn rename_army(&mut self, army_id: ArmyId, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            army.name = trimmed.to_string();
            true
        } else {
            false
        }
    }

    /// Move `div_id` from army `from` to army `to` (no-op if already in `to`).
    pub fn transfer_division(&mut self, div_id: u32, from: ArmyId, to: ArmyId) -> bool {
        if from == to {
            return false;
        }
        let to_exists = self.armies.iter().any(|a| a.id == to);
        let Some(src) = self.armies.iter_mut().find(|a| a.id == from) else {
            return false;
        };
        if !to_exists {
            return false;
        }
        let Some(pos) = src.divisions.iter().position(|&d| d == div_id) else {
            return false;
        };
        src.divisions.remove(pos);
        let plan = src.division_planning.remove(&div_id).unwrap_or(0.0);
        if let Some(dst) = self.armies.iter_mut().find(|a| a.id == to) {
            if !dst.divisions.contains(&div_id) {
                dst.divisions.push(div_id);
                dst.division_planning.insert(div_id, plan);
            }
        }
        true
    }

    /// Remove `div_id` from `army_id` (does not delete the division from the world).
    pub fn remove_division(&mut self, army_id: ArmyId, div_id: u32) -> bool {
        if let Some(army) = self.armies.iter_mut().find(|a| a.id == army_id) {
            let before = army.divisions.len();
            army.divisions.retain(|&d| d != div_id);
            army.division_planning.remove(&div_id);
            army.divisions.len() != before
        } else {
            false
        }
    }

    /// Split `army_id`, moving all divisions after the first `keep` into a new
    /// army of the same owner (named `<name> (B)`), which is returned.
    pub fn split_army(&mut self, army_id: ArmyId, keep: usize) -> Option<ArmyId> {
        let (owner, name, tail) = {
            let army = self.armies.iter_mut().find(|a| a.id == army_id)?;
            if army.divisions.len() <= keep.max(1) {
                return None;
            }
            let keep_n = keep.max(1).min(army.divisions.len() - 1);
            let tail: Vec<u32> = army.divisions.split_off(keep_n);
            for d in &tail {
                army.division_planning.remove(d);
            }
            (army.owner.clone(), format!("{} (B)", army.name), tail)
        };
        Some(self.create_army(&owner, name, tail))
    }

    /// Merge army `from` into army `into`, deleting `from`.
    pub fn merge_armies(&mut self, from: ArmyId, into: ArmyId) -> bool {
        if from == into {
            return false;
        }
        let Some(src_idx) = self.armies.iter().position(|a| a.id == from) else {
            return false;
        };
        if !self.armies.iter().any(|a| a.id == into) {
            return false;
        }
        let src = self.armies.remove(src_idx);
        if let Some(dst) = self.armies.iter_mut().find(|a| a.id == into) {
            for d in src.divisions {
                if !dst.divisions.contains(&d) {
                    dst.divisions.push(d);
                }
                if let Some(p) = src.division_planning.get(&d) {
                    dst.division_planning.insert(d, *p);
                }
            }
        }
        true
    }

    /// Disband army `army_id` entirely (divisions stay in the world, unassigned).
    pub fn disband_army(&mut self, army_id: ArmyId) -> bool {
        let before = self.armies.len();
        self.armies.retain(|a| a.id != army_id);
        self.armies.len() != before
    }

    /// All land commanders for `tag` from `world.characters`, ranked by skill.
    pub fn generals_for_country(world: &World, tag: &str) -> Vec<GeneralStats> {
        extract_country_generals(world, tag)
    }

    /// Assign the general identified by `character_id` (if available for `owner`).
    pub fn assign_general_by_id(
        &mut self,
        world: &World,
        army_id: ArmyId,
        character_id: &str,
    ) -> bool {
        let Some(owner) = self
            .armies
            .iter()
            .find(|a| a.id == army_id)
            .map(|a| a.owner.clone())
        else {
            return false;
        };
        let Some(general) = extract_country_generals(world, &owner)
            .into_iter()
            .find(|g| g.character_id == character_id)
        else {
            return false;
        };
        self.assign_general(army_id, general);
        true
    }

    /// Assign the next unassigned general for the army's owner (cycles through
    /// `world.characters`), returning the assigned character id.
    pub fn assign_next_general(&mut self, world: &World, army_id: ArmyId) -> Option<String> {
        let owner = self.armies.iter().find(|a| a.id == army_id)?.owner.clone();
        let candidates = extract_country_generals(world, &owner);
        if candidates.is_empty() {
            return None;
        }
        let current = self
            .armies
            .iter()
            .find(|a| a.id == army_id)
            .and_then(|a| a.general.as_ref())
            .map(|g| g.character_id.clone());
        let used: HashSet<String> = self
            .armies
            .iter()
            .filter(|a| a.id != army_id)
            .filter_map(|a| a.general.as_ref().map(|g| g.character_id.clone()))
            .collect();
        let cur_idx = current
            .as_ref()
            .and_then(|c| candidates.iter().position(|g| &g.character_id == c))
            .map(|i| i + 1)
            .unwrap_or(0);
        let chosen = (0..candidates.len())
            .map(|off| &candidates[(cur_idx + off) % candidates.len()])
            .find(|g| !used.contains(&g.character_id))
            .unwrap_or(&candidates[cur_idx % candidates.len()]);
        let id = chosen.character_id.clone();
        self.assign_general(army_id, chosen.clone());
        Some(id)
    }

    /// Raw planning bonus stored for `div_id`, clamped to `0.0..=MAX_PLANNING`.
    pub fn raw_planning_for(&self, div_id: u32) -> f32 {
        self.armies
            .iter()
            .find(|a| a.divisions.contains(&div_id))
            .and_then(|a| a.division_planning.get(&div_id).copied())
            .unwrap_or(0.0)
            .clamp(0.0, MAX_PLANNING)
    }

    /// Commanding general's attack modifier for `div_id` (`+2.5%` per attack skill).
    pub fn leader_attack_bonus_for(&self, div_id: u32) -> f32 {
        self.armies
            .iter()
            .find(|a| a.divisions.contains(&div_id))
            .and_then(|a| a.general.as_ref())
            .map(GeneralStats::attack_bonus)
            .unwrap_or(0.0)
    }

    /// Commanding general's defense modifier for `div_id` (`+2.5%` per defense skill).
    pub fn leader_defense_bonus_for(&self, div_id: u32) -> f32 {
        self.armies
            .iter()
            .find(|a| a.divisions.contains(&div_id))
            .and_then(|a| a.general.as_ref())
            .map(GeneralStats::defense_bonus)
            .unwrap_or(0.0)
    }

    /// Combined `(attack_bonus, defense_bonus)` for `div_id` from planning + commanding general.
    pub fn combat_bonuses_for(&self, div_id: u32) -> (f32, f32) {
        let planning = self.raw_planning_for(div_id);
        let atk = planning + self.leader_attack_bonus_for(div_id);
        let def = self.leader_defense_bonus_for(div_id);
        (atk, def)
    }

    /// Total offensive planning & general bonus for `div_id` (`0.0..=MAX_PLANNING` + leader attack bonus).
    pub fn planning_bonus_for(&self, div_id: u32) -> f32 {
        let planning = self.raw_planning_for(div_id);
        let leader_atk = self.leader_attack_bonus_for(div_id);
        planning + leader_atk
    }

    /// All armies belonging to `owner`.
    pub fn armies_of(&self, owner: &str) -> Vec<&Army> {
        self.armies.iter().filter(|a| a.owner == owner).collect()
    }

    /// Look up an army by its [`ArmyId`].
    pub fn army_by_id(&self, army_id: ArmyId) -> Option<&Army> {
        self.armies.iter().find(|a| a.id == army_id)
    }

    /// Advance all armies' frontlines, planning bonuses, rebalancing, and battleplan
    /// execution by one campaign day.
    ///
    /// Returns coordinated `(div_id, target_province)` movement/attack orders:
    /// 1. Refreshes frontline border provinces as territory changes hands.
    /// 2. Builds daily planning (`+0.02`/day up to `0.30`) for idle divisions standing
    ///    on their frontline; decays planning (`-0.01`/day on plan or `-0.03`/day on
    ///    manual orders) when moving/attacking/off-front.
    /// 3. Auto-rebalances unassigned/off-front divisions (and surplus stacked front
    ///    divisions) toward under-garrisoned frontline provinces.
    /// 4. When `frontline.executing && is_at_war(owner, target_tag)`: emits coordinated
    ///    `(div_id, enemy_prov)` attack orders governed by `BattleplanMode` thresholds
    ///    (`Cautious`: >= 1.5x & org >= 0.6; `Balanced`: >= 1.15x & org >= 0.4;
    ///    `Aggressive`: >= 0.85x & org >= 0.2).
    pub fn step_frontlines_day(
        &mut self,
        adj: &Adjacency,
        controllers: &HashMap<u32, String>,
        units: &UnitManager,
        is_at_war: impl Fn(&str, &str) -> bool,
    ) -> Vec<(u32, u32)> {
        let div_by_id: HashMap<u32, &Division> =
            units.divisions.iter().map(|d| (d.id, d)).collect();
        let mut divs_in_prov: HashMap<u32, Vec<&Division>> = HashMap::new();
        for div in &units.divisions {
            divs_in_prov.entry(div.province).or_default().push(div);
        }

        let mut orders: Vec<(u32, u32)> = Vec::new();
        let mut ordered_divs: HashSet<u32> = HashSet::new();

        for army in &mut self.armies {
            // 1. Refresh frontline border provinces as the border moves during war.
            if let Some(front) = &mut army.frontline {
                let prev_front: HashSet<u32> = front.friendly_provinces.iter().copied().collect();
                let army_provs: HashSet<u32> = army
                    .divisions
                    .iter()
                    .filter_map(|id| div_by_id.get(id).map(|d| d.province))
                    .collect();
                let (friendly, enemy) = extract_contiguous_border(
                    &army.owner,
                    &front.target_tag,
                    adj,
                    controllers,
                    &prev_front,
                    &army_provs,
                );
                front.friendly_provinces = friendly;
                front.enemy_border_provinces = enemy;
                front.offensive_targets.retain(|p| {
                    controllers.get(p).map(String::as_str) != Some(army.owner.as_str())
                });
            }

            // 2. Daily planning buildup / decay for every division in the army.
            update_army_daily_planning(army, &div_by_id);

            let Some(front) = &army.frontline else {
                continue;
            };
            if front.friendly_provinces.is_empty() {
                continue;
            }

            // 3. Auto-rebalance off-front & overcrowded divisions to under-garrisoned frontline tiles.
            let rebal = compute_rebalance_orders(
                army,
                front,
                adj,
                controllers,
                &div_by_id,
                &mut ordered_divs,
            );
            orders.extend(rebal);

            // 4. Coordinated battleplan offensive orders when executing and at war.
            if front.executing && is_at_war(&army.owner, &front.target_tag) {
                let attacks = compute_battleplan_attack_orders(
                    army,
                    front,
                    adj,
                    &div_by_id,
                    &divs_in_prov,
                    &mut ordered_divs,
                );
                orders.extend(attacks);
            }
        }

        orders
    }
}

fn ordinal_army_name(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (1, 11) | (2, 12) | (3, 13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix} Army")
}

/// Extract all land military commanders (`corps_commander` / `field_marshal`) for `tag`
/// from `world.characters`, ranked deterministically by total skill descending.
fn extract_country_generals(world: &World, tag: &str) -> Vec<GeneralStats> {
    let prefix = format!("{tag}_");
    let mut ranked: Vec<(u8, u16, GeneralStats)> = Vec::new();

    for ch in world.characters.values() {
        let tag_matches = if !ch.tag.is_empty() {
            ch.tag == tag
        } else {
            ch.id.starts_with(&prefix)
        };
        if !tag_matches {
            continue;
        }
        // Prefer `corps_commander` role; fall back to `field_marshal`.
        let role = ch
            .roles
            .iter()
            .find(|r| r.kind == "corps_commander")
            .or_else(|| ch.roles.iter().find(|r| r.kind == "field_marshal"));
        let Some(role) = role else {
            continue;
        };

        let base_skill = role.skills.get("skill").copied().unwrap_or(1);
        let read_skill = |key: &str| -> u8 {
            role.skills
                .get(key)
                .copied()
                .unwrap_or(base_skill)
                .clamp(1, 10) as u8
        };

        let portrait = ch
            .portraits
            .get("army")
            .and_then(|m| m.get("large").or_else(|| m.get("small")))
            .or_else(|| {
                ch.portraits
                    .get("civilian")
                    .and_then(|m| m.get("large").or_else(|| m.get("small")))
            })
            .cloned()
            .unwrap_or_default();

        let stats = GeneralStats {
            character_id: ch.id.clone(),
            name: if ch.name.is_empty() {
                ch.id.clone()
            } else {
                ch.name.clone()
            },
            portrait,
            attack: read_skill("attack_skill"),
            defense: read_skill("defense_skill"),
            planning: read_skill("planning_skill"),
            logistics: read_skill("logistics_skill"),
            traits: role.traits.clone(),
        };
        let role_rank = if role.kind == "corps_commander" { 0 } else { 1 };
        let total = stats.total_skill();
        ranked.push((role_rank, total, stats));
    }

    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.2.character_id.cmp(&b.2.character_id))
    });
    ranked.into_iter().map(|(_, _, g)| g).collect()
}

#[inline]
fn is_passable_land(adj: &Adjacency, prov: u32, kind: EdgeKind) -> bool {
    kind != EdgeKind::Impassable && !adj.is_water(prov)
}

/// Extract the best contiguous friendly border segment between `owner` and `target_tag`,
/// returning `(friendly_provinces, enemy_border_provinces)` in deterministic sorted order.
fn extract_contiguous_border(
    owner: &str,
    target_tag: &str,
    adj: &Adjacency,
    controllers: &HashMap<u32, String>,
    prev_front: &HashSet<u32>,
    army_provs: &HashSet<u32>,
) -> (Vec<u32>, Vec<u32>) {
    // 1. Collect all friendly provinces touching at least one passable enemy province.
    let mut friendly_to_enemies: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut enemy_to_friendlies: HashMap<u32, Vec<u32>> = HashMap::new();

    for (&prov, ctrl) in controllers {
        if ctrl != owner || adj.is_water(prov) {
            continue;
        }
        let mut adj_enemies = Vec::new();
        for &(nb, kind) in adj.neighbors_of(prov) {
            if !is_passable_land(adj, nb, kind) {
                continue;
            }
            if controllers.get(&nb).map(String::as_str) == Some(target_tag) {
                adj_enemies.push(nb);
            }
        }
        if !adj_enemies.is_empty() {
            for &e in &adj_enemies {
                enemy_to_friendlies.entry(e).or_default().push(prov);
            }
            friendly_to_enemies.insert(prov, adj_enemies);
        }
    }

    if friendly_to_enemies.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // 2. Partition friendly border provinces into contiguous components.
    // Two border provinces belong to the same contiguous front if they share a passable
    // land edge OR face the same enemy border province (sawtooth / corner contact).
    let mut visited: HashSet<u32> = HashSet::new();
    let mut components: Vec<Vec<u32>> = Vec::new();

    for &start in friendly_to_enemies.keys() {
        if !visited.insert(start) {
            continue;
        }
        let mut comp = Vec::new();
        let mut queue = VecDeque::from([start]);
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            for &(nb, kind) in adj.neighbors_of(u) {
                if is_passable_land(adj, nb, kind)
                    && friendly_to_enemies.contains_key(&nb)
                    && visited.insert(nb)
                {
                    queue.push_back(nb);
                }
            }
            if let Some(enemies) = friendly_to_enemies.get(&u) {
                for &e in enemies {
                    if let Some(peers) = enemy_to_friendlies.get(&e) {
                        for &peer in peers {
                            if visited.insert(peer) {
                                queue.push_back(peer);
                            }
                        }
                    }
                }
            }
        }
        comp.sort_unstable();
        components.push(comp);
    }

    // 3. Pick the contiguous component best matching existing army presence / previous front,
    // breaking ties by largest size and lowest minimum province ID.
    let best = components
        .into_iter()
        .max_by(|a, b| {
            let score = |c: &[u32]| {
                let army_hits = c.iter().filter(|p| army_provs.contains(p)).count();
                let prev_hits = c.iter().filter(|p| prev_front.contains(p)).count();
                // Also count 1-hop overlap with `prev_front` so an advancing front stays anchored.
                let prev_near = if prev_hits == 0 && !prev_front.is_empty() {
                    c.iter()
                        .filter(|&&p| {
                            adj.neighbors_of(p).iter().any(|&(nb, kind)| {
                                is_passable_land(adj, nb, kind) && prev_front.contains(&nb)
                            })
                        })
                        .count()
                } else {
                    0
                };
                let min_id = c.first().copied().unwrap_or(u32::MAX);
                (
                    army_hits,
                    prev_hits + prev_near,
                    c.len(),
                    std::cmp::Reverse(min_id),
                )
            };
            score(a).cmp(&score(b))
        })
        .unwrap_or_default();

    let mut enemy_set: BTreeSet<u32> = BTreeSet::new();
    for &fp in &best {
        if let Some(es) = friendly_to_enemies.get(&fp) {
            enemy_set.extend(es.iter().copied());
        }
    }
    (best, enemy_set.into_iter().collect())
}

fn update_army_daily_planning(army: &mut Army, div_by_id: &HashMap<u32, &Division>) {
    let front_set: HashSet<u32> = army
        .frontline
        .as_ref()
        .map(|f| f.friendly_provinces.iter().copied().collect())
        .unwrap_or_default();
    let executing = army.frontline.as_ref().is_some_and(|f| f.executing);
    let speed_mult = army
        .general
        .as_ref()
        .map(GeneralStats::planning_speed_mult)
        .unwrap_or(1.0);

    for &div_id in &army.divisions {
        let Some(div) = div_by_id.get(&div_id) else {
            continue;
        };
        let on_front = front_set.contains(&div.province);
        let is_idle = div.path.is_empty() && div.in_combat.is_none() && !div.retreating;
        let cur = army.division_planning.get(&div_id).copied().unwrap_or(0.0);

        let next = if army.frontline.is_some() && on_front && is_idle {
            (cur + PLANNING_GAIN * speed_mult).min(MAX_PLANNING)
        } else {
            let decay = if !executing && !div.path.is_empty() {
                PLANNING_DECAY_PLAYER_SPEED
            } else {
                PLANNING_DECAY
            };
            (cur - decay).max(0.0)
        };
        army.division_planning.insert(div_id, next);
    }
}

fn compute_rebalance_orders(
    army: &Army,
    front: &Frontline,
    adj: &Adjacency,
    controllers: &HashMap<u32, String>,
    div_by_id: &HashMap<u32, &Division>,
    ordered_divs: &mut HashSet<u32>,
) -> Vec<(u32, u32)> {
    let front_set: HashSet<u32> = front.friendly_provinces.iter().copied().collect();
    let mut assigned_counts: HashMap<u32, usize> = front
        .friendly_provinces
        .iter()
        .map(|&p| (p, 0usize))
        .collect();

    // Count divisions already on or marching to each frontline province.
    for &div_id in &army.divisions {
        let Some(div) = div_by_id.get(&div_id) else {
            continue;
        };
        if let Some(&dest) = div.path.last() {
            if let Some(c) = assigned_counts.get_mut(&dest) {
                *c += 1;
                continue;
            }
        }
        if let Some(c) = assigned_counts.get_mut(&div.province) {
            *c += 1;
        }
    }

    let mut orders = Vec::new();
    let mut div_ids = army.divisions.clone();
    div_ids.sort_unstable();

    // Pass 1: Move idle off-front divisions onto the most under-garrisoned frontline province.
    for &div_id in &div_ids {
        if ordered_divs.contains(&div_id) {
            continue;
        }
        let Some(div) = div_by_id.get(&div_id) else {
            continue;
        };
        let is_idle = div.path.is_empty() && div.in_combat.is_none() && !div.retreating;
        if !is_idle || front_set.contains(&div.province) {
            continue;
        }
        if let Some(target) = pick_best_front_province(
            div.province,
            &army.owner,
            &front.friendly_provinces,
            &assigned_counts,
            adj,
            controllers,
        ) {
            *assigned_counts.entry(target).or_insert(0) += 1;
            ordered_divs.insert(div_id);
            orders.push((div_id, target));
        }
    }

    // Pass 2: Spread surplus idle divisions from stacked (>=2) front tiles to empty (0) front tiles.
    for &div_id in &div_ids {
        if ordered_divs.contains(&div_id) {
            continue;
        }
        let Some(div) = div_by_id.get(&div_id) else {
            continue;
        };
        let is_idle = div.path.is_empty() && div.in_combat.is_none() && !div.retreating;
        if !is_idle || !front_set.contains(&div.province) {
            continue;
        }
        let cur_count = assigned_counts.get(&div.province).copied().unwrap_or(0);
        if cur_count < 2 {
            continue;
        }
        let empty_targets: Vec<u32> = front
            .friendly_provinces
            .iter()
            .copied()
            .filter(|p| assigned_counts.get(p).copied().unwrap_or(0) == 0)
            .collect();
        if empty_targets.is_empty() {
            break;
        }
        if let Some(target) = pick_best_front_province(
            div.province,
            &army.owner,
            &empty_targets,
            &assigned_counts,
            adj,
            controllers,
        ) {
            if let Some(c) = assigned_counts.get_mut(&div.province) {
                *c = c.saturating_sub(1);
            }
            *assigned_counts.entry(target).or_insert(0) += 1;
            ordered_divs.insert(div_id);
            orders.push((div_id, target));
        }
    }

    orders
}

/// Choose the most under-garrisoned reachable frontline province (preferring lowest count,
/// then shortest friendly hop distance, then lowest province ID).
fn pick_best_front_province(
    start: u32,
    owner: &str,
    candidates: &[u32],
    assigned_counts: &HashMap<u32, usize>,
    adj: &Adjacency,
    controllers: &HashMap<u32, String>,
) -> Option<u32> {
    if candidates.is_empty() {
        return None;
    }
    let dists = bfs_friendly_distances(start, owner, adj, controllers);
    candidates
        .iter()
        .copied()
        .filter(|&p| p != start && dists.contains_key(&p))
        .min_by_key(|&p| {
            (
                assigned_counts.get(&p).copied().unwrap_or(0),
                dists.get(&p).copied().unwrap_or(u32::MAX),
                p,
            )
        })
}

/// Shortest hop distance from `start` through passable land provinces controlled by `owner`.
fn bfs_friendly_distances(
    start: u32,
    owner: &str,
    adj: &Adjacency,
    controllers: &HashMap<u32, String>,
) -> HashMap<u32, u32> {
    let mut dists = HashMap::new();
    if adj.is_water(start) {
        return dists;
    }
    dists.insert(start, 0);
    let mut queue = VecDeque::from([start]);
    while let Some(u) = queue.pop_front() {
        let d = dists[&u];
        for &(nb, kind) in adj.neighbors_of(u) {
            if !is_passable_land(adj, nb, kind) {
                continue;
            }
            if controllers.get(&nb).map(String::as_str) != Some(owner) {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(e) = dists.entry(nb) {
                e.insert(d + 1);
                queue.push_back(nb);
            }
        }
    }
    dists
}

/// Base combat power of a single non-retreating division (`strength * (0.5 + 0.5 * org_ratio)`).
#[inline]
fn division_base_power(div: &Division) -> f32 {
    if div.retreating {
        return 0.0;
    }
    let str_r = div.strength.clamp(0.0, 1.0);
    let org_r = (div.org / div.max_org.max(1.0)).clamp(0.0, 1.0);
    str_r * (0.5 + 0.5 * org_r)
}

/// Shortest hop distance from `prov` to any province in `targets` over passable land.
fn dist_to_any_target(prov: u32, targets: &HashSet<u32>, adj: &Adjacency) -> u32 {
    if targets.is_empty() {
        return 0;
    }
    if targets.contains(&prov) {
        return 0;
    }
    let mut visited = HashSet::from([prov]);
    let mut queue = VecDeque::from([(prov, 0u32)]);
    while let Some((u, d)) = queue.pop_front() {
        if d >= 16 {
            break;
        }
        for &(nb, kind) in adj.neighbors_of(u) {
            if !is_passable_land(adj, nb, kind) || !visited.insert(nb) {
                continue;
            }
            if targets.contains(&nb) {
                return d + 1;
            }
            queue.push_back((nb, d + 1));
        }
    }
    u32::MAX
}

fn compute_battleplan_attack_orders(
    army: &Army,
    front: &Frontline,
    adj: &Adjacency,
    div_by_id: &HashMap<u32, &Division>,
    divs_in_prov: &HashMap<u32, Vec<&Division>>,
    ordered_divs: &mut HashSet<u32>,
) -> Vec<(u32, u32)> {
    let min_ratio = front.mode.min_strength_ratio();
    let min_org = front.mode.min_org_ratio();
    let front_set: HashSet<u32> = front.friendly_provinces.iter().copied().collect();
    let offensive_set: HashSet<u32> = front.offensive_targets.iter().copied().collect();
    let leader_atk = army
        .general
        .as_ref()
        .map(GeneralStats::attack_bonus)
        .unwrap_or(0.0);

    // Compute enemy defense power for each enemy border province and rank targets.
    let mut ranked_targets: Vec<(u32, u32, f32)> = front
        .enemy_border_provinces
        .iter()
        .copied()
        .map(|ep| {
            let enemy_power: f32 = divs_in_prov
                .get(&ep)
                .map(|list| {
                    list.iter()
                        .filter(|d| d.owner == front.target_tag && !d.retreating)
                        .map(|d| division_base_power(d))
                        .sum()
                })
                .unwrap_or(0.0);
            let off_dist = dist_to_any_target(ep, &offensive_set, adj);
            (off_dist, ep, enemy_power)
        })
        .collect();

    // Prioritize targets closest to the offensive line, then weakest defense, then lowest ID.
    ranked_targets.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.2.total_cmp(&b.2))
            .then_with(|| a.1.cmp(&b.1))
    });

    // Gather eligible idle friendly divisions standing on the frontline.
    let mut eligible_by_prov: HashMap<u32, Vec<(u32, f32)>> = HashMap::new();
    for &div_id in &army.divisions {
        if ordered_divs.contains(&div_id) {
            continue;
        }
        let Some(div) = div_by_id.get(&div_id) else {
            continue;
        };
        let is_idle = div.path.is_empty() && div.in_combat.is_none() && !div.retreating;
        if !is_idle || !front_set.contains(&div.province) {
            continue;
        }
        let org_ratio = (div.org / div.max_org.max(1.0)).clamp(0.0, 1.0);
        if org_ratio + 1e-5 < min_org || div.strength <= 0.1 {
            continue;
        }
        let plan = army
            .division_planning
            .get(&div_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, MAX_PLANNING);
        let eff_power = division_base_power(div) * (1.0 + plan + leader_atk);
        eligible_by_prov
            .entry(div.province)
            .or_default()
            .push((div_id, eff_power));
    }
    for list in eligible_by_prov.values_mut() {
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    }

    let mut orders = Vec::new();

    for (_, enemy_prov, enemy_power) in ranked_targets {
        // Collect all unused eligible divisions in adjacent friendly frontline provinces.
        let mut adj_attackers: Vec<(u32, f32)> = Vec::new();
        for &(nb, kind) in adj.neighbors_of(enemy_prov) {
            if !is_passable_land(adj, nb, kind) || !front_set.contains(&nb) {
                continue;
            }
            if let Some(list) = eligible_by_prov.get(&nb) {
                for &(div_id, pwr) in list {
                    if !ordered_divs.contains(&div_id) {
                        adj_attackers.push((div_id, pwr));
                    }
                }
            }
        }
        if adj_attackers.is_empty() {
            continue;
        }
        adj_attackers.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let total_attack_power: f32 = adj_attackers.iter().map(|(_, p)| *p).sum();
        if enemy_power <= 1e-6 {
            // Undefended tile: send the strongest adjacent division to walk in & capture.
            let (div_id, _) = adj_attackers[0];
            ordered_divs.insert(div_id);
            orders.push((div_id, enemy_prov));
        } else if total_attack_power + 1e-5 >= enemy_power * min_ratio {
            // Defended tile: commit enough coordinated divisions to achieve the required ratio.
            let mut committed = 0.0f32;
            for (div_id, pwr) in adj_attackers {
                ordered_divs.insert(div_id);
                orders.push((div_id, enemy_prov));
                committed += pwr;
                if committed + 1e-5 >= enemy_power * min_ratio {
                    break;
                }
            }
        }
    }

    orders
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharRole, Character, World};
    use std::path::Path;

    fn make_div(id: u32, owner: &str, province: u32, org_ratio: f32, strength: f32) -> Division {
        let max_org = 60.0;
        Division {
            id,
            owner: owner.to_string(),
            name: format!("{owner} Div {id}"),
            template: "Infantry".to_string(),
            province,
            org: max_org * org_ratio,
            max_org,
            strength,
            manpower: 9_000,
            max_manpower: 9_000,
            equipment_fill: 1.0,
            speed_kmh: 4.0,
            experience: 0.0,
            path: Vec::new(),
            move_progress_hours: 0.0,
            move_required_hours: 0.0,
            in_combat: None,
            retreating: false,
        }
    }

    fn make_general_char(
        id: &str,
        tag: &str,
        kind: &str,
        atk: i64,
        def: i64,
        pln: i64,
        log: i64,
        portrait: &str,
    ) -> Character {
        let mut skills = BTreeMap::new();
        skills.insert("skill".into(), atk.max(def));
        skills.insert("attack_skill".into(), atk);
        skills.insert("defense_skill".into(), def);
        skills.insert("planning_skill".into(), pln);
        skills.insert("logistics_skill".into(), log);

        let mut portraits = BTreeMap::new();
        let mut army_p = BTreeMap::new();
        army_p.insert("large".into(), portrait.to_string());
        portraits.insert("army".into(), army_p);

        Character {
            id: id.to_string(),
            name: id.to_string(),
            tag: tag.to_string(),
            portraits,
            roles: vec![CharRole {
                kind: kind.to_string(),
                skills,
                traits: vec!["brilliant_strategist".into()],
                ..Default::default()
            }],
        }
    }

    /// 3-province border: GER (1, 2, 3) + rear (4) vs POL (11, 12, 13) + deep (14).
    fn sample_border_map() -> (Adjacency, HashMap<u32, String>) {
        let mut adj = Adjacency::new();
        // Friendly front chain + rear
        adj.add_edge(1, 2, EdgeKind::Land);
        adj.add_edge(2, 3, EdgeKind::Land);
        adj.add_edge(4, 1, EdgeKind::Land);
        adj.add_edge(4, 2, EdgeKind::Land);
        // Enemy front chain + deep rear
        adj.add_edge(11, 12, EdgeKind::Land);
        adj.add_edge(12, 13, EdgeKind::Land);
        adj.add_edge(14, 11, EdgeKind::Land);
        adj.add_edge(14, 12, EdgeKind::Land);
        // Cross-border edges
        adj.add_edge(1, 11, EdgeKind::Land);
        adj.add_edge(2, 12, EdgeKind::Land);
        adj.add_edge(3, 13, EdgeKind::Land);

        let mut controllers = HashMap::new();
        for p in [1, 2, 3, 4] {
            controllers.insert(p, "GER".to_string());
        }
        for p in [11, 12, 13, 14] {
            controllers.insert(p, "POL".to_string());
        }
        (adj, controllers)
    }

    #[test]
    fn auto_organize_splits_by_24_cap_and_assigns_ranked_generals() {
        let mut world = World::default();
        let rommel = make_general_char(
            "GER_erwin_rommel",
            "GER",
            "corps_commander",
            5,
            4,
            4,
            3,
            "GFX_portrait_GER_erwin_rommel",
        );
        let guderian = make_general_char(
            "GER_heinz_guderian",
            "GER",
            "corps_commander",
            4,
            3,
            4,
            3,
            "GFX_portrait_GER_heinz_guderian",
        );
        let kluge = make_general_char(
            "GER_gunther_von_kluge",
            "GER",
            "field_marshal",
            3,
            3,
            3,
            2,
            "GFX_portrait_GER_gunther_von_kluge",
        );
        world.characters.insert(rommel.id.clone(), rommel);
        world.characters.insert(guderian.id.clone(), guderian);
        world.characters.insert(kluge.id.clone(), kluge);

        let mut units = UnitManager::new();
        for i in 1..=50u32 {
            units.divisions.push(make_div(i, "GER", 1, 1.0, 1.0));
        }

        let fm = FrontManager::auto_organize_from_units(&world, &units);
        let ger_armies = fm.armies_of("GER");
        assert_eq!(
            ger_armies.len(),
            3,
            "50 divisions should split into 24 + 24 + 2"
        );
        assert_eq!(ger_armies[0].divisions.len(), CORPS_COMMANDER_DIVISIONS_CAP);
        assert_eq!(ger_armies[1].divisions.len(), CORPS_COMMANDER_DIVISIONS_CAP);
        assert_eq!(ger_armies[2].divisions.len(), 2);

        let g0 = ger_armies[0].general.as_ref().expect("1st army general");
        let g1 = ger_armies[1].general.as_ref().expect("2nd army general");
        let g2 = ger_armies[2].general.as_ref().expect("3rd army general");
        assert_eq!(g0.character_id, "GER_erwin_rommel");
        assert_eq!(g0.portrait, "GFX_portrait_GER_erwin_rommel");
        assert_eq!(
            (g0.attack, g0.defense, g0.planning, g0.logistics),
            (5, 4, 4, 3)
        );
        assert_eq!(g1.character_id, "GER_heinz_guderian");
        assert_eq!(g2.character_id, "GER_gunther_von_kluge");
    }

    #[test]
    fn create_frontline_extracts_contiguous_border_and_refreshes_on_capture() {
        let (mut adj, mut controllers) = sample_border_map();
        // Add a disconnected 1-tile enclave that should not merge into the main 3-tile front.
        adj.add_edge(90, 91, EdgeKind::Land);
        controllers.insert(90, "GER".to_string());
        controllers.insert(91, "POL".to_string());

        let mut fm = FrontManager::new();
        let army_id = fm.create_army("GER", "1st Army".into(), vec![1, 2]);
        let count = fm
            .create_frontline(army_id, "POL", &adj, &controllers)
            .expect("frontline created");
        assert_eq!(count, 3);

        let front = fm.army_by_id(army_id).unwrap().frontline.as_ref().unwrap();
        assert_eq!(front.friendly_provinces, vec![1, 2, 3]);
        assert_eq!(front.enemy_border_provinces, vec![11, 12, 13]);

        // Set offensive targets including province 11 and 14.
        fm.set_offensive_line(army_id, vec![11, 14]);

        // Simulate GER capturing province 11 (which touches POL provinces 12 and 14).
        controllers.insert(11, "GER".to_string());
        let units = UnitManager::new();
        fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);

        let front = fm.army_by_id(army_id).unwrap().frontline.as_ref().unwrap();
        // Province 1 no longer borders POL; province 11 now borders POL (12 & 14)!
        assert_eq!(front.friendly_provinces, vec![2, 3, 11]);
        assert_eq!(front.enemy_border_provinces, vec![12, 13, 14]);
        assert_eq!(front.offensive_targets, vec![14]);
    }

    #[test]
    fn planning_bonus_buildup_cap_decay_and_leader_bonuses() {
        let (adj, controllers) = sample_border_map();
        let mut units = UnitManager::new();
        units.divisions.push(make_div(1, "GER", 1, 1.0, 1.0));

        let mut fm = FrontManager::new();
        let army_id = fm.create_army("GER", "1st Army".into(), vec![1]);
        fm.create_frontline(army_id, "POL", &adj, &controllers)
            .unwrap();

        // Day 1: +0.02 planning.
        fm.step_frontlines_day(&adj, &controllers, &units, |_, _| false);
        assert!((fm.raw_planning_for(1) - 0.02).abs() < 1e-5);
        assert!((fm.planning_bonus_for(1) - 0.02).abs() < 1e-5);

        // 20 more days: caps at MAX_PLANNING (0.30).
        for _ in 0..20 {
            fm.step_frontlines_day(&adj, &controllers, &units, |_, _| false);
        }
        assert!((fm.raw_planning_for(1) - MAX_PLANNING).abs() < 1e-5);

        // Assign general with attack=4 (+10%) and defense=3 (+7.5%).
        fm.assign_general(
            army_id,
            GeneralStats {
                character_id: "GER_rommel".into(),
                name: "Erwin Rommel".into(),
                portrait: "GFX_portrait_GER_erwin_rommel".into(),
                attack: 4,
                defense: 3,
                planning: 4,
                logistics: 2,
                traits: vec![],
            },
        );
        assert!((fm.leader_attack_bonus_for(1) - 0.10).abs() < 1e-5);
        assert!((fm.leader_defense_bonus_for(1) - 0.075).abs() < 1e-5);
        assert!((fm.planning_bonus_for(1) - 0.40).abs() < 1e-5);

        // Moving on executing battleplan decays by PLANNING_DECAY (0.01/day).
        fm.toggle_execute(army_id, true);
        units.divisions[0].path = vec![11];
        fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!((fm.raw_planning_for(1) - 0.29).abs() < 1e-5);

        // Manual move while NOT executing decays by PLANNING_DECAY_PLAYER_SPEED (0.03/day).
        fm.toggle_execute(army_id, false);
        fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!((fm.raw_planning_for(1) - 0.26).abs() < 1e-5);
    }

    #[test]
    fn rebalance_moves_off_front_and_surplus_divisions_to_empty_front_tiles() {
        let (adj, controllers) = sample_border_map();
        let mut units = UnitManager::new();
        // Div 1 & Div 2 stacked on front tile 1; Div 3 idle in rear tile 4; tiles 2 & 3 empty.
        units.divisions.push(make_div(1, "GER", 1, 1.0, 1.0));
        units.divisions.push(make_div(2, "GER", 1, 1.0, 1.0));
        units.divisions.push(make_div(3, "GER", 4, 1.0, 1.0));

        let mut fm = FrontManager::new();
        let army_id = fm.create_army("GER", "1st Army".into(), vec![1, 2, 3]);
        fm.create_frontline(army_id, "POL", &adj, &controllers)
            .unwrap();

        let orders = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| false);
        // Div 3 (off-front in rear tile 4) must be ordered to an empty front tile (2 or 3).
        let div3_order = orders.iter().find(|&&(d, _)| d == 3).copied();
        assert!(
            div3_order.is_some(),
            "off-front division 3 should rebalance to frontline"
        );
        assert!(matches!(div3_order.unwrap().1, 2 | 3));

        // One of the two stacked divisions on tile 1 must rebalance to the remaining empty front tile.
        let surplus_order = orders.iter().find(|&&(d, _)| d == 1 || d == 2).copied();
        assert!(
            surplus_order.is_some(),
            "surplus stacked division should cover empty front tile"
        );
        assert_ne!(surplus_order.unwrap().1, div3_order.unwrap().1);
        assert!(matches!(surplus_order.unwrap().1, 2 | 3));
    }

    #[test]
    fn battleplan_execute_modes_cautious_balanced_aggressive() {
        let (adj, controllers) = sample_border_map();

        // Scenario A: 1 vs 1 identical divisions (ratio = 1.0, org = 1.0, no planning).
        let mut units = UnitManager::new();
        units.divisions.push(make_div(1, "GER", 1, 1.0, 1.0));
        units.divisions.push(make_div(2, "GER", 2, 1.0, 1.0));
        units.divisions.push(make_div(3, "GER", 3, 1.0, 1.0));
        units.divisions.push(make_div(101, "POL", 11, 1.0, 1.0));
        units.divisions.push(make_div(102, "POL", 12, 1.0, 1.0));
        units.divisions.push(make_div(103, "POL", 13, 1.0, 1.0));

        let mut fm = FrontManager::new();
        let army_id = fm.create_army("GER", "1st Army".into(), vec![1, 2, 3]);
        fm.create_frontline(army_id, "POL", &adj, &controllers)
            .unwrap();

        // Not executing -> zero attack orders even at war.
        let orders_hold = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            orders_hold.is_empty(),
            "non-executing battleplan must not attack"
        );

        // Executing but NOT at war -> zero attack orders.
        fm.toggle_execute(army_id, true);
        let orders_peace = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| false);
        assert!(
            orders_peace.is_empty(),
            "executing battleplan must not attack at peace"
        );

        // Reset planning to 0 so ratio is strictly 1.0.
        fm.armies[0].division_planning.clear();

        // Cautious (needs >= 1.5x): 1.02x after 1 day planning -> holds.
        fm.set_mode(army_id, BattleplanMode::Cautious);
        let orders_cautious = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            orders_cautious.is_empty(),
            "Cautious should hold at ~1.02x ratio"
        );

        // Balanced (needs >= 1.15x): ~1.04x -> still holds.
        fm.set_mode(army_id, BattleplanMode::Balanced);
        let orders_balanced_low = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            orders_balanced_low.is_empty(),
            "Balanced should hold at ~1.04x ratio"
        );

        // Aggressive (needs >= 0.85x): ~1.06x -> attacks!
        fm.set_mode(army_id, BattleplanMode::Aggressive);
        let orders_aggr = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            !orders_aggr.is_empty(),
            "Aggressive should attack at ~1.06x ratio"
        );
        assert!(orders_aggr
            .iter()
            .all(|&(_, tgt)| [11, 12, 13].contains(&tgt)));

        // Balanced with 25% planning (~1.25x >= 1.15x) -> attacks!
        fm.set_mode(army_id, BattleplanMode::Balanced);
        for d in [1, 2, 3] {
            fm.armies[0].division_planning.insert(d, 0.25);
        }
        let orders_balanced_ok = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            !orders_balanced_ok.is_empty(),
            "Balanced should attack at 1.27x ratio"
        );

        // Cautious with 2 divisions on tile 1 attacking 1 enemy on tile 11 (~2.0x >= 1.5x)
        // vs low-org (0.50 < 0.60) holds, high-org (0.80 >= 0.60) attacks!
        units.divisions.push(make_div(4, "GER", 1, 0.50, 1.0));
        units.divisions[0].org = 60.0 * 0.50; // Div 1 also below 0.60 org
        fm.armies[0].divisions.push(4);
        fm.set_mode(army_id, BattleplanMode::Cautious);
        let orders_low_org = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            !orders_low_org.iter().any(|&(d, _)| d == 1 || d == 4),
            "Cautious must not attack with org < 0.60"
        );

        units.divisions[0].org = 60.0 * 0.90;
        units.divisions.last_mut().unwrap().org = 60.0 * 0.90;
        let orders_cautious_ok = fm.step_frontlines_day(&adj, &controllers, &units, |_, _| true);
        assert!(
            orders_cautious_ok.iter().any(|&(_, tgt)| tgt == 11),
            "Cautious should coordinate attack when 2 high-org divs exceed 1.5x ratio"
        );
    }

    #[test]
    fn army_management_split_merge_transfer_disband_rename() {
        let mut fm = FrontManager::new();
        let a = fm.create_army("GER", "1st Army".into(), vec![1, 2, 3, 4]);
        let b = fm.create_army("GER", "2nd Army".into(), vec![5, 6]);

        // Transfer 3 from A to B.
        assert!(fm.transfer_division(3, a, b));
        assert_eq!(fm.army_by_id(a).unwrap().divisions, vec![1, 2, 4]);
        assert_eq!(fm.army_by_id(b).unwrap().divisions, vec![5, 6, 3]);
        assert!(!fm.transfer_division(3, a, b), "division no longer in A");

        // Split A after 1 division -> new army with [2, 4].
        let c = fm.split_army(a, 1).expect("split");
        assert_eq!(fm.army_by_id(a).unwrap().divisions, vec![1]);
        assert_eq!(fm.army_by_id(c).unwrap().divisions, vec![2, 4]);
        assert!(fm.army_by_id(c).unwrap().name.ends_with("(B)"));

        // Merge C into B, then C disappears.
        assert!(fm.merge_armies(c, b));
        assert!(fm.army_by_id(c).is_none());
        assert_eq!(fm.army_by_id(b).unwrap().divisions, vec![5, 6, 3, 2, 4]);

        // Rename + priority + disband.
        assert!(fm.rename_army(b, "  Panzerarmee  "));
        assert_eq!(fm.army_by_id(b).unwrap().name, "Panzerarmee");
        assert!(!fm.rename_army(b, "   "));
        assert!(fm.set_reinforce_priority(b, 9));
        assert_eq!(fm.army_by_id(b).unwrap().reinforce_priority, 2);
        assert!(fm.prioritize_division(b, 4));
        assert_eq!(fm.army_by_id(b).unwrap().divisions[0], 4);
        assert!(fm.disband_army(b));
        assert!(fm.army_by_id(b).is_none());
    }

    #[test]
    fn order_tools_drive_offensive_line_targets() {
        let (adj, controllers) = sample_border_map();
        let mut fm = FrontManager::new();
        let army_id = fm.create_army("GER", "1st Army".into(), vec![1, 2, 3]);
        fm.create_frontline(army_id, "POL", &adj, &controllers)
            .unwrap();

        let n = fm.set_order_tool(army_id, OrderTool::OffensiveLine);
        let front = fm.army_by_id(army_id).unwrap().frontline.as_ref().unwrap();
        assert_eq!(n, 3);
        assert_eq!(front.offensive_targets, vec![11, 12, 13]);
        assert_eq!(front.order_tool, OrderTool::OffensiveLine);

        fm.set_order_tool(army_id, OrderTool::Spearhead);
        let front = fm.army_by_id(army_id).unwrap().frontline.as_ref().unwrap();
        assert_eq!(front.offensive_targets.len(), 1);
        assert_eq!(front.order_tool, OrderTool::Spearhead);

        fm.set_order_tool(army_id, OrderTool::GarrisonArea);
        let front = fm.army_by_id(army_id).unwrap().frontline.as_ref().unwrap();
        assert_eq!(front.offensive_targets, vec![1, 2, 3]);
        assert_eq!(front.order_tool, OrderTool::GarrisonArea);

        fm.toggle_execute(army_id, true);
        fm.set_order_tool(army_id, OrderTool::FallbackLine);
        let front = fm.army_by_id(army_id).unwrap().frontline.as_ref().unwrap();
        assert!(front.offensive_targets.is_empty());
        assert!(!front.executing, "fallback line halts execution");
        assert_eq!(OrderTool::from_key("blitz"), Some(OrderTool::Spearhead));
        assert_eq!(OrderTool::OffensiveLine.next(), OrderTool::Spearhead);
    }

    #[test]
    fn assign_general_by_id_and_next_cycles_available_commanders() {
        let mut world = World::default();
        for (id, atk) in [("GER_a", 5i64), ("GER_b", 3), ("GER_c", 2)] {
            let ch = make_general_char(id, "GER", "corps_commander", atk, atk, atk, atk, "");
            world.characters.insert(ch.id.clone(), ch);
        }
        let mut fm = FrontManager::new();
        let a = fm.create_army("GER", "1st Army".into(), vec![1]);
        let b = fm.create_army("GER", "2nd Army".into(), vec![2]);

        assert_eq!(FrontManager::generals_for_country(&world, "GER").len(), 3);
        assert!(fm.assign_general_by_id(&world, a, "GER_b"));
        assert_eq!(
            fm.army_by_id(a)
                .unwrap()
                .general
                .as_ref()
                .unwrap()
                .character_id,
            "GER_b"
        );
        assert!(!fm.assign_general_by_id(&world, a, "POL_nobody"));

        // B gets the highest-ranked general still unassigned (GER_a).
        let next = fm.assign_next_general(&world, b).expect("general");
        assert_eq!(next, "GER_a");
    }

    #[test]
    fn real_hoi4_1936_auto_organize_generals_and_armies() {
        let Ok(game_dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let root = Path::new(&game_dir);
        if !root.join("common/characters").is_dir() {
            return;
        }
        let world = World::load_for_gui(root).expect("load HOI4 world");
        let units = UnitManager::spawn_from_world(&world);
        let fm = FrontManager::auto_organize_from_units(&world, &units);

        let ger_armies = fm.armies_of("GER");
        assert!(!ger_armies.is_empty(), "GER should have 1936 armies");
        assert!(
            ger_armies
                .iter()
                .all(|a| !a.divisions.is_empty()
                    && a.divisions.len() <= CORPS_COMMANDER_DIVISIONS_CAP),
            "every army must obey the 24-division cap"
        );
        let first_gen = ger_armies[0]
            .general
            .as_ref()
            .expect("GER 1st Army should have a historical general");
        assert!(!first_gen.character_id.is_empty());
        assert!(!first_gen.portrait.is_empty());
        assert!(first_gen.attack >= 1 && first_gen.defense >= 1);
    }
}
