//! S7 world trigger evaluator differentials (triggers.rs) — the
//! session-34 census top-surface evaluated against the real 1936
//! world.
//!
//! Oracles from the shipped data itself:
//! * ITA at 1936 is at war with ETH (its setup file declares
//!   `declare_war_on = { target = ETH }` — the Second
//!   Italo-Ethiopian war).
//! * GER creates the Axis at setup (`create_faction_from_template =
//!   faction_template_axis`) — is_faction_leader.
//! * BEL set_autonomy over COG (`autonomy_colony`) — is_subject /
//!   is_subject_of / has_autonomy_state.
//! * DEN set_autonomy over ICE (`autonomy_dominion`).
//! * owns_state: GER owns state 64 (Berlin) — from history/states.
//! * has_government = fascism for GER (set_politics).

use cw_world::{ExecConfig, TriggerCtx, TriggerVerdict, World};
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

fn world(dir: &std::path::Path) -> World {
    let mut w = World::load(dir).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("start state executes");
    w
}

fn ctx<'a>(
    w: &'a World,
    tag: &str,
    cfg: &'a ExecConfig,
    scripted: &'a cw_world::triggers::ScriptedTriggers,
    idea_db: Option<&'a cw_world::typed::IdeaDb>,
) -> TriggerCtx<'a> {
    TriggerCtx {
        world: w,
        cfg,
        tag: tag.to_string(),
        scripted: Some(scripted),
        state_scope: None,
        country_adjacency: None,
        idea_db,
        from_tag: None,
    }
}

fn eval(
    w: &World,
    tag: &str,
    cfg: &ExecConfig,
    scripted: &cw_world::triggers::ScriptedTriggers,
    doc: &cw_parser::model::Doc,
    idx: u32,
) -> Option<bool> {
    let c = ctx(w, tag, cfg, scripted, None);
    let mut v = TriggerVerdict::default();
    c.eval_block(doc, idx, &mut v)
}

fn parse_doc(text: &str) -> cw_parser::model::Doc {
    let data = text.as_bytes().to_vec();
    let parsed = cw_parser::text::parse(&data, 0).unwrap();
    cw_parser::model::Doc {
        path: "inline".into(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: cw_parser::Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    }
}

/// Build a doc for one `X = {…}`-style snippet with a root container
/// at index 0.
fn snippet(text: &str) -> (cw_parser::model::Doc, u32) {
    let doc = parse_doc(&format!("root = {{ {text} }}"));
    let idx = doc.members(0).next().map(|m| m.idx).expect("snippet container");
    (doc, idx)
}

#[test]
fn s7_world_trigger_oracles() {
    let dir = require_game_dir!();
    let w = world(&dir);
    let cfg = ExecConfig::default();
    let scripted = cw_world::triggers::ScriptedTriggers::load(
        &dir.join("common/scripted_triggers"),
    )
    .expect("scripted triggers load");

    // identity + politics
    let (d, i) = snippet("original_tag = GER");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
    let (d, i) = snippet("original_tag = FRA");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(false));
    let (d, i) = snippet("has_government = fascism");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
    let (d, i) = snippet("has_government = democratic");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(false));

    // wars: ITA setup declares on ETH
    let (d, i) = snippet("has_war_with = ETH");
    assert_eq!(eval(&w, "ITA", &cfg, &scripted, &d, i), Some(true), "ITA at war with ETH at start");
    // mirrored: ETH's side sees the war too (has_war_with = ITA
    // under ETH's context)
    let (d, i) = snippet("has_war_with = ITA");
    assert_eq!(eval(&w, "ETH", &cfg, &scripted, &d, i), Some(true), "war mirrored to the defender");
    let (d, i) = snippet("has_war_with = GER");
    assert_eq!(eval(&w, "ITA", &cfg, &scripted, &d, i), Some(false));
    let (d, i) = snippet("has_war = yes");
    assert_eq!(eval(&w, "ITA", &cfg, &scripted, &d, i), Some(true));
    let (d, i) = snippet("has_war = no");
    assert_eq!(eval(&w, "SWE", &cfg, &scripted, &d, i), Some(true), "Sweden neutral");

    // factions: GER leads the Axis at setup
    let (d, i) = snippet("is_faction_leader = yes");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));

    // subjects: BEL set_autonomy over COG (autonomy_colony) — the
    // shipped block is Gotterdammerung-gated, so the relation
    // exists only in the DLC-enabled evaluation
    let mut cfg_dlc = cfg.clone();
    cfg_dlc.dlcs.insert("Gotterdammerung".to_string());
    cfg_dlc.dlcs.insert("Together for Victory".to_string());
    let mut w_dlc = World::load(&dir).expect("world loads");
    w_dlc.execute_start_state(&cfg_dlc).expect("execute");
    let c = ctx(&w_dlc, "COG", &cfg_dlc, &scripted, None);
    let (d, i) = snippet("is_subject = yes");
    let mut v = TriggerVerdict::default();
    assert_eq!(c.eval_block(&d, i, &mut v), Some(true), "COG is Belgium's subject (DLC)");
    let (d, i) = snippet("is_subject_of = BEL");
    assert_eq!(c.eval_block(&d, i, &mut v), Some(true));
    let (d, i) = snippet("has_autonomy_state = autonomy_colony");
    assert_eq!(c.eval_block(&d, i, &mut v), Some(true));
    // and DEN over ICE (autonomy_dominion, TfV/MtG-gated)
    let c = ctx(&w_dlc, "ICE", &cfg_dlc, &scripted, None);
    let (d, i) = snippet("has_autonomy_state = autonomy_dominion");
    let mut v = TriggerVerdict::default();
    assert_eq!(c.eval_block(&d, i, &mut v), Some(true));
    // base game (no DLC): COG is NOT a subject — the gate holds
    let c = ctx(&w, "COG", &cfg, &scripted, None);
    let (d, i) = snippet("is_subject = yes");
    let mut v = TriggerVerdict::default();
    assert_eq!(c.eval_block(&d, i, &mut v), Some(false), "COG not a subject without DLC");
    let (d, i) = snippet("is_subject = no");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));

    // states: GER owns Berlin (64)
    let (d, i) = snippet("owns_state = 64");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
    assert_eq!(eval(&w, "POL", &cfg, &scripted, &d, i), Some(false));
    let (d, i) = snippet("controls_state = 64");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));

    // country state: techs/ideas/flags
    let (d, i) = snippet("has_tech = GER_basic_infantry");
    let ger_techs = w
        .countries
        .get("GER")
        .and_then(|c| c.state.as_ref())
        .map(|s| s.technologies.len())
        .unwrap_or(0);
    if ger_techs > 0 {
        // spot-check with a tech GER actually has (from its
        // set_technology block)
        let any_tech = w
            .countries
            .get("GER")
            .and_then(|c| c.state.as_ref())
            .and_then(|s| s.technologies.keys().next().cloned());
        if let Some(t) = any_tech {
            let (d, i) = snippet(&format!("has_tech = {t}"));
            assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
        }
    }

    // logic combinators
    let (d, i) = snippet("NOT = { original_tag = FRA }");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
    let (d, i) = snippet("OR = { original_tag = FRA original_tag = GER }");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
    let (d, i) = snippet("AND = { original_tag = GER has_government = fascism }");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(true));
    let (d, i) = snippet("AND = { original_tag = GER has_government = democratic }");
    assert_eq!(eval(&w, "GER", &cfg, &scripted, &d, i), Some(false));

    // unknown triggers ledger honestly
    let (d, i) = snippet("is_fully_controlled_by = POL");
    let mut v = TriggerVerdict::default();
    let c = ctx(&w, "GER", &cfg, &scripted, None);
    assert_eq!(c.eval_block(&d, i, &mut v), None);
    assert_eq!(v.unknown.get("is_fully_controlled_by"), Some(&1));
}

