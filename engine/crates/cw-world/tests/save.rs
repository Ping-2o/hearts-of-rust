//! Save writer differentials:
//! 1. synthetic state → save bytes → parse → read-back == state
//!    (the identity law for everything the writer emits);
//! 2. HOI4_DIR-gated: the executed real 1936 world written as a
//!    save and read back per-country.

use cw_world::save::{parse_save, read_back_country, write_save, SaveMeta};
use cw_world::{Country, CountryState, GameDate, World};

fn synthetic_world() -> World {
    let mut w = World::default();
    let mut st = CountryState {
        tag: "GER".into(),
        capital: Some(64),
        research_slots: Some(4),
        stability: Some(0.80),
        war_support: Some(0.28),
        political_power: 25.5,
        ..Default::default()
    };
    st.politics = Some(cw_world::PoliticsState {
        ruling_party: "fascism".into(),
        last_election: Some("1933.3.5".into()),
        election_frequency: Some(48),
        elections_allowed: Some(false),
    });
    st.popularities.insert("fascism".into(), 35.0);
    st.popularities.insert("democratic".into(), 40.0);
    st.popularities.insert("communism".into(), 10.0);
    st.popularities.insert("neutrality".into(), 15.0);
    st.ideas = vec!["war_economy".into(), "GER_rosenberg".into()];
    st.technologies.insert("aa_cannon_1".into(), 1);
    st.technologies.insert("basic_tools".into(), 1);
    st.variables.insert("ger_test_var".into(), 435.0);
    st.variables.insert("den_original_core_states_array^num".into(), 9.0);
    st.country_flags.insert("GER_test_flag".into());
    st.completed_focuses.push("GER_remilitarize_the_rhineland".into());
    st.focus = Some("GER_reorganize_the_wehrmacht".into());
    st.focus_progress = 16.0;
    st.research_slots_in_progress.insert(
        "fuel_refining2".into(),
        cw_world::ResearchSlot {
            points_factor: 1.0,
            used_saved_points: 37.0,
            points: 37.0,
        },
    );
    let c = Country {
        tag: "GER".into(),
        name: "Germany".into(),
        capital: Some(64),
        state: Some(st),
        ..Default::default()
    };
    w.countries.insert("GER".into(), c);
    w
}

