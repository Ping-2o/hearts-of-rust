//! Runtime land divisions, movement execution, and live province/state occupation.
//!
//! Grounded in shipped game data (`common/defines/00_defines.lua`,
//! `common/terrain/00_terrain.txt`, `common/units/*.txt`, `history/units/*.txt`)
//! and binary define globals (`hoi4` Mach-O x86_64, SHA-256 `5911cc…dea1`):
//!
//! * `NGame::MAP_SCALE_PIXEL_TO_KM = 7.114` (`00_defines.lua:6`, `0x103423b98`)
//! * `NMilitary::SLOWEST_SPEED = 4.0` (`00_defines.lua:946`)
//! * `NMilitary::RETREAT_SPEED_FACTOR = 0.25` (`00_defines.lua:1080`)
//! * `NMilitary::HOURLY_ORG_MOVEMENT_IMPACT = -0.2` (`00_defines.lua:803`, `0x10342c568`)
//! * Base idle organization recovery: `+0.25` / hour up to `max_org`.

use std::collections::{BTreeSet, HashMap};

use crate::{DivisionTemplate, Oob, OobKind, World};

/// Unique runtime identifier for an active land division.
pub type DivisionId = u32;

/// `NGame::MAP_SCALE_PIXEL_TO_KM` (`00_defines.lua:6`, `0x103423b98`).
pub const MAP_SCALE_PIXEL_TO_KM: f32 = 7.114;

/// `NMilitary::SLOWEST_SPEED` (`00_defines.lua:946`) — base foot infantry speed in km/h.
pub const SLOWEST_SPEED_KMH: f32 = 4.0;

/// `NMilitary::RETREAT_SPEED_FACTOR` (`00_defines.lua:1080`) — +25% speed bonus when retreating.
pub const RETREAT_SPEED_FACTOR: f32 = 0.25;

/// `NMilitary::HOURLY_ORG_MOVEMENT_IMPACT` (`00_defines.lua:803`, `0x10342c568`).
pub const HOURLY_ORG_MOVEMENT_IMPACT: f32 = -0.2;

/// Base organization recovered per hour by an idle division not in combat.
pub const BASE_ORG_RECOVERY_PER_HOUR: f32 = 0.25;

/// One active land division on the campaign map.
#[derive(Clone, Debug, PartialEq)]
pub struct Division {
    pub id: DivisionId,
    /// Country tag (e.g. `"GER"`, `"ITA"`, `"ETH"`).
    pub owner: String,
    pub name: String,
    pub template: String,
    pub province: u32,
    pub org: f32,
    pub max_org: f32,
    /// HP / strength ratio in `0.0..=1.0`.
    pub strength: f32,
    pub manpower: u32,
    pub max_manpower: u32,
    /// Equipment fulfillment ratio in `0.0..=1.0`.
    pub equipment_fill: f32,
    /// Base land movement speed in km/h (determined by slowest line battalion).
    pub speed_kmh: f32,
    /// Unit experience factor in `0.0..=1.0`.
    pub experience: f32,
    /// Queued province IDs to march through (front = next target province).
    pub path: Vec<u32>,
    pub move_progress_hours: f32,
    pub move_required_hours: f32,
    /// Active land battle ID if currently locked in combat.
    pub in_combat: Option<u32>,
    pub retreating: bool,
}

/// Emitted when a moving division tries to enter a province containing hostile units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CombatTrigger {
    pub attacker: DivisionId,
    pub from: u32,
    pub target: u32,
}

/// Emitted when a division enters a hostile-controlled province and flips its controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvinceCaptured {
    pub province: u32,
    pub old_controller: String,
    pub new_controller: String,
}

/// Emitted when capturing provinces flips a state's majority controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateCaptured {
    pub state_id: i64,
    pub old_controller: String,
    pub new_controller: String,
}

/// Emitted when a division completes a step into its next province.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DivisionArrived {
    pub division_id: DivisionId,
    pub from: u32,
    pub to: u32,
}

/// Hourly movement & occupation summary returned by [`UnitManager::step_movement_hour`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MovementHourReport {
    pub combat_triggers: Vec<CombatTrigger>,
    pub captures: Vec<ProvinceCaptured>,
    pub state_captures: Vec<StateCaptured>,
    pub arrivals: Vec<DivisionArrived>,
    /// Retreating divisions destroyed on arrival because the retreat
    /// province was hostile-controlled or occupied (overrun).
    pub overruns: Vec<DivisionId>,
}

/// Derived base stats for a [`DivisionTemplate`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemplateStats {
    pub speed_kmh: f32,
    pub max_org: f32,
    pub max_manpower: u32,
}

/// Terrain `movement_cost` multiplier from `common/terrain/00_terrain.txt`.
pub fn terrain_movement_cost(terrain: &str) -> f32 {
    match terrain {
        "plains" => 1.0,
        "desert" => 1.05,
        "urban" => 1.2,
        "forest" | "hills" | "jungle" => 1.5,
        "mountain" | "marsh" => 2.0,
        _ => 1.0,
    }
}

