//! Research + production runtime tests (session-47 evidence ports:
//! RESEARCH_DAILY_MATH.md + PRODUCTION_LINE_MATH.md).

use cw_world::runtime::{ProductionLine, SimRuntime, BASE_FACTORY_SPEED_MIL, BASE_TECH_COST};
use cw_world::{CountryState, ExecConfig, World};

/// The research daily-speed expression + bank semantics
/// (sub_1015b98a0 / sub_1015ba8d0 verbatim).
#[test]
fn research_speed_expression() {
    // no bonuses, no penalty → 1.0/day
    let Some(rt) = test_runtime() else { return };
    let mut st = CountryState { tag: "GER".into(), ..Default::default() };
    let day = cw_sim::days_from_civil(1936, 1, 1);
    assert_eq!(rt.research_speed(&st, "infantry_weapons1", day), 1.0);

    // add_tech_bonus matching the tech's category: +50% → 1.5
    // (infantry_weapons1 categories = { infantry_weapons })
    st.tech_bonuses.push(cw_world::TechBonus {
        categories: vec!["infantry_weapons".into()],
        bonus: 0.5,
        uses: None,
    });
    let s = rt.research_speed(&st, "infantry_weapons1", day);
    assert!((s - 1.5).abs() < 1e-9, "matched bonus: {s}");

    // ahead-of-time: a later-start_year tech researched in 1936 →
    // penalty P = 2.0 × days_ahead/365
    let s_ahead = rt.research_speed(&st, "infantry_weapons3", day);
    assert!(s_ahead < s, "ahead penalty slows research: {s_ahead} < {s}");

    // Σ capped at MAX_TECH_SHARING_BONUS (0.5)
    st.tech_bonuses.push(cw_world::TechBonus {
        categories: vec!["infantry_weapons".into()],
        bonus: 0.5,
        uses: None,
    });
    let s_capped = rt.research_speed(&st, "infantry_weapons1", day);
    assert!((s_capped - 1.5).abs() < 1e-9, "bonus sum capped at 0.5: {s_capped}");
}

/// A no-bonus tech (cost coefficient 1) researched from scratch
/// takes exactly 110 days at speed 1.0; completion moves it into
/// technologies with the 110-point serializer value.
#[test]
fn research_completion_at_110_days() {
    let Some(mut rt) = test_runtime() else { return };
    let mut st = CountryState {
        tag: "GER".into(),
        research_slots: Some(1),
        ..Default::default()
    };
    // assign infantry_weapons1 at the campaign start (no bank, no
    // bonuses)
    let day = cw_sim::days_from_civil(1936, 1, 1);
    rt.assign_research(&mut st, "infantry_weapons1", day);
    let factor = st.research_slots_in_progress["infantry_weapons1"].points_factor;
    assert_eq!(factor, 1.0);
    // infantry_weapons1: research_cost = 1.5 → 165 days at speed 1.0
    let cost = BASE_TECH_COST
        * rt.dbs.techs["infantry_weapons1"].research_cost.unwrap_or(1.0);
    assert_eq!(cost, 165.0);
    // cost−1 days: not complete
    for _ in 0..(cost as i64 - 1) {
        rt.research_pass(&mut st, day);
    }
    assert!(!st.technologies.contains_key("infantry_weapons1"), "last day not yet");
    rt.research_pass(&mut st, day);
    assert_eq!(
        st.technologies.get("infantry_weapons1"),
        Some(&1),
        "completes on day {cost}"
    );
    assert_eq!(
        st.research_points.get("infantry_weapons1"),
        Some(&cost),
        "the serializer value = 110 × research_cost"
    );
    assert!(st.research_slots_in_progress.is_empty(), "slot freed");
    // the freed slot is immediately refilled by the AI pick
    // (CreateTechStrategies runs every RESEARCH_DAYS_BETWEEN_
    // WEIGHT_UPDATE — 7 shipped; our daily model picks the same
    // day; the bank only accrues while a slot stays empty)
    rt.research_pass(&mut st, day);
    assert!(
        !st.research_slots_in_progress.is_empty(),
        "the freed slot is refilled by the AI pick"
    );
}