#[test]
fn save_writer_roundtrip_identity() {    let world = synthetic_world();
    let date = GameDate { y: 1936, m: 3, d: 1 };
    let start = GameDate { y: 1936, m: 1, d: 1 };
    let meta = SaveMeta {
        fired_events: vec!["germany.4".into()],
        ..Default::default()
    };
    let bytes = write_save(&world, date, start, &meta);
    assert_eq!(&bytes[..7], b"HOI4bin");

    let doc = parse_save(bytes).expect("our own save parses");
    let ger = read_back_country(&doc, "GER").expect("GER readback");

    let st = world.countries["GER"].state.clone().unwrap();
    assert_eq!(ger.capital, st.capital);
    assert_eq!(ger.research_slots, st.research_slots);
    assert_eq!(ger.stability, st.stability);
    assert_eq!(ger.war_support, st.war_support);
    assert_eq!(ger.focus_completed, st.completed_focuses);
    assert_eq!(ger.focus_current.as_deref(), st.focus.as_deref());
    assert_eq!(ger.focus_progress, Some(st.focus_progress));
    assert_eq!(ger.ruling_party.as_deref(), Some("fascism"));
    assert_eq!(ger.political_power, Some(25.5));
    assert_eq!(ger.ideas, st.ideas);
    assert_eq!(ger.technologies, st.technologies);
    assert_eq!(ger.variables, st.variables);
    assert_eq!(ger.country_flags, st.country_flags);
    // popularities round-trip
    for (k, v) in &st.popularities {
        assert_eq!(ger.popularities.get(k), Some(v), "popularity {k}");
    }

    // the date member decodes back to the campaign date
    use cw_parser::model::Val;
    let date_member = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("date"))
        .expect("date member");
    let Val::I32(counter) = date_member.val else { panic!("date must be i32") };
    let gd = cw_sim::GameDate::from_counter(counter as i64);
    assert_eq!((gd.year(), gd.month(), gd.day()), (1936, 3, 1));

    // fired events round-trip
    let fired = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("fired_event_names"))
        .expect("fired_event_names");
    let ids: Vec<String> = doc
        .members(fired.idx)
        .filter_map(|m| match &m.val {
            Val::Str(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, vec!["germany.4".to_string()]);
}

/// The ticked world: the runtime's focus state + fired-event
/// registry round-trip through the save writer.
#[test]
fn save_writer_ticked_world() {
    let Ok(dir) = std::env::var("HOI4_DIR") else {
        eprintln!("set HOI4_DIR=<game dir>: skipping");
        return;
    };
    let mut world = World::load(&std::path::PathBuf::from(&dir)).expect("world");
    let cfg = cw_world::ExecConfig::default();
    let mut runner = cw_world::HistoryRunner::new(&mut world, &cfg).expect("runner");
    runner.run_setup();
    // tick one month — focuses selected, some completed, maybe an event
    runner.tick_to(GameDate { y: 1936, m: 2, d: 1 });
    let (fired, focuses_done) = (runner.sim.fired.clone(), runner.sim.focuses_completed);
    eprintln!("ticked Jan 1936: focuses completed x{focuses_done}, fired events: {fired:?}");

    let date = GameDate { y: 1936, m: 2, d: 1 };
    let meta = SaveMeta {
        player: "GER".into(),
        fired_events: fired.iter().cloned().collect(),
        ..Default::default()
    };
    let bytes = write_save(&world, date, GameDate { y: 1936, m: 1, d: 1 }, &meta);
    let doc = parse_save(bytes).expect("ticked-world save parses");
    for tag in ["GER", "SOV", "USA"] {
        let Some(st) = world.countries.get(tag).and_then(|c| c.state.clone()) else { continue };
        let rb = read_back_country(&doc, tag).unwrap_or_default();
        assert_eq!(rb.focus_current.as_deref(), st.focus.as_deref(), "{tag} current focus");
        assert_eq!(rb.focus_progress, Some(st.focus_progress), "{tag} progress");
        assert_eq!(rb.focus_completed, st.completed_focuses, "{tag} completed");
        // the stockpile round-trips through the instance registry
        assert_eq!(rb.equipment_stockpile, st.equipment_stockpile, "{tag} stockpile");
    }
    // the fired registry round-trips
    use cw_parser::model::Val;
    let fired_member = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("fired_event_names"))
        .expect("fired_event_names");
    let ids: Vec<String> = doc
        .members(fired_member.idx)
        .filter_map(|m| match &m.val {
            Val::Str(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), fired.len(), "fired registry size");
    for f in &fired {
        assert!(ids.contains(f), "fired event {f} present in the save");
    }
}

#[test]
fn save_writer_real_world() {
    let Ok(dir) = std::env::var("HOI4_DIR") else {
        eprintln!("set HOI4_DIR=<game dir> (…/hoi4.app/Contents/Game): skipping");
        return;
    };
    let mut world = World::load(&std::path::PathBuf::from(&dir)).expect("world loads");
    // execute the 1936 start state (bulk fast-forward)
    let cfg = cw_world::ExecConfig::default();
    world.execute_start_state(&cfg).expect("execute");

    let date = GameDate { y: 1936, m: 1, d: 1 };
    let meta = SaveMeta { player: "GER".into(), ..Default::default() };
    let bytes = write_save(&world, date, date, &meta);
    let doc = parse_save(bytes).expect("real-world save parses");
    for tag in ["GER", "SOV", "USA", "FRA", "ENG"] {
        let Some(c) = world.countries.get(tag) else { continue };
        let st = c.state.clone().unwrap();
        let rb = read_back_country(&doc, tag).unwrap_or_default();
        assert_eq!(rb.capital, st.capital, "{tag} capital");
        assert_eq!(rb.stability, st.stability, "{tag} stability");
        assert_eq!(rb.war_support, st.war_support, "{tag} war_support");
        assert_eq!(rb.political_power, Some(st.political_power), "{tag} pp");
        assert_eq!(rb.technologies, st.technologies, "{tag} technologies");
        assert_eq!(rb.variables, st.variables, "{tag} variables");
        assert_eq!(rb.country_flags, st.country_flags, "{tag} flags");
        assert_eq!(rb.ideas, st.ideas, "{tag} ideas");
    }
}