/// Base movement speed (km/h) for a HOI4 subunit type (`common/units/*.txt` & `00_defines.lua`).
pub fn subunit_base_speed_kmh(unit_type: &str) -> f32 {
    match unit_type {
        "cavalry" | "camelry" | "bicycle_battalion" => 6.4,
        "motorized"
        | "mechanized"
        | "amphibious_mechanized"
        | "mot_artillery_brigade"
        | "mot_anti_tank_brigade"
        | "mot_anti_air_brigade"
        | "mot_rocket_artillery_brigade"
        | "motorized_rocket_brigade" => 12.0,
        "light_armor"
        | "light_sp_artillery_brigade"
        | "light_tank_destroyer_brigade"
        | "light_sp_anti_air_brigade"
        | "armored_car" => 10.0,
        "medium_armor"
        | "medium_sp_artillery_brigade"
        | "medium_tank_destroyer_brigade"
        | "medium_sp_anti_air_brigade"
        | "modern_armor"
        | "amphibious_armor" => 8.0,
        "heavy_armor"
        | "heavy_sp_artillery_brigade"
        | "heavy_tank_destroyer_brigade"
        | "heavy_sp_anti_air_brigade" => 5.0,
        // Foot infantry, mountaineers, marines, paratroopers, militia, line artillery, etc.
        _ => SLOWEST_SPEED_KMH,
    }
}

/// Base `max_organisation` for a HOI4 subunit type (`common/units/*.txt`).
pub fn subunit_base_max_org(unit_type: &str) -> f32 {
    match unit_type {
        "mountaineers" | "marine" | "marines" | "paratrooper" | "paratroopers" | "cavalry"
        | "camelry" => 70.0,
        "infantry" | "motorized" | "mechanized" | "bicycle_battalion" | "amphibious_mechanized" => {
            60.0
        }
        "militia" | "irregular_infantry" | "penal_battalion" => 45.0,
        "light_armor"
        | "medium_armor"
        | "heavy_armor"
        | "super_heavy_armor"
        | "modern_armor"
        | "amphibious_armor" => 10.0,
        "armored_car" => 20.0,
        "artillery_brigade"
        | "mot_artillery_brigade"
        | "anti_tank_brigade"
        | "mot_anti_tank_brigade"
        | "anti_air_brigade"
        | "mot_anti_air_brigade"
        | "rocket_artillery_brigade"
        | "mot_rocket_artillery_brigade"
        | "artillery"
        | "anti_tank"
        | "anti_air"
        | "rocket_artillery" => 0.0,
        "engineer"
        | "recon"
        | "mot_recon"
        | "armored_car_recon"
        | "light_tank_recon"
        | "signal_company"
        | "maintenance_company"
        | "logistics_company"
        | "field_hospital"
        | "military_police" => 20.0,
        _ => 50.0,
    }
}

/// Default manpower per battalion when `world.subunits` is not populated.
pub fn subunit_default_manpower(unit_type: &str) -> u32 {
    match unit_type {
        "infantry"
        | "mountaineers"
        | "marine"
        | "marines"
        | "paratrooper"
        | "paratroopers"
        | "cavalry"
        | "camelry"
        | "bicycle_battalion"
        | "motorized"
        | "mechanized"
        | "amphibious_mechanized"
        | "militia"
        | "irregular_infantry"
        | "penal_battalion" => 1000,
        "engineer"
        | "artillery"
        | "anti_tank"
        | "anti_air"
        | "rocket_artillery"
        | "military_police" => 300,
        _ => 500,
    }
}

/// Compute division speed (slowest line battalion), average `max_org`, and total
/// manpower from a [`DivisionTemplate`] and `world.subunits`.
pub fn compute_template_stats(template: &DivisionTemplate, world: &World) -> TemplateStats {
    let speed_kmh = if template.regiments.is_empty() {
        SLOWEST_SPEED_KMH
    } else {
        template
            .regiments
            .iter()
            .map(|s| subunit_base_speed_kmh(&s.unit_type))
            .fold(f32::INFINITY, f32::min)
            .max(1.0)
    };

    let mut org_sum = 0.0f32;
    let mut battalion_count = 0u32;
    let mut max_manpower = 0u32;
    for slot in template.regiments.iter().chain(template.support.iter()) {
        org_sum += subunit_base_max_org(&slot.unit_type);
        battalion_count += 1;
        let mp = world
            .subunits
            .get(&slot.unit_type)
            .and_then(|su| su.manpower)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or_else(|| subunit_default_manpower(&slot.unit_type));
        max_manpower = max_manpower.saturating_add(mp);
    }
    let max_org = if battalion_count > 0 {
        (org_sum / battalion_count as f32).max(10.0)
    } else {
        60.0
    };
    if max_manpower == 0 {
        max_manpower = 9_000;
    }

    TemplateStats {
        speed_kmh,
        max_org,
        max_manpower,
    }
}

