//! Unit & integration tests for `cw_world::economy` and `cw_world::decisions_rt`.

use cw_world::decisions_rt::{
    list_available_decisions, list_available_decisions_with_catalog, take_decision,
    take_decision_with_catalog, tick_decisions_day, tick_decisions_day_with_catalog,
    DecisionCatalog, DecisionRuntimeState,
};
use cw_world::economy::{
    apply_daily_economy, apply_daily_economy_with_db, compute_country_economy,
    compute_country_economy_with_db, compute_country_modifiers_with_db, EconomyDb, IdeaModifiers,
};
use cw_world::{Country, CountryState, ExecConfig, PoliticsState, State, World};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn game_dir() -> Option<PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Read one numeric define from the shipped `00_defines.lua`.
fn shipped_define(dir: &std::path::Path, name: &str) -> Option<f64> {
    let src = std::fs::read_to_string(dir.join("common/defines/00_defines.lua")).ok()?;
    for line in src.lines() {
        let code = line.split("--").next().unwrap_or("").trim();
        let Some((k, v)) = code.split_once('=') else { continue };
        if k.trim() == name {
            return v.trim().trim_end_matches(',').trim().parse().ok();
        }
    }
    None
}

fn synthetic_world() -> (World, EconomyDb) {
    let mut world = World::default();
    let mut st = CountryState {
        tag: "TST".to_string(),
        politics: Some(PoliticsState {
            ruling_party: "fascism".to_string(),
            ..Default::default()
        }),
        stability: Some(0.75),   // +50% of stability_good_modifier
        war_support: Some(0.30), // 40% of war_support_bad_modifier
        political_power: 100.0,
        ideas: vec![
            "partial_economic_mobilisation".to_string(),
            "limited_conscription".to_string(),
            "limited_exports".to_string(),
            "silent_workhorse".to_string(),
        ],
        ..Default::default()
    };
    st.technologies.insert("basic_machine_tools".to_string(), 1);
    st.technologies.insert("electronic_mechanical_engineering".to_string(), 1);

    world.countries.insert(
        "TST".to_string(),
        Country {
            tag: "TST".to_string(),
            name: "Testland".to_string(),
            capital: Some(1),
            state: Some(st),
            ..Default::default()
        },
    );

    // Core state: 20M pop, 20 civ, 16 mil, 4 dock
    let mut b1 = BTreeMap::new();
    b1.insert("industrial_complex".to_string(), 20);
    b1.insert("arms_factory".to_string(), 16);
    b1.insert("dockyard".to_string(), 4);
    world.states.insert(
        1,
        State {
            id: 1,
            name: "STATE_1".to_string(),
            manpower: 20_000_000,
            owner: Some("TST".to_string()),
            cores: vec!["TST".to_string()],
            buildings: b1,
            ..Default::default()
        },
    );

    // Non-core state: 10M pop, 4 civ
    let mut b2 = BTreeMap::new();
    b2.insert("industrial_complex".to_string(), 4);
    world.states.insert(
        2,
        State {
            id: 2,
            name: "STATE_2".to_string(),
            manpower: 10_000_000,
            owner: Some("TST".to_string()),
            cores: vec!["OTH".to_string()],
            buildings: b2,
            ..Default::default()
        },
    );

    let mut db = EconomyDb::builtin_defaults();
    db.ideas.insert(
        "partial_economic_mobilisation".into(),
        IdeaModifiers {
            id: "partial_economic_mobilisation".into(),
            slot: "economy".into(),
            modifiers: vec![("consumer_goods_expected_value".into(), 0.25)],
            ..Default::default()
        },
    );
    db.ideas.insert(
        "limited_conscription".into(),
        IdeaModifiers {
            id: "limited_conscription".into(),
            slot: "mobilization_laws".into(),
            modifiers: vec![("conscription".into(), 0.025)],
            ..Default::default()
        },
    );
    db.ideas.insert(
        "limited_exports".into(),
        IdeaModifiers {
            id: "limited_exports".into(),
            slot: "trade_laws".into(),
            modifiers: vec![
                ("industrial_capacity_factory".into(), 0.05),
                ("production_speed_buildings_factor".into(), 0.05),
                ("research_speed_factor".into(), 0.01),
            ],
            ..Default::default()
        },
    );
    db.ideas.insert(
        "silent_workhorse".into(),
        IdeaModifiers {
            id: "silent_workhorse".into(),
            slot: "political_advisor".into(),
            modifiers: vec![("political_power_factor".into(), 0.15)],
            ..Default::default()
        },
    );
    db.tech_modifiers.insert(
        "basic_machine_tools".into(),
        vec![("production_factory_max_efficiency_factor".into(), 0.10)],
    );
    db.tech_modifiers.insert(
        "electronic_mechanical_engineering".into(),
        vec![("research_speed_factor".into(), 0.02)],
    );
    db.ideology_modifiers.insert(
        "fascism".into(),
        vec![("justify_war_goal_when_in_major_war_time".into(), -0.80)],
    );

    (world, db)
}

