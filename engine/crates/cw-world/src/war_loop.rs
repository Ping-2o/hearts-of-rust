//! Unified Milestone 2 live war runtime (`WarRuntime`).
//!
//! Coordinates [`UnitManager`], [`LandCombatManager`], [`DiplomacyState`],
//! [`RecruitmentQueue`], and [`compute_war_ai_orders`] on every simulation hour
//! and day rollover so movement, combat, province captures, reinforcement,
//! deployment, capitulation, peace annexation, and war AI execute as one loop.

use crate::diplomacy::{DiplomacyState, PeaceReport, VictoryPointMap};
use crate::recruit::{
    find_template, reinforce_divisions_day, RecruitmentQueue, ReinforceTarget,
};
use crate::units::{
    compute_template_stats, Division, UnitManager, MAP_SCALE_PIXEL_TO_KM,
};
use crate::war_ai::{
    compute_war_ai_orders, AiDivisionView, AiProvinceView, AiTheaterSnapshot, WarAiConfig,
    WarAiOrder,
};
use crate::{ProvinceKind, World};
use cw_combat::manager::Combatant as ManagerCombatant;
use cw_combat::{
    calculate_active_unit_stats, default_armor_battalion, default_artillery_battalion,
    default_infantry_battalion, ActiveUnitStats, BattalionSpec, BattleId, LandCombatManager,
    UnitStatModifiers,
};
use cw_map::{find_shortest_land_path, Adjacency, EdgeKind, PathCostConfig};
use std::collections::{HashMap, HashSet};

/// Summary returned by [`WarRuntime::step_hour`].
#[derive(Clone, Debug, Default)]
pub struct WarHourSummary {
    pub battles_started: usize,
    pub battles_finished: usize,
    pub provinces_captured: usize,
    pub divisions_deployed: usize,
    pub peace_reports: Vec<PeaceReport>,
    pub ai_orders_issued: usize,
}

/// Live Milestone 2 military, combat, diplomacy, recruitment, and AI state.
#[derive(Clone, Debug)]
pub struct WarRuntime {
    pub units: UnitManager,
    pub combat: LandCombatManager,
    pub diplo: DiplomacyState,
    pub vps: VictoryPointMap,
    pub queues: HashMap<String, RecruitmentQueue>,
    pub manpower_pool: HashMap<String, i64>,
    pub adj: Adjacency,
    pub centroids: Vec<(f32, f32)>,
    /// Set `true` whenever a province/state controller or owner changes so GUI
    /// callers refresh the GPU owner LUT live.
    pub map_dirty: bool,
}

impl WarRuntime {
    /// Initialize from a loaded [`World`], map [`Adjacency`], and province centroids.
    pub fn init(world: &World, adj: Adjacency, centroids: Vec<(f32, f32)>) -> Self {
        let vps = if !world.game_dir.as_os_str().is_empty() {
            VictoryPointMap::load(&world.game_dir).unwrap_or_default()
        } else {
            VictoryPointMap::default()
        };
        let units = UnitManager::spawn_from_world(world);
        let diplo = DiplomacyState::from_world(world);
        let combat = LandCombatManager::new(19360101);
        let manpower_pool = seed_manpower_pools(world, &units);
        Self {
            units,
            combat,
            diplo,
            vps,
            queues: HashMap::new(),
            manpower_pool,
            adj,
            centroids,
            map_dirty: false,
        }
    }

    /// Distance in km between two provinces using map centroids.
    pub fn dist_km(&self, a: u32, b: u32) -> f32 {
        let px = PathCostConfig::distance_px(&self.centroids, a, b).max(4.0);
        px * MAP_SCALE_PIXEL_TO_KM
    }

