//! Division reinforcement & recruitment / training queue (M2).
//!
//! Decoupled simulation layer for:
//! * Resolving a country's division template requirements (manpower,
//!   equipment archetypes, training days) from `World::oobs` and
//!   `World::subunits` (with subunit fallbacks when sim DBs are deferred).
//! * Daily reinforcement of live divisions (`reinforce_divisions_day`),
//!   pulling up to 10%/day of missing manpower and equipment from the
//!   country's manpower pool and `CountryState::equipment_stockpile`.
//! * Division recruitment & training queue (`RecruitmentQueue`), feeding
//!   manpower and stockpiled equipment into queued `TrainingLine`s,
//!   advancing training progress daily, supporting HOI4's 20% early
//!   green-deployment rule (`force_deploy_early`), and emitting
//!   `DeploymentReady` records for the unit manager to spawn.

use crate::{DivisionTemplate, OobKind, World};
use std::collections::{BTreeMap, BTreeSet};

/// Fraction of missing manpower / equipment reinforced per day out of combat.
pub const DAILY_REINFORCE_RATE: f32 = 0.10;
/// Fraction of missing manpower / equipment reinforced per day while in combat.
pub const COMBAT_REINFORCE_RATE: f32 = 0.05;
/// Minimum training progress required to force-deploy a division early (HOI4 20% law).
pub const EARLY_DEPLOY_MIN_PROGRESS: f32 = 0.20;
/// Experience level of a fully trained (100% progress) deployed division (Trained = 0.20).
pub const TRAINED_EXPERIENCE: f32 = 0.20;

/// Total manpower, equipment needs, and training duration for a division template.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemplateRequirements {
    pub manpower: u32,
    pub equipment: Vec<(String, f32)>,
    pub training_days: u32,
}

/// Snapshot of a live division needing reinforcement.
#[derive(Clone, Debug, PartialEq)]
pub struct ReinforceTarget {
    pub div_id: u32,
    pub template: String,
    pub strength: f32,
    pub equipment_fill: f32,
    pub manpower: u32,
    pub max_manpower: u32,
    pub in_combat: bool,
}

/// Concrete reinforcement delta produced for a live division on one day.
#[derive(Clone, Debug, PartialEq)]
pub struct ReinforceDelta {
    pub div_id: u32,
    pub added_manpower: u32,
    pub new_strength: f32,
    pub new_equipment_fill: f32,
    pub equipment_consumed: Vec<(String, f32)>,
}

/// One queued division recruitment / training line.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainingLine {
    pub id: u32,
    pub template: String,
    pub count: u32,
    pub progress: f32,
    pub equipment_fill: f32,
    pub manpower_filled: u32,
    pub target_province: Option<u32>,
    pub priority: u8,
}

/// A trained (or early-deployed) division ready to be spawned on the map.
#[derive(Clone, Debug, PartialEq)]
pub struct DeploymentReady {
    pub owner: String,
    pub template: String,
    pub province: u32,
    pub equipment_fill: f32,
    pub experience: f32,
    pub manpower: u32,
}

/// Country-level recruitment / training queue.
#[derive(Clone, Debug, PartialEq)]
pub struct RecruitmentQueue {
    pub lines: Vec<TrainingLine>,
    pub next_id: u32,
}

impl Default for RecruitmentQueue {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            next_id: 1,
        }
    }
}

/// Collect the deduplicated division templates belonging to `tag` from `world.oobs`.
///
/// Checks the country's declared army/legacy OOB references first, then falls
/// back to OOB files prefixed with `{tag}_` (or exact `{tag}`).
pub fn country_templates<'a>(world: &'a World, tag: &str) -> Vec<&'a DivisionTemplate> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<&'a str> = BTreeSet::new();

    if let Some(country) = world.countries.get(tag) {
        // Prefer Army / Legacy OOBs first, then any remaining refs.
        for pass in 0..2 {
            for oob_ref in &country.oobs {
                let is_land = matches!(oob_ref.kind, OobKind::Army | OobKind::Legacy);
                if (pass == 0) != is_land {
                    continue;
                }
                if let Some(oob) = world.oobs.get(&oob_ref.name) {
                    for tmpl in &oob.templates {
                        if !tmpl.name.is_empty() && seen.insert(tmpl.name.as_str()) {
                            out.push(tmpl);
                        }
                    }
                }
            }
        }
    }

    if out.is_empty() {
        let prefix = format!("{tag}_");
        for (name, oob) in &world.oobs {
            if name == tag || name.starts_with(&prefix) {
                for tmpl in &oob.templates {
                    if !tmpl.name.is_empty() && seen.insert(tmpl.name.as_str()) {
                        out.push(tmpl);
                    }
                }
            }
        }
    }

    out
}

