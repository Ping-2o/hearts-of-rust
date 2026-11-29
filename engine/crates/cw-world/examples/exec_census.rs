//! Executed-start-state census — evidence tool: run the S7-lite
//! evaluator over all country histories (base-game DLC config) and
//! print GER's concrete state, the aggregate surface, and the
//! honesty ledger (skipped effects / skipped conditionals).

use cw_world::{ExecConfig, World};

fn main() {
    let game_dir = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("HOI4_DIR").ok())
        .expect("pass <game-dir> or set HOI4_DIR");
    let mut w = World::load(std::path::Path::new(&game_dir)).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");

    // GER concrete state
    let ger = &w.countries["GER"];
    let st = ger.state.as_ref().expect("GER state");
    println!("== GER 1936 (base game, no DLC) ==");
    println!("politics: {:?}", st.politics);
    println!("popularities: {:?}", st.popularities);
    println!("research_slots: {:?}", st.research_slots);
    println!("convoys: {:?}, stability: {:?}, war_support: {:?}", st.convoys, st.stability, st.war_support);
    println!("ideas ({}): {:?}", st.ideas.len(), st.ideas);
    println!("doctrines ({}): {:?}", st.doctrines.len(), st.doctrines);
    println!("technologies: {}", st.technologies.len());
    println!("tech sample: infantry_weapons={:?} gwtank={:?} gwtank_chassis={:?}",
        st.technologies.get("infantry_weapons"),
        st.technologies.get("gwtank"),
        st.technologies.get("gwtank_chassis"));
    println!("GER skipped_effects: {:?}", st.skipped_effects);
    println!("GER skipped_triggers: {:?}", st.skipped_triggers);
    println!("GER scope_blocks: {:?}", st.scope_blocks);
    println!("GER capital (executed): {:?}", st.capital);

    // aggregate surface
    let mut skipped: std::collections::BTreeMap<String, usize> = Default::default();
    let mut triggers: std::collections::BTreeMap<String, usize> = Default::default();
    let mut scope: std::collections::BTreeMap<String, usize> = Default::default();
    let mut with_politics = 0;
    let mut techs = 0usize;
    let mut ideas = 0usize;
    for c in w.countries.values() {
        let Some(st) = &c.state else { continue };
        if st.politics.is_some() {
            with_politics += 1;
        }
        techs += st.technologies.len();
        ideas += st.ideas.len();
        for (k, n) in &st.skipped_effects {
            *skipped.entry(k.clone()).or_default() += n;
        }
        for (k, n) in &st.skipped_triggers {
            *triggers.entry(k.clone()).or_default() += n;
        }
        for (k, n) in &st.scope_blocks {
            *scope.entry(k.clone()).or_default() += n;
        }
    }
    println!("\n== aggregate ({} countries) ==", w.countries.len());
    println!("politics: {with_politics}, techs total: {techs}, ideas total: {ideas}");
    println!("skipped triggers: {triggers:?}");
    println!("scope blocks: {scope:?}");
    // characters
    println!("\n== characters ==");
    println!("catalog: {} characters across files", w.characters.len());
    let (mut cl, mut adv, mut cc, mut fm, mut nl) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for c in w.characters.values() {
        for r in &c.roles {
            match r.kind.as_str() {
                "country_leader" => cl += 1,
                "advisor" => adv += 1,
                "corps_commander" => cc += 1,
                "field_marshal" => fm += 1,
                "navy_leader" => nl += 1,
                _ => {}
            }
        }
    }
    println!("roles: country_leader={cl} advisor={adv} corps_commander={cc} field_marshal={fm} navy_leader={nl}");
    let hitler = &w.characters["GER_adolf_hitler"];
    println!("hitler: name={} roles={:?} portraits={:?}",
        hitler.name,
        hitler.roles.iter().map(|r| (&r.kind, &r.ideology, &r.traits)).collect::<Vec<_>>(),
        hitler.portraits);
    let rommel = &w.characters["GER_erwin_rommel"];
    println!("rommel: roles={:?}",
        rommel.roles.iter().map(|r| (&r.kind, &r.slot, &r.idea_token, &r.skills)).collect::<Vec<_>>());
    let mut roster_total = 0usize;
    let mut unresolved: Vec<String> = Vec::new();
    for c in w.countries.values() {
        let Some(st) = &c.state else { continue };
        roster_total += st.roster.len();
        for id in &st.roster {
            if !w.characters.contains_key(id) {
                unresolved.push(format!("{}: {id}", c.tag));
            }
        }
    }
    println!("roster total (recruited): {roster_total}, unresolved ids: {}", unresolved.len());
    for u in unresolved.iter().take(10) {
        println!("  UNRESOLVED: {u}");
    }
    println!("created_leaders total: {}",
        w.countries.values().filter_map(|c| c.state.as_ref().map(|s| s.created_leaders.len())).sum::<usize>());
}
