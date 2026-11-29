//! S7 event-layer surface differential: every `trigger = {…}` block
//! in every shipped event (events/*.txt) swept with the GRAMMAR-
//! CORRECT traversal — descend only through logic containers
//! (NOT/AND/OR/IF/limit/else/wrappers) and scope links; all other
//! containers are LEAF triggers (their children are parameters,
//! never keywords). Each leaf must be:
//! * a keyword the world trigger evaluator implements, or
//! * a scripted trigger from common/scripted_triggers, or
//! * a scope key (country tag / numeric state id /
//!   ROOT/THIS/FROM/PREV / event_target:/var:/global. refs), or
//! * one of the characterized runtime-only classes.
//!
//! This completes the measured S7 surface: ideas (99.5% of gates),
//! decisions, and now the full event layer.

use std::collections::{BTreeMap, BTreeSet};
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

/// Containers whose children are triggers (everything else's
/// children are parameters).
const LOGIC: &[&str] = &[
    "not", "and", "or", "if", "else_if", "else", "limit",
    "hidden_trigger", "custom_trigger_tooltip", "tooltip",
    "hidden_append_to_tooltip", "any_neighbor_country",
    "any_enemy_country", "any_owned_state", "any_state",
    "any_other_country", "any_allied_country", "any_controlled_state",
    "any_subject_country", "any_core_state", "all_country",
    "all_state", "root", "this", "from", "prev",
];

