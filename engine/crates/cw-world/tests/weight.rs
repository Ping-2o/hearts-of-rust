//! Weight-block grammar tests (focus ai_will_do, event MTTH,
//! option ai_chance — the shared factor/add + modifier surface).

use cw_world::weight::WeightBlock;
use cw_world::{load_event_db, load_focus_db, World};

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

#[test]
fn weight_block_grammar() {
    // ai_will_do with a gated modifier (the germany.txt shape)
    let d = doc(
        b"ai_will_do = { factor = 10 modifier = { factor = 0 CZE = { has_opinion = { target = GER value < 0 } } } modifier = { factor = 5 add = 2 } }",
    );
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(w.base, 10.0);
    assert_eq!(w.modifiers.len(), 2);
    assert_eq!(w.modifiers[0].factor, Some(0.0));
    assert_eq!(w.modifiers[0].add, None);
    assert_eq!(w.modifiers[0].triggers.len(), 1);
    assert_eq!(w.modifiers[0].triggers[0].0, "CZE");
    assert_eq!(w.modifiers[1].factor, Some(5.0));
    assert_eq!(w.modifiers[1].add, Some(2.0));
    assert!(w.modifiers[1].triggers.is_empty());

    // MTTH: days + months
    let d = doc(b"mtth = { days = 180 }");
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(w.base, 180.0);
    assert!(w.mtth);
    let d = doc(b"mtth = { months = 6 }");
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(w.base, 180.0, "months × 30");

    // ai_chance: base
    let d = doc(b"ai_chance = { base = 75 modifier = { factor = 4 has_opinion = { target = SOV value < -10 } } }");
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(w.base, 75.0);
    assert_eq!(w.modifiers.len(), 1);
    assert_eq!(w.modifiers[0].factor, Some(4.0));
    // leaf triggers are members too (has_opinion)
    assert_eq!(w.modifiers[0].triggers[0].0, "has_opinion");

    // empty block → base 1
    let d = doc(b"x = { }");
    let m = d.members(0).next().unwrap();
    let w = WeightBlock::parse(&d, m.idx);
    assert_eq!(w.base, 1.0);
}

#[test]
fn weight_surface_census_real_data() {
    let Ok(dir) = std::env::var("HOI4_DIR") else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    if !dir.is_dir() {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    }
    // focuses: every ai_will_do parses; count the modifier surface
    let fdb = load_focus_db(&dir).expect("focus db");
    let mut focus_wills = 0usize;
    for t in &fdb.trees {
        for f in &t.focuses {
            if f.ai_will_do_idx.is_some() {
                focus_wills += 1;
            }
        }
    }
    assert!(focus_wills > 1000, "ai_will_do blocks: {focus_wills}");

    // events: MTTH surface parses across the whole db
    let mut mtth = 0usize;
    let mut wills = 0usize;
    let db = load_event_db(&dir).expect("event db");
    for e in db.events.values() {
        if e.mtth_idx.is_some() {
            mtth += 1;
        }
        if !e.options.is_empty() {
            wills += e.options.len();
        }
    }
    assert!(mtth > 300, "mtth blocks: {mtth}"); // measured: 369 (most events are triggered-only)
    assert!(wills > 10_000, "options: {wills}");
}

#[test]
fn world_focus_will_blocks_resolve() {
    let Ok(dir) = std::env::var("HOI4_DIR") else {
        eprintln!("set HOI4_DIR=<game dir>: skipping");
        return;
    };
    let mut w = World::load(&std::path::PathBuf::from(&dir)).unwrap();
    // the focus db the runner injects carries the will blocks
    let _ = &mut w;
    let ger = w
        .focus_db
        .trees
        .iter()
        .find(|t| t.id == "german_focus")
        .unwrap();
    let with_will = ger.focuses.iter().filter(|f| f.ai_will_do_idx.is_some()).count();
    assert!(with_will > 100, "german tree ai_will_do: {with_will}");
}
