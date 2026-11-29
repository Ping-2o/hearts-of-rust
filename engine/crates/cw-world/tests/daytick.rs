//! Session 31 — the M2 DAY-TICK EXECUTOR self-differential:
//! driving the world's dated history blocks day-by-day
//! (`HistoryRunner`) must produce EXACTLY the same executed state
//! as the bulk fast-forward (`execute_history` with start_date =
//! 1939.1.1) — both model the same observable engine behavior
//! (blocks fire when the clock reaches their date; the bulk pass
//! is the 1939 bookmark's setup, the tick pass is a 1936 campaign
//! played to 1939.1.1).

use cw_world::{ExecConfig, GameDate, HistoryRunner};

fn game_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

macro_rules! require_game_dir {
    () => {
        match game_dir() {
            Some(dir) => dir,
            None => {
                eprintln!("skipping: set HOI4_DIR to run game-data tests");
                return;
            }
        }
    };
}

#[test]
fn day_tick_equals_bulk_fast_forward() {
    let dir = require_game_dir!();
    let end = GameDate { y: 1939, m: 1, d: 1 };
    // Path A: incremental — setup at the 1936.1.1 bookmark, then
    // tick day-by-day to 1939.1.1
    let mut w = cw_world::World::load(&dir).expect("world loads");
    let cfg = ExecConfig::default();
    let mut runner = HistoryRunner::new(&mut w, &cfg).expect("runner");
    // the pure dated-block law: the focus/event runtime is off
    // (session 46 — it adds state beyond the dated blocks by design)
    runner.sim_enabled = false;
    let n = runner.run_setup();
    assert!(n > 300, "{n} countries set up");
    let (days, fired) = runner.tick_to(end);
    assert_eq!(days, 1096, "1936 (leap) + 1937 + 1938");
    assert!(fired > 200, "{fired} dated blocks fired");
    let ticked: std::collections::BTreeMap<String, cw_world::CountryState> = w
        .countries
        .iter()
        .map(|(t, c)| (t.clone(), c.state.clone().expect("executed")))
        .collect();

    // Path B: the bulk fast-forward with the SAME campaign semantics
    // — bookmark 1936.1.1 fixed (has_start_date), blocks fired up to
    // 1939.1.1 via eval_until
    let mut w = cw_world::World::load(&dir).expect("world loads");
    let cfg_bulk = ExecConfig {
        start_date: GameDate { y: 1936, m: 1, d: 1 },
        eval_until: Some(end),
        ..Default::default()
    };
    w.execute_start_state(&cfg_bulk).expect("bulk execute");

    // the states must be IDENTICAL — every field, every country
    let mut compared = 0usize;
    for (tag, a) in &ticked {
        let b = w.countries[tag].state.as_ref().expect("bulk state");
        assert_eq!(a, b, "country {tag}: day-tick state == bulk state");
        compared += 1;
    }
    assert_eq!(compared, ticked.len());
}