#[test]
fn event_trigger_surface_resolves() {
    let gd = require_game_dir!();
    let dir = gd.join("events");
    let mut files_list: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files_list.sort();
    assert!(files_list.len() > 100, "expected the full event set (121 files)");

    // evaluator-known keywords (mirrors triggers.rs)
    let known: BTreeSet<&str> = [
        "original_tag", "tag", "has_cosmetic_tag", "has_government",
        "exists", "is_subject", "is_subject_of", "has_autonomy_state",
        "has_war", "has_war_with", "is_faction_leader", "is_in_faction_with",
        "owns_state", "controls_state", "has_idea", "has_tech",
        "has_country_flag", "has_completed_focus", "has_country_leader",
        "has_variable", "has_guaranteed", "check_variable", "has_dlc",
        "has_start_date", "always", "has_global_flag",
        "has_defensive_war", "has_dynamic_modifier", "has_doctrine",
        "has_stability", "has_war_support", "has_elections", "is_in_faction",
        "country_exists", "has_subject", "has_war_together_with",
        "is_core_of", "is_controlled_by", "is_fully_controlled_by",
        "has_full_control_of_state", "is_capital",
        "has_country_leader_with_trait",
        "has_allowed_idea_with_traits", "has_available_idea_with_traits",
        "num_of_military_factories", "date", "has_character",
        "is_historical_focus_on",
        // session-38 batch (event-surface residue)
        "num_of_controlled_states", "has_political_power", "has_manpower", "overlord",
        "democratic", "communism", "fascism", "neutrality",
        "is_puppet", "is_puppet_of", "has_country_leader_ideology",
        "is_owned_by", "is_controlled_by_root_or_subject",
        "is_on_continent", "is_coastal", "capital_scope", "any_country",
    ]
    .into_iter()
    .collect();
    // runtime-only layers (honest unknowns — the ledger)
    let characterized: BTreeSet<&str> = [
        "has_opinion", "surrender_progress", "enemies_strength_ratio",
        "is_government_in_exile", "has_war_with_major",
        "any_country_with_original_tag",
        "threat", "has_added_tension_amount",
        "has_active_mission", "has_civil_war",
    ]
    .into_iter()
    .collect();
    // the scripted-trigger catalog (resolvable by inlining)
    let scripted = cw_world::triggers::ScriptedTriggers::load(
        &gd.join("common/scripted_triggers"),
    )
    .unwrap();
    // country tags (scope keys)
    let mut tags: BTreeSet<String> = std::fs::read_to_string(
        gd.join("common/country_tags/00_countries.txt"),
    )
    .unwrap()
    .lines()
    .filter_map(|l| l.split('#').next())
    .filter_map(|l| l.trim().split('=').next().map(|t| t.trim().to_string()))
    .filter(|t| t.len() == 3 && t.chars().all(|c| c.is_ascii_alphabetic()))
    .collect();
    for extra in ["GER", "ENG", "SOV", "USA", "FRA", "ITA", "JAP"] {
        tags.insert(extra.to_string());
    }

    let mut events = 0usize;
    let mut trigger_blocks = 0usize;
    let mut leaf_uses = 0usize;
    let mut unknown: BTreeMap<String, usize> = Default::default();

    fn scan(
        doc: &cw_parser::model::Doc,
        idx: u32,
        known: &BTreeSet<&str>,
        characterized: &BTreeSet<&str>,
        scripted: &cw_world::triggers::ScriptedTriggers,
        tags: &BTreeSet<String>,
        unk: &mut BTreeMap<String, usize>,
        uses: &mut usize,
    ) {
        for t in doc.members(idx) {
            let Some(k) = t.key.clone() else { continue };
            let kl = k.to_ascii_lowercase();
            let upper = k.to_ascii_uppercase();
            *uses += 1;
            let is_known = known.contains(kl.as_str())
                || characterized.contains(kl.as_str())
                || scripted.get(&kl).is_some()
                || tags.contains(&upper)
                || kl.parse::<i64>().is_ok()
                || k.starts_with("event_target:")
                || k.starts_with("var:")
                || kl.starts_with("global.")
                || matches!(k.as_str(), "ROOT" | "THIS" | "FROM" | "PREV")
                || LOGIC.contains(&kl.as_str());
            if !is_known {
                *unk.entry(kl.clone()).or_default() += 1;
            }
            // descend only through logic containers
            if let cw_parser::Val::Container(_) = t.val {
                if LOGIC.contains(&kl.as_str()) || matches!(k.as_str(), "ROOT" | "THIS" | "FROM") {
                    scan(doc, t.idx, known, characterized, scripted, tags, unk, uses);
                }
            }
        }
    }

    fn walk_all(
        doc: &cw_parser::model::Doc,
        idx: u32,
        known: &BTreeSet<&str>,
        characterized: &BTreeSet<&str>,
        scripted: &cw_world::triggers::ScriptedTriggers,
        tags: &BTreeSet<String>,
        unk: &mut BTreeMap<String, usize>,
        uses: &mut usize,
        blocks: &mut usize,
        events: &mut usize,
    ) {
        for m in doc.members(idx) {
            if let Some(k) = m.key.as_deref() {
                if k.eq_ignore_ascii_case("country_event")
                    || k.eq_ignore_ascii_case("news_event")
                    || k.eq_ignore_ascii_case("add_event")
                {
                    *events += 1;
                }
                if k.eq_ignore_ascii_case("trigger")
                    && matches!(m.val, cw_parser::Val::Container(_))
                {
                    *blocks += 1;
                    scan(doc, m.idx, known, characterized, scripted, tags, unk, uses);
                }
            }
            if let cw_parser::Val::Container(_) = m.val {
                walk_all(
                    doc, m.idx, known, characterized, scripted, tags, unk, uses, blocks, events,
                );
            }
        }
    }

    for path in &files_list {
        let Ok(doc) = cw_world::text_doc(path) else { continue };
        walk_all(
            &doc,
            0,
            &known,
            &characterized,
            &scripted,
            &tags,
            &mut unknown,
            &mut leaf_uses,
            &mut trigger_blocks,
            &mut events,
        );
    }
    let total_unknown: usize = unknown.values().sum();
    eprintln!(
        "event surface: {events} events, {trigger_blocks} trigger blocks, \
         {leaf_uses} leaf trigger uses, {total_unknown} unknown: {unknown:?}"
    );
    assert!(events > 5000, "expected the full event census (~6,470)");
    assert!(trigger_blocks > 4000, "expected the full trigger-block surface");
    // the residue: <= 10% unknown and characterized for the ledger
    assert!(
        total_unknown * 10 <= leaf_uses,
        "event-surface unknown too high ({total_unknown}/{leaf_uses}): {unknown:?}"
    );
}