/// Effective movement hours for a single hop of `dist_km` at `speed_kmh`.
#[inline]
pub fn required_move_hours(dist_km: f32, speed_kmh: f32, retreating: bool) -> f32 {
    let mult = if retreating {
        1.0 + RETREAT_SPEED_FACTOR
    } else {
        1.0
    };
    let eff_speed = (speed_kmh.max(0.5)) * mult;
    (dist_km.max(0.0) / eff_speed).max(1.0)
}

/// Resolve a country's canonical 1936 land OOB from `world.countries` + `world.oobs`.
fn resolve_1936_army_oob<'a>(world: &'a World, tag: &str) -> Option<&'a Oob> {
    if let Some(country) = world.countries.get(tag) {
        for r in &country.oobs {
            if !matches!(r.kind, OobKind::Army | OobKind::Legacy) {
                continue;
            }
            if r.name.contains("1939") {
                continue;
            }
            if let Some(oob) = world.oobs.get(&r.name) {
                if !oob.divisions.is_empty() {
                    return Some(oob);
                }
            }
        }
    }

    // Many majors (GER, ITA, SOV, ENG, FRA, USA, JAP, POL, ...) wrap `set_oob = "<TAG>_1936"`
    // inside `if = { limit = { NOT = { has_dlc = "No Step Back" } } ... }`.
    let base_stem = format!("{tag}_1936");
    if let Some(oob) = world.oobs.get(&base_stem) {
        if !oob.divisions.is_empty() {
            return Some(oob);
        }
    }

    // Fallback for tags that ship only a DLC-qualified 1936 land OOB (e.g. BEL_WW_1936, AFG_1936_nsb).
    let prefix = format!("{tag}_");
    let mut candidates: Vec<&Oob> = world
        .oobs
        .iter()
        .filter(|(name, oob)| {
            if oob.divisions.is_empty() || !name.starts_with(&prefix) || !name.contains("1936") {
                return false;
            }
            let lower = name.to_ascii_lowercase();
            !lower.contains("_air")
                && !lower.contains("_naval")
                && !lower.contains("1939")
                && !lower.contains("civil_war")
                && !lower.contains("revolt")
                && !lower.contains("uprising")
        })
        .map(|(_, oob)| oob)
        .collect();
    candidates.sort_by(|a, b| a.name.len().cmp(&b.name.len()).then_with(|| a.name.cmp(&b.name)));
    candidates.into_iter().next()
}

/// Manages all live land divisions and province/state occupation controllers.
#[derive(Clone, Debug, Default)]
pub struct UnitManager {
    pub divisions: Vec<Division>,
    pub next_id: DivisionId,
    /// Live province-level controller tag (`province_id -> country_tag`).
    pub province_controllers: HashMap<u32, String>,
    /// Live state-level controller tag (`state_id -> country_tag`).
    pub state_controllers: HashMap<i64, String>,
    /// Fast reverse lookup from province ID to owning state ID.
    province_to_state: HashMap<u32, i64>,
}

impl UnitManager {
    pub fn new() -> Self {
        Self {
            divisions: Vec::new(),
            next_id: 1,
            province_controllers: HashMap::new(),
            state_controllers: HashMap::new(),
            province_to_state: HashMap::new(),
        }
    }