/// Find a named division template for `tag`, falling back to the global OOB union.
pub fn find_template<'a>(world: &'a World, tag: &str, template: &str) -> Option<&'a DivisionTemplate> {
    if let Some(found) = country_templates(world, tag)
        .into_iter()
        .find(|t| t.name == template)
    {
        return Some(found);
    }
    for oob in world.oobs.values() {
        if let Some(t) = oob.templates.iter().find(|t| t.name == template) {
            return Some(t);
        }
    }
    None
}

/// Default per-battalion `(manpower, training_days, equipment_needs)` fallback
/// matching shipped `common/units/*.txt` when `world.subunits` is not loaded.
fn default_subunit_spec(unit_type: &str) -> (u32, u32, &'static [(&'static str, f32)]) {
    match unit_type {
        "infantry" | "bicycle_battalion" | "irregular_infantry" | "militia" => {
            (1000, 90, &[("infantry_equipment", 100.0)])
        }
        "cavalry" | "camelry" => (1000, 120, &[("infantry_equipment", 120.0)]),
        "mountaineers" | "marine" | "paratrooper" | "penal_battalion" => {
            (1000, 120, &[("infantry_equipment", 140.0)])
        }
        "motorized" | "mot_infantry" => (
            1200,
            90,
            &[
                ("infantry_equipment", 100.0),
                ("motorized_equipment", 35.0),
            ],
        ),
        "mechanized" => (
            1200,
            120,
            &[
                ("infantry_equipment", 100.0),
                ("mechanized_equipment", 40.0),
            ],
        ),
        "light_armor" => (500, 180, &[("light_tank_chassis", 60.0)]),
        "medium_armor" => (500, 180, &[("medium_tank_chassis", 50.0)]),
        "heavy_armor" => (500, 180, &[("heavy_tank_chassis", 40.0)]),
        "modern_armor" => (500, 180, &[("modern_tank_chassis", 50.0)]),
        "super_heavy_armor" => (500, 180, &[("super_heavy_tank_chassis", 15.0)]),
        "artillery_brigade" | "rocket_artillery_brigade" => {
            (500, 120, &[("artillery_equipment", 36.0)])
        }
        "mot_artillery_brigade" | "mot_rocket_artillery_brigade" => (
            500,
            120,
            &[
                ("artillery_equipment", 36.0),
                ("motorized_equipment", 36.0),
            ],
        ),
        "anti_tank_brigade" => (500, 120, &[("anti_tank_equipment", 36.0)]),
        "anti_air_brigade" => (500, 120, &[("anti_air_equipment", 36.0)]),
        "artillery" | "rocket_artillery" => (300, 120, &[("artillery_equipment", 12.0)]),
        "anti_tank" => (300, 120, &[("anti_tank_equipment", 24.0)]),
        "anti_air" => (300, 120, &[("anti_air_equipment", 20.0)]),
        "mot_recon" | "logistics_company" | "field_hospital" | "signal_company" => (
            300,
            120,
            &[
                ("support_equipment", 20.0),
                ("motorized_equipment", 10.0),
            ],
        ),
        "engineer" | "recon" | "military_police" | "maintenance_company" => (
            300,
            120,
            &[
                ("support_equipment", 30.0),
                ("infantry_equipment", 10.0),
            ],
        ),
        _ => (1000, 90, &[("infantry_equipment", 100.0)]),
    }
}

