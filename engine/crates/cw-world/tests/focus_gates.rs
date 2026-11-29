//! S9×S7 tie-in — THE AI FOCUS-GATE SURFACE: every `available` /
//! `visible` / `allow_blocks` trigger block in every shipped focus
//! tree (common/national_focus/*.txt) evaluated with the world
//! trigger evaluator for the tree's country — the gate layer
//! behind CStrategicAI::UpdateFocusWeights (the per-focus loop
//! decompiled session 41: visible + available + ai_will_do per
//! focus, daily).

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
fn focus_gate_surface_evaluates() {
    let dir = require_game_dir!();
    let mut w = cw_world::World::load(&dir).unwrap();
    let cfg = cw_world::ExecConfig::default();
    w.execute_start_state(&cfg).unwrap();
    let scripted = cw_world::triggers::ScriptedTriggers::load(
        &dir.join("common/scripted_triggers"),
    )
    .unwrap();

    let mut files_list: Vec<PathBuf> = std::fs::read_dir(&dir.join("common/national_focus"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files_list.sort();
    assert!(files_list.len() > 60, "expected the full focus-tree set");

    let mut trees = 0usize;
    let mut gates = 0usize;
    let mut passed = 0usize;
    let mut unknown: std::collections::BTreeMap<String, usize> = Default::default();

    for path in &files_list {
        let Ok(doc) = cw_world::text_doc(path) else { continue };
        // walk to focus_tree blocks
        fn eval_gate(
            doc: &cw_parser::model::Doc,
            idx: u32,
            tags: &Vec<String>,
            w: &cw_world::World,
            cfg: &cw_world::ExecConfig,
            scripted: &cw_world::triggers::ScriptedTriggers,
            passed: &mut usize,
            unknown: &mut std::collections::BTreeMap<String, usize>,
        ) {
            let Some(tag) = tags.first() else { return };
            let c = cw_world::TriggerCtx {
                world: w,
                cfg,
                tag: tag.clone(),
                scripted: Some(scripted),
                state_scope: None,
                country_adjacency: None,
                idea_db: None,
                from_tag: None,
            };
            let mut v = cw_world::TriggerVerdict::default();
            match c.eval_block(doc, idx, &mut v) {
                Some(true) => *passed += 1,
                Some(false) => {}
                None => {
                    for (k, n) in v.unknown {
                        *unknown.entry(k).or_default() += n;
                    }
                }
            }
        }

        fn walk_focus(
            doc: &cw_parser::model::Doc,
            idx: u32,
            tags: &Vec<String>,
            w: &cw_world::World,
            cfg: &cw_world::ExecConfig,
            scripted: &cw_world::triggers::ScriptedTriggers,
            gates: &mut usize,
            passed: &mut usize,
            unknown: &mut std::collections::BTreeMap<String, usize>,
        ) {
            for m in doc.members(idx) {
                let Some(k) = m.key.as_deref() else { continue };
                let kl = k.to_ascii_lowercase();
                if matches!(kl.as_str(), "available" | "visible" | "allow_blocks")
                    && matches!(m.val, cw_parser::Val::Container(_))
                {
                    *gates += 1;
                    eval_gate(doc, m.idx, tags, w, cfg, scripted, passed, unknown);
                }
                if let cw_parser::Val::Container(_) = m.val {
                    walk_focus(doc, m.idx, tags, w, cfg, scripted, gates, passed, unknown);
                }
            }
        }

        for top in doc.members(0) {
            if top.key.as_deref() != Some("focus_tree") {
                continue;
            }
            let cw_parser::Val::Container(_) = top.val else { continue };
            trees += 1;
            // the tree's countries: `country = { factor = 0
            // modifier = { add = 10 tag = GER } }` — the tag
            // members (recursively) identify the tree's countries
            let mut tags: Vec<String> = Vec::new();
            fn collect_tags(
                doc: &cw_parser::model::Doc,
                idx: u32,
                tags: &mut Vec<String>,
            ) {
                for m in doc.members(idx) {
                    if m.key.as_deref().map(|k| k.eq_ignore_ascii_case("tag")).unwrap_or(false) {
                        if let cw_parser::Val::Bare(t) | cw_parser::Val::Str(t) = &m.val {
                            if t.len() == 3
                                && t.chars().all(|x| x.is_ascii_alphabetic())
                                && t.chars().all(|x| x.is_ascii_uppercase())
                            {
                                tags.push(t.clone());
                            }
                        }
                    }
                    if let cw_parser::Val::Container(_) = m.val {
                        collect_tags(doc, m.idx, tags);
                    }
                }
            }
            for f in doc.members(top.idx) {
                if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("country")).unwrap_or(false) {
                    if let cw_parser::Val::Container(_) = f.val {
                        collect_tags(&doc, f.idx, &mut tags);
                    }
                }
            }
            walk_focus(
                &doc,
                top.idx,
                &tags,
                &w,
                &cfg,
                &scripted,
                &mut gates,
                &mut passed,
                &mut unknown,
            );
        }
    }
    let total_unknown: usize = unknown.values().sum();
    eprintln!(
        "focus gates: {trees} trees, {gates} gate blocks evaluated, {passed} passed, \
         {total_unknown} unknown: {unknown:?}"
    );
    assert!(gates > 1000, "expected a large focus-gate surface, got {gates}");
    // The residue is characterized: the DOMINANT classes are
    // live-game runtime values the static 1936 start state cannot
    // answer by design — has_capitulated (719), divisions_in_state
    // params ("state" 170), has_civil_war (116), the BBA
    // power-balance system (96+45+3), surrender_progress (50),
    // world tension (44), resistance (36), army manpower (55) —
    // plus dynamic tags and event-target chains. The static
    // evaluator resolves the identity/ownership/relation/popularity/
    // building/family surface; the rest is the live-sim layer.
    assert!(
        total_unknown * 4 < gates,
        "focus-gate unknown too high ({total_unknown}/{gates}): {unknown:?}"
    );
}
