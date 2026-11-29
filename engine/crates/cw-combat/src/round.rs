//! The round — the engine order of sub_1000ff4a0 (CCombat::Round)
//! and the damage pass sub_10010afc0, on modeled stat inputs.
//!
//! The engine's round:
//! 1. both sides' stat pass (vtable+0xb8 = sub_100103e00 — the
//!    per-division stat collection; here the caller supplies the
//!    per-division stats as inputs);
//! 2. both sides' damage pass (vtable+0xa0 = sub_10010afc0):
//!    shuffle the committed divisions (Fisher–Yates), then per
//!    attacker: per-target hits, the split share, one focused
//!    extra shot at the weakest target;
//! 3. the post phases (+0x78 XP/equipment, +0x108 — ledgered).
//!
//! The share law (sub_10010afc0): the first target takes
//! `share = min(defender_mix + DAMAGE_SPLIT_ON_FIRST_TARGET,
//! 90%)` and the rest the remainder split; per-hit shares scale by
//! `(1e5 − that)/1e5` for subsequent targets.

use crate::damage::{apply_hit, armor_band, compute_hits, dice_faces, CombatDefines};
use crate::rng::CombatRng;
use crate::SCALE;

/// One division's combat-relevant stats (the 78-slot stat stack's
/// combat subset — INPUTS here; the stat pass that computes them
/// is sub_100103e00/sub_100080f00, ledgered open).
#[derive(Clone, Debug)]
pub struct Division {
    pub id: i64,
    /// The attack stat (slot 0, `sub_1017120f0(div, 0)`).
    pub attack: i64,
    /// Soft/hard attack for the defender-mix (the /10 pair,
    /// `+0xa8/+0xb0`).
    pub soft_attack: i64,
    pub hard_attack: i64,
    /// Hardness (`+0xa0`).
    pub hardness: i64,
    /// Armor / piercing (`+0x280` / `+0x288`).
    pub armor: i64,
    pub piercing: i64,
    /// Current organization / strength (the damage targets).
    pub org: i64,
    pub strength: i64,
}

/// One side of a combat. `attacker` = the engine's side flag
/// (`combatant+0xb8` qword 0x17 = 1).
#[derive(Clone, Debug)]
pub struct Combatant {
    pub attacker: bool,
    /// The committed divisions (`combatant+0x20` array / +0x2c
    /// count).
    pub divisions: Vec<Division>,
    /// The side's tactic multiplier (the tactic pair
    /// `sub_100109510(attacker, defender) + 1e5`; the tactic
    /// system itself is [`crate::tactics`]).
    pub tactic: i64,
    /// GIE_DIVISION_ATTACK_BONUS_ON_CORE / _DEFENSE (data_
    /// 1034259b8/9c8) — 0 by default.
    pub core_bonus: i64,
    /// The per-hit scale stat (`(arg7 + side_stat)·1e5` in
    /// sub_100108a70 — partially identified; 1e5 = neutral).
    pub per_hit_scale: i64,
}

/// A land combat — two sides (CCombat+0x28/+0x30).
#[derive(Clone, Debug)]
pub struct Combat {
    pub attacker: Combatant,
    pub defender: Combatant,
    pub defines: CombatDefines,
}

impl Default for Combatant {
    fn default() -> Self {
        Combatant {
            attacker: false,
            divisions: Vec::new(),
            tactic: SCALE,
            core_bonus: 0,
            per_hit_scale: SCALE,
        }
    }
}

/// One round's results (per-division damage totals — for the
/// differentials and the UI).
#[derive(Clone, Debug, Default)]
pub struct RoundLog {
    pub hits: i64,
    pub org_damage: i64,
    pub str_damage: i64,
}

/// One hour of combat: the engine-ordered round.
///
/// Returns per-side logs. The `rng` is shared across both damage
/// passes exactly like the engine's single counter state.
pub fn round_hour(c: &mut Combat, rng: &mut CombatRng) -> (RoundLog, RoundLog) {
    let mut a_log = RoundLog::default();
    let mut d_log = RoundLog::default();

    // damage pass A→B (the attacker side first — the engine calls
    // A->+0xa0(A,B) then B->+0xa0(B,A))
    damage_pass(&mut c.attacker, &mut c.defender, &c.defines, rng, &mut a_log);
    // damage pass B→A
    damage_pass(&mut c.defender, &mut c.attacker, &c.defines, rng, &mut d_log);

    (a_log, d_log)
}