#[test]
fn synthetic_economy_formulas_exact() {
    let (mut world, db) = synthetic_world();

    let mods = compute_country_modifiers_with_db(&world, "TST", &db);
    // political_power_factor: +0.15 (advisor) + 0.05 (50% of 0.10 stability_good) = +0.20
    assert!((mods.value_by_name("political_power_factor", &db.registry) - 0.20).abs() < 1e-4);

    let econ = compute_country_economy_with_db(&world, "TST", &db);
    assert!((econ.pp_daily_base - 2.0).abs() < 1e-5);
    assert!((econ.pp_focus_cost - 0.0).abs() < 1e-5);
    // (2.0 + 0.0) * (1.0 + 0.20) = 2.40
    assert!((econ.pp_daily_net - 2.40).abs() < 1e-4, "got {}", econ.pp_daily_net);

    // Factories: 24 civ, 16 mil, 4 dock => total_ic = 40
    assert_eq!(econ.total_civ, 24);
    assert_eq!(econ.total_mil, 16);
    assert_eq!(econ.total_dock, 4);
    // CG: expected 0.25 * (1.0 - 0.10 from 75% stab) = 0.225 -> floor(40 * 0.225) = 9
    assert!((econ.consumer_goods_ratio - 0.225).abs() < 1e-4);
    assert_eq!(econ.consumer_goods_civ, 9);
    assert_eq!(econ.available_civ, 15);

    // Manpower: core 20M * 0.025 = 500,000; noncore 10M * 0.02 * 0.025 = 5,000 => 505,000
    assert_eq!(econ.manpower_core, 20_000_000);
    assert_eq!(econ.manpower_noncore, 10_000_000);
    assert!((econ.conscription_rate - 0.025).abs() < 1e-5);
    assert_eq!(econ.recruitable_manpower, 505_000);
    assert_eq!(econ.available_manpower, 505_000);

    // Research: 1.0 + 0.01 (trade) + 0.02 (tech) = 1.03
    assert!((econ.research_speed_mult - 1.03).abs() < 1e-4);
    // Eff cap: 0.50 + 0.10 (tech) = 0.60
    assert!((econ.production_efficiency_cap - 0.60).abs() < 1e-4);
    // Eff growth: 0.01 * (1.0 + 0.0) = 0.01
    assert!((econ.production_efficiency_growth - 0.01).abs() < 1e-5);
    // Factory output: 1.0 + 0.05 (trade) + 0.10 (stab) = 1.15
    assert!((econ.factory_output_mult - 1.15).abs() < 1e-4);
    // Construction speed: 1.0 + 0.05 (trade) = 1.05
    assert!((econ.construction_speed_mult - 1.05).abs() < 1e-4);
    assert!(!econ.breakdown.is_empty());

    // Setting an active focus costs 1.0 PP/day (`gain_focus`)
    world.countries.get_mut("TST").unwrap().state.as_mut().unwrap().focus =
        Some("test_focus".to_string());
    let econ_focus = compute_country_economy_with_db(&world, "TST", &db);
    assert!((econ_focus.pp_focus_cost - 1.0).abs() < 1e-5);
    assert!((econ_focus.pp_daily_net - 1.40).abs() < 1e-4);

    // Daily PP update & clamping
    let s1 = apply_daily_economy_with_db(&mut world, "TST", &db);
    let pp = world.countries["TST"].state.as_ref().unwrap().political_power;
    assert!((pp - (100.0 + s1.pp_daily_net as f64)).abs() < 1e-4);

    world.countries.get_mut("TST").unwrap().state.as_mut().unwrap().political_power = 1999.5;
    apply_daily_economy_with_db(&mut world, "TST", &db);
    assert_eq!(world.countries["TST"].state.as_ref().unwrap().political_power, 2000.0);
}

