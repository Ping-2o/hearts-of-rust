//! Division active unit stat aggregation — `CArmy::CalculateActiveUnitStats`
//! (`sub_100080f00` -> `sub_1005a1f90` -> `sub_100a17280`, Binary Ninja
//! `hoi4.bndb` / `view_1`, binary hash `5911cc…dea1`) and shipped defines
//! (`common/defines/00_defines.lua`, `NMilitary`).
//!
//! Zero dependency on `cw-world` so the engine crate graph stays acyclic.

/// `NDefines::NMilitary::ARMOR_VS_AVERAGE = 0.4` (`00_defines.lua:1089`,
/// `data_10342d428`, consumed in `sub_1005a1f90` for stat slot `0x3f`).
pub const ARMOR_VS_AVERAGE: f32 = 0.4;

/// `NDefines::NMilitary::PEN_VS_AVERAGE = 0.4` (`00_defines.lua:1090`,
/// `data_10342d438`, consumed in `sub_1005a1f90` for stat slot `0x40`).
pub const PIERCING_VS_AVERAGE: f32 = 0.4;

/// `NDefines::NMilitary::SLOWEST_SPEED = 4` (`00_defines.lua:946`).
pub const DEFAULT_MIN_SPEED: f32 = 4.0;

/// Minimum environmental combat modifier floor so stacked terrain/river/fort
/// penalties never invert stats to negative values.
const MIN_ENV_MODIFIER: f32 = 0.05;

/// Input specification for one battalion or support company inside a division
/// template.
#[derive(Clone, Debug, PartialEq)]
pub struct BattalionSpec {
    pub kind: String,
    pub is_support: bool,
    pub max_org: f32,
    pub max_hp: f32,
    pub combat_width: f32,
    pub max_speed: f32,
    pub soft_attack: f32,
    pub hard_attack: f32,
    pub defense: f32,
    pub breakthrough: f32,
    pub armor: f32,
    pub piercing: f32,
    pub hardness: f32,
    pub manpower: u32,
    pub equipment_soft_attack: f32,
    pub equipment_hard_attack: f32,
    pub equipment_defense: f32,
    pub equipment_breakthrough: f32,
    pub equipment_armor: f32,
    pub equipment_piercing: f32,
}

/// Division-level and environmental modifiers applied when computing active
/// combat stats. All fields default to `0.0` (neutral: `1.0 + 0.0 = 1.0`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitStatModifiers {
    pub soft_attack_factor: f32,
    pub hard_attack_factor: f32,
    pub defense_factor: f32,
    pub breakthrough_factor: f32,
    pub org_factor: f32,
    pub terrain_attack_mod: f32,
    pub terrain_defense_mod: f32,
    pub river_penalty: f32,
    pub fort_penalty: f32,
    pub entrenchment_bonus: f32,
    pub experience_mod: f32,
}

/// Computed active combat statistics for a division (output of
/// [`calculate_active_unit_stats`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActiveUnitStats {
    pub soft_attack: f32,
    pub hard_attack: f32,
    pub defense: f32,
    pub breakthrough: f32,
    pub armor: f32,
    pub piercing: f32,
    pub hardness: f32,
    pub combat_width: f32,
    pub max_org: f32,
    pub max_hp: f32,
    pub max_speed: f32,
    pub total_manpower: u32,
}