    /// Spawn all 1936 OOB land divisions from `world.countries` + `world.oobs`
    /// and initialize live `province_controllers` / `state_controllers` from `world.states`.
    pub fn spawn_from_world(world: &World) -> Self {
        let mut mgr = Self::new();

        // Initialize province & state controllers from 1936 state owners.
        let mut active_tags: BTreeSet<String> = BTreeSet::new();
        for (&state_id, st) in &world.states {
            if let Some(owner) = &st.owner {
                active_tags.insert(owner.clone());
                mgr.state_controllers.insert(state_id, owner.clone());
                for &pid in &st.provinces {
                    if let Ok(p) = u32::try_from(pid) {
                        mgr.province_controllers.insert(p, owner.clone());
                        mgr.province_to_state.insert(p, state_id);
                    }
                }
            }
        }

        // In synthetic test worlds without states, fall back to all registered countries.
        if active_tags.is_empty() {
            for tag in world.countries.keys() {
                active_tags.insert(tag.clone());
            }
        }

        // Global template lookup across all OOBs (union resolution scope).
        let mut global_templates: HashMap<&str, &DivisionTemplate> = HashMap::new();
        for oob in world.oobs.values() {
            for tpl in &oob.templates {
                global_templates.entry(tpl.name.as_str()).or_insert(tpl);
            }
        }

        let default_stats = TemplateStats {
            speed_kmh: SLOWEST_SPEED_KMH,
            max_org: 60.0,
            max_manpower: 9_000,
        };

        for tag in active_tags {
            let Some(oob) = resolve_1936_army_oob(world, &tag) else {
                continue;
            };
            let local_templates: HashMap<&str, &DivisionTemplate> = oob
                .templates
                .iter()
                .map(|t| (t.name.as_str(), t))
                .collect();

            for (idx, spawn) in oob.divisions.iter().enumerate() {
                let Some(loc) = spawn.location.and_then(|p| u32::try_from(p).ok()) else {
                    continue;
                };
                if loc == 0 {
                    continue;
                }
                let tpl = local_templates
                    .get(spawn.template.as_str())
                    .copied()
                    .or_else(|| global_templates.get(spawn.template.as_str()).copied());
                let stats = tpl
                    .map(|t| compute_template_stats(t, world))
                    .unwrap_or(default_stats);

                let name = if let Some(literal) = spawn.name.as_deref().filter(|s| !s.is_empty()) {
                    literal.to_owned()
                } else if let Some(order) = spawn.name_order {
                    format!("{order}. {}", spawn.template)
                } else {
                    format!("{} #{}", spawn.template, idx + 1)
                };

                let exp = spawn.experience.unwrap_or(0.0).clamp(0.0, 1.0) as f32;
                let id = mgr.next_id;
                mgr.next_id += 1;
                mgr.divisions.push(Division {
                    id,
                    owner: tag.clone(),
                    name,
                    template: spawn.template.clone(),
                    province: loc,
                    org: stats.max_org,
                    max_org: stats.max_org,
                    strength: 1.0,
                    manpower: stats.max_manpower,
                    max_manpower: stats.max_manpower,
                    equipment_fill: 1.0,
                    speed_kmh: stats.speed_kmh,
                    experience: exp,
                    path: Vec::new(),
                    move_progress_hours: 0.0,
                    move_required_hours: 0.0,
                    in_combat: None,
                    retreating: false,
                });
            }
        }

        mgr
    }

    /// Add a division manually (assigning a fresh [`DivisionId`]) and return its ID.
    pub fn spawn_division(&mut self, mut div: Division) -> DivisionId {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        div.id = id;
        self.divisions.push(div);
        id
    }

    pub fn division(&self, div_id: DivisionId) -> Option<&Division> {
        self.divisions.iter().find(|d| d.id == div_id)
    }

    pub fn division_mut(&mut self, div_id: DivisionId) -> Option<&mut Division> {
        self.divisions.iter_mut().find(|d| d.id == div_id)
    }

    /// Assign a movement path to `div_id` and compute travel time for its first hop.
    pub fn order_move(
        &mut self,
        div_id: DivisionId,
        path: Vec<u32>,
        dist_km_fn: impl Fn(u32, u32) -> f32,
    ) -> Result<(), String> {
        let div = self
            .divisions
            .iter_mut()
            .find(|d| d.id == div_id)
            .ok_or_else(|| format!("division {div_id} not found"))?;
        if div.in_combat.is_some() && !div.retreating {
            return Err(format!("division {div_id} is locked in combat"));
        }
        if path.is_empty() {
            div.path.clear();
            div.move_progress_hours = 0.0;
            div.move_required_hours = 0.0;
            return Ok(());
        }
        let next_prov = path[0];
        let req = required_move_hours(dist_km_fn(div.province, next_prov), div.speed_kmh, div.retreating);
        div.path = path;
        div.move_progress_hours = 0.0;
        div.move_required_hours = req;
        Ok(())
    }

    /// Cancel any active movement order for `div_id`.
    pub fn cancel_move(&mut self, div_id: DivisionId) {
        if let Some(div) = self.division_mut(div_id) {
            div.path.clear();
            div.move_progress_hours = 0.0;
            div.move_required_hours = 0.0;
        }
    }

    /// All divisions currently located in `prov`.
    pub fn divisions_in_province(&self, prov: u32) -> Vec<&Division> {
        self.divisions
            .iter()
            .filter(|d| d.province == prov)
            .collect()
    }

    /// All divisions owned by country `tag`.
    pub fn divisions_of(&self, tag: &str) -> Vec<&Division> {
        self.divisions.iter().filter(|d| d.owner == tag).collect()
    }

    /// Current live controller tag of province `prov`.
    pub fn controller_of(&self, prov: u32) -> Option<&str> {
        self.province_controllers.get(&prov).map(String::as_str)
    }

    /// Current live majority controller tag of state `state_id`.
    pub fn state_controller_of(&self, state_id: i64) -> Option<&str> {
        self.state_controllers.get(&state_id).map(String::as_str)
    }