#[test]
fn synthetic_economy_bad_stability_and_clamps() {
    let (mut world, mut db) = synthetic_world();
    {
        let st = world.countries.get_mut("TST").unwrap().state.as_mut().unwrap();
        st.stability = Some(0.0); // 100% of stability_bad_modifier (-0.50 factory, -0.20 pp_factor)
        st.ideas = vec!["low_cg_law".to_string()];
        st.technologies.clear();
    }
    db.ideas.insert(
        "low_cg_law".into(),
        IdeaModifiers {
            id: "low_cg_law".into(),
            slot: "economy".into(),
            modifiers: vec![
                ("consumer_goods_expected_value".into(), 0.05), // below 0.10 min -> clamped to 0.10
                ("research_speed_factor".into(), -0.95),        // clamped to 0.10
                ("production_factory_max_efficiency_factor".into(), 0.80), // clamped to 1.0
                ("political_power_gain".into(), 0.50),
            ],
            ..Default::default()
        },
    );

    let econ = compute_country_economy_with_db(&world, "TST", &db);
    // Binary 0x1012eb190: (2.0 + 0.50) * (1.0 - 0.20) = 2.00
    assert!((econ.pp_daily_net - 2.00).abs() < 1e-4, "got {}", econ.pp_daily_net);
    assert!((econ.consumer_goods_ratio - 0.10).abs() < 1e-5);
    assert_eq!(econ.consumer_goods_civ, 4); // floor(40 * 0.10) = 4
    assert_eq!(econ.available_civ, 20);
    assert!((econ.research_speed_mult - 0.10).abs() < 1e-5);
    assert!((econ.production_efficiency_cap - 1.00).abs() < 1e-5);
    assert!((econ.factory_output_mult - 0.50).abs() < 1e-4);
}

