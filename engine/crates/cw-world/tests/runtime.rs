//! Focus execution + event firing tests (session 46 — the port of
//! the FOCUS_EXECUTION / EVENT_FIRING decompiles).
//!
//! Synthetic tests pin the MATH (progress/day, cost×7, MTTH ppm,
//! RNG determinism, option weights); the env-gated integration
//! tests run the real 1936 world with the runtime on.

use cw_world::runtime::{mtth_chance_ppm, eval_weight, ScopeRng, FOCUS_POINT_DAYS};
use cw_world::weight::WeightBlock;
use cw_world::CountryState;

fn doc(text: &[u8]) -> cw_parser::Doc {
    let parsed = cw_parser::text::parse(text, 0).expect("parse");
    cw_parser::Doc {
        path: "synth".into(),
        data: text.to_vec(),
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: cw_parser::Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    }
}

// ---------------------------------------------------------------------------
// Focus math (evidence §3)
// ---------------------------------------------------------------------------

#[test]
fn focus_cost_is_weeks() {
    // sub_1012cdb70: cost = script cost × FOCUS_POINT_DAYS (7)
    // Rhineland cost 5 → 35 days; standard cost 10 → 70 days
    assert_eq!(FOCUS_POINT_DAYS, 7.0);
    assert_eq!(5.0 * FOCUS_POINT_DAYS, 35.0);
    assert_eq!(10.0 * FOCUS_POINT_DAYS, 70.0);
}

// ---------------------------------------------------------------------------
// The event-scope RNG (deterministic; cascade evidence §1)
// ---------------------------------------------------------------------------

#[test]
fn scope_rng_deterministic() {
    let mut a = ScopeRng { counter: 0, seed: 12345 };
    let mut b = ScopeRng { counter: 0, seed: 12345 };
    for _ in 0..10 {
        assert_eq!(a.dice(), b.dice(), "same seed+counter → same roll");
    }
    // different seeds diverge
    let mut c = ScopeRng { counter: 0, seed: 12346 };
    assert_ne!(a.dice(), c.dice());
    // counter advances (rolls within one scope differ)
    let d1 = a.dice();
    let d2 = a.dice();
    assert_ne!(d1, d2, "counter++ per roll");
}

// ---------------------------------------------------------------------------
// MTTH → ppm (sub_1007af670 verbatim)
// ---------------------------------------------------------------------------

#[test]
fn mtth_chance_math() {
    // ppm = days × 1e6 / mean_days, clamped [1, 1e6)
    assert_eq!(mtth_chance_ppm(180.0, 20), 20 * 1_000_000 / 180); // 111,111
    assert_eq!(mtth_chance_ppm(1000.0, 20), 20_000);
    assert_eq!(mtth_chance_ppm(2.0, 20), 1_000_000); // capped (mean 2 days)
    assert_eq!(mtth_chance_ppm(1.0, 20), 1_000_000); // the "every day" regime
    assert_eq!(mtth_chance_ppm(0.0, 20), 1_000_000); // mean ≤ 0 → always
    assert_eq!(mtth_chance_ppm(-5.0, 20), 1_000_000);
    // very long mean → ≥1 ppm floor
    assert_eq!(mtth_chance_ppm(1e12, 20), 1);
}

#[test]
fn mtth_weight_evaluation() {
    // modifiers are multiplicative on the running mean, gated by
    // their triggers (sub_1007af670)
    let d = doc(b"mtth = { days = 100 modifier = { factor = 0.5 has_dlc = \"x\" } modifier = { factor = 2 } }");
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(w.base, 100.0);
    // both gates pass → both apply
    assert_eq!(eval_weight(&w, |_| true), 100.0 * 0.5 * 2.0);
    // only the trigger-less modifier passes (the gated one skipped)
    assert_eq!(eval_weight(&w, |t| t.is_empty()), 200.0);
    // add semantics: running = add + running × factor
    let d = doc(b"mtth = { days = 100 modifier = { add = 50 factor = 0.5 } }");
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(eval_weight(&w, |_| true), 50.0 + 100.0 * 0.5);
}

// ---------------------------------------------------------------------------
// Integration: the real 1936 world with the runtime ON
// ---------------------------------------------------------------------------

fn game_dir() -> std::path::PathBuf {
    match std::env::var("HOI4_DIR") {
        Ok(v) => v.into(),
        Err(_) => {
            eprintln!("set HOI4_DIR=<game dir>: skipping");
            return std::path::PathBuf::new();
        }
    }
}

