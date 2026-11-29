//! Event-database tests (session 30): the db loads with the
//! shipped census, ids are unique, the sample germany.4 parses,
//! and the history differential holds — every `country_event` /
//! `news_event` firing across ALL executed histories resolves.

use cw_world::{load_event_db, World, ExecConfig};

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
fn event_db_loads_with_census() {
    let db = load_event_db(&require_game_dir!()).expect("event db loads");
    assert!(db.events.len() > 6000, "event count: {}", db.events.len());
    assert!(db.namespaces.len() > 300, "namespaces: {}", db.namespaces.len());
    let kinds: std::collections::BTreeMap<&str, usize> =
        db.events.values().fold(Default::default(), |mut m, e| {
            *m.entry(e.kind.as_str()).or_default() += 1;
            m
        });
    assert!(kinds.get("country_event").copied().unwrap_or(0) > 5000);
    assert!(kinds.get("news_event").copied().unwrap_or(0) > 500);
    // sample: germany.4 (Anschluss completed)
    let e = db.get("germany.4").expect("germany.4");
    assert_eq!(e.kind, "country_event");
    assert!(e.is_triggered_only);
    assert!(!e.id.is_empty() && e.file == "Germany.txt");
    assert!(!e.options.is_empty(), "has options");
    assert!(e.immediate_idx.is_some());
}

#[test]
fn history_event_firings_all_resolve() {
    let dir = require_game_dir!();
    let db = load_event_db(&dir).expect("event db");

    // (config, minimum expected firings — measured on shipped data)
    for (date, min) in [("1936.1.1", 4), ("1939.1.1", 2)] {
        let mut w = World::load(&dir).expect("world loads");
        let cfg = ExecConfig {
            start_date: cw_world::GameDate::parse(date).unwrap(),
            ..ExecConfig::default()
        };
        w.execute_start_state(&cfg).expect("execute");

        let mut queued = 0usize;
        let mut unresolved: Vec<String> = Vec::new();
        for c in w.countries.values() {
            let Some(st) = &c.state else { continue };
            for (id, _) in &st.queued_events {
                queued += 1;
                if db.get(id).is_none() {
                    unresolved.push(format!("{}:{}", c.tag, id));
                }
            }
        }
        assert!(queued >= min, "{date}: queued event firings: {queued}");
        assert!(
            unresolved.is_empty(),
            "{date}: unresolved event refs: {unresolved:?}"
        );
    }
}