#[test]
fn synthetic_decisions_runtime_lifecycle() {
    let (mut world, _db) = synthetic_world();
    let decisions_script = r#"
        test_political = {
            wrong_country_dec = {
                icon = generic_political_discourse
                allowed = { tag = OTH }
                cost = 10
                complete_effect = { add_political_power = 5 }
            }
            timed_reform = {
                icon = generic_industry
                allowed = { original_tag = TST }
                visible = { always = yes }
                available = { has_stability > 0.5 }
                cost = 50
                days_remove = 3
                days_re_enable = 2
                complete_effect = {
                    set_country_flag = reform_started
                    add_stability = 0.05
                }
                remove_effect = {
                    set_country_flag = reform_finished
                }
            }
            one_shot_dec = {
                icon = generic_decision
                allowed = { tag = TST }
                cost = 60
                fire_only_once = yes
                complete_effect = {
                    set_country_flag = one_shot_done
                }
            }
        }
    "#;
    let catalog = DecisionCatalog::from_script(decisions_script, None).expect("catalog parses");
    let mut rt = DecisionRuntimeState::default();

    // Initially: TST has 100 PP -> wrong_country_dec excluded, both TST decisions visible & takeable.
    let list = list_available_decisions_with_catalog(&world, &rt, "TST", &catalog);
    assert_eq!(list.len(), 2);
    let timed = list.iter().find(|d| d.id == "timed_reform").expect("timed_reform");
    assert!(timed.can_take);
    assert_eq!(timed.pp_cost, 50.0);
    assert_eq!(timed.days_remove, 3);
    assert_eq!(timed.days_re_enable, 2);

    // Take `timed_reform`: deducts 50 PP (100 -> 50), sets flag, adds +0.05 stability, starts 3d timer.
    take_decision_with_catalog(&mut world, &mut rt, "TST", "timed_reform", &catalog).unwrap();
    {
        let st = world.countries["TST"].state.as_ref().unwrap();
        assert!((st.political_power - 50.0).abs() < 1e-6);
        assert!(st.country_flags.contains("reform_started"));
        assert!(!st.country_flags.contains("reform_finished"));
        assert!((st.stability.unwrap() - 0.80).abs() < 1e-6);
    }
    assert_eq!(rt.active_timers.get("timed_reform"), Some(&3));

    // Cannot take `timed_reform` again while active; cannot take `one_shot_dec` (needs 60 PP, have 50).
    assert!(take_decision_with_catalog(&mut world, &mut rt, "TST", "timed_reform", &catalog).is_err());
    assert!(take_decision_with_catalog(&mut world, &mut rt, "TST", "one_shot_dec", &catalog).is_err());
    let list2 = list_available_decisions_with_catalog(&world, &rt, "TST", &catalog);
    let timed2 = list2.iter().find(|d| d.id == "timed_reform").unwrap();
    assert!(!timed2.can_take);
    assert_eq!(timed2.active_days_left, Some(3));
    let oneshot = list2.iter().find(|d| d.id == "one_shot_dec").unwrap();
    assert!(!oneshot.can_take);
    assert!(oneshot.reason.as_deref().unwrap_or("").contains("60 PP"));

    // Tick 2 days: timer 3 -> 2 -> 1, remove_effect not fired yet.
    tick_decisions_day_with_catalog(&mut world, &mut rt, "TST", &catalog);
    tick_decisions_day_with_catalog(&mut world, &mut rt, "TST", &catalog);
    assert_eq!(rt.active_timers.get("timed_reform"), Some(&1));
    assert!(!world.countries["TST"].state.as_ref().unwrap().country_flags.contains("reform_finished"));

    // Day 3: timer expires -> remove_effect runs, cooldown starts at 2 days.
    tick_decisions_day_with_catalog(&mut world, &mut rt, "TST", &catalog);
    assert!(!rt.active_timers.contains_key("timed_reform"));
    assert!(world.countries["TST"].state.as_ref().unwrap().country_flags.contains("reform_finished"));
    assert_eq!(rt.cooldowns.get("timed_reform"), Some(&2));
    assert!(take_decision_with_catalog(&mut world, &mut rt, "TST", "timed_reform", &catalog).is_err());

    // Tick 2 more days: cooldown expires -> decision re-enabled!
    tick_decisions_day_with_catalog(&mut world, &mut rt, "TST", &catalog);
    tick_decisions_day_with_catalog(&mut world, &mut rt, "TST", &catalog);
    assert!(!rt.cooldowns.contains_key("timed_reform"));

    // Grant PP and take `one_shot_dec` (fire_only_once = yes) -> disappears & cannot be retaken.
    world.countries.get_mut("TST").unwrap().state.as_mut().unwrap().political_power = 100.0;
    take_decision_with_catalog(&mut world, &mut rt, "TST", "one_shot_dec", &catalog).unwrap();
    assert!(rt.taken_once.contains("one_shot_dec"));
    assert!(world.countries["TST"].state.as_ref().unwrap().country_flags.contains("one_shot_done"));
    assert!(take_decision_with_catalog(&mut world, &mut rt, "TST", "one_shot_dec", &catalog).is_err());
    let list3 = list_available_decisions_with_catalog(&world, &rt, "TST", &catalog);
    assert!(list3.iter().all(|d| d.id != "one_shot_dec"));
}

