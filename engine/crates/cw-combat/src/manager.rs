//! Full land combat lifecycle manager: battle creation/joining, flanking
//! combat width, frontline/reserve placement, hourly combat rounds wired to
//! the decompiled `cw-combat` damage/dice/tactic engine, hourly reserve
//! reinforcement, retreat/overrun resolution, and battle progress tracking.
//!
//! Shipped defines verified in `common/defines/00_defines.lua` (`NMilitary`)
//! and `hoi4.bndb` (`view_1`):
//! * `REINFORCE_CHANCE = 0.02` (`00_defines.lua:987`, `data_10342ced8`)
//! * `BASE_CHANCE_TO_AVOID_HIT = 90` (`00_defines.lua:896`)
//! * `CHANCE_TO_AVOID_HIT_AT_NO_DEF = 60` (`00_defines.lua:897`)
//! * `EQUIPMENT_COMBAT_LOSS_FACTOR = 0.70` (`00_defines.lua:968`)
//! * `TACTIC_SWAP_FREQUENCEY = 12` (`00_defines.lua:899`)
//! * `BASE_COMBAT_WIDTH = 80.0`, `ADDITIONAL_COMBAT_WIDTH = 40.0`

use std::collections::BTreeSet;

use crate::damage::{apply_hit, armor_band, compute_hits, dice_faces, CombatDefines};
use crate::rng::CombatRng;
use crate::stats::ActiveUnitStats;
use crate::tactics::{Tactic, TacticContext, TacticDb};
use crate::SCALE;

pub type BattleId = u32;

/// Base combat width for a single-direction attack.
pub const BASE_COMBAT_WIDTH: f32 = 80.0;

/// Additional combat width per extra distinct attacking province (`from_province`).
pub const ADDITIONAL_COMBAT_WIDTH: f32 = 40.0;

/// Terrain combat width from shipped `common/terrain/00_terrain.txt`
/// (`categories.<terrain>.combat_width`): plains/desert/urban 80,
/// forest/jungle 60, hills 70, mountain/marsh 50. Unknown terrain
/// falls back to [`BASE_COMBAT_WIDTH`].
pub fn terrain_combat_width(terrain: &str) -> f32 {
    match terrain.to_ascii_lowercase().as_str() {
        "forest" | "jungle" => 60.0,
        "hills" => 70.0,
        "mountain" | "mountains" | "marsh" => 50.0,
        "urban" => 80.0,
        "plains" | "desert" => BASE_COMBAT_WIDTH,
        _ => BASE_COMBAT_WIDTH,
    }
}

/// `NDefines::NMilitary::REINFORCE_CHANCE = 0.02` (`00_defines.lua:987`,
/// `data_10342ced8`): base hourly probability a reserve division enters
/// available frontline width.
pub const REINFORCE_CHANCE: f32 = 0.02;

/// `NDefines::NMilitary::EQUIPMENT_COMBAT_LOSS_FACTOR = 0.70` (`00_defines.lua:968`).
pub const EQUIPMENT_COMBAT_LOSS_FACTOR: f32 = 0.70;

/// `NDefines::NMilitary::BASE_CHANCE_TO_AVOID_HIT = 90` (`00_defines.lua:896`).
pub const BASE_CHANCE_TO_AVOID_HIT: f32 = 0.90;

/// `NDefines::NMilitary::CHANCE_TO_AVOID_HIT_AT_NO_DEF = 60` (`00_defines.lua:897`).
pub const CHANCE_TO_AVOID_HIT_AT_NO_DEF: f32 = 0.60;

/// `NDefines::NMilitary::TACTIC_SWAP_FREQUENCEY = 12` (`00_defines.lua:899`).
pub const TACTIC_SWAP_FREQUENCY: u32 = 12;

/// `NDefines::NMilitary::RIVER_CROSSING_PENALTY = -0.3` (`00_defines.lua:937`).
pub const RIVER_CROSSING_PENALTY: f32 = -0.30;

/// `NDefines::NMilitary::RIVER_CROSSING_PENALTY_LARGE = -0.6` (`00_defines.lua:938`).
pub const RIVER_CROSSING_PENALTY_LARGE: f32 = -0.60;

/// `NDefines::NMilitary::BASE_FORT_PENALTY = -0.15` (`00_defines.lua:944`) per
/// fort level (linear model; the full fort formula also folds in engineers
/// and railway guns).
pub const BASE_FORT_PENALTY: f32 = -0.15;

/// `NDefines::NMilitary::DIG_IN_FACTOR = 0.02` (`00_defines.lua:945`) per
/// dug-in level.
pub const DIG_IN_FACTOR: f32 = 0.02;

/// `NDefines::NMilitary::UNIT_DIGIN_CAP = 5` (`00_defines.lua:1003`).
pub const UNIT_DIGIN_CAP: u32 = 5;

/// The attacker-side environment penalty as a fraction (`≤ 0`): river plus
/// fort. `large_river` selects `RIVER_CROSSING_PENALTY_LARGE`.
pub fn attacker_environment_penalty(
    river: Option<bool>,
    fort_levels: u32,
) -> f32 {
    let river_p = match river {
        Some(true) => RIVER_CROSSING_PENALTY_LARGE,
        Some(false) => RIVER_CROSSING_PENALTY,
        None => 0.0,
    };
    (river_p + BASE_FORT_PENALTY * fort_levels.min(10) as f32).max(-0.9)
}

/// The defender-side entrenchment bonus (`DIG_IN_FACTOR × levels`, capped at
/// `UNIT_DIGIN_CAP`).
pub fn entrenchment_bonus(levels: u32) -> f32 {
    DIG_IN_FACTOR * levels.min(UNIT_DIGIN_CAP) as f32
}

/// One division participating in an active land battle.
#[derive(Clone, Debug)]
pub struct Combatant {
    pub div_id: u32,
    pub owner: String,
    pub name: String,
    pub org: f32,
    pub max_org: f32,
    pub strength: f32,
    pub max_hp: f32,
    pub stats: ActiveUnitStats,
    pub in_frontline: bool,
    pub from_province: u32,
}