/// The damage pass (sub_10010afc0): shuffle the FIRING side's
/// divisions, then per attacker: the per-target loop with share
/// `target_share × (1e5 − DAMAGE_SPLIT)/1e5` and one final
/// FOCUSED shot with share `DAMAGE_SPLIT` at the lowest-defense
/// target (the engine's first-target law — the decompile's loop
/// + the trailing `sub_100108e00(…, rdx_13, …)` call).
fn damage_pass(
    side: &mut Combatant,
    enemy: &mut Combatant,
    defs: &CombatDefines,
    rng: &mut CombatRng,
    log: &mut RoundLog,
) {
    if side.divisions.is_empty() || enemy.divisions.is_empty() {
        return;
    }
    let split = defs.damage_split_on_first_target.min(9 * SCALE);
    // the Fisher–Yates firing order (the engine shuffles the
    // firing side's array)
    let mut order: Vec<usize> = (0..side.divisions.len()).collect();
    rng.shuffle(&mut order);

    for &ai in &order {
        let attacker = side.divisions[ai].clone();
        // the per-target loop pass: equal target shares of
        // (1 − split) (the /10-targeting weights are the S6
        // SOFT/HARD_ATTACK_TARGETING_FACTOR inputs — modeled
        // equal here, ledgered)
        let n = enemy.divisions.len() as i64;
        let rest = (SCALE - split) / n;
        let focus_idx = enemy
            .divisions
            .iter()
            .enumerate()
            .min_by_key(|(_, d)| d.org)
            .map(|(i, _)| i)
            .unwrap_or(0);
        for (ti, target) in enemy.divisions.iter_mut().enumerate() {
            let share = if ti == focus_idx { rest + split } else { rest };
            hit_target(rng, defs, side, &attacker, target, share, log);
        }
    }
}

/// One attacker-division × one target-division: the hit roll +
/// the per-hit dice × band multiplier (sub_100108e00 +
/// sub_100108a70).
fn hit_target(
    rng: &mut CombatRng,
    defs: &CombatDefines,
    side: &Combatant,
    attacker: &Division,
    target: &mut Division,
    share: i64,
    log: &mut RoundLog,
) {
    // the two bands: damage from OUR piercing vs THEIR armor; the
    // dice faces from THEIR piercing vs OUR armor
    let band = armor_band(attacker.piercing, target.armor, &defs.piercing_thresholds);
    let mult = defs.damage_multiplier(band);
    let faces = dice_faces(defs, attacker.armor, target.piercing);
    let hits = compute_hits(
        rng,
        attacker.attack,
        side.tactic,
        side.core_bonus,
        share,
        target.hardness,
        attacker.soft_attack,
        attacker.hard_attack,
    );
    for _ in 0..hits {
        let (org, str) = apply_hit(rng, defs, faces, mult, side.per_hit_scale);
        target.org -= org;
        target.strength -= str;
        log.hits += 1;
        log.org_damage += org;
        log.str_damage += str;
        // the engine stops rolling for a destroyed/retreating
        // target (division vtable+0x120 check)
        if target.org <= 0 {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn div(id: i64) -> Division {
        Division {
            id,
            attack: 1_000_000,
            soft_attack: 100_000,
            hard_attack: 0,
            hardness: 0,
            armor: 0,
            piercing: 0,
            org: 10 * SCALE,
            strength: 100 * SCALE,
        }
    }

    #[test]
    fn round_is_deterministic_and_damages_both_sides() {
        let mk = |att: bool| Combatant {
            attacker: att,
            divisions: vec![div(1), div(2)],
            ..Default::default()
        };
        let mut c1 = Combat {
            attacker: mk(true),
            defender: mk(false),
            defines: CombatDefines::default(),
        };
        let mut c2 = c1.clone();
        let mut r1 = CombatRng::new(0xb11);
        let mut r2 = CombatRng::new(0xb11);
        let (a1, d1) = round_hour(&mut c1, &mut r1);
        let (a2, d2) = round_hour(&mut c2, &mut r2);
        assert_eq!(a1.hits, a2.hits);
        assert_eq!(a1.org_damage, a2.org_damage);
        assert_eq!(d1.org_damage, d2.org_damage);
        assert!(a1.org_damage > 0, "attacker deals org damage");
        assert!(d1.org_damage > 0, "defender deals org damage");
        // org was actually subtracted
        assert!(c2.defender.divisions.iter().all(|d| d.org < 10 * SCALE));
        assert!(c2.attacker.divisions.iter().all(|d| d.org < 10 * SCALE));
    }

    #[test]
    fn armor_reduces_damage_via_the_band() {
        // same fight, but the defender gets heavy armor the
        // attacker cannot pierce → band 3 → ×0.50 damage
        let mk = |armor: i64| Combatant {
            attacker: false,
            divisions: vec![Division { armor, ..div(9) }],
            ..Default::default()
        };
        let run = |armor: i64| {
            let mut c = Combat {
                attacker: Combatant {
                    attacker: true,
                    divisions: vec![div(1)],
                    ..Default::default()
                },
                defender: mk(armor),
                defines: CombatDefines::default(),
            };
            let mut r = CombatRng::new(0xb11);
            let (a, _) = round_hour(&mut c, &mut r);
            a.org_damage
        };
        let no_armor = run(0);
        let heavy = run(10_000_000);
        assert!(
            heavy < no_armor,
            "unpierced armor must reduce damage: {heavy} vs {no_armor}"
        );
    }
}