#[test]
fn consumer_goods_factor_multiplies_per_leaf() {
    // sub_10138c800: accumulator starts at 1.0 and is multiplied by
    // (1 + value) for EVERY leaf consumer_goods_factor entry.
    let (mut world, mut db) = synthetic_world();
    for (id, v) in [("cg_a", -0.10), ("cg_b", -0.10)] {
        db.ideas.insert(
            id.into(),
            IdeaModifiers {
                id: id.into(),
                slot: "political_advisor".into(),
                modifiers: vec![("consumer_goods_factor".into(), v)],
                ..Default::default()
            },
        );
    }
    world
        .countries
        .get_mut("TST")
        .unwrap()
        .state
        .as_mut()
        .unwrap()
        .ideas
        .extend(["cg_a".to_string(), "cg_b".to_string()]);

    let econ = compute_country_economy_with_db(&world, "TST", &db);
    // stability 0.75 -> 0.5 * (-0.20) = -0.10; two ideas -0.10 each
    // => 0.9 * 0.9 * 0.9 = 0.729; expected value 0.25 => 0.18225
    // (an additive sum would give 0.25 * 0.7 = 0.175, which is wrong).
    let want = 0.25 * 0.9 * 0.9 * 0.9;
    assert!((econ.consumer_goods_ratio as f64 - want).abs() < 1e-5, "{}", econ.consumer_goods_ratio);
}

#[test]
fn real_hoi4_economy_defines_match_shipped_lua() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let db = EconomyDb::load(&dir).expect("economy db loads");
    let d = &db.defines;
    let get = |name: &str| shipped_define(&dir, name).unwrap_or_else(|| panic!("define {name}"));
    assert_eq!(d.base_political_power_increase, get("BASE_POLITICAL_POWER_INCREASE"));
    assert_eq!(d.political_power_lower_cap, get("POLITICAL_POWER_LOWER_CAP"));
    assert_eq!(d.political_power_upper_cap, get("POLITICAL_POWER_UPPER_CAP"));
    assert_eq!(d.default_stability, get("DEFAULT_STABILITY"));
    assert_eq!(d.default_war_support, get("DEFAULT_WAR_SUPPORT"));
    assert_eq!(d.non_core_manpower_factor, get("LOCAL_MANPOWER_ACCESSIBLE_NON_CORE_FACTOR"));
    assert_eq!(d.max_non_core_manpower_factor, get("MAX_NON_CORE_MANPOWER_FACTOR"));
    assert_eq!(
        d.min_cg_percent,
        get("MINIMUM_NUMBER_OF_FACTORIES_TAKEN_BY_CONSUMER_GOODS_PERCENT")
    );
    assert_eq!(
        d.min_cg_value as f64,
        get("MINIMUM_NUMBER_OF_FACTORIES_TAKEN_BY_CONSUMER_GOODS_VALUE")
    );
    assert_eq!(d.min_research_speed, get("MIN_RESEARCH_SPEED"));
    assert_eq!(d.base_factory_max_efficiency, get("BASE_FACTORY_MAX_EFFICIENCY_FACTOR") / 100.0);
    assert_eq!(d.base_factory_efficiency_gain, get("BASE_FACTORY_EFFICIENCY_GAIN") / 100.0);
}

