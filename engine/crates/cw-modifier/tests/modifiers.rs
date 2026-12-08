//! cw-modifier differential tests against the real game data (S6).

use cw_modifier::{
    parse_fixed_point, ComposedFamilies, Registry, StaticModifierDatabase, SCALE,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn game_dir() -> Option<PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn full_registry(dir: &Path) -> (Registry, ComposedFamilies) {
    let mut reg = Registry::new();
    reg.load_modifier_definitions(&dir.join("common/modifier_definitions"))
        .expect("modifier_definitions loads");
    let fam = ComposedFamilies::load(dir).expect("composed families load");
    (reg, fam)
}

/// Parse one file into a Doc (text format).
fn sorted_txt(dir: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    Ok(files)
}

fn parse_file(p: &Path) -> Option<cw_parser::Doc> {
    let data = std::fs::read(p).ok()?;
    let parsed = cw_parser::text::parse(&data, 0).ok()?;
    Some(cw_parser::Doc {
        path: p.to_string_lossy().into_owned(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: cw_parser::Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    })
}

// ---------------------------------------------------------------------------
// Fixed point (engine-exact, sub_1029bb600)
// ---------------------------------------------------------------------------

#[test]
fn fixed_point_engine_semantics() {
    // integer part × 1e5
    assert_eq!(parse_fixed_point("10").unwrap(), 10 * SCALE);
    assert_eq!(parse_fixed_point("-3").unwrap(), -3 * SCALE);
    assert_eq!(parse_fixed_point("0").unwrap(), 0);
    // fraction: up to 5 digits, right-padded with zeros
    assert_eq!(parse_fixed_point("0.02").unwrap(), 2000); // "02" -> 2000
    assert_eq!(parse_fixed_point("0.1").unwrap(), 10_000); // "1" -> "10000"
    assert_eq!(parse_fixed_point("1.5").unwrap(), 150_000);
    assert_eq!(parse_fixed_point("0.123456").unwrap(), 12_345); // truncates
    // -0.x: the integer part alone would be 0 -> whole value negated
    assert_eq!(parse_fixed_point("-0.5").unwrap(), -50_000);
    assert_eq!(parse_fixed_point("-0.05").unwrap(), -5000);
    // sign follows the integer part for "-3.5"
    assert_eq!(parse_fixed_point("-3.5").unwrap(), -350_000);
    // malformed: no digits for %lli
    assert!(parse_fixed_point(".5").is_err());
    assert!(parse_fixed_point("abc").is_err());
    assert!(parse_fixed_point("").is_err());
}

// ---------------------------------------------------------------------------
// Registry (hardcoded table extracted from sub_1007c3210)
// ---------------------------------------------------------------------------

#[test]
fn registry_loads_all_652_definitions() {
    let r = Registry::new();
    assert_eq!(r.len(), 652, "652 AddDefinition sites extracted");
    // ground-truth rows from the disassembly:
    let d = r.definition("research_speed_factor").unwrap();
    assert_eq!(d.token, 0x32ec);
    assert_eq!(d.type_id, 203);
    assert_eq!(d.flags.0, 3); // percent | good
    assert_eq!(d.max_decimals, 2);
    assert_eq!(d.categories, 0x1008);
    assert_eq!(d.loc_key, "MODIFIER_RESEARCH_SPEED_FACTOR");
    assert_eq!(d.evidence, 0);

    let d = r.definition("research_sharing_per_country_bonus").unwrap();
    assert_eq!(d.type_id, 204);
    assert_eq!(d.categories, 0x8);

    // "none": the dummy entry with all 24 category bits (0xffffff)
    let d = r.definition("none").unwrap();
    assert_eq!(d.type_id, 0);
    assert_eq!(d.categories, 0xff_ffff);

    // type ids are unique and densely used up to 650
    let mut types: Vec<u32> = r.iter().map(|d| d.type_id).collect();
    types.sort();
    let max = *types.last().unwrap();
    assert!(max >= 650, "highest ModifierType is {max}");
    // spot: political_power_gain = type 37 (0x25 at 0x1007c5d11)
    assert_eq!(r.type_of("political_power_gain"), Some(37));
}

// ---------------------------------------------------------------------------
// Composed families
// ---------------------------------------------------------------------------

#[test]
fn composed_families_resolve() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let (mut reg, fam) = full_registry(&dir);
    // ideology family (engine composes <ideology>_drift etc.)
    assert!(fam.family("communism_drift").is_some());
    assert!(fam.family("fascism_acceptance").is_some());
    assert!(fam.family("democratic_monthly_growth").is_some());
    // slot/law family (idea_tags slot / character_slot names)
    assert!(fam.family("political_advisor_cost_factor").is_some());
    assert!(fam.family("trade_laws_cost_factor").is_some());
    assert!(fam.family("theorist_cost_factor").is_some());
    // buildings
    assert!(fam.family("production_speed_arms_factory_factor").is_some());
    assert!(fam.family("repair_speed_infrastructure_factor").is_some());
    // sub-units
    assert!(fam.family("modifier_army_sub_unit_infantry_attack_factor").is_some());
    assert!(fam.family("unit_infantry_design_cost_factor").is_some());
    // resources
    assert!(fam.family("country_resource_steel").is_some());
    // random garbage does not resolve
    assert!(fam.family("not_a_real_family_member_x").is_none());
    // runtime allocation starts past the hardcoded range (engine 0x28b+)
    let t = reg.resolve("communism_drift", &fam).unwrap();
    assert!(t >= 651, "runtime types start at 651 (0x28b), got {t}");
    // file-defined modifiers (lar_operation_modifiers_pre_definition.txt)
    assert!(reg.type_of("operation_outcome").is_some());
    assert!(reg.type_of("operation_cost").is_some());
    let d = reg.definition("operation_outcome").unwrap();
    assert!(d.from_file);
    assert!(d.flags.is_good(), "color_type = good");
    assert!(d.flags.show_as_percent(), "value_type = percentage");
    assert_eq!(d.max_decimals, 0, "precision = 0");
}

// ---------------------------------------------------------------------------
// Static modifier database differential (real common/modifiers)
// ---------------------------------------------------------------------------

#[test]
fn static_modifiers_load_from_real_game() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let (mut reg, fam) = full_registry(&dir);
    let db =
        StaticModifierDatabase::load_dir(&dir.join("common/modifiers"), &mut reg, &fam)
            .expect("common/modifiers loads with zero unknown modifiers");
    // measured: 93 blocks in 00_static_modifiers + AAT/BBA power balance
    // files = 127 named static modifiers
    assert!(db.len() >= 120, "expected the full static modifier set, got {}", db.len());

    // every builtin token-cache name the engine resolves after loading
    // must exist in the shipped files (sub_1007c05e0's cache slots)
    let missing = db.builtin_check();
    assert!(missing.is_empty(), "missing builtin static modifiers: {missing:?}");

    // weather_rain_light ground truth from 00_static_modifiers.txt
    let w = db.get("weather_rain_light").unwrap();
    let air_mission = reg.type_of("air_mission_efficiency").unwrap();
    assert_eq!(w.set.get(air_mission), Some(-10_000), "-0.1 = -10,000");
    let org = reg.type_of("local_org_regain").unwrap();
    assert_eq!(w.set.get(org), Some(-5_000), "-0.05 = -5,000");

    // weather_snow carries truck_attrition_factor = 0.3
    let s = db.get("weather_snow").unwrap();
    let truck = reg.type_of("truck_attrition_factor").unwrap();
    assert_eq!(s.set.get(truck), Some(30_000));

    // the license static modifiers carry valid_relation_trigger script
    let lic = db.get("ROM_license_german_equipment").unwrap();
    assert!(lic.valid_relation_trigger.is_some());

    // duplicate handling: shipped files don't trip the warning
    assert!(db.warnings().is_empty(), "{:?}", db.warnings());
}

