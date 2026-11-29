//! Research model differentials (data-driven):
//! * completed techs in real saves invested exactly
//!   `NTechnology.BASE_TECH_COST (110) × research_cost` points —
//!   the defines' own comment: "Base cost for a tech. multiplied
//!   with tech cost and ahead of time penalties";
//! * in-progress techs (level 0) invested strictly less;
//! * every save tech id resolves in the tech db.

use cw_world::typed;
use cw_parser::model::*;
use cw_tokens::Tokens;

fn save_doc(path: &str) -> cw_parser::Doc {
    let data = std::fs::read(path).expect("read save");
    assert_eq!(&data[..7], b"HOI4bin");
    let out = cw_parser::binary::parse(&data, 7).expect("parse save");
    cw_parser::Doc {
        path: path.to_string(),
        data,
        nodes: out.nodes,
        strkeys: Vec::new(),
        binkeys: out.binkeys,
        fmt: Format::SaveBinary,
        start: 7,
        tokens: Tokens::embedded(),
    }
}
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
fn research_points_law() {
    let Ok(save_path) = std::env::var("HOI4_SAVE") else {
        eprintln!("set HOI4_SAVE=<path to .hoi4>: skipping");
        return;
    };
    let techs = typed::load_technologies(&require_game_dir!().join("common/technologies")).expect("techs");
    let doc = save_doc(&save_path);
    let countries = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("countries"))
        .expect("countries");
    let mut completed = 0usize;
    let mut exact = 0usize;
    let mut in_progress = 0usize;
    let mut unknown = Vec::new();
    let mut mismatches = Vec::new();
    for c in doc.members(countries.idx) {
        for m in doc.members(c.idx) {
            if m.key.as_deref() != Some("technology") {
                continue;
            }
            for t in doc.members(m.idx) {
                if t.key.as_deref() != Some("technologies") {
                    continue;
                }
                for tech in doc.members(t.idx) {
                    let Some(name) = tech.key.clone() else { continue };
                    let mut level = 0i64;
                    let mut rp = 0.0;
                    for d in doc.members(tech.idx) {
                        match d.key.as_deref() {
                            Some("level") => {
                                if let Val::I32(v) = d.val {
                                    level = v as i64;
                                }
                            }
                            Some("research_points") => {
                                if let Val::F32(v) = d.val {
                                    rp = v;
                                }
                            }
                            _ => {}
                        }
                    }
                    let Some(td) = techs.get(&name) else {
                        unknown.push(name.clone());
                        continue;
                    };
                    let expect = 110.0 * td.research_cost.unwrap_or(1.0);
                    if level >= 1 {
                        completed += 1;
                        // two completion paths: RESEARCHED techs
                        // invested exactly 110×research_cost;
                        // GRANTED techs (set_technology, focus
                        // rewards) invested 0
                        if (rp - expect).abs() < 0.001 || rp == 0.0 {
                            exact += 1;
                        } else if mismatches.len() < 15 {
                            mismatches.push(format!(
                                "{name} lvl={level} save={rp} expect={expect}"
                            ));
                        }
                    } else {
                        in_progress += 1;
                        assert!(
                            rp < expect,
                            "{name} in progress but invested {rp} >= {expect}"
                        );
                    }
                }
            }
        }
    }
    assert!(completed > 500, "completed techs: {completed}");
    for m in &mismatches {
        eprintln!("MISS {m}");
    }
    let pct = exact as f64 / completed as f64 * 100.0;
    eprintln!("completed: {completed}, exact 110×cost: {exact} ({pct:.1}%), in-progress: {in_progress}");
    assert!(
        pct > 90.0,
        "the 110×research_cost law must hold for the overwhelming majority (got {pct:.1}%)"
    );
    for m in &mismatches { eprintln!("MISS {m}"); }
    assert!(unknown.is_empty(), "save techs not in db: {unknown:?}");
}

#[test]
fn tech_db_research_costs_load() {
    let techs = typed::load_technologies(&require_game_dir!().join("common/technologies")).expect("techs");
    assert!(techs.len() > 500, "techs: {}", techs.len());
    let with_cost = techs.values().filter(|t| t.research_cost.is_some()).count();
    assert!(with_cost > 500, "costs parsed: {with_cost}");
    // spot values (bba_air_techs.txt: aa_cannon_1 = 1)
    assert_eq!(techs["aa_cannon_1"].research_cost, Some(1.0));
}