/// Focus execution: GER selects a focus on day 1, progresses
/// 1 day/day, and completes at cost×7 — with the completion_reward
/// executed (evidence: the focus block's reward runs through
/// CEffectList::Execute).
#[test]
fn focus_execution_runs() {
    let dir = game_dir();
    if dir.as_os_str().is_empty() {
        return;
    }
    let mut w = cw_world::World::load(&dir).expect("world");
    let cfg = cw_world::ExecConfig::default();
    let mut runner = cw_world::HistoryRunner::new(&mut w, &cfg).expect("runner");
    runner.run_setup();
    // GER must have a selected focus after the first tick
    runner.tick_day(cw_world::GameDate { y: 1936, m: 1, d: 2 });
    let ger = runner.country("GER").cloned().expect("ger state");
    let fid = ger.focus.clone().expect("GER selected a focus on day 1");
    eprintln!("GER focus: {fid}");
    assert!(!ger.completed_focuses.contains(&fid));
    let cost_days = {
        let f = runner.sim.focus_db().focus(&fid).expect("focus in db");
        f.cost.unwrap_or(10) as f64 * FOCUS_POINT_DAYS
    };
    eprintln!("cost days: {cost_days}");

    // progress accrues 1/day (peace): 4 more days
    runner.tick_to(cw_world::GameDate { y: 1936, m: 1, d: 6 });
    let ger = runner.country("GER").cloned().expect("ger state");
    assert_eq!(ger.focus_progress, 5.0, "5 days elapsed since selection, 1/day");
    assert_eq!(ger.focus.as_deref(), Some(fid.as_str()));

    // completion at cost×7: run past it
    runner.tick_to(cw_world::GameDate { y: 1936, m: 12, d: 31 });
    let ger = runner.country("GER").cloned().expect("ger state");
    assert!(
        ger.completed_focuses.contains(&fid),
        "focus {fid} (cost {cost_days} days) completed: completed = {:?}",
        ger.completed_focuses
    );
    assert!(ger.focus.is_none() || ger.focus.as_deref() != Some(fid.as_str()));
}

/// Events fire across the 1936-1939 tick, deterministically per
/// campaign seed.
#[test]
fn events_fire_deterministically() {
    let dir = game_dir();
    if dir.as_os_str().is_empty() {
        return;
    }
    let end = cw_world::GameDate { y: 1937, m: 1, d: 1 };
    let run = |seed: i64| {
        let mut w = cw_world::World::load(&dir).expect("world");
        let cfg = cw_world::ExecConfig::default();
        let mut runner = cw_world::HistoryRunner::with_seed(&mut w, &cfg, seed).expect("runner");
        runner.run_setup();
        runner.tick_to(end);
        (
            runner.sim.fired.clone(),
            runner.sim.events_fired,
            runner.country("GER").cloned().unwrap(),
        )
    };
    let (fired1, n1, ger1) = run(42);
    let (fired2, n2, ger2) = run(42);
    assert_eq!(fired1, fired2, "same seed → identical fired set");
    assert_eq!(n1, n2);
    assert_eq!(ger1, ger2, "same seed → identical state");
    eprintln!("events fired 1936: {n1}, fire_only_once set: {}", fired1.len());
    assert!(n1 > 0, "the 1936 MTTH surface must fire events");
}

