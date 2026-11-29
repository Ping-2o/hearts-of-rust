// Focus-reward execution census: after ticking 1936-1939 with the
// runtime on, what share of focus-reward effect members executed vs
// landed in the honesty ledger (skipped_effects)?
use cw_world::{ExecConfig, GameDate, HistoryRunner};
use std::collections::BTreeMap;

fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let end = GameDate { y: 1939, m: 1, d: 1 };
    let mut w = cw_world::World::load(std::path::Path::new(&dir)).unwrap();
    let cfg = ExecConfig::default();
    let mut runner = HistoryRunner::new(&mut w, &cfg).unwrap();
    runner.run_setup();
    runner.tick_to(end);
    let focuses_done = runner.sim.focuses_completed;
    let events = runner.sim.events_fired;
    let mut skipped: BTreeMap<String, usize> = BTreeMap::new();
    let mut skipped_triggers: BTreeMap<String, usize> = BTreeMap::new();
    let mut countries = 0usize;
    for c in w.countries.values() {
        let Some(st) = &c.state else { continue };
        countries += 1;
        for (k, v) in &st.skipped_effects {
            *skipped.entry(k.clone()).or_default() += v;
        }
        for (k, v) in &st.skipped_triggers {
            *skipped_triggers.entry(k.clone()).or_default() += v;
        }
    }
    println!("countries: {countries}");
    println!("focuses completed: {focuses_done}");
    println!("events fired: {events}");
    println!("top unexecuted effects:");
    let mut v: Vec<_> = skipped.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in v.iter().take(15) {
        println!("  {k}: {n}");
    }
    println!("top unmodeled triggers (skipped if-limits):");
    let mut v: Vec<_> = skipped_triggers.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in v.iter().take(10) {
        println!("  {k}: {n}");
    }
}
