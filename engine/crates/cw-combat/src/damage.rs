//! The per-hit damage law — sub_100108e00 (combatland.cpp:0x9c4) +
//! the dice split sub_100108a70, with the shipped define values
//! (common/defines/00_defines.lua, NMilitary — the
//! data_10342c/d758 slots resolved via analysis/define_targets.txt).
//!
//! The law (all values in 1e5 fixed point unless noted):
//!
//! ```text
//! raw        = attack_stat × (tactic + 1e5 + attacker_core_bonus)
//!              × share / 1e5 × defender_mix
//! defender_mix = (hardness · hard_attack/10
//!                 + (1e5 − hardness) · soft_attack/10) / 1e5
//! whole      = raw / 1e10
//! hits       = whole + (dice % 100 < (frac_1e5 / 100))
//! ```
//! The /10 on the attack stats and the ×10 on the Bernoulli
//! threshold (`frac/100` against `%100`) are the engine's
//! expected-value form — together they preserve the mean while
//! making a 10%-fraction roll a certainty.
//!
//! Damage multiplication: the band multiplier
//! (`PIERCING_THRESHOLD_DAMAGE_VALUES[band(attacker.piercing /
//! defender.armor)]`), then per hit TWO dice
//! (org on the twist stream, str on the plain cascade) with faces
//! switched by the SECOND band (`defender.piercing /
//! attacker.armor`): fully-outclassed → the ARMOR_ON_SOFT faces.
//! Finally org × [`ORG_DAMAGE_MODIFIER`], str ×
//! [`STR_DAMAGE_MODIFIER`] (both /1e5).

use crate::rng::CombatRng;
use crate::SCALE;

/// The shipped combat defines (common/defines/00_defines.lua,
/// NMilitary) — the decompile's `data_10342c7xx/d7xx/db08` slots.
#[derive(Clone, Debug)]
pub struct CombatDefines {
    /// LAND_COMBAT_ORG_DICE_SIZE (4) — data_10342c768.
    pub org_dice_size: i64,
    /// LAND_COMBAT_STR_DICE_SIZE (2) — data_10342c778.
    pub str_dice_size: i64,
    /// LAND_COMBAT_ORG_ARMOR_ON_SOFT_DICE_SIZE (6) —
    /// data_10342c798.
    pub org_armor_on_soft_dice_size: i64,
    /// LAND_COMBAT_STR_ARMOR_ON_SOFT_DICE_SIZE (2) —
    /// data_10342c788.
    pub str_armor_on_soft_dice_size: i64,
    /// LAND_COMBAT_STR_DAMAGE_MODIFIER (0.060) — data_10342c7d8.
    pub str_damage_modifier: i64,
    /// LAND_COMBAT_ORG_DAMAGE_MODIFIER (0.053) — data_10342c7c8.
    pub org_damage_modifier: i64,
    /// PIERCING_THRESHOLDS {1.00, 0.75, 0.50, 0.00} —
    /// data_10342d738[] (data_10342d744 = the count 4).
    pub piercing_thresholds: Vec<i64>,
    /// PIERCING_THRESHOLD_DAMAGE_VALUES {1.00, 0.80, 0.65, 0.50}
    /// — data_10342d758[].
    pub piercing_threshold_damage_values: Vec<i64>,
    /// DAMAGE_SPLIT_ON_FIRST_TARGET (0.35) — data_10342db08,
    /// clamped at 0.90 (0x15f90 — the define's own comment:
    /// "Modifiers can affect this up to a maximum of 0.9").
    pub damage_split_on_first_target: i64,
    /// ENEMY_AIR_SUPERIORITY_IMPACT (−0.35) — data_10342ca48
    /// (consumed by the stat pass; carried for the caller).
    pub enemy_air_superiority_impact: i64,
    /// DIG_IN_FACTOR (0.02) — data_10342ca18 (stat pass).
    pub dig_in_factor: i64,
}

impl Default for CombatDefines {
    fn default() -> Self {
        CombatDefines {
            org_dice_size: 4,
            str_dice_size: 2,
            org_armor_on_soft_dice_size: 6,
            str_armor_on_soft_dice_size: 2,
            str_damage_modifier: 600,
            org_damage_modifier: 530,
            piercing_thresholds: vec![100_000, 75_000, 50_000, 0],
            piercing_threshold_damage_values: vec![100_000, 80_000, 65_000, 50_000],
            damage_split_on_first_target: 35_000,
            enemy_air_superiority_impact: -35_000,
            dig_in_factor: 2_000,
        }
    }
}