// ---------------------------------------------------------------------------
// Sweep: every `modifier = { }` key in ideas, country_leader and bop
// resolves in the registry (static + file + composed families)
// ---------------------------------------------------------------------------

#[test]
fn modifier_blocks_resolve_across_shipped_data() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let (mut reg, fam) = full_registry(&dir);
    let common = dir.join("common");
    let mut unresolved: BTreeMap<String, usize> = BTreeMap::new();
    let mut blocks = 0usize;
    let mut entries = 0usize;

    let dirs: Vec<PathBuf> = vec![
        common.join("ideas"),
        common.join("country_leader"),
        common.join("bop"),
        common.join("dynamic_modifiers"),
    ];

    for dir in dirs {
        let files = sorted_txt(&dir).unwrap_or_default();
        for path in files {
            let Some(doc) = parse_file(&path) else { continue };
            // stack of (node, in_script_context): `modifier = { }` inside
            // ai_will_do blocks is a script-VM construct (ai factor adjust),
            // NOT a CPdxModifier set — skip those.
            let mut stack = vec![(0u32, false)];
            while let Some((i, script)) = stack.pop() {
                for m in doc.members(i) {
                    if let cw_parser::Val::Container(_) = m.val {
                        let child_script = script
                            || m.key.as_deref() == Some("ai_will_do")
                            || m.key.as_deref() == Some("hidden_ai_will_do");
                        stack.push((m.idx, child_script));
                    }
                    if script {
                        continue;
                    }
                    if m.key.as_deref() == Some("modifier")
                        || m.key.as_deref() == Some("hidden_modifier")
                    {
                        if let cw_parser::Val::Container(_) = m.val {
                            blocks += 1;
                            for sub in doc.members(m.idx) {
                                let Some(k) = &sub.key else { continue };
                                entries += 1;
                                if reg.resolve(k, &fam).is_none() {
                                    *unresolved.entry(k.clone()).or_insert(0) += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(blocks > 1000, "expected many modifier blocks, got {blocks}");
    assert!(entries > 5000, "expected many entries, got {entries}");
    // measured honesty ledger (data-driven; see S6 evidence notes):
    //  - modifiers the engine registry does NOT define but shipped data
    //    uses (dead or legacy-handled members): command_power
    //  - DLC-era runtime modifier families the engine applies outside the
    //    hardcoded registry: non-core army combat, resource/mastery gains
    //    (energy, coal, land/naval mastery) added by recent patches
    //  - exotic composed families not yet modeled: special-project tags,
    //    ship hulls / plane airframes, sub-unit categories, spirit
    //    category types
    //  - members the engine's ModifierType table does not define but the
    //    shipped data still uses (dead / legacy-handled members, all
    //    ignored with the engine's non-strict "Unknown modifier" path):
    //    mastery gain factors, energy gain, local coal, army non-core
    //    attack/defence (BN: no AddDefinition site in sub_1007c3210 and no
    //    common/modifier_definitions entry defines them)
    //  - idea-block members that are not modifiers:
    //    custom_modifier_tooltip, hidden_modifier
    let known_unresolved: &[&str] = &[
        "command_power",
        "manpower_per_military_factory",
        "army_non_core_attack_factor",
        "army_non_core_defence_factor",
        "energy_gain_factor",
        "land_mastery_gain_factor",
        "local_resources_coal_factor",
        "naval_mastery_gain_factor",
        "custom_modifier_tooltip",
        "hidden_modifier",
        "specialization_nuclear_speed_factor",
        "target_sabotage_cost",
        "target_sabotage_risk",
        "modifier_army_sub_unit_category_special_forces_max_org_factor",
        "cat_battlefield_support_cost_factor",
        "cat_mass_mobilization_cost_factor",
        "air_spirit_category_type_cost_factor",
        "army_spirit_category_type_cost_factor",
        "navy_spirit_category_type_cost_factor",
        "fighter_aircraft_track_mastery_gain_factor",
        "strike_aircraft_track_mastery_gain_factor",
        "medium_aircraft_track_mastery_gain_factor",
        "heavy_aircraft_track_mastery_gain_factor",
        "production_cost_max_ship_hull_cruiser",
        "production_cost_max_ship_hull_heavy",
        "production_cost_max_ship_hull_carrier",
        "energy_gain_factor",
        "land_mastery_gain_factor",
        "naval_mastery_gain_factor",
        "local_resources_coal_factor",
        "army_non_core_attack_factor",
        "army_non_core_defence_factor",
    ];
    let unexpected: Vec<_> = unresolved
        .keys()
        .filter(|k| {
            !known_unresolved.contains(&k.as_str())
                && !k.starts_with("sp_")
                && !k.starts_with("trait_")
                && !k.starts_with("ship_hull_")
                && !k.contains("airframe_design_cost_factor")
        })
        .collect();
    assert!(
        unexpected.is_empty(),
        "unresolved modifier names outside the ledger: {unexpected:?} (all unresolved: {unresolved:?})"
    );
}

#[test]
fn modifier_set_aggregation_helpers() {
    let reg = Registry::new();
    let pp_fac = reg.type_of("political_power_factor").unwrap();
    let rsf = reg.type_of_ci("RESEARCH_SPEED_FACTOR").unwrap();
    assert_eq!(reg.name_of(pp_fac), Some("political_power_factor"));
    assert_eq!(reg.name_of(rsf), Some("research_speed_factor"));

    let mut base = cw_modifier::ModifierSet::default();
    base.add_f64(pp_fac, 0.15);
    base.add_f64(rsf, 0.05);

    let mut stab = cw_modifier::ModifierSet::default();
    stab.add_f64(pp_fac, 0.10);
    base.merge_scaled(&stab, 0.5);

    assert!((base.value_by_name("political_power_factor", &reg) - 0.20).abs() < 1e-6);
    assert!((base.value_by_name("research_speed_factor", &reg) - 0.05).abs() < 1e-6);

    // Canceling delta removes entry cleanly
    base.add_f64(rsf, -0.05);
    assert_eq!(base.get(rsf), None);
}

#[test]
fn modifier_category_grouping_and_caps() {
    let reg = Registry::new();
    // research_speed_factor: categories 0x1008 (bits 3 and 12)
    let rsf = reg.type_of("research_speed_factor").unwrap();
    assert_eq!(reg.category_bits(rsf), 0x1008);
    // "none": all 24 category bits
    let none = reg.type_of("none").unwrap();
    assert_eq!(reg.category_bits(none), 0xff_ffff);

    let mut set = cw_modifier::ModifierSet::default();
    set.add_f64(rsf, 0.10);
    set.add_f64(none, 0.05);
    let groups = set.grouped_by_category(&reg);
    // bit 3 (0x8) and bit 12 (0x1000) each get research 0.10 + none 0.05
    assert!((groups[&3] - 0.15).abs() < 1e-6);
    assert!((groups[&12] - 0.15).abs() < 1e-6);
    // every other of the 24 bits only sees "none"
    assert!((groups[&0] - 0.05).abs() < 1e-6);

    // Read-time cap: additive accumulation, then a single clamp.
    let mut capped = cw_modifier::ModifierSet::default();
    capped.add_delta_capped(rsf, 40_000, None, Some(SCALE)); // +0.4, cap 1.0
    capped.add_delta_capped(rsf, 90_000, None, Some(SCALE)); // +0.9 -> 1.3 -> capped 1.0
    assert_eq!(capped.get(rsf), Some(SCALE));
    // Floor applies before the cap.
    capped.add_delta_capped(rsf, -200_000, Some(10_000), Some(SCALE));
    assert_eq!(capped.get(rsf), Some(10_000));
    // Clamped float read.
    assert!((capped.value_clamped(rsf, 0.0, 0.5) - 0.10).abs() < 1e-6);
}