#[test]
fn real_1936_major_powers_economy_census() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let mut world = cw_world::World::load(&dir).expect("world loads");
    world.execute_start_state(&ExecConfig::default()).expect("1936 start executes");

    // (tag, pp, civ, mil, dock, cg_ratio, cg_civ, avail_civ, core, noncore,
    //  conscription_rate, recruitable, available_mp, research, eff_cap,
    //  eff_growth, factory_out, construction)
    let expected: &[(&str, f64, u32, u32, u32, f64, u32, u32, i64, i64, f64, i64, i64, f64, f64, f64, f64, f64)] = &[
        ("GER", 2.30, 35, 28, 10, 0.2475, 15, 20, 65_513_907, 0, 0.025, 1_637_847, 1_368_247, 1.01, 0.50, 0.01, 1.15, 1.05),
        ("FRA", 1.20, 35, 8, 11, 0.35, 15, 20, 42_197_733, 66_734_656, 0.0165, 718_285, 139_285, 1.05, 0.50, 0.01, 0.90, 1.10),
        ("SOV", 1.80, 46, 33, 6, 0.4235, 33, 13, 164_932_892, 0, 0.015, 2_473_993, 1_338_793, 1.05, 0.60, 0.007, 1.10, 1.10),
        ("USA", 1.10, 129, 10, 22, 0.72, 100, 29, 122_774_976, 2_145_403, 0.005, 614_089, 268_989, 1.10, 0.50, 0.01, 1.25, 1.15),
    ];
    for &(tag, pp, civ, mil, dock, cg_ratio, cg_civ, avail_civ, core, noncore, rate,
            recr, avail_mp, research, eff_cap, eff_growth, out, constr) in expected
    {
        let e = compute_country_economy(&world, tag);
        assert!((e.pp_daily_net as f64 - pp).abs() < 1e-4, "{tag} pp {}", e.pp_daily_net);
        assert_eq!(e.total_civ, civ, "{tag} civ");
        assert_eq!(e.total_mil, mil, "{tag} mil");
        assert_eq!(e.total_dock, dock, "{tag} dock");
        assert!((e.consumer_goods_ratio as f64 - cg_ratio).abs() < 1e-5, "{tag} cg");
        assert_eq!(e.consumer_goods_civ, cg_civ, "{tag} cg_civ");
        assert_eq!(e.available_civ, avail_civ, "{tag} avail_civ");
        assert_eq!(e.manpower_core, core, "{tag} core pop");
        assert_eq!(e.manpower_noncore, noncore, "{tag} noncore pop");
        assert!((e.conscription_rate as f64 - rate).abs() < 1e-6, "{tag} rate");
        assert_eq!(e.recruitable_manpower, recr, "{tag} recruitable");
        assert_eq!(e.available_manpower, avail_mp, "{tag} available manpower");
        assert!((e.research_speed_mult as f64 - research).abs() < 1e-5, "{tag} research");
        assert!((e.production_efficiency_cap as f64 - eff_cap).abs() < 1e-5, "{tag} eff cap");
        assert!((e.production_efficiency_growth as f64 - eff_growth).abs() < 1e-6, "{tag} growth");
        assert!((e.factory_output_mult as f64 - out).abs() < 1e-5, "{tag} factory out");
        assert!((e.construction_speed_mult as f64 - constr).abs() < 1e-5, "{tag} construction");
        // Basic invariants.
        assert!(e.available_civ + e.consumer_goods_civ == e.total_civ);
        assert!(e.available_manpower <= e.recruitable_manpower);
    }
}