/// Aggregate battalion specs into active division combat stats following the
/// verified HOI4 aggregation laws (`sub_100080f00` / `sub_1005a1f90` /
/// `sub_100a17280`):
///
/// * `max_org` — arithmetic mean across all battalions × `(1 + org_factor)`.
/// * `max_hp`, `combat_width`, `total_manpower` — sum across all battalions.
/// * `soft_attack`, `hard_attack`, `defense`, `breakthrough` — sum across all
///   battalions (unit base + equipment stat), scaled by `strength_ratio`,
///   `equip_ratio`, and [`UnitStatModifiers`].
/// * `armor` — `0.4 * max_battalion_armor + 0.6 * avg_battalion_armor`
///   (`ARMOR_VS_AVERAGE = 0.4`, `data_10342d428`).
/// * `piercing` — `0.4 * max_battalion_piercing + 0.6 * avg_battalion_piercing`
///   (`PEN_VS_AVERAGE = 0.4`, `data_10342d438`).
/// * `hardness` — arithmetic mean across non-support line battalions (`arg3`
///   divisor in `sub_100a17280`).
/// * `max_speed` — minimum positive speed across non-support line battalions
///   (defaults to `4.0`, `SLOWEST_SPEED`).
pub fn calculate_active_unit_stats(
    battalions: &[BattalionSpec],
    strength_ratio: f32,
    equip_ratio: f32,
    mods: &UnitStatModifiers,
) -> ActiveUnitStats {
    if battalions.is_empty() {
        return ActiveUnitStats {
            max_speed: DEFAULT_MIN_SPEED,
            ..Default::default()
        };
    }

    let str_r = strength_ratio.clamp(0.0, 1.0);
    let eq_r = equip_ratio.clamp(0.0, 1.0);
    let combat_eff = str_r * eq_r;

    let mut sum_org = 0.0_f32;
    let mut sum_hp = 0.0_f32;
    let mut sum_width = 0.0_f32;
    let mut sum_soft = 0.0_f32;
    let mut sum_hard = 0.0_f32;
    let mut sum_def = 0.0_f32;
    let mut sum_bt = 0.0_f32;
    let mut sum_armor = 0.0_f32;
    let mut max_armor = 0.0_f32;
    let mut sum_piercing = 0.0_f32;
    let mut max_piercing = 0.0_f32;
    let mut sum_hardness_line = 0.0_f32;
    let mut line_count = 0_u32;
    let mut min_line_speed: Option<f32> = None;
    let mut total_manpower = 0_u32;

    for b in battalions {
        sum_org += b.max_org;
        sum_hp += b.max_hp;
        sum_width += b.combat_width;
        sum_soft += b.soft_attack + b.equipment_soft_attack;
        sum_hard += b.hard_attack + b.equipment_hard_attack;
        sum_def += b.defense + b.equipment_defense;
        sum_bt += b.breakthrough + b.equipment_breakthrough;

        let b_armor = ((b.armor + b.equipment_armor) * eq_r).max(0.0);
        let b_piercing = ((b.piercing + b.equipment_piercing) * eq_r).max(0.0);
        sum_armor += b_armor;
        if b_armor > max_armor {
            max_armor = b_armor;
        }
        sum_piercing += b_piercing;
        if b_piercing > max_piercing {
            max_piercing = b_piercing;
        }

        if !b.is_support {
            line_count += 1;
            sum_hardness_line += b.hardness.clamp(0.0, 1.0);
            if b.max_speed > 0.0 {
                min_line_speed = Some(match min_line_speed {
                    Some(cur) => cur.min(b.max_speed),
                    None => b.max_speed,
                });
            }
        }

        total_manpower = total_manpower.saturating_add(b.manpower);
    }

    let n = battalions.len() as f32;
    let avg_org = sum_org / n;
    let avg_armor = sum_armor / n;
    let avg_piercing = sum_piercing / n;

    let armor = ARMOR_VS_AVERAGE * max_armor + (1.0 - ARMOR_VS_AVERAGE) * avg_armor;
    let piercing = PIERCING_VS_AVERAGE * max_piercing + (1.0 - PIERCING_VS_AVERAGE) * avg_piercing;

    let hardness = if line_count > 0 {
        (sum_hardness_line / line_count as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let max_speed = min_line_speed.unwrap_or(DEFAULT_MIN_SPEED);

    let exp_mult = (1.0 + mods.experience_mod).max(MIN_ENV_MODIFIER);
    let attack_env = (1.0 + mods.terrain_attack_mod).max(MIN_ENV_MODIFIER)
        * (1.0 + mods.river_penalty).max(MIN_ENV_MODIFIER)
        * (1.0 + mods.fort_penalty).max(MIN_ENV_MODIFIER)
        * exp_mult;
    let defense_env = (1.0 + mods.terrain_defense_mod).max(MIN_ENV_MODIFIER)
        * (1.0 + mods.entrenchment_bonus).max(0.0)
        * exp_mult;

    ActiveUnitStats {
        soft_attack: sum_soft * combat_eff * (1.0 + mods.soft_attack_factor).max(0.0) * attack_env,
        hard_attack: sum_hard * combat_eff * (1.0 + mods.hard_attack_factor).max(0.0) * attack_env,
        defense: sum_def * combat_eff * (1.0 + mods.defense_factor).max(0.0) * defense_env,
        breakthrough: sum_bt * combat_eff * (1.0 + mods.breakthrough_factor).max(0.0) * attack_env,
        armor,
        piercing,
        hardness,
        combat_width: sum_width,
        max_org: avg_org * (1.0 + mods.org_factor).max(0.0),
        max_hp: sum_hp,
        max_speed,
        total_manpower,
    }
}

/// Standard 1936 infantry battalion (`common/units/infantry.txt` +
/// `infantry_equipment_1` in `common/units/equipment/infantry.txt`).
pub fn default_infantry_battalion() -> BattalionSpec {
    BattalionSpec {
        kind: "infantry".to_string(),
        is_support: false,
        max_org: 60.0,
        max_hp: 25.0,
        combat_width: 2.0,
        max_speed: 4.0,
        soft_attack: 0.0,
        hard_attack: 0.0,
        defense: 0.0,
        breakthrough: 0.0,
        armor: 0.0,
        piercing: 0.0,
        hardness: 0.0,
        manpower: 1000,
        equipment_soft_attack: 6.0,
        equipment_hard_attack: 1.0,
        equipment_defense: 22.0,
        equipment_breakthrough: 3.0,
        equipment_armor: 0.0,
        equipment_piercing: 4.0,
    }
}

/// Standard 1939 medium armor battalion (`common/units/medium_armor.txt` +
/// `medium_tank_equipment` baseline in `common/units/equipment/tank_medium.txt`).
pub fn default_armor_battalion() -> BattalionSpec {
    BattalionSpec {
        kind: "medium_armor".to_string(),
        is_support: false,
        max_org: 10.0,
        max_hp: 2.0,
        combat_width: 2.0,
        max_speed: 8.0,
        soft_attack: 0.0,
        hard_attack: 0.0,
        defense: 0.0,
        breakthrough: 0.0,
        armor: 0.0,
        piercing: 0.0,
        hardness: 0.9,
        manpower: 500,
        equipment_soft_attack: 19.0,
        equipment_hard_attack: 14.0,
        equipment_defense: 5.0,
        equipment_breakthrough: 36.0,
        equipment_armor: 60.0,
        equipment_piercing: 61.0,
    }
}

/// Standard line artillery battalion (`common/units/artillery_brigade.txt` +
/// `artillery_equipment_1` in `common/units/equipment/artillery.txt`).
pub fn default_artillery_battalion() -> BattalionSpec {
    BattalionSpec {
        kind: "artillery_brigade".to_string(),
        is_support: false,
        max_org: 0.0,
        max_hp: 0.6,
        combat_width: 3.0,
        max_speed: 4.0,
        soft_attack: 0.0,
        hard_attack: 0.0,
        defense: 0.0,
        breakthrough: 0.0,
        armor: 0.0,
        piercing: 0.0,
        hardness: 0.0,
        manpower: 500,
        equipment_soft_attack: 25.0,
        equipment_hard_attack: 2.0,
        equipment_defense: 10.0,
        equipment_breakthrough: 6.0,
        equipment_armor: 0.0,
        equipment_piercing: 5.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "expected {b}, got {a}");
    }

    #[test]
    fn nine_infantry_division_matches_vanilla_1936_stats() {
        let battalions = vec![default_infantry_battalion(); 9];
        let stats = calculate_active_unit_stats(
            &battalions,
            1.0,
            1.0,
            &UnitStatModifiers::default(),
        );
        approx(stats.max_org, 60.0);
        approx(stats.max_hp, 225.0);
        approx(stats.combat_width, 18.0);
        approx(stats.max_speed, 4.0);
        approx(stats.soft_attack, 54.0);
        approx(stats.hard_attack, 9.0);
        approx(stats.defense, 198.0);
        approx(stats.breakthrough, 27.0);
        approx(stats.armor, 0.0);
        approx(stats.piercing, 4.0);
        approx(stats.hardness, 0.0);
        assert_eq!(stats.total_manpower, 9000);
    }

    #[test]
    fn armor_and_piercing_follow_04_max_06_avg_law() {
        // 1 medium armor (armor 60, piercing 61) + 3 infantry (armor 0, piercing 4)
        // avg_armor = 60 / 4 = 15, max_armor = 60
        // armor = 0.4 * 60 + 0.6 * 15 = 24 + 9 = 33.0
        // avg_piercing = (61 + 12) / 4 = 18.25, max_piercing = 61
        // piercing = 0.4 * 61 + 0.6 * 18.25 = 24.4 + 10.95 = 35.35
        let mut battalions = vec![default_infantry_battalion(); 3];
        battalions.push(default_armor_battalion());
        let stats = calculate_active_unit_stats(
            &battalions,
            1.0,
            1.0,
            &UnitStatModifiers::default(),
        );
        approx(stats.armor, 33.0);
        approx(stats.piercing, 35.35);
        // hardness = (0 + 0 + 0 + 0.9) / 4 = 0.225
        approx(stats.hardness, 0.225);
        // min speed across line battalions = min(4, 8) = 4.0
        approx(stats.max_speed, 4.0);
        // avg org = (60*3 + 10) / 4 = 47.5
        approx(stats.max_org, 47.5);
    }

    #[test]
    fn support_battalions_excluded_from_hardness_and_speed_but_affect_org() {
        let mut support_recon = BattalionSpec {
            kind: "recon".to_string(),
            is_support: true,
            max_org: 20.0,
            max_hp: 2.0,
            combat_width: 0.0,
            max_speed: 2.0, // slower than armor, must NOT drag down line speed
            soft_attack: 1.0,
            hard_attack: 0.0,
            defense: 5.0,
            breakthrough: 1.0,
            armor: 0.0,
            piercing: 0.0,
            hardness: 0.0, // must NOT dilute line hardness
            manpower: 500,
            equipment_soft_attack: 0.0,
            equipment_hard_attack: 0.0,
            equipment_defense: 0.0,
            equipment_breakthrough: 0.0,
            equipment_armor: 0.0,
            equipment_piercing: 0.0,
        };
        let battalions = vec![default_armor_battalion(), support_recon.clone()];
        let stats = calculate_active_unit_stats(
            &battalions,
            1.0,
            1.0,
            &UnitStatModifiers::default(),
        );
        // line speed stays 8.0 and line hardness stays 0.9
        approx(stats.max_speed, 8.0);
        approx(stats.hardness, 0.9);
        // org is arithmetic mean across ALL battalions: (10 + 20) / 2 = 15.0
        approx(stats.max_org, 15.0);
        approx(stats.combat_width, 2.0);
        assert_eq!(stats.total_manpower, 1000);

        // Empty division defaults speed to 4.0
        support_recon.is_support = true;
        let empty = calculate_active_unit_stats(&[], 1.0, 1.0, &UnitStatModifiers::default());
        approx(empty.max_speed, DEFAULT_MIN_SPEED);
        approx(empty.soft_attack, 0.0);
    }

    #[test]
    fn strength_equipment_and_modifiers_scale_stats() {
        let battalions = vec![
            default_infantry_battalion(),
            default_infantry_battalion(),
            default_artillery_battalion(),
        ];
        // base soft_attack = 6 + 6 + 25 = 37; defense = 22 + 22 + 10 = 54
        // base org avg = (60 + 60 + 0) / 3 = 40
        let mods = UnitStatModifiers {
            soft_attack_factor: 0.2,
            org_factor: 0.1,
            river_penalty: -0.3,
            entrenchment_bonus: 0.1,
            experience_mod: 0.25,
            ..Default::default()
        };
        let stats = calculate_active_unit_stats(&battalions, 0.8, 0.5, &mods);
        // combat_eff = 0.8 * 0.5 = 0.4
        // soft_attack = 37 * 0.4 * 1.2 * 0.7 * 1.25 = 15.54
        approx(stats.soft_attack, 37.0 * 0.4 * 1.2 * 0.7 * 1.25);
        // defense = 54 * 0.4 * 1.0 * 1.1 * 1.25 = 29.7
        approx(stats.defense, 54.0 * 0.4 * 1.1 * 1.25);
        // max_org = 40 * 1.1 = 44.0
        approx(stats.max_org, 44.0);
        approx(stats.combat_width, 7.0);
    }
}