impl CombatDefines {
    /// The damage-multiplier band (sub_100108e00's tail walk):
    /// `band = first i where ratio < thresholds[i]`, saturating at
    /// the table length; the multiplier is
    /// `damage_values[band.min(len-1)]` — "0 armor will always
    /// receive maximum damage" (the lua's own note; ratio 10.0
    /// sentinel when armor is 0).
    pub fn damage_band(&self, attacker_piercing: i64, defender_armor: i64) -> usize {
        armor_band(attacker_piercing, defender_armor, &self.piercing_thresholds)
    }

    pub fn damage_multiplier(&self, band: usize) -> i64 {
        self.piercing_threshold_damage_values
            [band.min(self.piercing_threshold_damage_values.len() - 1)]
    }
}

/// The band walk: `ratio = piercing × 1e5 / armor` (armor 0 → the
/// 10.0 sentinel 0x989680), then `while ratio < thresholds[band]
/// { band += 1 }` (data_10342d744 caps the walk).
pub fn armor_band(piercing: i64, armor: i64, thresholds: &[i64]) -> usize {
    let ratio = if armor == 0 {
        10 * SCALE
    } else {
        piercing.saturating_mul(SCALE) / armor
    };
    let mut band = 0;
    while band < thresholds.len() && ratio < thresholds[band] {
        band += 1;
    }
    band.min(thresholds.len().saturating_sub(1))
}

/// The dice-face selector: the SECOND band of the law —
/// `defender.piercing / attacker.armor` — switches the faces to
/// the ARMOR_ON_SOFT pair when the attacker's armor outclasses the
/// defender's piercing ("extra damage dice if our armor
/// outclasses enemy" — the define's own comment).
#[derive(Clone, Copy, Debug)]
pub struct ArmorDice {
    pub org_face: i64,
    pub str_face: i64,
}

pub fn dice_faces(
    defs: &CombatDefines,
    attacker_armor: i64,
    defender_piercing: i64,
) -> ArmorDice {
    // band(defender_piercing / attacker_armor): 0 = the defender
    // can pierce us → normal faces; >0 → the ARMOR_ON_SOFT set.
    let band = armor_band(defender_piercing, attacker_armor, &defs.piercing_thresholds);
    if band == 0 {
        ArmorDice { org_face: defs.org_dice_size, str_face: defs.str_dice_size }
    } else {
        ArmorDice {
            org_face: defs.org_armor_on_soft_dice_size,
            str_face: defs.str_armor_on_soft_dice_size,
        }
    }
}

/// One attacker division's hit roll against one defender
/// division — the fully-decompiled core of sub_100108e00.
///
/// Inputs (1e5 fixed point):
/// * `attack_stat` — the attacker's attack stat
///   (`sub_1017120f0(attacker, 0)`, slot 0 of the stat stack)
/// * `tactic` — the tactic multiplier (+`core_bonus` is added
///   inside; `sub_100109510` + GIE_DIVISION_ATTACK_BONUS_ON_CORE)
/// * `share` — the per-target damage share (the round's
///   `DAMAGE_SPLIT_ON_FIRST_TARGET` machinery, sub_10010afc0)
/// * `hardness`, `soft_attack`, `hard_attack` — the defender-mix
///   (`+0xa0` hardness, the /10 stat pair)
///
/// Returns the hit count (whole + Bernoulli remainder).
#[allow(clippy::too_many_arguments)]
pub fn compute_hits(
    rng: &mut CombatRng,
    attack_stat: i64,
    tactic: i64,
    core_bonus: i64,
    share: i64,
    hardness: i64,
    soft_attack: i64,
    hard_attack: i64,
) -> i64 {
    let tactic_total = tactic + SCALE + core_bonus;
    let per_attack = attack_stat.saturating_mul(tactic_total) / SCALE;
    let after_share = per_attack.saturating_mul(share) / SCALE;
    // defender mix: hardness·(hard/10) + (1−hardness)·(soft/10)
    let mix = hardness.saturating_mul(hard_attack / 10).saturating_add(
        (SCALE - hardness).saturating_mul(soft_attack / 10),
    ) / SCALE;
    let raw = after_share.saturating_mul(mix);
    let whole = raw / crate::SCALE2;
    let frac_1e5 = raw / SCALE - whole * SCALE;
    // the engine's ×10 form: dice%100 < frac/100
    let hit = rng.roll_percent(frac_1e5 / 100);
    whole + hit as i64
}