#[test]
fn s7_shipped_idea_allowed_sweep() {
    // THE differential: evaluate every shipped idea's `allowed` and
    // `available` blocks against its country (original_tag = X gates
    // them to the defining country). Unknown triggers are ledgered —
    // the top-census surface must cover the shipped idea-gate layer.
    let gd = require_game_dir!();
    let w = world(&gd);
    let cfg = ExecConfig::default();
    let scripted = cw_world::triggers::ScriptedTriggers::load(
        &gd.join("common/scripted_triggers"),
    )
    .unwrap();
    let ideas = cw_world::typed::load_ideas(&gd.join("common/ideas")).unwrap();
    let dir = gd.join("common/ideas");
    let mut files_list: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files_list.sort();
    let mut blocks = 0usize;
    let mut passed = 0usize;
    let mut unknown: std::collections::BTreeMap<String, usize> = Default::default();
    for path in &files_list {
        let doc = cw_world::text_doc(path).unwrap();
        for outer in doc.members(0) {
            if outer.key.as_deref() != Some("ideas") {
                continue;
            }
            if let cw_parser::Val::Container(_) = outer.val {
                for slot in doc.members(outer.idx) {
                    if let cw_parser::Val::Container(_) = slot.val {
                        for idea in doc.members(slot.idx) {
                            if let cw_parser::Val::Container(_) = idea.val {
                                for f in doc.members(idea.idx) {
                                    let is_gate = f.key.as_deref().map(|k| {
                                        matches!(k, "allowed" | "available")
                                    });
                                    if !is_gate.unwrap_or(false) {
                                        continue;
                                    }
                                    if !matches!(f.val, cw_parser::Val::Container(_)) {
                                        continue;
                                    }
                                    // country: the original_tag inside the block
                                    let mut tag = None;
                                    for t in doc.members(f.idx) {
                                        if t.key.as_deref() == Some("original_tag") {
                                            if let cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) =
                                                &t.val
                                            {
                                                tag = Some(s.clone());
                                            }
                                        }
                                    }
                                    let tag = tag.unwrap_or_else(|| "GER".to_string());
                                    let c = ctx(&w, &tag, &cfg, &scripted, Some(&ideas));
                                    let mut v = TriggerVerdict::default();
                                    match c.eval_block(&doc, f.idx, &mut v) {
                                        Some(true) => passed += 1,
                                        Some(false) => {}
                                        None => {
                                            for (k, n) in v.unknown {
                                                *unknown.entry(k).or_default() += n;
                                            }
                                        }
                                    }
                                    blocks += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("idea allowed/available blocks: {blocks} evaluated, {passed} passed, unknown: {unknown:?}");
    // The shipped idea-gate surface must be fully modeled by the
    // top-census trigger set (anything else is a real gap — printed)
    assert!(blocks > 500, "expected a large sweep, got {blocks}");
    assert!(
        unknown.values().sum::<usize>() * 20 < blocks,
        "too many unknown trigger uses in idea gates: {unknown:?}"
    );
}