    /// Compute shortest land path and issue movement orders to all valid `div_ids`.
    /// Returns how many divisions accepted a movement order.
    pub fn order_divisions_move(
        &mut self,
        world: &World,
        div_ids: &[u32],
        goal_prov: u32,
    ) -> usize {
        if self.adj.is_water(goal_prov) {
            return 0;
        }
        if let Some(p) = world.provinces.get(&(goal_prov as i64)) {
            if p.kind != ProvinceKind::Land {
                return 0;
            }
        }
        let mut ordered = 0usize;
        for &div_id in div_ids {
            let Some((owner, start, locked)) = self
                .units
                .division(div_id)
                .map(|d| (d.owner.clone(), d.province, d.in_combat.is_some() && !d.retreating))
            else {
                continue;
            };
            if locked || start == goal_prov {
                continue;
            }
            let allies: HashSet<String> = self.diplo.allies_in_war(&owner).into_iter().collect();
            let path = find_shortest_land_path(&self.adj, &self.centroids, start, goal_prov, |pid| {
                if self.adj.is_water(pid) {
                    return false;
                }
                match self.units.controller_of(pid) {
                    None => true,
                    Some(ctrl) => {
                        ctrl == owner
                            || allies.contains(ctrl)
                            || self.diplo.are_at_war(&owner, ctrl)
                    }
                }
            });
            if let Some(path) = path {
                if !path.is_empty() {
                    let centroids = &self.centroids;
                    let res = self.units.order_move(div_id, path, |u, v| {
                        PathCostConfig::distance_px(centroids, u, v).max(4.0)
                            * MAP_SCALE_PIXEL_TO_KM
                    });
                    if res.is_ok() {
                        ordered += 1;
                    }
                }
            }
        }
        ordered
    }

    /// Advance the entire military/diplomatic simulation by 1 hour (and run the
    /// daily reinforcement, recruitment, diplomacy, and war AI pass on day rollover).
    pub fn step_hour(
        &mut self,
        world: &mut World,
        player_tag: Option<&str>,
        day_rolled_over: bool,
    ) -> WarHourSummary {
        let mut summary = WarHourSummary::default();

        // 1. Hourly movement & combat triggers.
        let report = {
            let diplo = &self.diplo;
            let centroids = &self.centroids;
            self.units.step_movement_hour(
                world,
                |a, b| diplo.are_at_war(a, b),
                |u, v| {
                    PathCostConfig::distance_px(centroids, u, v).max(4.0) * MAP_SCALE_PIXEL_TO_KM
                },
            )
        };
        if !report.captures.is_empty() || !report.state_captures.is_empty() {
            summary.provinces_captured += report.captures.len();
            self.map_dirty = true;
        }
        for trig in report.combat_triggers {
            if let Some(bid) = self.trigger_battle(world, trig.attacker, trig.from, trig.target) {
                summary.battles_started += 1;
                if let Some(d) = self.units.division_mut(trig.attacker) {
                    d.in_combat = Some(bid);
                }
            }
        }

        // 2. Hourly combat tick + sync org/strength + retreats/advances.
        self.step_combat_hour(world, &mut summary);

        // 3. Daily war pass (reinforce, recruit, diplomacy/peace, war AI).
        if day_rolled_over {
            self.step_daily_war(world, player_tag, &mut summary);
        }

        summary
    }

    fn trigger_battle(
        &mut self,
        world: &World,
        attacker_id: u32,
        from_prov: u32,
        target_prov: u32,
    ) -> Option<BattleId> {
        let att_div = self.units.division(attacker_id)?.clone();
        let terrain = world
            .provinces
            .get(&(target_prov as i64))
            .map(|p| p.terrain.as_str())
            .unwrap_or("plains");
        let att_comb = build_combatant(world, &att_div, from_prov);

        let def_divs: Vec<Division> = self
            .units
            .divisions
            .iter()
            .filter(|d| {
                d.province == target_prov
                    && !d.retreating
                    && self.diplo.are_at_war(&att_div.owner, &d.owner)
            })
            .cloned()
            .collect();
        if def_divs.is_empty() {
            return None;
        }
        let def_ids: Vec<u32> = def_divs.iter().map(|d| d.id).collect();
        let defenders: Vec<ManagerCombatant> = def_divs
            .iter()
            .map(|d| build_combatant(world, d, target_prov))
            .collect();

        let bid = self
            .combat
            .start_or_join_battle(target_prov, terrain, att_comb, defenders);
        for did in def_ids {
            if let Some(d) = self.units.division_mut(did) {
                d.in_combat = Some(bid);
            }
        }
        Some(bid)
    }