/// Compute manpower, equipment needs, and training days for `template` owned by `tag`.
///
/// Parses every regiment and support battalion from `world.oobs`, consulting
/// `world.subunits` when loaded and falling back to HOI4 standard subunit specs.
pub fn template_requirements(world: &World, tag: &str, template: &str) -> TemplateRequirements {
    let Some(tmpl) = find_template(world, tag, template) else {
        return TemplateRequirements {
            manpower: 1000,
            equipment: vec![("infantry_equipment".to_string(), 100.0)],
            training_days: 90,
        };
    };

    let mut total_manpower: u32 = 0;
    let mut max_training_days: u32 = 0;
    let mut eq_totals: BTreeMap<String, f32> = BTreeMap::new();

    for slot in tmpl.regiments.iter().chain(tmpl.support.iter()) {
        let (fallback_mp, days, fallback_eq) = default_subunit_spec(&slot.unit_type);
        max_training_days = max_training_days.max(days);

        if let Some(sub) = world.subunits.get(&slot.unit_type) {
            let mp = sub
                .manpower
                .filter(|&m| m > 0)
                .map(|m| m as u32)
                .unwrap_or(fallback_mp);
            total_manpower = total_manpower.saturating_add(mp);

            if !sub.equipment.is_empty() {
                for (eq_key, &amt) in &sub.equipment {
                    if amt > 0 {
                        *eq_totals.entry(eq_key.clone()).or_insert(0.0) += amt as f32;
                    }
                }
            } else {
                for &(eq_key, amt) in fallback_eq {
                    *eq_totals.entry(eq_key.to_string()).or_insert(0.0) += amt;
                }
            }
        } else {
            total_manpower = total_manpower.saturating_add(fallback_mp);
            for &(eq_key, amt) in fallback_eq {
                *eq_totals.entry(eq_key.to_string()).or_insert(0.0) += amt;
            }
        }
    }

    if total_manpower == 0 && eq_totals.is_empty() {
        return TemplateRequirements {
            manpower: 1000,
            equipment: vec![("infantry_equipment".to_string(), 100.0)],
            training_days: 90,
        };
    }

    TemplateRequirements {
        manpower: total_manpower,
        equipment: eq_totals.into_iter().collect(),
        training_days: max_training_days.max(1),
    }
}

/// Check whether a concrete stockpile key (e.g. `infantry_equipment_1`,
/// `light_tank_equipment_1`, `infantry_equipment`) satisfies `archetype`.
fn stockpile_key_matches(stockpile_key: &str, archetype: &str) -> bool {
    let key = stockpile_key.to_ascii_lowercase();
    let arch = archetype.to_ascii_lowercase();
    if key == arch || (key.starts_with(&arch) && key.as_bytes().get(arch.len()) == Some(&b'_')) {
        return true;
    }
    if let Some(stem) = arch.strip_suffix("_chassis") {
        let alt = format!("{stem}_equipment");
        if key == alt || (key.starts_with(&alt) && key.as_bytes().get(alt.len()) == Some(&b'_')) {
            return true;
        }
    } else if let Some(stem) = arch.strip_suffix("_equipment") {
        let alt = format!("{stem}_chassis");
        if key == alt || (key.starts_with(&alt) && key.as_bytes().get(alt.len()) == Some(&b'_')) {
            return true;
        }
    }
    false
}

/// Pull up to `needed` units matching `archetype` from `stockpile`.
/// Returns `(total_pulled, Vec<(concrete_key, pulled_amount)>)`.
fn consume_from_stockpile(
    stockpile: &mut BTreeMap<String, i64>,
    archetype: &str,
    needed: f32,
) -> (f32, Vec<(String, f32)>) {
    if needed <= 1e-6 {
        return (0.0, Vec::new());
    }
    let mut remaining = needed.ceil().max(1.0) as i64;
    let matching_keys: Vec<String> = stockpile
        .iter()
        .filter(|(k, &v)| v > 0 && stockpile_key_matches(k, archetype))
        .map(|(k, _)| k.clone())
        .collect();

    let mut pulled_total = 0.0f32;
    let mut consumed = Vec::new();
    for key in matching_keys {
        if remaining <= 0 {
            break;
        }
        if let Some(avail) = stockpile.get_mut(&key) {
            if *avail <= 0 {
                continue;
            }
            let take = (*avail).min(remaining);
            *avail -= take;
            remaining -= take;
            pulled_total += take as f32;
            consumed.push((key, take as f32));
        }
    }
    (pulled_total, consumed)
}