/// The bank head-start: banked days pay days×factor points up
/// front (sub_1015ba8d0's withdrawal).
#[test]
fn research_bank_head_start() {
    let Some(rt) = test_runtime() else { return };
    let mut st = CountryState {
        tag: "GER".into(),
        research_slots: Some(1),
        research_bank: 30.0,
        ..Default::default()
    };
    rt.assign_research(&mut st, "infantry_weapons1", cw_sim::days_from_civil(1936, 1, 1));
    let slot = &st.research_slots_in_progress["infantry_weapons1"];
    assert_eq!(slot.used_saved_points, 30.0, "all 30 bank days withdrawn (110-day tech)");
    assert_eq!(slot.points, 30.0, "head start = 30 × factor(1.0)");
    assert_eq!(st.research_bank, 0.0);
}

/// The production line math: speed = 3.5 × factories × eff; units =
/// speed / build_cost_ic; the stockpile grows by whole units.
#[test]
fn production_line_math() {
    let Some(mut rt) = test_runtime() else { return };
    let mut st = CountryState { tag: "GER".into(), ..Default::default() };
    st.production_lines.push(ProductionLine {
        equipment: "infantry_equipment_0".into(),
        requested_factories: 10,
        active_factories: 10,
        efficiency: 0.10,
        produced: 0.0,
        speed: 0.0,
        cost: 0.43, // infantry.txt build_cost_ic
    });
    // one day: eff 0.11, speed = 3.5 × 10 × 0.11 = 3.85; units = 8.95
    rt.production_pass(&mut st, 0, 0, &[]);
    let line = &st.production_lines[0];
    assert!((line.efficiency - 0.11).abs() < 1e-9, "efficiency gains 1%/day");
    assert!((line.speed - BASE_FACTORY_SPEED_MIL * 10.0 * 0.11).abs() < 1e-9);
    let units = line.speed / 0.43;
    assert!(units > 8.0 && units < 9.0, "units/day ≈ 8.95: {units}");
    assert_eq!(st.equipment_stockpile.get("infantry_equipment_0"), Some(&(units as i64)));
    assert!(line.produced >= 0.0 && line.produced < 1.0, "produced keeps the fraction");
    // a second day accumulates
    rt.production_pass(&mut st, 0, 0, &[]);
    assert!(st.equipment_stockpile["infantry_equipment_0"] >= 18);
}

// ---------------------------------------------------------------------------
// Integration (env-gated): the real world ticks with research +
// production on
// ---------------------------------------------------------------------------

#[test]
fn research_production_integration() {
    let Ok(dir) = std::env::var("HOI4_DIR") else {
        eprintln!("set HOI4_DIR=<game dir>: skipping");
        return;
    };
    let mut w = World::load(&std::path::PathBuf::from(&dir)).expect("world");
    let cfg = ExecConfig::default();
    let mut runner = cw_world::HistoryRunner::new(&mut w, &cfg).expect("runner");
    runner.run_setup();
    runner.tick_to(cw_world::GameDate { y: 1937, m: 1, d: 1 });
    let ger = runner.country("GER").cloned().unwrap();
    eprintln!(
        "GER 1937: in-progress techs: {:?}, researched-extra: {}, lines: {}, stockpile top: {:?}",
        ger.research_slots_in_progress.keys().collect::<Vec<_>>(),
        ger.research_points.values().filter(|v| **v > 0.0).count(),
        ger.production_lines.len(),
        ger.equipment_stockpile
            .iter()
            .take(4)
            .map(|(k, v)| (k.clone(), *v))
            .collect::<Vec<_>>()
    );
    // research runs: GER must hold in-progress techs and have
    // completed non-granted techs (research_points = 110×cost > 0)
    assert!(!ger.research_slots_in_progress.is_empty(), "GER research in progress");
    let researched = ger.research_points.values().filter(|v| **v > 0.0).count();
    assert!(researched > 0, "techs completed via research in 1936: {researched}");
    // production runs: lines exist with factories assigned
    assert!(!ger.production_lines.is_empty(), "GER production lines created");
    let factories: i64 = ger.production_lines.iter().map(|l| l.active_factories).sum();
    assert!(factories > 0, "factories assigned to lines: {factories}");
    assert!(
        ger.equipment_stockpile.values().sum::<i64>() > 1000,
        "equipment produced in 1936: {}",
        ger.equipment_stockpile.values().sum::<i64>()
    );
}

fn test_runtime() -> Option<SimRuntime> {
    let Ok(dir) = std::env::var("HOI4_DIR") else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return None;
    };
    if dir.is_empty() || !std::path::Path::new(&dir).is_dir() {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return None;
    }
    let w = World::load(std::path::Path::new(&dir)).expect("world");
    Some(SimRuntime::new(&w, &ExecConfig::default(), 0).expect("runtime"))
}