    fn step_combat_hour(&mut self, world: &World, summary: &mut WarHourSummary) {
        if self.combat.battles.is_empty() {
            return;
        }
        let pre_participants: HashMap<BattleId, (Vec<u32>, Vec<u32>)> = self
            .combat
            .battles
            .iter()
            .map(|b| {
                (
                    b.id,
                    (
                        b.attackers.iter().map(|c| c.div_id).collect(),
                        b.defenders.iter().map(|c| c.div_id).collect(),
                    ),
                )
            })
            .collect();

        let outcomes = self.combat.tick_hour();

        // Sync active battles' live org & strength back to UnitManager.
        for b in &self.combat.battles {
            for c in b.attackers.iter().chain(b.defenders.iter()) {
                if let Some(d) = self.units.division_mut(c.div_id) {
                    d.org = c.org.clamp(0.0, d.max_org);
                    if c.max_hp > 0.0 {
                        d.strength = (c.strength / c.max_hp).clamp(0.0, 1.0);
                        d.manpower = ((d.max_manpower as f32) * d.strength).round() as u32;
                    }
                }
            }
        }

        let mut destroyed: HashSet<u32> = HashSet::new();
        for out in outcomes {
            let (att_ids, def_ids) = pre_participants
                .get(&out.battle_id)
                .cloned()
                .unwrap_or_default();
            let def_set: HashSet<u32> = def_ids.iter().copied().collect();

            for &did in &out.overrun_divs {
                destroyed.insert(did);
            }
            for &did in &out.retreated_divs {
                if let Some(d) = self.units.division_mut(did) {
                    d.in_combat = None;
                    d.org = 0.0;
                }
                if def_set.contains(&did) {
                    if !self.retreat_defender(did, out.province) {
                        destroyed.insert(did);
                    }
                } else {
                    self.units.cancel_move(did);
                }
            }

            if out.finished {
                summary.battles_finished += 1;
                for &did in att_ids.iter().chain(def_ids.iter()) {
                    if let Some(d) = self.units.division_mut(did) {
                        d.in_combat = None;
                    }
                }
                if out.attacker_won == Some(true) {
                    for &did in &def_ids {
                        if !destroyed.contains(&did)
                            && self
                                .units
                                .division(did)
                                .is_some_and(|d| d.province == out.province && !d.retreating)
                            && !self.retreat_defender(did, out.province)
                        {
                            destroyed.insert(did);
                        }
                    }
                    let mut winner_tag: Option<String> = None;
                    for &aid in &att_ids {
                        if destroyed.contains(&aid) {
                            continue;
                        }
                        if let Some(d) = self.units.division_mut(aid) {
                            winner_tag.get_or_insert_with(|| d.owner.clone());
                            d.province = out.province;
                            if d.path.first() == Some(&out.province) {
                                d.path.remove(0);
                            }
                            d.move_progress_hours = 0.0;
                            d.move_required_hours = 0.0;
                        }
                    }
                    if let Some(tag) = winner_tag {
                        let prev = self.units.province_controllers.get(&out.province).cloned();
                        if prev.as_deref() != Some(tag.as_str()) {
                            self.units
                                .province_controllers
                                .insert(out.province, tag.clone());
                            update_state_controller_for_province(
                                world,
                                &mut self.units,
                                out.province,
                            );
                            summary.provinces_captured += 1;
                            self.map_dirty = true;
                        }
                    }
                } else if out.attacker_won == Some(false) {
                    for &aid in &att_ids {
                        self.units.cancel_move(aid);
                    }
                }
            }
        }

        if !destroyed.is_empty() {
            self.units.divisions.retain(|d| !destroyed.contains(&d.id));
        }
    }

    /// Retreat a defender out of `from_prov` to an adjacent friendly non-hostile land tile.
    /// Returns `false` if encircled (no safe retreat tile -> overrun).
    fn retreat_defender(&mut self, div_id: u32, from_prov: u32) -> bool {
        let Some(owner) = self.units.division(div_id).map(|d| d.owner.clone()) else {
            return false;
        };
        let allies: HashSet<String> = self.diplo.allies_in_war(&owner).into_iter().collect();
        let safe = self
            .adj
            .neighbors_of(from_prov)
            .iter()
            .filter(|(_, kind)| !matches!(kind, EdgeKind::Impassable))
            .map(|(n, _)| *n)
            .find(|&n| {
                if self.adj.is_water(n) {
                    return false;
                }
                let ctrl_ok = self
                    .units
                    .controller_of(n)
                    .is_some_and(|c| c == owner || allies.contains(c));
                let no_hostile = !self.units.divisions.iter().any(|other| {
                    other.province == n
                        && !other.retreating
                        && self.diplo.are_at_war(&owner, &other.owner)
                });
                ctrl_ok && no_hostile
            });
        let Some(retreat_prov) = safe else {
            return false;
        };
        if let Some(d) = self.units.division_mut(div_id) {
            d.retreating = true;
            d.in_combat = None;
        }
        let centroids = &self.centroids;
        self.units
            .order_move(div_id, vec![retreat_prov], |u, v| {
                PathCostConfig::distance_px(centroids, u, v).max(4.0) * MAP_SCALE_PIXEL_TO_KM
            })
            .is_ok()
    }