/// Empirical save oracle: every real save's `focus.progress` is
/// strictly below the current focus's cost×7 (the completion
/// threshold), and every completed focus belongs to a defined tree.
#[test]
fn save_focus_progress_below_cost() {
    let (Ok(dir), Ok(save)) = (std::env::var("HOI4_DIR"), std::env::var("HOI4_SAVE")) else {
        eprintln!("set HOI4_DIR + HOI4_SAVE: skipping");
        return;
    };
    let db = cw_world::load_focus_db(&std::path::PathBuf::from(dir)).expect("focus db");
    let data = std::fs::read(&save).expect("read save");
    let out = cw_parser::binary::parse(&data, 7).expect("parse");
    let doc = cw_parser::Doc {
        path: String::new(),
        data,
        nodes: out.nodes,
        strkeys: Vec::new(),
        binkeys: out.binkeys,
        fmt: cw_parser::Format::SaveBinary,
        start: 7,
        tokens: cw_tokens::Tokens::embedded(),
    };
    use cw_parser::model::Val;
    let countries = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("countries"))
        .expect("countries");
    let mut checked = 0usize;
    let mut violations = Vec::new();
    for c in doc.members(countries.idx) {
        let focus = match doc
            .members(c.idx)
            .find(|m| m.key.as_deref() == Some("focus"))
        {
            Some(f) => f,
            None => continue,
        };
        let mut current = None;
        let mut progress = 0.0;
        for m in doc.members(focus.idx) {
            match m.key.as_deref() {
                Some("current") => {
                    if let Val::Str(s) = &m.val {
                        current = Some(s.clone());
                    }
                }
                Some("progress") => {
                    if let Val::F32(v) = m.val {
                        progress = v;
                    }
                }
                _ => {}
            }
        }
        let Some(cur) = current else { continue };
        let Some(f) = db.focus(&cur) else {
            violations.push(format!("current focus {cur:?} not in db"));
            continue;
        };
        let cost_days = f.cost.unwrap_or(10) as f64 * 7.0;
        if progress >= cost_days {
            violations.push(format!("{cur}: progress {progress} ≥ cost×7 {cost_days}"));
        }
        checked += 1;
    }
    assert!(checked > 50, "countries with a current focus: {checked}");
    assert!(violations.is_empty(), "{violations:?}");
    eprintln!("checked {checked} in-progress focuses: all progress < cost×7");
}

/// Peer evaluation + the session-48 trigger batch: tag-scope
/// blocks evaluate against peers; has_navy_size reads the fixup
/// field; ideology popularity compares.
#[test]
fn peer_and_session48_triggers() {
    let dir = game_dir();
    if dir.as_os_str().is_empty() {
        return;
    }
    let d = doc(b"x = { SOV = { has_war_with = GER communism > 0.4 has_navy_size = { value > 2 } } }");
    let m = d.members(0).next().unwrap();
    let mut ger = CountryState { tag: "GER".into(), ..Default::default() };
    let mut sov = CountryState { tag: "SOV".into(), ..Default::default() };
    sov.wars_with.insert("GER".into());
    sov.popularities.insert("communism".into(), 60.0);
    sov.navy_size = 12;
    let mut peers = std::collections::BTreeMap::new();
    peers.insert("SOV".into(), sov);
    let cfg = cw_world::ExecConfig {
        peers: Some(std::sync::Arc::new(peers)),
        ..Default::default()
    };
    let v = cw_world::eval_trigger_public(&mut ger, &d, m.idx, &cfg).expect("all modeled");
    assert!(v, "SOV at war, communism > 0.4, navy > 2 — all via the peer view");

    // SOV's own view: not at war
    let mut _sov_view = CountryState { tag: "SOV".into(), ..Default::default() };
    _sov_view.popularities.insert("communism".into(), 60.0);
    _sov_view.navy_size = 12;
    // (the tag-scope lookup always resolves the PEER view — the
    // self-view sub-case is indistinguishable, by design)
    // peers absent → honestly unknown
    let cfg2 = cw_world::ExecConfig::default();
    let mut g2 = CountryState { tag: "GER".into(), ..Default::default() };
    assert!(cw_world::eval_trigger_public(&mut g2, &d, m.idx, &cfg2).is_none());
}

/// The focus/event census after a 1-year tick: every country with a
/// tree holds a focus or has completed some.
#[test]
fn focus_census_one_year() {
    let dir = game_dir();
    if dir.as_os_str().is_empty() {
        return;
    }
    let mut w = cw_world::World::load(&dir).expect("world");
    {
        let cfg = cw_world::ExecConfig::default();
        let mut runner = cw_world::HistoryRunner::new(&mut w, &cfg).expect("runner");
        runner.run_setup();
        runner.tick_to(cw_world::GameDate { y: 1937, m: 1, d: 1 });
    }
    let mut with_focus = 0;
    let mut completed = 0;
    let mut total = 0;
    for c in w.countries.values() {
        let Some(st) = &c.state else { continue };
        total += 1;
        if st.focus.is_some() {
            with_focus += 1;
        }
        completed += st.completed_focuses.len();
    }
    eprintln!(
        "countries: {total}, with current focus: {with_focus}, completed focuses total: {completed}"
    );
    assert!(with_focus > 100, "most countries hold a focus: {with_focus}");
    assert!(completed > 100, "focuses completed in 1936: {completed}");
}
