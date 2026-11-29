//! S5 decisions-view differentials: the decision catalog
//! (common/decisions + categories) cross-checked against the
//! category definitions, with the allowed/visible/available blocks
//! kept as S7 raw (the biggest `allowed`-block consumer).

use std::path::PathBuf;

fn game_dir() -> Option<PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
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
fn decisions_load_and_cross_check() {
    let dir = require_game_dir!();
    let decisions =
        cw_world::typed::load_decisions(&dir.join("common/decisions")).expect("decisions load");
    let categories = cw_world::typed::load_decision_categories(
        &dir.join("common/decisions/categories"),
    )
    .expect("categories load");

    let total: usize = decisions.values().map(|v| v.len()).sum();
    eprintln!("decisions: {total} in {} categories ({} category definitions)",
        decisions.len(), categories.len());
    assert!(total > 1000, "expected a large decision set, got {total}");

    // every decision's category exists in the category catalog
    for (cat, list) in &decisions {
        assert!(
            categories.contains_key(cat),
            "decision category {cat} not defined in decisions/categories"
        );
        for d in list {
            assert!(!d.id.is_empty());
        }
    }

    // spot check: GER's debug decisions carry priority 999 and
    // tag-gated allowed blocks
    let debug = decisions.get("debug_decisions").expect("debug_decisions category");
    assert!(debug.iter().any(|d| d.priority == Some(999) && d.raw_blocks.contains_key("allowed")));

    // the biggest trigger-block consumer: count allowed/visible/
    // available blocks across the catalog (S7 evaluation surface)
    let mut blocks = 0usize;
    for list in decisions.values() {
        for d in list {
            blocks += d
                .raw_blocks
                .keys()
                .filter(|k| matches!(k.as_str(), "allowed" | "visible" | "available"))
                .count();
        }
    }
    eprintln!("decision trigger blocks (allowed/visible/available): {blocks}");
    assert!(blocks > 3000);

    // every category definition is referenced by at least one
    // decision OR is a formable/empty special (print unmatched)
    let mut unreferenced = Vec::new();
    for cat in categories.keys() {
        if !decisions.contains_key(cat) {
            unreferenced.push(cat.clone());
        }
    }
    eprintln!("categories with no decisions: {unreferenced:?}");
    assert!(unreferenced.len() < 40, "too many empty categories: {unreferenced:?}");
}

#[test]
fn decision_gates_evaluate_with_s7_world() {
    // The flagship tie-in: evaluate every decision's `allowed` block
    // with the S7 world trigger evaluator for ITS country (the
    // `tag = X` gate inside). The residue must stay tiny and
    // characterized — the same standard as the idea-gate sweep.
    let dir = require_game_dir!();
    let mut w = cw_world::World::load(&dir).unwrap();
    let cfg = cw_world::ExecConfig::default();
    w.execute_start_state(&cfg).unwrap();
    let scripted = cw_world::triggers::ScriptedTriggers::load(
        &dir.join("common/scripted_triggers"),
    )
    .unwrap();
    let decisions = cw_world::typed::load_decisions(&dir.join("common/decisions")).unwrap();

    let mut evaluated = 0usize;
    let mut passed = 0usize;
    let mut unknown: std::collections::BTreeMap<String, usize> = Default::default();
    let mut files_list: Vec<PathBuf> = std::fs::read_dir(&dir.join("common/decisions"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .filter(|p| !p.to_string_lossy().contains("categories"))
        .collect();
    files_list.sort();
    for path in &files_list {
        let doc = cw_world::text_doc(path).unwrap();
        // walk every allowed/visible/available container in the file
        fn walk(
            doc: &cw_parser::model::Doc,
            idx: u32,
            f: &mut impl FnMut(&cw_parser::model::Doc, &cw_parser::reader::Member),
        ) {
            for m in doc.members(idx) {
                if let Some(k) = m.key.as_deref() {
                    if matches!(k, "allowed" | "visible" | "available") {
                        if let cw_parser::Val::Container(_) = m.val {
                            f(doc, &m);
                        }
                    }
                }
                if let cw_parser::Val::Container(_) = m.val {
                    walk(doc, m.idx, f);
                }
            }
        }
        let mut cb = |doc: &cw_parser::model::Doc, m: &cw_parser::reader::Member| {
            // the gate's country: the tag = inside
            let mut tag = None;
            for t in doc.members(m.idx) {
                if t.key.as_deref().map(|k| k.eq_ignore_ascii_case("tag")).unwrap_or(false) {
                    if let cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) = &t.val {
                        tag = Some(s.clone());
                    }
                }
            }
            let Some(tag) = tag else { return };
            let c = cw_world::TriggerCtx {
                world: &w,
                cfg: &cfg,
                tag: tag.to_ascii_uppercase(),
                scripted: Some(&scripted),
                state_scope: None,
                country_adjacency: None,
                idea_db: None,
                from_tag: None,
            };
            let mut v = cw_world::TriggerVerdict::default();
            match c.eval_block(doc, m.idx, &mut v) {
                Some(true) => passed += 1,
                Some(false) => {}
                None => {
                    for (k, n) in v.unknown {
                        *unknown.entry(k).or_default() += n;
                    }
                }
            }
            evaluated += 1;
        };
        walk(&doc, 0, &mut cb);
    }
    let total_unknown: usize = unknown.values().sum();
    eprintln!(
        "decision gates: {evaluated} evaluated, {passed} passed, unknown {total_unknown}: {unknown:?}"
    );
    assert!(evaluated > 400, "expected the direct-tag decision-gate population, got {evaluated}");
    // residue: <= 5% unknown, printed for the ledger
    assert!(
        total_unknown * 20 < evaluated,
        "too many unknown decision-gate triggers: {unknown:?}"
    );
    let _ = &decisions;
}