/// The org/str damage split for one hit — sub_100108a70's two-dice
/// law: org die on the twist stream, str die on the plain cascade,
/// both `(raw % face + 1) × per_hit_scale / 1e5`, then the
/// modifiers × band multiplier (sub_100108e00's tail).
///
/// `per_hit_scale` = the `(value + stat)/1e5` factor the engine
/// multiplies every die by (`(arg7 + side_stat)·1e5` in
/// sub_100108a70 — the attacker-side scale stat; IDENTITY partially
/// inferred, see LAND_COMBAT_ROUND.md §5.6).
#[allow(clippy::too_many_arguments)]
pub fn apply_hit(
    rng: &mut CombatRng,
    defs: &CombatDefines,
    faces: ArmorDice,
    band_mult: i64,
    per_hit_scale: i64,
) -> (i64, i64) {
    let (org_die, str_die) = rng.roll_dice_pair(faces.org_face, faces.str_face);
    let org = org_die
        .saturating_mul(per_hit_scale)
        .saturating_mul(defs.org_damage_modifier)
        .saturating_mul(band_mult)
        / (SCALE * SCALE);
    let str = str_die
        .saturating_mul(per_hit_scale)
        .saturating_mul(defs.str_damage_modifier)
        .saturating_mul(band_mult)
        / (SCALE * SCALE);
    (org, str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_band_tables_are_engine_exact() {
        let d = CombatDefines::default();
        // ratio ≥ 1.0 → band 0 → ×1.00
        assert_eq!(d.damage_band(200_000, 100_000), 0);
        assert_eq!(d.damage_multiplier(0), 100_000);
        // 0.75 ≤ ratio < 1.0 → band 1 → ×0.80
        assert_eq!(d.damage_band(80_000, 100_000), 1);
        assert_eq!(d.damage_multiplier(1), 80_000);
        // 0.5 ≤ ratio < 0.75 → band 2 → ×0.65
        assert_eq!(d.damage_band(60_000, 100_000), 2);
        // ratio < 0.5 → band 3 → ×0.50
        assert_eq!(d.damage_band(10_000, 100_000), 3);
        assert_eq!(d.damage_multiplier(3), 50_000);
        // armor 0 → the 10.0 sentinel → band 0 ("0 armor always
        // receives maximum damage")
        assert_eq!(d.damage_band(0, 0), 0);
    }

    #[test]
    fn armor_on_soft_faces_switch() {
        let d = CombatDefines::default();
        // the defender pierces us (ratio ≥ 1) → normal faces 4/2
        let f = dice_faces(&d, 100_000, 200_000);
        assert_eq!((f.org_face, f.str_face), (4, 2));
        // our armor outclasses their piercing → the 6/2 pair
        let f = dice_faces(&d, 500_000, 100_000);
        assert_eq!((f.org_face, f.str_face), (6, 2));
    }

    #[test]
    fn hit_law_mean_and_bernoulli() {
        // The law's exact normalization: threshold = frac_1e5/100
        // against dice%100 — certainty iff frac_1e5 ≥ 10_000.
        // attack 1.0 (1e5), tactic 1.0 (→ tactic_total 2e5),
        // share 1.0, hardness 0, soft 100_000 (→ /10 → mix 10_000):
        // raw = 2e5 × 10_000 = 2e9 → whole 0, frac_1e5 = 20_000 →
        // threshold 200 ≥ 100 → ALWAYS 1 hit.
        let mut rng = CombatRng::new(1);
        let mut hits = 0;
        for _ in 0..50 {
            hits += compute_hits(&mut rng, 100_000, SCALE, 0, SCALE, 0, 100_000, 0);
        }
        assert_eq!(hits, 50, "frac_1e5 20_000 → certainty (the /100 threshold)");
        // low fraction: soft 500 → mix 50 → raw 1e7 → frac_1e5 100
        // → threshold 1 → ~1% per roll (range check only)
        let mut rng = CombatRng::new(2);
        let mut ones = 0;
        for _ in 0..10_000 {
            ones += compute_hits(&mut rng, 100_000, SCALE, 0, SCALE, 0, 500, 0);
        }
        assert!(ones > 50 && ones < 250, "≈1% of 10k rolls: {ones}");
        // whole hits: attack 100.0 (1e7), soft 10_000 (mix 1_000):
        // per_attack = 1e7×2e5/1e5 = 2e7 → raw = 2e10 → whole 2,
        // frac 0 → exactly 2, no roll
        let mut rng = CombatRng::new(3);
        let h = compute_hits(&mut rng, 10_000_000, SCALE, 0, SCALE, 0, 10_000, 0);
        assert_eq!(h, 2, "raw 2e10 / 1e10 = 2 whole hits");
    }

    #[test]
    fn damage_split_ranges() {
        let d = CombatDefines::default();
        let mut rng = CombatRng::new(0x9c4);
        let f = ArmorDice { org_face: 4, str_face: 2 };
        for _ in 0..200 {
            let (org, str) = apply_hit(&mut rng, &d, f, 100_000, SCALE);
            // die ∈ [1, face]; × 0.053/0.060 modifiers
            assert!(org > 0 && str > 0, "org {org} str {str}");
        }
    }
}