    /// Advance all divisions by 1 simulation hour:
    ///
    /// * Moving divisions not locked in combat check whether `path[0]` holds
    ///   hostile divisions (`is_hostile`); if so, emit [`CombatTrigger`] instead
    ///   of walking through.
    /// * Otherwise advance `move_progress_hours += 1.0`. On arrival, update
    ///   `province`, pop `path[0]`, flip hostile `province_controllers[next]`
    ///   to `div.owner`, emit [`ProvinceCaptured`], and update
    ///   `state_controllers[state_id]` when the captor controls a majority of
    ///   the state's provinces.
    /// * Idle divisions not in combat recover `+0.25` organization/hour up to
    ///   `max_org`.
    pub fn step_movement_hour(
        &mut self,
        world: &mut World,
        is_hostile: impl Fn(&str, &str) -> bool,
        dist_km_fn: impl Fn(u32, u32) -> f32,
    ) -> MovementHourReport {
        let mut report = MovementHourReport::default();
        let mut overrun_ids: Vec<DivisionId> = Vec::new();

        for idx in 0..self.divisions.len() {
            if self.divisions[idx].in_combat.is_some() {
                continue;
            }
            if self.divisions[idx].path.is_empty() {
                let div = &mut self.divisions[idx];
                div.org = (div.org + BASE_ORG_RECOVERY_PER_HOUR).min(div.max_org);
                continue;
            }

            let div_id = self.divisions[idx].id;
            let div_owner = self.divisions[idx].owner.clone();
            let from_prov = self.divisions[idx].province;
            let next_prov = self.divisions[idx].path[0];
            let retreating = self.divisions[idx].retreating;

            // Check whether any non-retreating hostile division currently occupies `next_prov`.
            if !retreating {
                let blocked_by_hostile = self.divisions.iter().any(|other| {
                    other.id != div_id
                        && other.province == next_prov
                        && !other.retreating
                        && is_hostile(&div_owner, &other.owner)
                });
                if blocked_by_hostile {
                    report.combat_triggers.push(CombatTrigger {
                        attacker: div_id,
                        from: from_prov,
                        target: next_prov,
                    });
                    continue;
                }
            }

            // Advance hourly movement progress.
            let arrived = {
                let div = &mut self.divisions[idx];
                if div.move_required_hours <= 0.0 {
                    div.move_required_hours =
                        required_move_hours(dist_km_fn(from_prov, next_prov), div.speed_kmh, retreating);
                }
                div.move_progress_hours += 1.0;
                div.move_progress_hours >= div.move_required_hours
            };

            if !arrived {
                continue;
            }

            // Enter `next_prov` and queue up the next hop if any remains.
            {
                let div = &mut self.divisions[idx];
                div.province = next_prov;
                div.path.remove(0);
                div.move_progress_hours = 0.0;
                if let Some(&upcoming) = div.path.first() {
                    div.move_required_hours = required_move_hours(
                        dist_km_fn(div.province, upcoming),
                        div.speed_kmh,
                        div.retreating,
                    );
                } else {
                    div.move_required_hours = 0.0;
                    div.retreating = false;
                }
            }
            // A retreating division that reaches a hostile-controlled or
            // enemy-occupied province is overrun, not an arrival (and it
            // never captures the province).
            let hostile_ctrl = self
                .province_controllers
                .get(&next_prov)
                .filter(|ctrl| ctrl.as_str() != div_owner.as_str() && is_hostile(&div_owner, ctrl))
                .cloned();
            let hostile_unit = retreating
                && self.divisions.iter().any(|other| {
                    other.id != div_id
                        && other.province == next_prov
                        && !other.retreating
                        && is_hostile(&div_owner, &other.owner)
                });
            if retreating && (hostile_ctrl.is_some() || hostile_unit) {
                overrun_ids.push(div_id);
                report.overruns.push(div_id);
                continue;
            }
            report.arrivals.push(DivisionArrived {
                division_id: div_id,
                from: from_prov,
                to: next_prov,
            });

            // Capture hostile province and check majority state control.
            if let Some(old_controller) = hostile_ctrl {
                self.province_controllers.insert(next_prov, div_owner.clone());
                report.captures.push(ProvinceCaptured {
                    province: next_prov,
                    old_controller,
                    new_controller: div_owner.clone(),
                });

                // Resolve owning state and recompute majority controller.
                let state_id = self.province_to_state.get(&next_prov).copied().or_else(|| {
                    let target_i64 = next_prov as i64;
                    world
                        .states
                        .iter()
                        .find(|(_, s)| s.provinces.contains(&target_i64))
                        .map(|(&sid, _)| sid)
                });
                if let Some(sid) = state_id {
                    self.province_to_state.insert(next_prov, sid);
                    if let Some(st) = world.states.get(&sid) {
                        let total = st.provinces.len();
                        let owned_by_captor = st
                            .provinces
                            .iter()
                            .filter(|&&pid| {
                                u32::try_from(pid)
                                    .ok()
                                    .and_then(|p| self.province_controllers.get(&p))
                                    .map(|c| c.as_str() == div_owner.as_str())
                                    .unwrap_or(false)
                            })
                            .count();
                        if total > 0 && owned_by_captor * 2 > total {
                            let prev_state_ctrl = self
                                .state_controllers
                                .get(&sid)
                                .cloned()
                                .or_else(|| st.owner.clone())
                                .unwrap_or_default();
                            if prev_state_ctrl != div_owner {
                                self.state_controllers.insert(sid, div_owner.clone());
                                report.state_captures.push(StateCaptured {
                                    state_id: sid,
                                    old_controller: prev_state_ctrl,
                                    new_controller: div_owner,
                                });
                            }
                        }
                    }
                }
            }
        }

        if !overrun_ids.is_empty() {
            self.divisions.retain(|d| !overrun_ids.contains(&d.id));
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, OobRef, Slot, State};

    fn make_slot(unit_type: &str) -> Slot {
        Slot {
            unit_type: unit_type.to_owned(),
            x: 0,
            y: 0,
        }
    }

    fn synthetic_world() -> World {
        let mut w = World::default();

        // State 10 (GER): provinces 1, 2
        w.states.insert(
            10,
            State {
                id: 10,
                name: "STATE_10".into(),
                owner: Some("GER".into()),
                provinces: vec![1, 2],
                ..Default::default()
            },
        );
        // State 20 (POL): provinces 3, 4, 5
        w.states.insert(
            20,
            State {
                id: 20,
                name: "STATE_20".into(),
                owner: Some("POL".into()),
                provinces: vec![3, 4, 5],
                ..Default::default()
            },
        );

        w.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                oobs: vec![OobRef {
                    kind: OobKind::Army,
                    name: "GER_1936".into(),
                }],
                ..Default::default()
            },
        );
        w.countries.insert(
            "POL".into(),
            Country {
                tag: "POL".into(),
                name: "Poland".into(),
                oobs: vec![OobRef {
                    kind: OobKind::Army,
                    name: "POL_1936".into(),
                }],
                ..Default::default()
            },
        );