    fn step_daily_war(
        &mut self,
        world: &mut World,
        player_tag: Option<&str>,
        summary: &mut WarHourSummary,
    ) {
        // 3a. Daily reinforcement of damaged divisions.
        let mut by_tag: HashMap<String, Vec<ReinforceTarget>> = HashMap::new();
        for d in &self.units.divisions {
            if d.strength < 0.999 || d.equipment_fill < 0.999 || d.manpower < d.max_manpower {
                by_tag.entry(d.owner.clone()).or_default().push(ReinforceTarget {
                    div_id: d.id,
                    template: d.template.clone(),
                    strength: d.strength,
                    equipment_fill: d.equipment_fill,
                    manpower: d.manpower,
                    max_manpower: d.max_manpower,
                    in_combat: d.in_combat.is_some(),
                });
            }
        }
        for (tag, targets) in by_tag {
            let pool = self.manpower_pool.entry(tag.clone()).or_insert(0);
            let deltas = reinforce_divisions_day(world, &tag, pool, &targets);
            for delta in deltas {
                if let Some(d) = self.units.division_mut(delta.div_id) {
                    d.manpower = d.manpower.saturating_add(delta.added_manpower).min(d.max_manpower);
                    d.strength = delta.new_strength;
                    d.equipment_fill = delta.new_equipment_fill;
                }
            }
        }

        // 3b. Daily recruitment queue progress & deployment into UnitManager.
        let queue_tags: Vec<String> = self.queues.keys().cloned().collect();
        for tag in queue_tags {
            let fallback_prov = self.fallback_capital_province(world, &tag);
            let pool = self.manpower_pool.entry(tag.clone()).or_insert(0);
            let ready = match self.queues.get_mut(&tag) {
                Some(q) => q.tick_day(world, &tag, pool, fallback_prov),
                None => Vec::new(),
            };
            for dep in ready {
                let stats = find_template(world, &dep.owner, &dep.template)
                    .map(|t| compute_template_stats(t, world));
                let (speed_kmh, max_org, max_mp) = stats
                    .map(|s| (s.speed_kmh, s.max_org, s.max_manpower))
                    .unwrap_or((4.0, 60.0, dep.manpower.max(1000)));
                let div = Division {
                    id: 0,
                    owner: dep.owner.clone(),
                    name: format!("{} {}", dep.owner, dep.template),
                    template: dep.template,
                    province: dep.province,
                    org: max_org * 0.5,
                    max_org,
                    strength: 1.0,
                    manpower: dep.manpower.max(1),
                    max_manpower: max_mp.max(dep.manpower.max(1)),
                    equipment_fill: dep.equipment_fill,
                    speed_kmh,
                    experience: dep.experience,
                    path: Vec::new(),
                    move_progress_hours: 0.0,
                    move_required_hours: 0.0,
                    in_combat: None,
                    retreating: false,
                };
                self.units.spawn_division(div);
                summary.divisions_deployed += 1;
            }
        }

        // 3c. Daily diplomacy, capitulation, and peace annexation.
        let peace = self
            .diplo
            .tick_day(world, &self.vps, &mut self.units.province_controllers);
        if !peace.is_empty() {
            for rep in &peace {
                if !rep.annexed_states.is_empty() {
                    for &sid in &rep.annexed_states {
                        self.units
                            .state_controllers
                            .insert(sid as i64, rep.winner.clone());
                    }
                    self.map_dirty = true;
                }
                // Disband defeated country's remaining divisions after annexation.
                self.units.divisions.retain(|d| d.owner != rep.loser);
                self.combat
                    .battles
                    .retain(|b| b.attacker_tag != rep.loser && b.defender_tag != rep.loser);
            }
            summary.peace_reports = peace;
        }

        // 3d. Daily war AI for every warring AI country (skipping player_tag).
        let mut warring_tags: Vec<String> = self
            .diplo
            .wars
            .iter()
            .filter(|w| w.active)
            .flat_map(|w| w.attackers.iter().chain(w.defenders.iter()))
            .filter(|t| Some(t.as_str()) != player_tag)
            .cloned()
            .collect();
        warring_tags.sort();
        warring_tags.dedup();

        let ai_cfg = WarAiConfig::default();
        for tag in warring_tags {
            let snap = self.build_ai_snapshot(world, &tag);
            if snap.enemies.is_empty() || snap.divisions.is_empty() {
                continue;
            }
            let orders = compute_war_ai_orders(&snap, &ai_cfg);
            for order in orders {
                match order {
                    WarAiOrder::MoveUnit {
                        div_id,
                        target_province,
                    } => {
                        summary.ai_orders_issued +=
                            self.order_divisions_move(world, &[div_id], target_province);
                    }
                    WarAiOrder::RetreatUnit {
                        div_id,
                        safe_province,
                    } => {
                        summary.ai_orders_issued +=
                            self.order_divisions_move(world, &[div_id], safe_province);
                    }
                    WarAiOrder::PrioritizeEquipment { .. } => {}
                }
            }
        }
    }