#[test]
fn real_1936_germany_economy_and_decisions() {
    let Some(dir) = game_dir() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let mut world = cw_world::World::load(&dir).expect("world loads");
    let cfg = ExecConfig::default();
    world.execute_start_state(&cfg).expect("1936 start executes");

    let econ = compute_country_economy(&world, "GER");
    eprintln!("=== 1936 GER Economy Summary ===");
    eprintln!(
        "PP: base={:.2}, net={:.2}, focus_cost={:.2}",
        econ.pp_daily_base, econ.pp_daily_net, econ.pp_focus_cost
    );
    eprintln!(
        "Factories: civ={}, mil={}, dock={}, cg_ratio={:.4}, cg_civ={}, avail_civ={}",
        econ.total_civ,
        econ.total_mil,
        econ.total_dock,
        econ.consumer_goods_ratio,
        econ.consumer_goods_civ,
        econ.available_civ
    );
    eprintln!(
        "Manpower: core={}, noncore={}, rate={:.4}, recruitable={}, available={}",
        econ.manpower_core,
        econ.manpower_noncore,
        econ.conscription_rate,
        econ.recruitable_manpower,
        econ.available_manpower
    );
    eprintln!(
        "Multipliers: research={:.3}, eff_cap={:.3}, eff_growth={:.4}, factory_out={:.3}, constr={:.3}",
        econ.research_speed_mult,
        econ.production_efficiency_cap,
        econ.production_efficiency_growth,
        econ.factory_output_mult,
        econ.construction_speed_mult
    );
    eprintln!("Breakdown entries ({}):", econ.breakdown.len());
    for (src, m, v) in &econ.breakdown {
        eprintln!("  {src:36} {m:42} {v:+.4}");
    }

    // Exact 1936 Germany invariants:
    assert!((econ.pp_daily_base - 2.0).abs() < 1e-5);
    // GER_der_fuhrer (+0.10) + stability 0.75 (+0.05) = +0.15 pp_factor -> 2.0 * 1.15 = 2.30
    assert!((econ.pp_daily_net - 2.30).abs() < 0.01, "expected ~2.30 PP/day, got {}", econ.pp_daily_net);
    assert!(econ.total_civ >= 30, "expected >=30 civs, got {}", econ.total_civ);
    assert!(econ.total_mil >= 25, "expected >=25 mils, got {}", econ.total_mil);
    assert!(econ.total_dock >= 8, "expected >=8 dockyards, got {}", econ.total_dock);
    assert!(econ.consumer_goods_civ > 0 && econ.available_civ < econ.total_civ);
    assert!(econ.manpower_core > 60_000_000, "core pop {}", econ.manpower_core);
    assert!((econ.conscription_rate - 0.025).abs() < 1e-4, "limited_conscription 2.5%");
    assert!(econ.recruitable_manpower > 1_500_000);
    assert!(econ.available_manpower > 1_000_000 && econ.available_manpower < econ.recruitable_manpower);
    assert!(econ.research_speed_mult >= 1.0);
    assert!((econ.production_efficiency_cap - 0.50).abs() < 1e-4);
    assert!(econ.factory_output_mult > 1.0);

    // Daily economy tick updates GER PP
    let pp_before = world.countries["GER"].state.as_ref().unwrap().political_power;
    let ticked_summary = apply_daily_economy(&mut world, "GER");
    let pp_after = world.countries["GER"].state.as_ref().unwrap().political_power;
    assert!((pp_after - (pp_before + ticked_summary.pp_daily_net as f64)).abs() < 1e-4);

    // Real 1936 GER decisions
    world.countries.get_mut("GER").unwrap().state.as_mut().unwrap().political_power = 250.0;
    let mut rt = DecisionRuntimeState::default();
    let decs = list_available_decisions(&world, &rt, "GER");
    eprintln!("=== 1936 GER Decisions ({}) ===", decs.len());
    for d in decs.iter().take(20) {
        eprintln!(
            "  [{:28}] {:36} cost={:5.0} rm={:3} cd={:3} take={} reason={:?}",
            d.category, d.id, d.pp_cost, d.days_remove, d.days_re_enable, d.can_take, d.reason
        );
    }
    assert!(!decs.is_empty(), "1936 GER should have visible decisions");
    assert!(decs.iter().all(|d| !d.category.eq_ignore_ascii_case("debug_decisions")));

    if let Some(pick) = decs.iter().find(|d| d.can_take && d.pp_cost > 0.0).cloned() {
        let pp0 = world.countries["GER"].state.as_ref().unwrap().political_power;
        take_decision(&mut world, &mut rt, "GER", &pick.id)
            .unwrap_or_else(|e| panic!("take {} failed: {e}", pick.id));
        let pp1 = world.countries["GER"].state.as_ref().unwrap().political_power;
        assert!(
            (pp1 - (pp0 - pick.pp_cost as f64)).abs() < 1e-4,
            "PP should deduct by {}",
            pick.pp_cost
        );
        if pick.days_remove > 0 {
            assert_eq!(rt.active_timers.get(&pick.id), Some(&pick.days_remove));
            for _ in 0..pick.days_remove {
                tick_decisions_day(&mut world, &mut rt, "GER");
            }
            assert!(!rt.active_timers.contains_key(&pick.id));
        }
    }
}