        let ger_oob = Oob {
            name: "GER_1936".into(),
            templates: vec![
                DivisionTemplate {
                    name: "Infanterie".into(),
                    regiments: vec![make_slot("infantry"), make_slot("infantry")],
                    support: vec![make_slot("engineer")],
                    ..Default::default()
                },
                DivisionTemplate {
                    name: "Motorized".into(),
                    regiments: vec![make_slot("motorized"), make_slot("motorized")],
                    support: vec![make_slot("artillery")],
                    ..Default::default()
                },
                DivisionTemplate {
                    name: "Cavalry".into(),
                    regiments: vec![make_slot("cavalry"), make_slot("motorized")],
                    ..Default::default()
                },
            ],
            divisions: vec![
                crate::oob::Division {
                    name: Some("1. Infanterie".into()),
                    template: "Infanterie".into(),
                    location: Some(1),
                    experience: Some(0.3),
                    ..Default::default()
                },
                crate::oob::Division {
                    name: None,
                    name_order: Some(2),
                    template: "Motorized".into(),
                    location: Some(2),
                    experience: Some(0.2),
                },
                crate::oob::Division {
                    name: Some("1. Kavallerie".into()),
                    template: "Cavalry".into(),
                    location: Some(2),
                    experience: Some(0.1),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let pol_oob = Oob {
            name: "POL_1936".into(),
            templates: vec![DivisionTemplate {
                name: "Dywizja".into(),
                regiments: vec![make_slot("infantry"), make_slot("infantry")],
                ..Default::default()
            }],
            divisions: vec![crate::oob::Division {
                name: Some("1. Dywizja".into()),
                template: "Dywizja".into(),
                location: Some(5),
                experience: Some(0.15),
                ..Default::default()
            }],
            ..Default::default()
        };
        w.oobs.insert("GER_1936".into(), ger_oob);
        w.oobs.insert("POL_1936".into(), pol_oob);
        w
    }

    #[test]
    fn retreating_into_hostile_province_is_overrun_not_captured() {
        let mut w = synthetic_world();
        let mut mgr = UnitManager::spawn_from_world(&w);
        let div_id = mgr
            .divisions
            .iter()
            .find(|d| d.owner == "GER" && d.province == 1)
            .unwrap()
            .id;
        {
            let div = mgr.division_mut(div_id).unwrap();
            div.path = vec![3];
            div.retreating = true;
            div.move_progress_hours = 0.0;
            div.move_required_hours = 0.5;
        }
        let is_hostile = |a: &str, b: &str| {
            (a == "GER" && b == "POL") || (a == "POL" && b == "GER")
        };
        let r = mgr.step_movement_hour(&mut w, is_hostile, |_, _| 24.0);
        assert!(r.overruns.contains(&div_id), "retreat into POL province is an overrun");
        assert!(mgr.division(div_id).is_none(), "overrun division is destroyed");
        assert!(
            !r.arrivals.iter().any(|a| a.division_id == div_id),
            "an overrun retreat is not reported as an arrival"
        );
        assert_eq!(mgr.controller_of(3), Some("POL"), "a retreat never captures");
    }

    #[test]
    fn spawns_oob_with_template_speeds_manpower_and_controllers() {
        let w = synthetic_world();
        let mgr = UnitManager::spawn_from_world(&w);

        assert_eq!(mgr.divisions.len(), 4);
        assert_eq!(mgr.divisions_of("GER").len(), 3);
        assert_eq!(mgr.divisions_of("POL").len(), 1);
        assert_eq!(mgr.controller_of(1), Some("GER"));
        assert_eq!(mgr.controller_of(3), Some("POL"));
        assert_eq!(mgr.state_controller_of(20), Some("POL"));

        let inf = mgr.divisions.iter().find(|d| d.name == "1. Infanterie").unwrap();
        assert!((inf.speed_kmh - 4.0).abs() < 1e-4);
        assert_eq!(inf.max_manpower, 2300);

        let mot = mgr.divisions.iter().find(|d| d.name == "2. Motorized").unwrap();
        // Support artillery does NOT slow down motorized regiments
        assert!((mot.speed_kmh - 12.0).abs() < 1e-4);

        let cav = mgr.divisions.iter().find(|d| d.name == "1. Kavallerie").unwrap();
        // Slowest line regiment: min(cavalry 6.4, motorized 12.0) = 6.4
        assert!((cav.speed_kmh - 6.4).abs() < 1e-4);
    }

    #[test]
    fn movement_captures_provinces_and_flips_state_majority() {
        let mut w = synthetic_world();
        let mut mgr = UnitManager::spawn_from_world(&w);
        let mot_id = mgr.divisions.iter().find(|d| d.name == "2. Motorized").unwrap().id;
        let is_hostile = |a: &str, b: &str| (a == "GER" && b == "POL") || (a == "POL" && b == "GER");
        // 24 km per hop at 12 km/h = 2 hours per province
        let dist = |_, _| 24.0f32;

        mgr.order_move(mot_id, vec![3, 4], dist).unwrap();
        assert_eq!(mgr.division(mot_id).unwrap().move_required_hours, 2.0);

        // Hour 1: still moving
        let r1 = mgr.step_movement_hour(&mut w, is_hostile, dist);
        assert!(r1.arrivals.is_empty());
        assert!(r1.captures.is_empty());
        assert_eq!(mgr.division(mot_id).unwrap().province, 2);

        // Hour 2: arrives in province 3 (1/3 of state 20 -> state still POL)
        let r2 = mgr.step_movement_hour(&mut w, is_hostile, dist);
        assert_eq!(r2.arrivals.len(), 1);
        assert_eq!(r2.captures.len(), 1);
        assert_eq!(r2.captures[0].province, 3);
        assert_eq!(r2.captures[0].old_controller, "POL");
        assert_eq!(r2.captures[0].new_controller, "GER");
        assert!(r2.state_captures.is_empty());
        assert_eq!(mgr.controller_of(3), Some("GER"));
        assert_eq!(mgr.state_controller_of(20), Some("POL"));

        // Hours 3-4: arrives in province 4 (2/3 of state 20 -> state flips to GER!)
        mgr.step_movement_hour(&mut w, is_hostile, dist);
        let r4 = mgr.step_movement_hour(&mut w, is_hostile, dist);
        assert_eq!(r4.captures.len(), 1);
        assert_eq!(r4.captures[0].province, 4);
        assert_eq!(r4.state_captures.len(), 1);
        assert_eq!(r4.state_captures[0].state_id, 20);
        assert_eq!(r4.state_captures[0].new_controller, "GER");
        assert_eq!(mgr.state_controller_of(20), Some("GER"));
        assert!(mgr.division(mot_id).unwrap().path.is_empty());
    }

    #[test]
    fn hostile_occupied_province_emits_combat_trigger_and_blocks_entry() {
        let mut w = synthetic_world();
        let mut mgr = UnitManager::spawn_from_world(&w);
        let mot_id = mgr.divisions.iter().find(|d| d.name == "2. Motorized").unwrap().id;
        let is_hostile = |a: &str, b: &str| (a == "GER" && b == "POL") || (a == "POL" && b == "GER");
        let dist = |_, _| 12.0f32;

        // Order German motorized directly into province 5 where Polish division sits
        mgr.order_move(mot_id, vec![5], dist).unwrap();
        let report = mgr.step_movement_hour(&mut w, is_hostile, dist);

        assert_eq!(report.combat_triggers.len(), 1);
        assert_eq!(
            report.combat_triggers[0],
            CombatTrigger {
                attacker: mot_id,
                from: 2,
                target: 5,
            }
        );
        // Division stayed in province 2 and did NOT capture province 5
        assert_eq!(mgr.division(mot_id).unwrap().province, 2);
        assert_eq!(mgr.controller_of(5), Some("POL"));
        assert!(report.captures.is_empty());
    }

    #[test]
    fn idle_org_recovery_and_combat_lock_and_cancel_move() {
        let mut w = synthetic_world();
        let mut mgr = UnitManager::spawn_from_world(&w);
        let inf_id = mgr.divisions.iter().find(|d| d.name == "1. Infanterie").unwrap().id;
        let mot_id = mgr.divisions.iter().find(|d| d.name == "2. Motorized").unwrap().id;

        mgr.division_mut(inf_id).unwrap().org = 10.0;
        mgr.division_mut(mot_id).unwrap().org = 10.0;
        mgr.division_mut(mot_id).unwrap().in_combat = Some(99);

        // Combat-locked division rejects normal move order
        assert!(mgr.order_move(mot_id, vec![3], |_, _| 10.0).is_err());

        // Step 4 hours: idle inf recovers +1.0 org, combat-locked mot recovers 0.0
        for _ in 0..4 {
            mgr.step_movement_hour(&mut w, |_, _| false, |_, _| 10.0);
        }
        assert!((mgr.division(inf_id).unwrap().org - 11.0).abs() < 1e-4);
        assert!((mgr.division(mot_id).unwrap().org - 10.0).abs() < 1e-4);

        // Cancel move clears path & progress
        mgr.order_move(inf_id, vec![2, 3], |_, _| 20.0).unwrap();
        mgr.cancel_move(inf_id);
        let inf = mgr.division(inf_id).unwrap();
        assert!(inf.path.is_empty());
        assert_eq!(inf.move_required_hours, 0.0);
    }

    #[test]
    fn real_1936_oob_spawns_and_italy_ethiopia_occupation() {
        let Some(game_dir) = std::env::var("HOI4_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            eprintln!("skipping: set HOI4_DIR to run real 1936 OOB test");
            return;
        };

        let mut world = World::load(&game_dir).expect("world loads");
        let mut mgr = UnitManager::spawn_from_world(&world);

        eprintln!(
            "1936 OOB spawned divisions: {} (GER={}, ITA={}, ETH={}, SOV={}, ENG={}, FRA={})",
            mgr.divisions.len(),
            mgr.divisions_of("GER").len(),
            mgr.divisions_of("ITA").len(),
            mgr.divisions_of("ETH").len(),
            mgr.divisions_of("SOV").len(),
            mgr.divisions_of("ENG").len(),
            mgr.divisions_of("FRA").len(),
        );

        assert!(
            mgr.divisions.len() > 500,
            "expected > 500 spawned 1936 divisions, got {}",
            mgr.divisions.len()
        );
        for major in ["GER", "ITA", "ETH", "SOV", "ENG", "FRA", "USA", "JAP"] {
            assert!(
                !mgr.divisions_of(major).is_empty(),
                "expected 1936 divisions for {major}"
            );
        }

        // Verify Italy -> Ethiopia movement, combat trigger, and province capture!
        // Find an Ethiopian state (271) province with no ETH division and one with an ETH division.
        let eth_state = world.states.get(&271).expect("state 271 (Ethiopia)");
        assert_eq!(eth_state.owner.as_deref(), Some("ETH"));
        let guarded_prov = 5010u32; // Addis Ababa (Kebur Zabagna starts here in ETH_1936.txt)
        assert!(
            mgr.divisions_in_province(guarded_prov)
                .iter()
                .any(|d| d.owner == "ETH"),
            "expected ETH garrison in Addis Ababa (5010)"
        );
        let unguarded_prov = eth_state
            .provinces
            .iter()
            .filter_map(|&p| u32::try_from(p).ok())
            .find(|&p| mgr.divisions_in_province(p).is_empty())
            .expect("unguarded province in state 271");

        let ita_div_id = mgr.divisions_of("ITA")[0].id;
        let is_ita_eth_war =
            |a: &str, b: &str| (a == "ITA" && b == "ETH") || (a == "ETH" && b == "ITA");

        // 1) Ordering Italian division into guarded Addis Ababa emits CombatTrigger
        mgr.order_move(ita_div_id, vec![guarded_prov], |_, _| 20.0)
            .unwrap();
        let combat_rep = mgr.step_movement_hour(&mut world, is_ita_eth_war, |_, _| 20.0);
        assert!(
            combat_rep
                .combat_triggers
                .iter()
                .any(|c| c.attacker == ita_div_id && c.target == guarded_prov),
            "expected CombatTrigger against ETH garrison in {guarded_prov}"
        );
        assert_eq!(mgr.controller_of(guarded_prov), Some("ETH"));

        // 2) Redirect Italian division into unguarded Ethiopian province -> captures it!
        mgr.order_move(ita_div_id, vec![unguarded_prov], |_, _| 20.0)
            .unwrap();
        let mut captured = false;
        for _ in 0..24 {
            let rep = mgr.step_movement_hour(&mut world, is_ita_eth_war, |_, _| 20.0);
            if rep
                .captures
                .iter()
                .any(|c| c.province == unguarded_prov && c.new_controller == "ITA")
            {
                captured = true;
                break;
            }
        }
        assert!(captured, "ITA should capture unguarded ETH province {unguarded_prov}");
        assert_eq!(mgr.controller_of(unguarded_prov), Some("ITA"));
    }
}