impl Combatant {
    /// Construct a full-org, full-strength combatant from computed [`ActiveUnitStats`].
    pub fn from_stats(
        div_id: u32,
        owner: impl Into<String>,
        name: impl Into<String>,
        stats: ActiveUnitStats,
        from_province: u32,
    ) -> Self {
        let max_org = stats.max_org;
        let max_hp = stats.max_hp;
        Combatant {
            div_id,
            owner: owner.into(),
            name: name.into(),
            org: max_org,
            max_org,
            strength: max_hp,
            max_hp,
            stats,
            in_frontline: false,
            from_province,
        }
    }

    #[inline]
    fn strength_ratio(&self) -> f32 {
        if self.max_hp > 0.0 {
            (self.strength / self.max_hp).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    #[inline]
    fn org_ratio(&self) -> f32 {
        if self.max_org > 0.0 {
            (self.org / self.max_org).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// An ongoing land battle in a single defender province.
#[derive(Clone, Debug)]
pub struct ActiveBattle {
    pub id: BattleId,
    /// Defender's province id.
    pub province: u32,
    pub terrain: String,
    pub attacker_tag: String,
    pub defender_tag: String,
    pub attackers: Vec<Combatant>,
    pub defenders: Vec<Combatant>,
    /// `80.0 + 40.0 * extra_directions`.
    pub combat_width: f32,
    pub hours_elapsed: u32,
    pub attacker_tactic: u32,
    pub defender_tactic: u32,
    /// `0.0..=1.0` — `> 0.5` attacker winning, `< 0.5` defender winning.
    pub progress: f32,
    /// River-crossing penalty applied to the attacker (`RIVER_CROSSING_PENALTY*`).
    pub river_penalty: f32,
    /// Fort penalty applied to the attacker (`BASE_FORT_PENALTY × levels`).
    pub fort_penalty: f32,
    /// Defender entrenchment bonus (`DIG_IN_FACTOR × levels`).
    pub entrenchment_bonus: f32,
}

/// Summary of one combat hour for a single battle.
#[derive(Clone, Debug, Default)]
pub struct BattleHourOutcome {
    pub battle_id: BattleId,
    pub province: u32,
    pub finished: bool,
    pub attacker_won: Option<bool>,
    pub retreated_divs: Vec<u32>,
    pub overrun_divs: Vec<u32>,
    pub manpower_lost_att: u32,
    pub manpower_lost_def: u32,
    pub equip_lost_att: f32,
    pub equip_lost_def: f32,
}

/// Manager owning all active land battles and a deterministic RNG seed.
#[derive(Clone, Debug)]
pub struct LandCombatManager {
    pub battles: Vec<ActiveBattle>,
    pub next_id: BattleId,
    pub rng_seed: u64,
    /// Optional shipped tactic catalog (`common/combat_tactics.txt`). When
    /// present its real weights/effects drive selection; otherwise the
    /// built-in table is used.
    pub tactics: Option<crate::tactics::TacticCatalog>,
}

impl Default for LandCombatManager {
    fn default() -> Self {
        Self::new(0xC04B_A701)
    }
}

/// Terrain attack modifier from shipped `common/terrain/00_terrain.txt`.
pub fn terrain_attack_modifier(terrain: &str) -> f32 {
    match terrain.to_ascii_lowercase().as_str() {
        "forest" => -0.15,
        "hills" => -0.25,
        "mountain" | "mountains" => -0.50,
        "urban" | "jungle" => -0.30,
        "marsh" => -0.40,
        _ => 0.0,
    }
}

/// Built-in land tactic table fed into [`TacticContext::evaluate`].
/// Mirrors the shipped `common/combat_tactics.txt` shape (attacker
/// `tactic_basic_attack` / `tactic_assault`, defender
/// `tactic_basic_defend` / `tactic_counterattack`): base weights are the
/// `base = { factor = … }` values, `countered_by` the script links, and
/// `attacker`/`defender` the damage bonuses.
fn default_tactic_dbs() -> (TacticDb, TacticDb) {
    let mk = |id: i64, key: &str, is_attacker: bool, base: i64, countered_by: Option<i64>, attacker: i64, defender: i64| Tactic {
        id,
        key: key.to_string(),
        is_attacker,
        base_weight: base * SCALE,
        countered_by,
        phase: None,
        attacker_bonus: attacker,
        defender_bonus: defender,
    };
    // Attacker: 0 = basic attack, 1 = assault (countered by counterattack)
    let att = TacticDb {
        tactics: vec![
            mk(0, "tactic_basic_attack", true, 4, Some(4), 5_000, 0),
            mk(1, "tactic_assault", true, 2, Some(4), 25_000, 0),
        ],
    };
    // Defender: 3 = basic defend, 4 = counterattack (counters attack/assault)
    let def = TacticDb {
        tactics: vec![
            mk(3, "tactic_basic_defend", false, 4, None, 0, 5_000),
            mk(4, "tactic_counterattack", false, 4, None, 0, 25_000),
        ],
    };
    (att, def)
}

#[inline]
fn to_fp(v: f32) -> i64 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    (v.min(1.0e9) * SCALE as f32).round() as i64
}

fn compute_combat_width(attackers: &[Combatant], terrain: &str) -> f32 {
    let dirs: BTreeSet<u32> = attackers.iter().map(|c| c.from_province).collect();
    let extra = dirs.len().saturating_sub(1) as f32;
    terrain_combat_width(terrain) + ADDITIONAL_COMBAT_WIDTH * extra
}

fn used_frontline_width(side: &[Combatant]) -> f32 {
    side.iter()
        .filter(|c| c.in_frontline)
        .map(|c| c.stats.combat_width.max(0.0))
        .sum()
}

fn frontline_count(side: &[Combatant]) -> usize {
    side.iter().filter(|c| c.in_frontline).count()
}

/// Try to place eligible reserve units into the frontline up to `combat_width`
/// (initial deployment or freshly joining units).
fn fill_frontline_initial(side: &mut [Combatant], combat_width: f32) {
    let mut used = used_frontline_width(side);
    let mut count = frontline_count(side);
    for c in side.iter_mut() {
        if c.in_frontline || c.org <= 0.0 || c.strength <= 0.0 {
            continue;
        }
        let w = c.stats.combat_width.max(0.0);
        if count == 0 || used + w <= combat_width + 1e-4 {
            c.in_frontline = true;
            used += w;
            count += 1;
        }
    }
}

/// Roll hourly reserve reinforcement (`REINFORCE_CHANCE + radio_bonus`) for
/// reserves that fit into available frontline combat width.
fn roll_reinforcements(
    side: &mut [Combatant],
    combat_width: f32,
    chance: f32,
    rng: &mut CombatRng,
) {
    let threshold = (chance.clamp(0.0, 1.0) * 10_000.0).round() as i64;
    if threshold <= 0 {
        return;
    }
    let mut used = used_frontline_width(side);
    for c in side.iter_mut() {
        if c.in_frontline || c.org <= 0.0 || c.strength <= 0.0 {
            continue;
        }
        let w = c.stats.combat_width.max(0.0);
        if used + w <= combat_width + 1e-4 && rng.roll_range(10_000) < threshold {
            c.in_frontline = true;
            used += w;
        }
    }
}

fn select_tactic(db: &TacticDb, enemy_current: Option<i64>, rng: &mut CombatRng) -> u32 {
    // The engine boosts the tactic that counters the enemy's current one by
    // (1 + INITIATIVE_PICK_COUNTER_ADVANTAGE_FACTOR × advantage) (sub_10010d720
    // arg6/arg7). One level of advantage is modeled here.
    let counter_target = enemy_current.and_then(|cur| {
        // find the tactic that `cur` is countered by, if present in this db
        db.by_id(cur).and_then(|t| t.countered_by).filter(|id| db.by_id(*id).is_some())
    });
    let ctx = TacticContext {
        counter_target,
        counter_advantage: 1,
        ..Default::default()
    };
    let allowed = vec![true; db.tactics.len()];
    let (weights, _) = ctx.evaluate(db, &allowed);
    let total: i64 = weights.iter().sum();
    if total <= 0 {
        return db.tactics.first().map(|t| t.id as u32).unwrap_or(0);
    }
    let mut pick = rng.roll_range(total);
    for (i, &w) in weights.iter().enumerate() {
        if pick < w {
            return db.tactics[i].id as u32;
        }
        pick -= w;
    }
    db.tactics.last().map(|t| t.id as u32).unwrap_or(0)
}

fn tactic_bonus_fp(
    db: &TacticDb,
    chosen_id: u32,
    as_attacker: bool,
    enemy_db: &TacticDb,
    enemy_id: u32,
) -> i64 {
    // If the enemy's tactic is the one that counters ours, our bonus is
    // cancelled (the counter-tactic effect).
    if enemy_db.is_countered_by(chosen_id as i64, enemy_id as i64) {
        return 0;
    }
    db.by_id(chosen_id as i64)
        .map(|t| if as_attacker { t.attacker_bonus } else { t.defender_bonus })
        .unwrap_or(0)
}

fn compute_progress(attackers: &[Combatant], defenders: &[Combatant]) -> f32 {
    let side_score = |side: &[Combatant]| -> f32 {
        side.iter()
            .filter(|c| c.org > 0.0 && c.strength > 0.0)
            .map(|c| {
                let presence = if c.in_frontline { 1.0 } else { 0.5 };
                let org_r = c.org_ratio();
                let str_r = c.strength_ratio();
                let power = (c.stats.soft_attack
                    + c.stats.hard_attack
                    + c.stats.defense
                    + c.stats.breakthrough)
                    .max(1.0);
                presence * power * (0.7 * org_r + 0.3 * str_r)
            })
            .sum::<f32>()
    };
    let att = side_score(attackers);
    let def = side_score(defenders);
    let total = att + def;
    if total <= 0.0 {
        0.5
    } else {
        (att / total).clamp(0.0, 1.0)
    }
}

/// Execute one side's damage pass (`sub_10010afc0` firing shuffle +
/// `DAMAGE_SPLIT_ON_FIRST_TARGET` + decompiled `armor_band`, `dice_faces`,
/// `compute_hits`, and `apply_hit`).
///
/// Returns `(manpower_lost_by_targets, equip_lost_by_targets)`.
#[allow(clippy::too_many_arguments)]
fn damage_pass_side(
    shooters: &[Combatant],
    targets: &mut [Combatant],
    shooters_are_attackers: bool,
    terrain_att_mod: f32,
    target_defense_mod: f32,
    attack_air_mod: f32,
    target_defense_air_mod: f32,
    tactic_mod_fp: i64,
    defs: &CombatDefines,
    rng: &mut CombatRng,
) -> (u32, f32) {
    let shooter_idxs: Vec<usize> = shooters
        .iter()
        .enumerate()
        .filter(|(_, c)| c.in_frontline && c.org > 0.0 && c.strength > 0.0)
        .map(|(i, _)| i)
        .collect();
    let target_idxs: Vec<usize> = targets
        .iter()
        .enumerate()
        .filter(|(_, c)| c.in_frontline && c.org > 0.0 && c.strength > 0.0)
        .map(|(i, _)| i)
        .collect();
    if shooter_idxs.is_empty() || target_idxs.is_empty() {
        return (0, 0.0);
    }

    let mut order = shooter_idxs;
    rng.shuffle(&mut order);

    // Per-target defense/breakthrough pool for this hour.
    let mut def_pool: Vec<f32> = target_idxs
        .iter()
        .map(|&ti| {
            let t = &targets[ti];
            let base = if shooters_are_attackers {
                t.stats.defense
            } else {
                t.stats.breakthrough
            };
            let def_mod = (1.0 + target_defense_mod).max(0.0);
            let air_mod = (1.0 + target_defense_air_mod).max(0.05);
            (base * def_mod * air_mod * t.strength_ratio()).max(0.0)
        })
        .collect();

    let split = defs.damage_split_on_first_target.min(9 * SCALE);
    let att_mult = if shooters_are_attackers {
        (1.0 + terrain_att_mod).max(0.05)
    } else {
        1.0
    } * (1.0 + attack_air_mod).max(0.05);
    let hit_defended = 1.0 - BASE_CHANCE_TO_AVOID_HIT;
    let hit_undefended = 1.0 - CHANCE_TO_AVOID_HIT_AT_NO_DEF;

    let mut total_mp_lost: f32 = 0.0;
    let mut total_eq_lost: f32 = 0.0;

    for &si in &order {
        let shooter = &shooters[si];
        let eff_scale = shooter.strength_ratio() * att_mult;
        let eff_sa = shooter.stats.soft_attack * eff_scale;
        let eff_ha = shooter.stats.hard_attack * eff_scale;
        if eff_sa <= 0.0 && eff_ha <= 0.0 {
            continue;
        }

        let alive_targets: Vec<usize> = (0..target_idxs.len())
            .filter(|&k| {
                let t = &targets[target_idxs[k]];
                t.org > 0.0 && t.strength > 0.0
            })
            .collect();
        if alive_targets.is_empty() {
            break;
        }

        let n = alive_targets.len() as i64;
        let rest = (SCALE - split) / n;
        let focus_k = alive_targets
            .iter()
            .copied()
            .min_by(|&a, &b| {
                targets[target_idxs[a]]
                    .org
                    .total_cmp(&targets[target_idxs[b]].org)
            })
            .unwrap_or(alive_targets[0]);

        for &k in &alive_targets {
            let ti = target_idxs[k];
            let share = if k == focus_k { rest + split } else { rest };
            let target = &mut targets[ti];
            let h = target.stats.hardness.clamp(0.0, 1.0);
            let incoming = ((1.0 - h) * eff_sa + h * eff_ha) * (share as f32 / SCALE as f32);
            if incoming <= 0.0 {
                continue;
            }

            let blocked = incoming.min(def_pool[k].max(0.0));
            let unblocked = (incoming - blocked).max(0.0);
            def_pool[k] = (def_pool[k] - blocked).max(0.0);
            let hit_prob = (blocked * hit_defended + unblocked * hit_undefended) / incoming;

            let band = armor_band(
                to_fp(shooter.stats.piercing),
                to_fp(target.stats.armor),
                &defs.piercing_thresholds,
            );
            let band_mult = defs.damage_multiplier(band);
            let faces = dice_faces(defs, to_fp(shooter.stats.armor), to_fp(target.stats.piercing));
            let attack_stat = to_fp(hit_prob * 10.0);
            let hits = compute_hits(
                rng,
                attack_stat,
                tactic_mod_fp,
                0,
                share,
                to_fp(h),
                to_fp(eff_sa),
                to_fp(eff_ha),
            );

            for _ in 0..hits {
                let (org_fp, str_fp) = apply_hit(rng, defs, faces, band_mult, 10 * SCALE);
                let org_dmg = org_fp as f32 / SCALE as f32;
                let hp_dmg = str_fp as f32 / SCALE as f32;
                let actual_hp = hp_dmg.min(target.strength.max(0.0));
                target.org -= org_dmg;
                target.strength -= hp_dmg;

                if target.max_hp > 0.0 && actual_hp > 0.0 {
                    let hp_frac = actual_hp / target.max_hp;
                    total_mp_lost += hp_frac * target.stats.total_manpower as f32;
                    total_eq_lost += hp_frac * EQUIPMENT_COMBAT_LOSS_FACTOR;
                }
                if target.org <= 0.0 || target.strength <= 0.0 {
                    break;
                }
            }
        }
    }

    (total_mp_lost.round() as u32, total_eq_lost)
}

fn derive_battle_rng(rng_seed: u64, battle_id: BattleId, hour: u32) -> CombatRng {
    let mut x = rng_seed
        .wrapping_add((battle_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add((hour as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    CombatRng::new((x as u32 & 0x7fff_ffff) as i32)
}

fn remove_broken(
    side: &mut Vec<Combatant>,
    retreated: &mut Vec<u32>,
    overrun: &mut Vec<u32>,
) {
    side.retain(|c| {
        if c.strength <= 0.0 {
            overrun.push(c.div_id);
            false
        } else if c.org <= 0.0 {
            retreated.push(c.div_id);
            false
        } else {
            true
        }
    });
}

impl LandCombatManager {
    pub fn new(rng_seed: u64) -> Self {
        LandCombatManager {
            battles: Vec::new(),
            next_id: 1,
            rng_seed,
            tactics: None,
        }
    }

    /// Load the shipped `common/combat_tactics.txt` so real tactic weights,
    /// counter links and damage bonuses drive the hourly round.
    pub fn load_tactics(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.tactics = Some(crate::tactics::TacticCatalog::load(path)?);
        Ok(())
    }

    /// Start a new land battle in `province`, or join an already active battle
    /// there. Recomputes flanking combat width (`80.0 + 40.0 * extra_directions`
    /// per distinct attacker `from_province`), fills frontline slots up to
    /// `combat_width`, and places excess divisions into reserves.
    pub fn start_or_join_battle(
        &mut self,
        province: u32,
        terrain: &str,
        mut attacker: Combatant,
        defenders: Vec<Combatant>,
    ) -> BattleId {
        attacker.in_frontline = false;

        if let Some(battle) = self.battles.iter_mut().find(|b| b.province == province) {
            if !battle.attackers.iter().any(|c| c.div_id == attacker.div_id) {
                battle.attackers.push(attacker);
            }
            for mut d in defenders {
                d.in_frontline = false;
                if !battle.defenders.iter().any(|c| c.div_id == d.div_id) {
                    battle.defenders.push(d);
                }
            }
            battle.combat_width = compute_combat_width(&battle.attackers, &battle.terrain);
            fill_frontline_initial(&mut battle.attackers, battle.combat_width);
            fill_frontline_initial(&mut battle.defenders, battle.combat_width);
            battle.progress = compute_progress(&battle.attackers, &battle.defenders);
            return battle.id;
        }

        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);

        let attacker_tag = attacker.owner.clone();
        let defender_tag = defenders
            .first()
            .map(|d| d.owner.clone())
            .unwrap_or_default();

        let mut attackers = vec![attacker];
        let mut defs: Vec<Combatant> = defenders
            .into_iter()
            .map(|mut d| {
                d.in_frontline = false;
                d
            })
            .collect();

        let combat_width = compute_combat_width(&attackers, terrain);
        fill_frontline_initial(&mut attackers, combat_width);
        fill_frontline_initial(&mut defs, combat_width);
        let progress = compute_progress(&attackers, &defs);

        self.battles.push(ActiveBattle {
            id,
            province,
            terrain: terrain.to_string(),
            attacker_tag,
            defender_tag,
            attackers,
            defenders: defs,
            combat_width,
            hours_elapsed: 0,
            attacker_tactic: 0,
            defender_tactic: 3,
            progress,
            river_penalty: 0.0,
            fort_penalty: 0.0,
            entrenchment_bonus: 0.0,
        });
        id
    }

    /// Set the province environment for an active battle: river crossing
    /// (`Some(true)` = large river), fort levels and defender dug-in levels.
    /// Penalties are the shipped defines (`RIVER_CROSSING_PENALTY*`,
    /// `BASE_FORT_PENALTY`, `DIG_IN_FACTOR`).
    pub fn set_battle_environment(
        &mut self,
        province: u32,
        river: Option<bool>,
        fort_levels: u32,
        dig_in_levels: u32,
    ) -> bool {
        let Some(battle) = self.battles.iter_mut().find(|b| b.province == province) else {
            return false;
        };
        battle.river_penalty = match river {
            Some(true) => RIVER_CROSSING_PENALTY_LARGE,
            Some(false) => RIVER_CROSSING_PENALTY,
            None => 0.0,
        };
        battle.fort_penalty = BASE_FORT_PENALTY * fort_levels.min(10) as f32;
        battle.entrenchment_bonus = entrenchment_bonus(dig_in_levels);
        true
    }

    /// Advance every active land battle by one combat hour using the base
    /// `REINFORCE_CHANCE` (`0.02`).
    pub fn tick_hour(&mut self) -> Vec<BattleHourOutcome> {
        self.tick_hour_with_reinforce_bonus(0.0)
    }

    /// Advance every active land battle by one combat hour with an additional
    /// radio/initiative reinforcement bonus added to `REINFORCE_CHANCE`.
    pub fn tick_hour_with_reinforce_bonus(&mut self, radio_bonus: f32) -> Vec<BattleHourOutcome> {
        self.tick_hour_with_air(radio_bonus, 0.0, 0.0)
    }

    /// Advance every active land battle by one combat hour with air support.
    ///
    /// * `radio_bonus` — added to `REINFORCE_CHANCE`.
    /// * `attacker_cas_bonus` — close-air-support attack bonus for the
    ///   attacker (≥ 0, e.g. `NMilitary::AIR_SUPPORT_BASE` scaled by the
    ///   CAS mission strength computed in `cw-world::air`).
    /// * `attacker_air_superiority` — attacker air superiority in
    ///   `-1.0..=1.0` (positive = attacker holds the air). The side facing
    ///   enemy superiority has its defense reduced by
    ///   `ENEMY_AIR_SUPERIORITY_IMPACT` (`-0.35`) scaled by that margin.
    pub fn tick_hour_with_air(
        &mut self,
        radio_bonus: f32,
        attacker_cas_bonus: f32,
        attacker_air_superiority: f32,
    ) -> Vec<BattleHourOutcome> {
        let defs = CombatDefines::default();
        let (att_tactics, def_tactics) = match &self.tactics {
            Some(cat) => (cat.db_for(true), cat.db_for(false)),
            None => default_tactic_dbs(),
        };
        let reinforce_chance = (REINFORCE_CHANCE + radio_bonus).clamp(0.0, 1.0);
        let seed = self.rng_seed;
        let superiority = attacker_air_superiority.clamp(-1.0, 1.0);
        let impact = defs.enemy_air_superiority_impact as f32 / SCALE as f32;
        let defender_air_penalty = if superiority > 0.0 { impact * superiority } else { 0.0 };
        let attacker_air_penalty = if superiority < 0.0 { impact * -superiority } else { 0.0 };
        let attacker_cas_bonus = attacker_cas_bonus.max(0.0);

        let mut outcomes = Vec::with_capacity(self.battles.len());
        let mut finished_ids = BTreeSet::new();

        for battle in &mut self.battles {
            battle.hours_elapsed = battle.hours_elapsed.saturating_add(1);
            let mut rng = derive_battle_rng(seed, battle.id, battle.hours_elapsed);

            if battle.hours_elapsed == 1 || battle.hours_elapsed % TACTIC_SWAP_FREQUENCY == 0 {
                let prev_def = Some(battle.defender_tactic as i64);
                let prev_att = Some(battle.attacker_tactic as i64);
                battle.attacker_tactic = select_tactic(&att_tactics, prev_def, &mut rng);
                battle.defender_tactic = select_tactic(&def_tactics, prev_att, &mut rng);
            }

            battle.combat_width = compute_combat_width(&battle.attackers, &battle.terrain);
            let terrain_att_mod = terrain_attack_modifier(&battle.terrain)
                + battle.river_penalty
                + battle.fort_penalty;
            let att_tac_fp = tactic_bonus_fp(
                &att_tactics,
                battle.attacker_tactic,
                true,
                &def_tactics,
                battle.defender_tactic,
            );
            let def_tac_fp = tactic_bonus_fp(
                &def_tactics,
                battle.defender_tactic,
                false,
                &att_tactics,
                battle.attacker_tactic,
            );

            // Simultaneous hourly round (CCombat::Round = sub_1000ff4a0):
            // attackers fire at defenders, defenders fire at attackers.
            let att_snapshot = battle.attackers.clone();
            let def_snapshot = battle.defenders.clone();
            let (mp_lost_def, eq_lost_def) = damage_pass_side(
                &att_snapshot,
                &mut battle.defenders,
                true,
                terrain_att_mod,
                battle.entrenchment_bonus,
                attacker_cas_bonus,
                defender_air_penalty,
                att_tac_fp,
                &defs,
                &mut rng,
            );
            let (mp_lost_att, eq_lost_att) = damage_pass_side(
                &def_snapshot,
                &mut battle.attackers,
                false,
                0.0,
                0.0,
                0.0,
                attacker_air_penalty,
                def_tac_fp,
                &defs,
                &mut rng,
            );

            let mut outcome = BattleHourOutcome {
                battle_id: battle.id,
                province: battle.province,
                finished: false,
                attacker_won: None,
                retreated_divs: Vec::new(),
                overrun_divs: Vec::new(),
                manpower_lost_att: mp_lost_att,
                manpower_lost_def: mp_lost_def,
                equip_lost_att: eq_lost_att,
                equip_lost_def: eq_lost_def,
            };

            remove_broken(
                &mut battle.attackers,
                &mut outcome.retreated_divs,
                &mut outcome.overrun_divs,
            );
            remove_broken(
                &mut battle.defenders,
                &mut outcome.retreated_divs,
                &mut outcome.overrun_divs,
            );

            battle.combat_width = compute_combat_width(&battle.attackers, &battle.terrain);

            // Reinforce BEFORE deciding the battle is over: a side whose
            // frontline has just retreated but which still holds reserve
            // divisions is not defeated (the engine feeds reserves into the
            // vacated width; only an empty side ends the battle).
            roll_reinforcements(
                &mut battle.attackers,
                battle.combat_width,
                reinforce_chance,
                &mut rng,
            );
            roll_reinforcements(
                &mut battle.defenders,
                battle.combat_width,
                reinforce_chance,
                &mut rng,
            );

            let att_alive = !battle.attackers.is_empty();
            let def_alive = !battle.defenders.is_empty();

            if def_alive && att_alive {
                battle.progress = compute_progress(&battle.attackers, &battle.defenders);
            } else if !def_alive && att_alive {
                outcome.finished = true;
                outcome.attacker_won = Some(true);
                battle.progress = 1.0;
                finished_ids.insert(battle.id);
            } else {
                outcome.finished = true;
                outcome.attacker_won = Some(false);
                battle.progress = 0.0;
                finished_ids.insert(battle.id);
            }

            outcomes.push(outcome);
        }

        if !finished_ids.is_empty() {
            self.battles.retain(|b| !finished_ids.contains(&b.id));
        }

        outcomes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::{
        calculate_active_unit_stats, default_armor_battalion, default_infantry_battalion,
        UnitStatModifiers,
    };

    fn inf_stats() -> ActiveUnitStats {
        calculate_active_unit_stats(
            &vec![default_infantry_battalion(); 9],
            1.0,
            1.0,
            &UnitStatModifiers::default(),
        )
    }

    fn inf_20w_stats() -> ActiveUnitStats {
        calculate_active_unit_stats(
            &vec![default_infantry_battalion(); 10],
            1.0,
            1.0,
            &UnitStatModifiers::default(),
        )
    }

    fn armor_stats() -> ActiveUnitStats {
        // 6 medium armor + 4 infantry = 20w armored division with high armor & hardness
        let mut b = vec![default_armor_battalion(); 6];
        b.extend(vec![default_infantry_battalion(); 4]);
        calculate_active_unit_stats(&b, 1.0, 1.0, &UnitStatModifiers::default())
    }

    #[test]
    fn three_vs_one_infantry_resolves_deterministically_to_attacker_victory() {
        let run = || {
            let mut mgr = LandCombatManager::new(0x1939_0901);
            let s = inf_stats();
            let def = Combatant::from_stats(100, "POL", "1. Dywizja", s.clone(), 50);
            let id = mgr.start_or_join_battle(
                50,
                "plains",
                Combatant::from_stats(1, "GER", "1. Infanterie", s.clone(), 10),
                vec![def],
            );
            mgr.start_or_join_battle(
                50,
                "plains",
                Combatant::from_stats(2, "GER", "2. Infanterie", s.clone(), 10),
                vec![],
            );
            mgr.start_or_join_battle(
                50,
                "plains",
                Combatant::from_stats(3, "GER", "3. Infanterie", s, 10),
                vec![],
            );
            assert_eq!(mgr.battles[0].id, id);
            assert!(mgr.battles[0].progress > 0.5, "3v1 starts favored for attacker");

            let mut hours = 0u32;
            let mut total_mp_def = 0u32;
            let mut total_eq_def = 0.0f32;
            let mut won = None;
            while !mgr.battles.is_empty() && hours < 500 {
                let outs = mgr.tick_hour();
                hours += 1;
                let o = &outs[0];
                total_mp_def += o.manpower_lost_def;
                total_eq_def += o.equip_lost_def;
                if o.finished {
                    won = o.attacker_won;
                }
            }
            (hours, won, total_mp_def, total_eq_def)
        };

        let r1 = run();
        let r2 = run();
        assert_eq!(r1.0, r2.0, "deterministic duration");
        assert_eq!(r1.1, r2.1, "deterministic winner");
        assert_eq!(r1.2, r2.2, "deterministic casualties");
        assert_eq!(r1.1, Some(true), "3v1 infantry must end in attacker victory");
        assert!(r1.0 > 0 && r1.0 < 500, "resolved in {} hours", r1.0);
        assert!(r1.2 > 0, "defender took manpower casualties");
        assert!(r1.3 > 0.0, "defender took equipment losses");
    }

    #[test]
    fn width_overflow_puts_fifth_division_in_reserves_and_reinforces_on_retreat() {
        let mut mgr = LandCombatManager::new(0x5555_0001);
        let s20 = inf_20w_stats();
        // Defenders with high defense/org so the frontline fight stays active
        // long enough for a 2%/hr reserve reinforcement roll after div 1 retreats.
        let mut def_stats = inf_20w_stats();
        def_stats.max_org = 180.0;
        let defenders = vec![
            Combatant::from_stats(200, "FRA", "1re Inf", def_stats.clone(), 99),
            Combatant::from_stats(201, "FRA", "2e Inf", def_stats, 99),
        ];

        // 5 × 20w attackers from the SAME province (10) -> width 80 -> 4 frontline, 5th in reserves
        for div_id in 1..=5 {
            let mut att =
                Combatant::from_stats(div_id, "GER", format!("Div {div_id}"), s20.clone(), 10);
            if div_id == 1 {
                // Low org on div 1 so it retreats early while divs 2..4 hold the frontline
                att.org = 0.5;
            } else {
                // Give divs 2..5 ample org so frontline stays active during reserve rolls
                att.org = 180.0;
                att.max_org = 180.0;
            }
            mgr.start_or_join_battle(
                99,
                "plains",
                att,
                if div_id == 1 { defenders.clone() } else { vec![] },
            );
        }

        let b = &mgr.battles[0];
        assert!((b.combat_width - 80.0).abs() < 1e-4);
        assert_eq!(b.attackers.iter().filter(|c| c.in_frontline).count(), 4);
        assert!(
            !b.attackers[4].in_frontline,
            "5th 20w division must start in reserves"
        );

        // Tick until div 1 retreats and div 5 reinforces into the vacated 20w slot
        let mut div1_retreated = false;
        let mut div5_reinforced = false;
        for _ in 0..300 {
            if mgr.battles.is_empty() {
                break;
            }
            let outs = mgr.tick_hour();
            if outs[0].retreated_divs.contains(&1) {
                div1_retreated = true;
            }
            if let Some(battle) = mgr.battles.first() {
                if battle.attackers.iter().any(|c| c.div_id == 5 && c.in_frontline) {
                    div5_reinforced = true;
                    break;
                }
            }
        }
        assert!(div1_retreated, "low-org frontline div 1 must retreat");
        assert!(div5_reinforced, "reserve div 5 must reinforce once width opens");
    }

    #[test]
    fn flanking_from_second_province_expands_combat_width_by_40() {
        let mut mgr = LandCombatManager::new(7);
        let s20 = inf_20w_stats();
        let def = Combatant::from_stats(90, "SOV", "Def", s20.clone(), 5);
        for div_id in 1..=4 {
            mgr.start_or_join_battle(
                5,
                "plains",
                Combatant::from_stats(div_id, "GER", format!("A{div_id}"), s20.clone(), 1),
                if div_id == 1 { vec![def.clone()] } else { vec![] },
            );
        }
        assert!((mgr.battles[0].combat_width - 80.0).abs() < 1e-4);

        // 5th division attacks from a second province (2) -> width 120 -> fits in frontline!
        mgr.start_or_join_battle(
            5,
            "plains",
            Combatant::from_stats(5, "GER", "Flanker", s20, 2),
            vec![],
        );
        assert!((mgr.battles[0].combat_width - 120.0).abs() < 1e-4);
        assert_eq!(mgr.battles[0].attackers.iter().filter(|c| c.in_frontline).count(), 5);
    }

    #[test]
    fn zero_org_retreats_and_zero_strength_overruns() {
        let mut mgr = LandCombatManager::new(42);
        let s = inf_stats();
        let att = Combatant::from_stats(1, "GER", "Att", s.clone(), 1);
        let mut low_org_def = Combatant::from_stats(2, "POL", "LowOrg", s.clone(), 2);
        low_org_def.org = 0.01;
        let mut low_hp_def = Combatant::from_stats(3, "POL", "LowHP", s, 2);
        low_hp_def.strength = 0.01;

        mgr.start_or_join_battle(2, "plains", att, vec![low_org_def, low_hp_def]);

        let mut retreated = Vec::new();
        let mut overrun = Vec::new();
        for _ in 0..20 {
            if mgr.battles.is_empty() {
                break;
            }
            let outs = mgr.tick_hour();
            retreated.extend(&outs[0].retreated_divs);
            overrun.extend(&outs[0].overrun_divs);
        }
        assert!(retreated.contains(&2), "0-org division must retreat: {retreated:?}");
        assert!(overrun.contains(&3), "0-strength division must be overrun: {overrun:?}");
        assert!(mgr.battles.is_empty(), "battle ends once all defenders are gone");
    }

    #[test]
    fn defender_wins_when_armored_against_infantry() {
        let mut mgr = LandCombatManager::new(0xA4A0_0001);
        let att_inf = Combatant::from_stats(1, "ITA", "Inf", inf_stats(), 10);
        let def_tank = Combatant::from_stats(2, "UK", "Armored", armor_stats(), 20);
        assert!(
            def_tank.stats.armor > att_inf.stats.piercing * 2.0,
            "tank armor {} must outclass infantry piercing {}",
            def_tank.stats.armor,
            att_inf.stats.piercing
        );

        mgr.start_or_join_battle(20, "plains", att_inf, vec![def_tank]);

        let mut winner = None;
        for _ in 0..500 {
            if mgr.battles.is_empty() {
                break;
            }
            let outs = mgr.tick_hour();
            if outs[0].finished {
                winner = outs[0].attacker_won;
            }
        }
        assert_eq!(
            winner,
            Some(false),
            "armored defender must defeat lone infantry attacker"
        );
    }

    #[test]
    fn defender_wins_when_outnumbering_attacker() {
        let mut mgr = LandCombatManager::new(0x0001_0003);
        let s = inf_stats();
        let att = Combatant::from_stats(1, "GER", "1. Inf", s.clone(), 1);
        let defs = vec![
            Combatant::from_stats(10, "SOV", "1. Rifle", s.clone(), 2),
            Combatant::from_stats(11, "SOV", "2. Rifle", s.clone(), 2),
            Combatant::from_stats(12, "SOV", "3. Rifle", s, 2),
        ];
        mgr.start_or_join_battle(2, "hills", att, defs);
        assert!(mgr.battles[0].progress < 0.5, "1v3 starts favored for defender");

        let mut winner = None;
        for _ in 0..500 {
            if mgr.battles.is_empty() {
                break;
            }
            let outs = mgr.tick_hour();
            if outs[0].finished {
                winner = outs[0].attacker_won;
            }
        }
        assert_eq!(winner, Some(false), "3 defenders must repel 1 attacker");
    }

    #[test]
    fn environment_penalties_follow_shipped_defines() {
        // RIVER_CROSSING_PENALTY (-0.3), _LARGE (-0.6), BASE_FORT_PENALTY (-0.15)
        assert!((attacker_environment_penalty(None, 0) - 0.0).abs() < 1e-6);
        assert!((attacker_environment_penalty(Some(false), 0) + 0.30).abs() < 1e-6);
        assert!((attacker_environment_penalty(Some(true), 0) + 0.60).abs() < 1e-6);
        assert!((attacker_environment_penalty(None, 2) + 0.30).abs() < 1e-6);
        // DIG_IN_FACTOR 0.02 × levels, capped at UNIT_DIGIN_CAP (5)
        assert!((entrenchment_bonus(3) - 0.06).abs() < 1e-6);
        assert!((entrenchment_bonus(9) - 0.10).abs() < 1e-6);
    }

    #[test]
    fn set_battle_environment_applies_to_the_active_battle() {
        let mut mgr = LandCombatManager::new(7);
        let s = inf_stats();
        mgr.start_or_join_battle(
            50,
            "plains",
            Combatant::from_stats(1, "GER", "1. Inf", s.clone(), 10),
            vec![Combatant::from_stats(100, "POL", "1. Dyw", s, 50)],
        );
        assert!(mgr.set_battle_environment(50, Some(true), 2, 4));
        let b = &mgr.battles[0];
        assert!((b.river_penalty + 0.60).abs() < 1e-6);
        assert!((b.fort_penalty + 0.30).abs() < 1e-6);
        assert!((b.entrenchment_bonus - 0.08).abs() < 1e-6);
        assert!(!mgr.set_battle_environment(999, None, 0, 0));
    }

    #[test]
    fn terrain_combat_width_matches_shipped_terrain_data() {
        // common/terrain/00_terrain.txt categories.*.combat_width
        assert_eq!(terrain_combat_width("plains"), 80.0);
        assert_eq!(terrain_combat_width("urban"), 80.0);
        assert_eq!(terrain_combat_width("forest"), 60.0);
        assert_eq!(terrain_combat_width("jungle"), 60.0);
        assert_eq!(terrain_combat_width("hills"), 70.0);
        assert_eq!(terrain_combat_width("mountain"), 50.0);
        assert_eq!(terrain_combat_width("marsh"), 50.0);
        assert_eq!(terrain_combat_width("unknown"), BASE_COMBAT_WIDTH);

        let mut mgr = LandCombatManager::new(11);
        let s = inf_stats();
        mgr.start_or_join_battle(
            10,
            "forest",
            Combatant::from_stats(1, "GER", "A", s.clone(), 1),
            vec![Combatant::from_stats(2, "POL", "D", s, 2)],
        );
        assert!((mgr.battles[0].combat_width - 60.0).abs() < 1e-4);
    }

    #[test]
    fn reserve_defender_keeps_battle_alive_after_frontline_retreats() {
        let mut mgr = LandCombatManager::new(0x5EED_0001);
        let mut weak = inf_stats();
        weak.max_org = 10.0;
        let mut strong = inf_stats();
        strong.max_org = 200.0;
        let mut front = Combatant::from_stats(200, "FRA", "Front", weak, 99);
        front.org = 0.01;
        let mut reserve = Combatant::from_stats(201, "FRA", "Reserve", strong, 99);
        reserve.org = 200.0;
        let defs = vec![front, reserve];
        let mut att = Combatant::from_stats(1, "GER", "Att", inf_stats(), 10);
        att.org = 200.0;
        att.max_org = 200.0;
        mgr.start_or_join_battle(99, "plains", att, defs);

        let mut retreated = false;
        let mut reserve_reached_front = false;
        for _ in 0..800 {
            if mgr.battles.is_empty() {
                break;
            }
            let outs = mgr.tick_hour();
            let o = &outs[0];
            if o.retreated_divs.contains(&200) {
                retreated = true;
                assert!(
                    !o.finished,
                    "a reserve defender must keep the battle alive after a frontline retreat"
                );
            }
            if let Some(b) = mgr.battles.first() {
                if b.defenders.iter().any(|c| c.div_id == 201 && c.in_frontline) {
                    reserve_reached_front = true;
                    break;
                }
            }
        }
        assert!(retreated, "weak frontline defender must retreat");
        assert!(reserve_reached_front, "reserve defender must reinforce the vacated slot");
    }

    #[test]
    fn air_superiority_and_cas_shift_land_combat_damage() {
        let mk = || {
            let mut mgr = LandCombatManager::new(0xA1B2_C3D4);
            let s = inf_stats();
            mgr.start_or_join_battle(
                10,
                "plains",
                Combatant::from_stats(1, "GER", "A", s.clone(), 1),
                vec![Combatant::from_stats(2, "POL", "D", s, 2)],
            );
            mgr
        };

        let mut favourable = mk();
        let out_fav = favourable.tick_hour_with_air(0.0, 0.0, 1.0);
        let mut unfavourable = mk();
        let out_unfav = unfavourable.tick_hour_with_air(0.0, 0.0, -1.0);
        let mut no_air = mk();
        let out_none = no_air.tick_hour_with_air(0.0, 0.0, 0.0);

        // With attacker air superiority the defender's defense is reduced,
        // so the attacker inflicts more casualties; with enemy superiority the
        // attacker's own defense is reduced and it suffers more.
        assert!(
            out_fav[0].manpower_lost_def >= out_none[0].manpower_lost_def,
            "friendly air superiority must not reduce attacker damage"
        );
        assert!(
            out_unfav[0].manpower_lost_att >= out_none[0].manpower_lost_att,
            "enemy air superiority must not reduce damage against the attacker"
        );
        assert!(
            out_unfav[0].manpower_lost_att > out_fav[0].manpower_lost_att,
            "attacker casualties must be higher under enemy air superiority"
        );

        // CAS attack bonus increases the damage the attacker lands.
        let mut cas = mk();
        let out_cas = cas.tick_hour_with_air(0.0, 0.25, 0.0);
        assert!(
            out_cas[0].manpower_lost_def > out_none[0].manpower_lost_def,
            "CAS bonus must increase defender casualties: {} vs {}",
            out_cas[0].manpower_lost_def,
            out_none[0].manpower_lost_def
        );
    }
}



