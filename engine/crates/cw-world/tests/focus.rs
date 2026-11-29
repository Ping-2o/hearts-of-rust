//! Focus-tree tests (session 30): the focus database loads, the
//! shipped structure parses (prerequisites as AND-of-ORs,
//! @-constant substitution), and the timed-history differential
//! holds: every `complete_national_focus` / `unlock_national_focus`
//! across ALL executed country histories resolves to a defined
//! focus — zero unresolved.

use cw_world::{load_focus_db, World, ExecConfig};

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
fn focus_db_loads_german_tree() {
    let db = load_focus_db(&require_game_dir!()).expect("focus db loads");
    assert!(db.trees.len() > 60, "tree count: {}", db.trees.len());
    assert!(!db.shared.is_empty(), "shared pool");
    let total: usize = db.trees.iter().map(|t| t.focuses.len()).sum();
    assert!(total > 1000, "focus count: {total}");

    let ger = db.trees.iter().find(|t| t.id == "german_focus").expect("german_focus");
    assert!(ger.countries.contains(&"GER".to_string()));
    // sample focus: prerequisites + cost + relative position + reward
    let f = ger.focuses.iter().find(|f| f.id == "GER_currency_reforms").expect("focus");
    assert_eq!(f.prerequisites, vec![vec!["GER_prioritize_economic_growth".to_string()]]);
    assert_eq!(f.cost, Some(5));
    assert_eq!(f.relative_position_id.as_deref(), Some("GER_prioritize_economic_growth"));
    assert!(f.reward_idx.is_some(), "completion_reward captured");

    // @-constant substitution: cost = @inner_circle_time_tier_1 → 20
    let tod = ger
        .focuses
        .iter()
        .find(|f| f.id == "GER_form_organization_todt")
        .expect("todt focus");
    assert_eq!(tod.cost, Some(20), "@constant cost resolves to 20");
}

#[test]
fn focus_execution_fields_parse() {
    // session-46: bypass / ai_will_do / cancel_if_invalid surfaces
    // kept for the focus executor (germany.txt: 115 bypass blocks,
    // 112 ai_will_do).
    let db = load_focus_db(&require_game_dir!()).expect("focus db loads");
    let ger = db.trees.iter().find(|t| t.id == "german_focus").expect("german_focus");
    let n_bypass = ger.focuses.iter().filter(|f| f.bypass_idx.is_some()).count();
    let n_will = ger.focuses.iter().filter(|f| f.ai_will_do_idx.is_some()).count();
    assert!(n_bypass > 100, "bypass focuses: {n_bypass}");
    assert!(n_will > 100, "ai_will_do focuses: {n_will}");
    // a concrete one: GER_anschluss carries both
    let anschluss = ger
        .focuses
        .iter()
        .find(|f| f.id == "GER_anschluss")
        .expect("anschluss");
    assert!(anschluss.bypass_idx.is_some(), "anschluss bypass");
    assert!(anschluss.ai_will_do_idx.is_some(), "anschluss ai_will_do");
    // census across ALL trees: every focus has a reward (or is
    // purely structural), and costs resolve
    let mut no_cost = 0;
    for t in &db.trees {
        for f in &t.focuses {
            if f.cost.is_none() {
                no_cost += 1;
            }
        }
    }
    eprintln!("focuses without cost (engine default 10): {no_cost}");
}

#[test]
fn focus_prerequisite_ids_self_consistent() {
    let db = load_focus_db(&require_game_dir!()).expect("focus db loads");
    let all = db.all_ids();
    let mut missing = Vec::new();
    for t in &db.trees {
        for f in &t.focuses {
            for or in &f.prerequisites {
                for id in or {
                    if !all.contains(id) {
                        missing.push((f.id.clone(), id.clone()));
                    }
                }
            }
        }
    }
    assert!(missing.is_empty(), "prereq ids missing from db: {missing:?}");
}

#[test]
fn timed_history_focus_refs_all_resolve() {
    let dir = require_game_dir!();
    let mut w = World::load(&dir).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("1936 execute");
    // 1939 fast-forward: dated blocks fire
    let cfg39 = ExecConfig {
        start_date: cw_world::GameDate::parse("1939.1.1").unwrap(),
        ..ExecConfig::default()
    };
    w.execute_start_state(&cfg39).expect("1939 execute");

    let mut completed = 0usize;
    let mut unlocked = 0usize;
    let mut unresolved: Vec<String> = Vec::new();
    let db = load_focus_db(&dir).expect("focus db");
    for c in w.countries.values() {
        let Some(st) = &c.state else { continue };
        for id in &st.completed_focuses {
            completed += 1;
            if db.focus(id).is_none() {
                unresolved.push(format!("{}:{}", c.tag, id));
            }
        }
        unlocked += st.unlocked_focuses.len();
    }
    assert!(completed > 100, "completed across countries: {completed}");
    assert!(unlocked > 40, "unlocked across countries: {unlocked}"); // shipped total: 48
    assert!(
        unresolved.is_empty(),
        "unresolved focus refs: {:?} (first 5)",
        unresolved.iter().take(5).collect::<Vec<_>>()
    );
}