/// Run one daily reinforcement pass for `tag`'s live divisions.
///
/// Pulls up to 10%/day of missing manpower from `available_manpower` and up to
/// 10%/day of missing equipment from `country.state.equipment_stockpile`
/// (halved to 5%/day while `in_combat`), returning concrete [`ReinforceDelta`]s
/// for every division that received manpower and/or equipment.
pub fn reinforce_divisions_day(
    world: &mut World,
    tag: &str,
    available_manpower: &mut i64,
    targets: &[ReinforceTarget],
) -> Vec<ReinforceDelta> {
    let reqs: Vec<TemplateRequirements> = targets
        .iter()
        .map(|t| template_requirements(world, tag, &t.template))
        .collect();

    let mut stockpile = world
        .countries
        .get_mut(tag)
        .and_then(|c| c.state.as_mut())
        .map(|st| &mut st.equipment_stockpile);

    let mut deltas = Vec::new();

    for (target, req) in targets.iter().zip(reqs.iter()) {
        let rate = if target.in_combat {
            COMBAT_REINFORCE_RATE
        } else {
            DAILY_REINFORCE_RATE
        };

        let max_mp = if target.max_manpower > 0 {
            target.max_manpower
        } else {
            req.manpower.max(1)
        };
        let cur_mp = target.manpower.min(max_mp);
        let missing_mp = max_mp.saturating_sub(cur_mp);
        let mut added_manpower = 0u32;

        if missing_mp > 0 && *available_manpower > 0 {
            let daily_cap = ((missing_mp as f32) * rate).ceil().max(1.0) as u32;
            let avail_u32 = (*available_manpower).min(u32::MAX as i64) as u32;
            let pull = daily_cap.min(missing_mp).min(avail_u32);
            *available_manpower -= pull as i64;
            added_manpower = pull;
        }

        let cur_eq_fill = target.equipment_fill.clamp(0.0, 1.0);
        let missing_eq_frac = (1.0 - cur_eq_fill).max(0.0);
        let total_eq_needed: f32 = req.equipment.iter().map(|(_, amt)| *amt).sum();
        let mut equipment_consumed: Vec<(String, f32)> = Vec::new();
        let mut eq_pulled_total = 0.0f32;

        if missing_eq_frac > 1e-5 && total_eq_needed > 0.0 {
            if let Some(sp) = stockpile.as_deref_mut() {
                for (arch, full_amt) in &req.equipment {
                    let missing_arch = *full_amt * missing_eq_frac;
                    let daily_want = (missing_arch * rate).min(missing_arch);
                    let (pulled, items) = consume_from_stockpile(sp, arch, daily_want);
                    eq_pulled_total += pulled.min(missing_arch);
                    equipment_consumed.extend(items);
                }
            }
        }

        if added_manpower == 0 && equipment_consumed.is_empty() {
            continue;
        }

        let new_mp = cur_mp.saturating_add(added_manpower).min(max_mp);
        let mp_ratio = (new_mp as f32 / max_mp as f32).clamp(0.0, 1.0);
        let mut new_equipment_fill = if total_eq_needed > 0.0 {
            (cur_eq_fill + eq_pulled_total / total_eq_needed).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if 1.0 - new_equipment_fill < 1e-4 {
            new_equipment_fill = 1.0;
        }
        let new_strength = ((mp_ratio + new_equipment_fill) * 0.5)
            .max(target.strength.clamp(0.0, 1.0))
            .clamp(0.0, 1.0);

        deltas.push(ReinforceDelta {
            div_id: target.div_id,
            added_manpower,
            new_strength,
            new_equipment_fill,
            equipment_consumed,
        });
    }

    deltas
}

impl RecruitmentQueue {
    /// Create an empty recruitment queue with IDs starting at 1.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a new training line for `template` and return its assigned line ID.
    pub fn add_line(&mut self, template: String, count: u32, target_province: Option<u32>) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id.saturating_add(1);
        self.lines.push(TrainingLine {
            id,
            template,
            count: count.max(1),
            progress: 0.0,
            equipment_fill: 0.0,
            manpower_filled: 0,
            target_province,
            priority: 1,
        });
        id
    }

    /// Remove a training line by ID.
    pub fn remove_line(&mut self, line_id: u32) {
        self.lines.retain(|l| l.id != line_id);
    }

    /// Adjust the unit series count of a training line by `delta` (clamped to `1..=999`).
    pub fn set_count(&mut self, line_id: u32, delta: i32) {
        if let Some(line) = self.lines.iter_mut().find(|l| l.id == line_id) {
            let next = (line.count as i64 + delta as i64).clamp(1, 999) as u32;
            line.count = next;
        }
    }

    /// Set the target deployment province for a training line.
    pub fn set_target_province(&mut self, line_id: u32, prov: u32) {
        if let Some(line) = self.lines.iter_mut().find(|l| l.id == line_id) {
            line.target_province = Some(prov);
        }
    }

    /// Force-deploy a division early when `progress >= 0.20` (HOI4's 20% green-deploy law).
    pub fn force_deploy_early(
        &mut self,
        _world: &World,
        tag: &str,
        line_id: u32,
        fallback_prov: u32,
    ) -> Option<DeploymentReady> {
        let idx = self.lines.iter().position(|l| l.id == line_id)?;
        if self.lines[idx].progress + 1e-5 < EARLY_DEPLOY_MIN_PROGRESS {
            return None;
        }

        let line = &mut self.lines[idx];
        let experience = if line.progress >= 1.0 - 1e-4 {
            TRAINED_EXPERIENCE
        } else {
            (((line.progress - EARLY_DEPLOY_MIN_PROGRESS) / (1.0 - EARLY_DEPLOY_MIN_PROGRESS))
                .clamp(0.0, 1.0))
                * TRAINED_EXPERIENCE
        };
        let ready = DeploymentReady {
            owner: tag.to_string(),
            template: line.template.clone(),
            province: line.target_province.unwrap_or(fallback_prov),
            equipment_fill: line.equipment_fill.clamp(0.0, 1.0),
            experience,
            manpower: line.manpower_filled,
        };

        if line.count > 1 {
            line.count -= 1;
            line.progress = 0.0;
            line.equipment_fill = 0.0;
            line.manpower_filled = 0;
        } else {
            self.lines.remove(idx);
        }

        Some(ready)
    }

    /// Advance all queued training lines by one game day.
    ///
    /// Feeds manpower from `available_manpower` and equipment from
    /// `country.state.equipment_stockpile` into each training line (highest
    /// priority first), advances `progress += 1.0 / training_days` while
    /// equipped, and emits [`DeploymentReady`] entries at `progress >= 1.0`.
    pub fn tick_day(
        &mut self,
        world: &mut World,
        tag: &str,
        available_manpower: &mut i64,
        fallback_prov: u32,
    ) -> Vec<DeploymentReady> {
        let reqs: Vec<TemplateRequirements> = self
            .lines
            .iter()
            .map(|l| template_requirements(world, tag, &l.template))
            .collect();

        let mut order: Vec<usize> = (0..self.lines.len()).collect();
        order.sort_by_key(|&i| (std::cmp::Reverse(self.lines[i].priority), i));

        let mut stockpile = world
            .countries
            .get_mut(tag)
            .and_then(|c| c.state.as_mut())
            .map(|st| &mut st.equipment_stockpile);

        let mut ready_out = Vec::new();

        for idx in order {
            let line = &mut self.lines[idx];
            if line.count == 0 {
                continue;
            }
            let req = &reqs[idx];

            // 1. Feed manpower from pool.
            let missing_mp = req.manpower.saturating_sub(line.manpower_filled);
            if missing_mp > 0 && *available_manpower > 0 {
                let avail_u32 = (*available_manpower).min(u32::MAX as i64) as u32;
                let pull = missing_mp.min(avail_u32);
                *available_manpower -= pull as i64;
                line.manpower_filled = line.manpower_filled.saturating_add(pull);
            }

            // 2. Feed equipment from country stockpile.
            let total_eq_needed: f32 = req.equipment.iter().map(|(_, amt)| *amt).sum();
            let cur_eq_fill = line.equipment_fill.clamp(0.0, 1.0);
            let missing_eq_frac = (1.0 - cur_eq_fill).max(0.0);
            if total_eq_needed <= 0.0 {
                line.equipment_fill = 1.0;
            } else if missing_eq_frac > 1e-5 {
                if let Some(sp) = stockpile.as_deref_mut() {
                    let mut pulled_total = 0.0f32;
                    for (arch, full_amt) in &req.equipment {
                        let missing_arch = *full_amt * missing_eq_frac;
                        let (pulled, _) = consume_from_stockpile(sp, arch, missing_arch);
                        pulled_total += pulled.min(missing_arch);
                    }
                    let mut next_fill = (cur_eq_fill + pulled_total / total_eq_needed).clamp(0.0, 1.0);
                    if 1.0 - next_fill < 1e-4 {
                        next_fill = 1.0;
                    }
                    line.equipment_fill = next_fill;
                }
            }

            // 3. Advance training progress (capped by readiness = min(equipment, manpower)).
            let mp_fill = if req.manpower > 0 {
                (line.manpower_filled as f32 / req.manpower as f32).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let readiness = line.equipment_fill.min(mp_fill);
            if readiness > 0.0 && line.progress < readiness {
                let step = 1.0 / req.training_days.max(1) as f32;
                line.progress = (line.progress + step).min(readiness);
                if readiness >= 1.0 - 1e-4 && line.progress >= 1.0 - 1e-4 {
                    line.progress = 1.0;
                }
            }

            // 4. Deploy when fully trained.
            if line.progress >= 1.0 - 1e-4 {
                ready_out.push(DeploymentReady {
                    owner: tag.to_string(),
                    template: line.template.clone(),
                    province: line.target_province.unwrap_or(fallback_prov),
                    equipment_fill: line.equipment_fill.clamp(0.0, 1.0),
                    experience: TRAINED_EXPERIENCE,
                    manpower: line.manpower_filled,
                });

                if line.count > 1 {
                    line.count -= 1;
                    line.progress = 0.0;
                    line.equipment_fill = 0.0;
                    line.manpower_filled = 0;
                } else {
                    line.count = 0;
                }
            }
        }

        self.lines.retain(|l| l.count > 0);
        ready_out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, DivisionTemplate, Oob, OobRef, Slot, SubUnit, World};

    fn slot(unit_type: &str, x: i64, y: i64) -> Slot {
        Slot {
            unit_type: unit_type.to_string(),
            x,
            y,
        }
    }

    fn test_world() -> World {
        let mut world = World::default();

        let inf_tmpl = DivisionTemplate {
            name: "Infanterie-Division".into(),
            names_group: Some("GER_Inf_01".into()),
            role: None,
            regiments: vec![
                slot("infantry", 0, 0),
                slot("infantry", 0, 1),
                slot("infantry", 0, 2),
                slot("infantry", 1, 0),
                slot("infantry", 1, 1),
                slot("infantry", 1, 2),
                slot("infantry", 2, 0),
                slot("infantry", 2, 1),
                slot("infantry", 2, 2),
            ],
            support: vec![],
        };

        let single_inf = DivisionTemplate {
            name: "Single Battalion".into(),
            names_group: None,
            role: None,
            regiments: vec![slot("infantry", 0, 0)],
            support: vec![],
        };

        let panzer_tmpl = DivisionTemplate {
            name: "Panzer-Division".into(),
            names_group: Some("GER_Arm_01".into()),
            role: None,
            regiments: vec![
                slot("light_armor", 0, 0),
                slot("light_armor", 0, 1),
                slot("motorized", 1, 0),
            ],
            support: vec![slot("engineer", 0, 0)],
        };

        world.oobs.insert(
            "GER_1936".into(),
            Oob {
                name: "GER_1936".into(),
                templates: vec![inf_tmpl, single_inf, panzer_tmpl],
                ..Default::default()
            },
        );

        let mut cs = CountryState::default();
        cs.equipment_stockpile
            .insert("infantry_equipment_1".into(), 5000);
        cs.equipment_stockpile
            .insert("light_tank_equipment_1".into(), 500);
        cs.equipment_stockpile
            .insert("motorized_equipment_1".into(), 500);
        cs.equipment_stockpile
            .insert("support_equipment_1".into(), 500);

        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                oobs: vec![OobRef {
                    kind: OobKind::Army,
                    name: "GER_1936".into(),
                }],
                state: Some(cs),
                ..Default::default()
            },
        );

        world
    }

    #[test]
    fn template_requirements_parses_oob_battalions_and_subunits() {
        let mut world = test_world();

        let single = template_requirements(&world, "GER", "Single Battalion");
        assert_eq!(single.manpower, 1000);
        assert_eq!(single.training_days, 90);
        assert_eq!(single.equipment, vec![("infantry_equipment".into(), 100.0)]);

        let inf9 = template_requirements(&world, "GER", "Infanterie-Division");
        assert_eq!(inf9.manpower, 9000);
        assert_eq!(inf9.training_days, 90);
        assert_eq!(inf9.equipment, vec![("infantry_equipment".into(), 900.0)]);

        let pz = template_requirements(&world, "GER", "Panzer-Division");
        assert_eq!(pz.manpower, 500 + 500 + 1200 + 300);
        assert_eq!(pz.training_days, 180);
        assert!(pz
            .equipment
            .iter()
            .any(|(k, v)| k == "light_tank_chassis" && (*v - 120.0).abs() < 1e-3));

        // Loaded world.subunits overrides fallback manpower/equipment counts.
        let mut sub = SubUnit {
            name: "infantry".into(),
            types: vec!["infantry".into()],
            manpower: Some(1250),
            equipment: BTreeMap::new(),
        };
        sub.equipment.insert("infantry_equipment".into(), 120);
        world.subunits.insert("infantry".into(), sub);
        let single_custom = template_requirements(&world, "GER", "Single Battalion");
        assert_eq!(single_custom.manpower, 1250);
        assert_eq!(
            single_custom.equipment,
            vec![("infantry_equipment".into(), 120.0)]
        );
    }

    #[test]
    fn reinforce_divisions_day_drains_manpower_and_stockpile() {
        let mut world = test_world();
        let mut avail_mp: i64 = 10_000;

        let targets = vec![
            ReinforceTarget {
                div_id: 1,
                template: "Infanterie-Division".into(),
                strength: 0.5,
                equipment_fill: 0.5,
                manpower: 4500,
                max_manpower: 9000,
                in_combat: false,
            },
            // In-combat division reinforces at half speed (5%/day).
            ReinforceTarget {
                div_id: 2,
                template: "Single Battalion".into(),
                strength: 0.5,
                equipment_fill: 0.5,
                manpower: 500,
                max_manpower: 1000,
                in_combat: true,
            },
            // Already full division produces no delta.
            ReinforceTarget {
                div_id: 3,
                template: "Single Battalion".into(),
                strength: 1.0,
                equipment_fill: 1.0,
                manpower: 1000,
                max_manpower: 1000,
                in_combat: false,
            },
        ];

        let deltas = reinforce_divisions_day(&mut world, "GER", &mut avail_mp, &targets);
        assert_eq!(deltas.len(), 2);

        // Div 1: missing 4500 mp -> +450; missing 450 inf_eq -> 10% = 45.
        let d1 = &deltas[0];
        assert_eq!(d1.div_id, 1);
        assert_eq!(d1.added_manpower, 450);
        assert!((d1.new_equipment_fill - 0.55).abs() < 1e-3);
        assert!((d1.new_strength - 0.55).abs() < 1e-3);
        assert_eq!(
            d1.equipment_consumed,
            vec![("infantry_equipment_1".into(), 45.0)]
        );

        // Div 2: in combat -> missing 500 mp * 5% = 25; missing 50 inf_eq * 5% = 2.5 -> ceil 3.
        let d2 = &deltas[1];
        assert_eq!(d2.div_id, 2);
        assert_eq!(d2.added_manpower, 25);
        assert_eq!(
            d2.equipment_consumed,
            vec![("infantry_equipment_1".into(), 3.0)]
        );

        assert_eq!(avail_mp, 10_000 - 450 - 25);
        let sp = &world.countries["GER"].state.as_ref().unwrap().equipment_stockpile;
        assert_eq!(sp["infantry_equipment_1"], 5000 - 45 - 3);
    }

    #[test]
    fn recruitment_queue_full_90_day_training_and_series_reset() {
        let mut world = test_world();
        let mut avail_mp: i64 = 50_000;
        let mut queue = RecruitmentQueue::new();

        let id = queue.add_line("Infanterie-Division".into(), 2, Some(6521));
        assert_eq!(id, 1);

        // Days 1..89: still training.
        for _ in 0..89 {
            let ready = queue.tick_day(&mut world, "GER", &mut avail_mp, 6521);
            assert!(ready.is_empty());
        }
        assert_eq!(queue.lines.len(), 1);
        assert!(queue.lines[0].progress > 0.98 && queue.lines[0].progress < 1.0);

        // Day 90: first division deploys, series count decrements 2 -> 1 and resets progress.
        let ready = queue.tick_day(&mut world, "GER", &mut avail_mp, 6521);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].owner, "GER");
        assert_eq!(ready[0].template, "Infanterie-Division");
        assert_eq!(ready[0].province, 6521);
        assert!((ready[0].equipment_fill - 1.0).abs() < 1e-4);
        assert!((ready[0].experience - TRAINED_EXPERIENCE).abs() < 1e-4);
        assert_eq!(ready[0].manpower, 9000);
        assert_eq!(queue.lines.len(), 1);
        assert_eq!(queue.lines[0].count, 1);
        assert_eq!(queue.lines[0].progress, 0.0);

        // 90 more days: second division deploys and line is removed.
        let mut deployed_second = Vec::new();
        for _ in 0..90 {
            deployed_second.extend(queue.tick_day(&mut world, "GER", &mut avail_mp, 6521));
        }
        assert_eq!(deployed_second.len(), 1);
        assert!(queue.lines.is_empty());
        assert_eq!(avail_mp, 50_000 - 18_000);
        let sp = &world.countries["GER"].state.as_ref().unwrap().equipment_stockpile;
        assert_eq!(sp["infantry_equipment_1"], 5000 - 1800);
    }

    #[test]
    fn recruitment_queue_early_deploy_20_percent_law() {
        let mut world = test_world();
        let mut avail_mp: i64 = 20_000;
        let mut queue = RecruitmentQueue::new();
        let id = queue.add_line("Single Battalion".into(), 1, None);

        // 17 days of 90 = 18.89% -> rejected.
        for _ in 0..17 {
            queue.tick_day(&mut world, "GER", &mut avail_mp, 6521);
        }
        assert!(queue.force_deploy_early(&world, "GER", id, 6521).is_none());

        // Day 18 of 90 = 20.0% -> allowed as green division.
        queue.tick_day(&mut world, "GER", &mut avail_mp, 6521);
        let ready = queue
            .force_deploy_early(&world, "GER", id, 6521)
            .expect("20% green deploy allowed");
        assert_eq!(ready.owner, "GER");
        assert_eq!(ready.template, "Single Battalion");
        assert_eq!(ready.province, 6521);
        assert_eq!(ready.manpower, 1000);
        assert!(ready.experience <= 0.01);
        assert!(queue.lines.is_empty());
    }

    #[test]
    fn recruitment_queue_stalls_without_equipment_and_supports_mutations() {
        let mut world = test_world();
        world
            .countries
            .get_mut("GER")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .equipment_stockpile
            .clear();

        let mut avail_mp: i64 = 10_000;
        let mut queue = RecruitmentQueue::new();
        let id = queue.add_line("Single Battalion".into(), 1, None);
        queue.set_count(id, 3);
        assert_eq!(queue.lines[0].count, 4);
        queue.set_count(id, -10);
        assert_eq!(queue.lines[0].count, 1);
        queue.set_target_province(id, 9387);
        assert_eq!(queue.lines[0].target_province, Some(9387));

        for _ in 0..10 {
            let ready = queue.tick_day(&mut world, "GER", &mut avail_mp, 6521);
            assert!(ready.is_empty());
        }
        assert_eq!(queue.lines[0].equipment_fill, 0.0);
        assert_eq!(queue.lines[0].progress, 0.0);

        queue.remove_line(id);
        assert!(queue.lines.is_empty());
    }
}