    fn fallback_capital_province(&self, world: &World, tag: &str) -> u32 {
        if let Some(cap_sid) = world.countries.get(tag).and_then(|c| c.capital) {
            if let Some(st) = world.states.get(&cap_sid) {
                if let Some(&pid) = st.provinces.first() {
                    if pid > 0 {
                        return pid as u32;
                    }
                }
            }
        }
        self.units
            .province_controllers
            .iter()
            .find(|(_, ctrl)| ctrl.as_str() == tag)
            .map(|(&pid, _)| pid)
            .unwrap_or(1)
    }

    fn build_ai_snapshot(&self, world: &World, tag: &str) -> AiTheaterSnapshot {
        let enemies: HashSet<String> = self.diplo.enemies_of(tag).into_iter().collect();
        let allies: HashSet<String> = self.diplo.allies_in_war(tag).into_iter().collect();
        let mut relevant: HashSet<String> = HashSet::new();
        relevant.insert(tag.to_string());
        relevant.extend(enemies.iter().cloned());
        relevant.extend(allies.iter().cloned());

        let capital_prov = self.fallback_capital_province(world, tag);
        let mut provinces: HashMap<u32, AiProvinceView> = HashMap::new();
        for (&pid, ctrl) in &self.units.province_controllers {
            if !relevant.contains(ctrl) {
                continue;
            }
            let is_land = !self.adj.is_water(pid)
                && world
                    .provinces
                    .get(&(pid as i64))
                    .map(|p| p.kind == ProvinceKind::Land)
                    .unwrap_or(true);
            let neighbors: Vec<u32> = self
                .adj
                .neighbors_of(pid)
                .iter()
                .filter(|(_, k)| !matches!(k, EdgeKind::Impassable))
                .map(|(n, _)| *n)
                .collect();
            provinces.insert(
                pid,
                AiProvinceView {
                    id: pid,
                    controller: ctrl.clone(),
                    is_land,
                    vp: self.vps.province_vp(pid),
                    is_capital: pid == capital_prov && ctrl == tag,
                    neighbors,
                },
            );
        }

        let divisions: Vec<AiDivisionView> = self
            .units
            .divisions
            .iter()
            .filter(|d| relevant.contains(&d.owner))
            .map(|d| AiDivisionView {
                id: d.id,
                owner: d.owner.clone(),
                province: d.province,
                org_ratio: if d.max_org > 0.0 {
                    (d.org / d.max_org).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                strength_ratio: d.strength.clamp(0.0, 1.0),
                combat_power: (d.max_manpower as f32 / 1000.0).max(1.0) * 10.0,
                is_moving: !d.path.is_empty(),
                in_combat: d.in_combat.is_some(),
                retreating: d.retreating,
            })
            .collect();

        AiTheaterSnapshot {
            tag: tag.to_string(),
            enemies,
            allies,
            divisions,
            provinces,
        }
    }
}

/// Build a [`ManagerCombatant`] for `div` using `cw_combat::calculate_active_unit_stats`
/// from its division template (or a 9-battalion infantry fallback).
pub fn build_combatant(world: &World, div: &Division, from_province: u32) -> ManagerCombatant {
    let stats = compute_division_combat_stats(world, div);
    let mut c = ManagerCombatant::from_stats(div.id, &div.owner, &div.name, stats, from_province);
    c.org = div.org.clamp(0.0, c.max_org);
    c.strength = (c.max_hp * div.strength.clamp(0.0, 1.0)).max(0.01);
    c
}

/// Compute [`ActiveUnitStats`] for a live division from its template battalions.
pub fn compute_division_combat_stats(world: &World, div: &Division) -> ActiveUnitStats {
    let battalions: Vec<BattalionSpec> = match find_template(world, &div.owner, &div.template) {
        Some(tpl) if !tpl.regiments.is_empty() || !tpl.support.is_empty() => tpl
            .regiments
            .iter()
            .map(|s| battalion_spec_for(&s.unit_type, false))
            .chain(tpl.support.iter().map(|s| battalion_spec_for(&s.unit_type, true)))
            .collect(),
        _ => vec![default_infantry_battalion(); 9],
    };
    calculate_active_unit_stats(
        &battalions,
        div.strength,
        div.equipment_fill,
        &UnitStatModifiers::default(),
    )
}

fn battalion_spec_for(unit_type: &str, is_support: bool) -> BattalionSpec {
    let mut spec = if unit_type.contains("armor") || unit_type.contains("tank") {
        default_armor_battalion()
    } else if unit_type.contains("artillery") || unit_type.contains("rocket") {
        default_artillery_battalion()
    } else {
        default_infantry_battalion()
    };
    spec.kind = unit_type.to_string();
    spec.is_support = is_support;
    if is_support {
        spec.combat_width = 0.0;
    }
    spec
}

fn seed_manpower_pools(world: &World, units: &UnitManager) -> HashMap<String, i64> {
    let mut state_mp: HashMap<String, i64> = HashMap::new();
    for st in world.states.values() {
        if let Some(owner) = &st.owner {
            *state_mp.entry(owner.clone()).or_insert(0) += st.manpower.max(0);
        }
    }
    let mut fielded: HashMap<String, i64> = HashMap::new();
    for d in &units.divisions {
        *fielded.entry(d.owner.clone()).or_insert(0) += d.manpower as i64;
    }
    let mut pools = HashMap::new();
    for (tag, total) in state_mp {
        let rec = ((total as f64) * 0.025).floor() as i64;
        let used = fielded.get(&tag).copied().unwrap_or(0);
        pools.insert(tag, (rec - used).max(10_000));
    }
    pools
}

fn update_state_controller_for_province(world: &World, units: &mut UnitManager, prov: u32) {
    let pid_i64 = prov as i64;
    for (&sid, st) in &world.states {
        if !st.provinces.contains(&pid_i64) {
            continue;
        }
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for &p in &st.provinces {
            if let Some(ctrl) = units.controller_of(p as u32) {
                *counts.entry(ctrl).or_insert(0) += 1;
            }
        }
        if let Some((&winner, _)) = counts.iter().max_by_key(|(_, &c)| c) {
            units.state_controllers.insert(sid, winner.to_string());
        }
        break;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, Province, State};
    use cw_map::ProvinceType;
    use std::collections::BTreeSet;

    fn make_two_nation_war_world() -> (World, Adjacency, Vec<(f32, f32)>, VictoryPointMap) {
        let mut world = World::default();
        // 4 land provinces in a line: 1 (ATT rear) - 2 (ATT front) - 3 (DEF front) - 4 (DEF capital/VP)
        for pid in 1..=4i64 {
            world.provinces.insert(
                pid,
                Province {
                    id: pid,
                    rgb: (pid, 0, 0),
                    kind: ProvinceKind::Land,
                    coastal: false,
                    terrain: "plains".to_string(),
                    continent: Some("europe".to_string()),
                },
            );
        }
        world.states.insert(
            10,
            State {
                id: 10,
                name: "STATE_10".to_string(),
                manpower: 500_000,
                owner: Some("AAA".to_string()),
                cores: vec!["AAA".to_string()],
                provinces: vec![1, 2],
                ..Default::default()
            },
        );
        world.states.insert(
            20,
            State {
                id: 20,
                name: "STATE_20".to_string(),
                manpower: 500_000,
                owner: Some("BBB".to_string()),
                cores: vec!["BBB".to_string()],
                provinces: vec![3, 4],
                ..Default::default()
            },
        );
        let mut st_a = CountryState::default();
        st_a.tag = "AAA".to_string();
        st_a.owned_states = BTreeSet::from([10]);
        st_a.wars_with.insert("BBB".to_string());
        world.countries.insert(
            "AAA".to_string(),
            Country {
                tag: "AAA".to_string(),
                name: "Alpha".to_string(),
                capital: Some(10),
                state: Some(st_a),
                ..Default::default()
            },
        );
        let mut st_b = CountryState::default();
        st_b.tag = "BBB".to_string();
        st_b.owned_states = BTreeSet::from([20]);
        st_b.defensive_wars.insert("AAA".to_string());
        world.countries.insert(
            "BBB".to_string(),
            Country {
                tag: "BBB".to_string(),
                name: "Beta".to_string(),
                capital: Some(20),
                state: Some(st_b),
                ..Default::default()
            },
        );

        let mut adj = Adjacency::new();
        for pid in 1..=4u32 {
            adj.set_province_kind(pid, ProvinceType::Land);
            adj.set_terrain_cost(pid, 1.0);
        }
        adj.add_edge(1, 2, EdgeKind::Land);
        adj.add_edge(2, 3, EdgeKind::Land);
        adj.add_edge(3, 4, EdgeKind::Land);
        let centroids = vec![
            (0.0, 0.0),
            (0.0, 0.0),
            (4.0, 0.0),
            (8.0, 0.0),
            (12.0, 0.0),
        ];

        let mut vps = VictoryPointMap::default();
        vps.prov_vp.insert(1, 10);
        vps.prov_vp.insert(3, 10);
        vps.prov_vp.insert(4, 20);
        vps.state_vp.insert(10, 10);
        vps.state_vp.insert(20, 30);

        (world, adj, centroids, vps)
    }

    fn make_div(owner: &str, name: &str, prov: u32) -> Division {
        Division {
            id: 0,
            owner: owner.to_string(),
            name: name.to_string(),
            template: "Infantry".to_string(),
            province: prov,
            org: 60.0,
            max_org: 60.0,
            strength: 1.0,
            manpower: 9000,
            max_manpower: 9000,
            equipment_fill: 1.0,
            speed_kmh: 4.0,
            experience: 0.2,
            path: Vec::new(),
            move_progress_hours: 0.0,
            move_required_hours: 0.0,
            in_combat: None,
            retreating: false,
        }
    }

    #[test]
    fn end_to_end_ai_war_combat_capture_capitulation_and_peace_annexation() {
        let (mut world, adj, centroids, vps) = make_two_nation_war_world();
        let mut war = WarRuntime::init(&world, adj, centroids);
        war.vps = vps;
        assert!(war.diplo.are_at_war("AAA", "BBB"));

        // 4 Alpha divisions vs 1 Beta division on the border.
        for i in 1..=4 {
            war.units
                .spawn_division(make_div("AAA", &format!("Alpha Div {i}"), 2));
        }
        war.units.spawn_division(make_div("BBB", "Beta Div 1", 3));

        let mut battles_started = 0usize;
        let mut battles_finished = 0usize;
        let mut provinces_captured = 0usize;
        let mut peace_reports = Vec::new();
        let mut ai_orders = 0usize;

        for hour in 0..(24 * 60) {
            let day_roll = hour % 24 == 0;
            let sum = war.step_hour(&mut world, None, day_roll);
            battles_started += sum.battles_started;
            battles_finished += sum.battles_finished;
            provinces_captured += sum.provinces_captured;
            ai_orders += sum.ai_orders_issued;
            peace_reports.extend(sum.peace_reports);
            if !peace_reports.is_empty() {
                break;
            }
        }

        assert!(ai_orders > 0, "war AI must issue attack orders");
        assert!(battles_started > 0, "combat must be triggered via cw-combat");
        assert!(battles_finished > 0, "battle must resolve");
        assert!(provinces_captured > 0, "provinces must flip controller");
        assert!(war.map_dirty, "map_dirty must flag GPU LUT refresh");
        assert!(!peace_reports.is_empty(), "VP loss must trigger capitulation & peace");
        assert_eq!(peace_reports[0].winner, "AAA");
        assert_eq!(peace_reports[0].loser, "BBB");
        assert_eq!(world.states[&20].owner.as_deref(), Some("AAA"));
        assert!(!war.diplo.are_at_war("AAA", "BBB"));
    }
}



