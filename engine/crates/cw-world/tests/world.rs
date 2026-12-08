//! cw-world integration tests against the real game data.

use cw_world::{ExecConfig, GameDate, Popularities, ProvinceKind, World};

fn game_dir() -> Option<std::path::PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Recursively count `.txt` files under `dir` (shipped-data source of
/// truth for loader file counts).
fn count_txt_files(dir: &std::path::Path) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "txt") {
                n += 1;
            }
        }
    }
    n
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
fn world_loads() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    // base-game facts: 100+ country tags (incl. dynamic-file entries),
    // 800+ states, > 10,000 provinces
    println!("tags={} states={} provinces={}",
        w.tags.len(), w.states.len(), w.province_count());
    assert!(w.tags.len() > 100, "tags: {}", w.tags.len());
    assert!(w.states.len() > 700, "states: {}", w.states.len());
    assert!(w.province_count() > 10_000, "provinces: {}", w.province_count());
}

#[test]
fn known_1936_facts() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    // STATE_1 = Corsica, owned by FRA in 1936 (history/states/1-France.txt)
    let s = w.states.get(&1).expect("state 1 exists");
    assert_eq!(s.name, "STATE_1");
    assert_eq!(s.owner.as_deref(), Some("FRA"));
    assert!(s.cores.contains(&"FRA".to_string()));
    assert!(s.provinces.contains(&3838));
    assert!(s.manpower > 100_000);
    // Germany owns several states in 1936
    assert!(w.states_of("GER").len() > 10, "GER states: {}", w.states_of("GER").len());
    // tag registry includes the majors
    for t in ["GER", "ENG", "SOV", "FRA", "USA", "JAP"] {
        assert!(w.tags.contains_key(t), "missing tag {t}");
    }
}

#[test]
fn country_history_static_extraction() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    // Germany: capital = 64 (Berlin/Brandenburg), BOM-prefixed file
    let ger = w.countries.get("GER").expect("GER country history");
    assert_eq!(ger.name, "Germany");
    assert_eq!(ger.capital, Some(64), "GER capital must be 64");
    // GER's set_oob lives inside `if = { limit = … }` blocks —
    // conditional script, invisible to static top-level extraction
    // (asserted by construction; the full script VM evaluates it).
    assert!(ger.effects_used.iter().any(|k| k == "if"),
        "GER history must use conditional blocks: {:?}", ger.effects_used);
    assert!(!ger.effects_used.is_empty());
    println!("countries loaded: {}", w.countries.len());
    assert!(w.countries.len() > 100, "expected 100+ country histories");
    // a country with a top-level (unconditional) OOB reference:
    let afa = w.countries.get("AFA").expect("AFA history");
    assert!(afa.effects_used.iter().any(|k| k.eq_ignore_ascii_case("OOB"))
        || afa.oobs.iter().any(|o| o.name.starts_with("AFA_")),
        "AFA uses legacy `OOB =` or `set_oob`");
}

#[test]
fn map_province_definitions_load() {
    let dir = require_game_dir!();
    let w = World::load(&dir).expect("world loads");
    // Derive the expected table straight from map/definition.csv
    // instead of pinning counts that drift with game patches.
    let defs = cw_map::ProvinceDefs::load(&dir.join("map/definition.csv"))
        .expect("map/definition.csv loads");
    assert_eq!(w.provinces.len(), defs.provinces.len(), "province rows");
    let count = |k: ProvinceKind| w.provinces.values().filter(|p| p.kind == k).count();
    let src_count =
        |k: cw_map::ProvinceType| defs.provinces.values().filter(|p| p.kind == k).count();
    assert_eq!(count(ProvinceKind::Land), src_count(cw_map::ProvinceType::Land));
    assert_eq!(count(ProvinceKind::Sea), src_count(cw_map::ProvinceType::Sea));
    assert_eq!(count(ProvinceKind::Lake), src_count(cw_map::ProvinceType::Lake));
    assert!(w.provinces.len() > 10_000, "sanity: {}", w.provinces.len());
    // province 3838 = Corsica (STATE_1): land, coastal, hills, europe
    let p = w.provinces.get(&3838).expect("province 3838");
    assert_eq!(p.kind, ProvinceKind::Land);
    assert!(p.coastal);
    assert_eq!(p.terrain, "hills");
    assert_eq!(p.continent.as_deref(), Some("europe"));
    // continent list is 1-based-indexed by definition.csv
    assert_eq!(w.continents.names.len(), 7);
    assert_eq!(w.continents.names[0], "europe");
    assert_eq!(w.continents.names[6], "middle_east");
}

/// Differential: every province id referenced by a state exists in
/// definition.csv and is land or lake (no sea, no unknown).
#[test]
fn state_provinces_exist_in_map() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    let mut uniq = std::collections::BTreeSet::new();
    for s in w.states.values() {
        for p in &s.provinces {
            let def = w
                .provinces
                .get(p)
                .unwrap_or_else(|| panic!("state province {p} missing from definition.csv"));
            assert!(
                def.kind == ProvinceKind::Land || def.kind == ProvinceKind::Lake,
                "state province {p} is {:?}",
                def.kind
            );
            uniq.insert(*p);
        }
    }
    // Count is a measurement of shipped data; keep a sanity floor so
    // a loader regression (dropping states) still fails.
    assert!(uniq.len() > 10_000, "unique state provinces: {}", uniq.len());
}

#[test]
fn oobs_load() {
    let dir = require_game_dir!();
    let w = World::load(&dir).expect("world loads");
    let oob_files = count_txt_files(&dir.join("history/units"));
    assert_eq!(w.oobs.len(), oob_files, "history/units file count");
    let (templates, divisions, wings, fleets, ships): (usize, usize, usize, usize, usize) =
        w.oobs.values().fold((0, 0, 0, 0, 0), |acc, o| {
            (
                acc.0 + o.templates.len(),
                acc.1 + o.divisions.len(),
                acc.2 + o.air_wings.len(),
                acc.3 + o.fleets.len(),
                acc.4 + o.fleets.iter().map(|f| f.task_forces.iter().map(|t| t.ships.len()).sum::<usize>()).sum::<usize>(),
            )
        });
    // Aggregate measurements of shipped data: keep sanity floors
    // (examples/oob_census.rs prints the current numbers).
    println!(
        "oob census: templates={templates} divisions={divisions} wings={wings} fleets={fleets} ships={ships}"
    );
    assert!(templates > 700, "division templates: {templates}");
    assert!(divisions > 4_000, "placed divisions: {divisions}");
    assert!(wings > 400, "air wings: {wings}");
    assert!(fleets > 200, "fleets: {fleets}");
    assert!(ships > 6_000, "ships: {ships}");
    // concrete GER facts: the Infanterie-Division template is 9
    // infantry regiments + 2 support; the Kriegsmarine has ships
    let ger = w.oobs.get("GER_1936_nsb").expect("GER_1936_nsb");
    let inf = ger
        .templates
        .iter()
        .find(|t| t.name == "Infanterie-Division")
        .expect("Infanterie-Division template");
    assert_eq!(inf.regiments.len(), 9);
    assert!(inf.regiments.iter().all(|r| r.unit_type == "infantry"));
    assert_eq!(inf.support.len(), 2);
    let naval = w.oobs.get("GER_1936_naval_mtg").expect("GER naval oob");
    let km = naval.fleets.iter().find(|f| f.name.as_deref() == Some("Kriegsmarine"));
    let km = km.expect("Kriegsmarine fleet");
    assert!(km.naval_base == Some(241), "Wilhelmshaven naval base");
    assert!(km.task_forces.iter().map(|t| t.ships.len()).sum::<usize>() > 10);
}

/// Differential: division template refs resolve within the UNION of
/// all loaded OOBs (the engine's resolution scope — `set_oob` +
/// `load_oob` effect 0x3471); the only unresolved refs are the
/// engine-tolerated ones (measured: 32 instances / 3 template names).
/// Division locations are land (one engine quirk: lake) provinces;
/// air wings sit on land or sea provinces; naval bases and task
/// forces are on land provinces.
#[test]
fn oob_references_resolve() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    // union-level template resolution + engine-tolerated exceptions
    let unresolved = w.unresolved_template_refs();
    println!("unresolved template refs: {}", unresolved.len());
    let tolerated: std::collections::BTreeSet<&str> =
        unresolved.iter().map(|(_, t)| *t).collect();
    assert_eq!(
        tolerated,
        ["Rats of Tobruk", "Swiss Citizen Militia"]
            .into_iter()
            .collect::<std::collections::BTreeSet<&str>>(),
        "unexpected tolerated template set"
    );
    assert_eq!(unresolved.len(), 32, "unresolved template instances");
    assert!(
        unresolved.iter().all(|(o, _)| {
            o.starts_with("AST_TFV_rats") || *o == "SWI_1939_BBA"
        }),
        "unexpected oobs with unresolved templates: {unresolved:?}"
    );

    let mut bad_div_loc = Vec::new();
    let mut bad_wing_loc = Vec::new();
    let mut bad_base = Vec::new();
    let mut bad_tf_loc = Vec::new();
    for o in w.oobs.values() {
        for d in &o.divisions {
            if let Some(loc) = d.location {
                match w.provinces.get(&loc).map(|p| p.kind) {
                    Some(ProvinceKind::Land) | Some(ProvinceKind::Lake) => {}
                    k => bad_div_loc.push(format!("{}: {} -> {:?}", o.name, loc, k)),
                }
            }
        }
        for wing in &o.air_wings {
            match w.provinces.get(&wing.location).map(|p| p.kind) {
                Some(ProvinceKind::Land) | Some(ProvinceKind::Sea) => {}
                k => bad_wing_loc.push(format!("{}: {} -> {:?}", o.name, wing.location, k)),
            }
        }
        for f in &o.fleets {
            if let Some(b) = f.naval_base {
                match w.provinces.get(&b).map(|p| p.kind) {
                    Some(ProvinceKind::Land) => {}
                    k => bad_base.push(format!("{}: {} -> {:?}", o.name, b, k)),
                }
            }
            for tf in &f.task_forces {
                if let Some(loc) = tf.location {
                    match w.provinces.get(&loc).map(|p| p.kind) {
                        Some(ProvinceKind::Land) => {}
                        k => bad_tf_loc.push(format!("{}: {} -> {:?}", o.name, loc, k)),
                    }
                }
            }
        }
    }
    assert!(bad_div_loc.is_empty(), "bad division locations: {bad_div_loc:?}");
    assert!(bad_wing_loc.is_empty(), "bad air wing locations: {bad_wing_loc:?}");
    assert!(bad_base.is_empty(), "bad naval bases: {bad_base:?}");
    assert!(bad_tf_loc.is_empty(), "bad task force locations: {bad_tf_loc:?}");
}

/// The engine tolerates country `set_oob` references to files that do
/// not exist (releasable countries ship history but no OOB). Measured
/// 10 top-level refs (more live inside conditional `if` blocks,
/// invisible to static extraction — see the GER `if = {…}` case).
#[test]
fn unresolved_oob_refs_are_tolerated() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    let un = w.unresolved_oob_refs();
    println!("unresolved oob refs: {} e.g. {:?}", un.len(), &un[..un.len().min(5)]);
    assert_eq!(un.len(), 10, "base game's top-level missing-OOB refs");
}

#[test]
fn dated_event_blocks_extract() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    // GER: two 1939.1.1 blocks (top level, both extracted)
    let ger = w.countries.get("GER").expect("GER");
    let d = GameDate { y: 1939, m: 1, d: 1 };
    let evs = ger.dated_events.get(&d).expect("GER 1939.1.1 blocks");
    println!("GER 1939.1.1 keywords ({}): {:?}", evs.len(), evs);
    assert!(evs.len() > 10);
    assert!(evs.iter().any(|k| k == "set_war_support"));
    assert!(evs.iter().any(|k| k == "add_ideas"));
    // dates parse in both formats (1939.1.1 / 1936.05.05) and sort
    assert_eq!(GameDate::parse("1936.05.05"), Some(GameDate { y: 1936, m: 5, d: 5 }));
    assert_eq!(GameDate::parse("1936.1.1"), Some(GameDate { y: 1936, m: 1, d: 1 }));
    assert_eq!(GameDate::parse("set_stability"), None);
    // the majority of country files carry a 1939 bookmark block
    // (measured: 252 of 350 top-level; the rest use conditional
    // blocks or none)
    let d = GameDate { y: 1939, m: 1, d: 1 };
    let with_39 = w
        .countries
        .values()
        .filter(|c| c.dated_events.contains_key(&d))
        .count();
    println!("countries with 1939.1.1 block: {with_39}/{}", w.countries.len());
    assert!(with_39 > 250, "most countries have a 1939.1.1 block: {with_39}");
}

/// S7-lite executed start state (base-game DLC config = none).
/// GER ground truth from the shipped history file: fascism, the
/// no-`Gotterdammerung` ELSE branch (uppercase `ELSE` — the
/// engine's case-insensitive lookup), the no-`No Step Back` tank
/// tech branch, and the four national-spirit ideas.
#[test]
fn executed_start_state_ger() {
    let mut w = World::load(&require_game_dir!()).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");
    let st = w.countries["GER"].state.as_ref().expect("GER executed");
    let pol = st.politics.as_ref().expect("GER politics");
    assert_eq!(pol.ruling_party, "fascism");
    assert_eq!(pol.last_election.as_deref(), Some("1933.3.5"));
    assert_eq!(pol.election_frequency, Some(48));
    assert_eq!(pol.elections_allowed, Some(false));
    assert_eq!(
        st.popularities,
        [
            ("communism", 10.0),
            ("democratic", 35.0),
            ("fascism", 40.0),
            ("neutrality", 15.0)
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect::<Popularities>()
    );
    assert_eq!(st.research_slots, Some(4));
    assert_eq!(st.convoys, Some(200));
    // uppercase `IF`/`ELSE` in the file: no Gotterdammerung → 0.75
    assert_eq!(st.stability, Some(0.75));
    assert_eq!(st.war_support, Some(0.3));
    assert_eq!(st.capital, Some(64));
    for idea in ["sour_loser", "limited_exports", "limited_conscription", "partial_economic_mobilisation"] {
        assert!(st.ideas.iter().any(|i| i == idea), "missing idea {idea}");
    }
    // doctrines: the three grand doctrines, top level
    assert_eq!(st.doctrines, ["new_mobile_warfare", "new_convoy_raiding", "new_battlefield_support"]);
    // the no-NSB tank branch fired, not the NSB one
    assert_eq!(st.technologies.get("gwtank"), Some(&1));
    assert!(!st.technologies.contains_key("gwtank_chassis"));
    assert_eq!(st.technologies.get("infantry_weapons"), Some(&1));
    assert!(st.technologies.len() > 30, "GER tech count: {}", st.technologies.len());
    // honesty ledger: the variable layer is now EXECUTED
    // (session 30) — GER history sets wehrmacht_anger/ss_anger = 0
    assert!(!st.skipped_effects.contains_key("set_variable"));
    assert_eq!(st.variables.get("wehrmacht_anger"), Some(&0.0));
    assert_eq!(st.variables.get("ss_anger"), Some(&0.0));
    assert!(!st.skipped_effects.contains_key("recruit_character"));
    assert!(!st.roster.is_empty(), "GER roster is populated");
    assert!(st.skipped_triggers.is_empty(), "conditional surface fully modeled: {:?}", st.skipped_triggers);
}

/// The conditional layer end-to-end, on the exact shipped shapes:
/// * PRC `set_capital` inside `if`/`else_if` → base-game capital 1032
/// * JAN `has_aat = yes` gate → the gated recruit_character does
///   NOT fire without AAT
/// * RAJ `has_start_date < 1939.1.1` → fires at the 1936 bookmark
/// * FIN `has_start_date < 1936.01.02` (zero-padded) → fires
#[test]
fn executed_start_state_conditionals() {
    let mut w = World::load(&require_game_dir!()).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");

    // PRC: no top-level capital; the else_if branch executed
    let prc = &w.countries["PRC"];
    assert_eq!(prc.capital, None, "PRC has no static capital");
    let st = prc.state.as_ref().expect("PRC executed");
    assert_eq!(st.capital, Some(1032), "PRC else_if (no DLC) → 1032");

    // JAN: has_aat gate false without the DLC → gated character not executed
    let jan = w.countries["JAN"].state.as_ref().expect("JAN executed");
    assert_eq!(jan.capital, Some(914));
    assert!(!jan.skipped_effects.contains_key("recruit_character"),
        "has_aat=false must skip the gated recruit_character: {:?}",
        jan.skipped_effects);

    // RAJ: has_start_date < 1939.1.1 fires at the 1936 bookmark →
    // its country_event firings queue (session 30: events resolve
    // against the event db instead of hitting the ledger)
    let raj = w.countries["RAJ"].state.as_ref().expect("RAJ executed");
    assert!(
        raj.queued_events.iter().any(|(id, _)| id == "GOE_RAJ_partition.1")
            && raj.queued_events.iter().any(|(id, _)| id == "GOE_RAJ.32"),
        "has_start_date block must fire: {:?}",
        raj.queued_events
    );

    // FIN: zero-padded date form parses and fires
    let fin = w.countries["FIN"].state.as_ref().expect("FIN executed");
    assert!(fin.skipped_effects.contains_key("set_power_balance"),
        "has_start_date < 1936.01.02 must fire: {:?}", fin.skipped_effects);
}

/// Aggregate: every country executes; the trigger surface is
/// COMPLETELY modeled (zero skipped conditionals across all shipped
/// country files); most countries carry set_politics in the base game.
#[test]
fn executed_start_state_aggregate() {
    let mut w = World::load(&require_game_dir!()).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");
    let mut with_politics = 0;
    let mut unmodeled_triggers: Vec<String> = Vec::new();
    let mut techs = 0usize;
    for c in w.countries.values() {
        let st = c.state.as_ref().expect("every country executes");
        if st.politics.is_some() {
            with_politics += 1;
        }
        techs += st.technologies.len();
        for k in st.skipped_triggers.keys() {
            unmodeled_triggers.push(format!("{}: {k}", c.tag));
        }
    }
    println!("executed: {with_politics}/{} with politics, {techs} technologies", w.countries.len());
    // Measured count drifts with the install; require that a solid
    // majority of loaded countries got politics, and never more than
    // there are countries.
    assert!(with_politics > 300, "countries with set_politics: {with_politics}");
    assert!(with_politics <= w.countries.len());
    assert!(techs > 4_000, "total technologies: {techs}");
    assert!(
        unmodeled_triggers.is_empty(),
        "the trigger surface must be fully modeled: {:?}",
        &unmodeled_triggers[..unmodeled_triggers.len().min(5)]
    );
}

/// Character catalog (`common/characters/*.txt`): each file wraps its
/// characters in `characters = {…}`; every role has one of the five
/// known kinds and the concrete leader/advisor facts below hold.
#[test]
fn characters_catalog_loads() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    assert!(w.characters.len() > 5_000, "catalog size: {}", w.characters.len());
    let kind_count = |k: &str| {
        w.characters
            .values()
            .flat_map(|c| &c.roles)
            .filter(|r| r.kind == k)
            .count()
    };
    // Every role carries one of the known kinds: the per-kind sum
    // must equal the total role count (catches a new unhandled kind).
    let role_total: usize = w.characters.values().map(|c| c.roles.len()).sum();
    let kinds = ["advisor", "country_leader", "corps_commander", "field_marshal", "navy_leader"];
    let kind_total: usize = kinds.iter().map(|k| kind_count(k)).sum();
    assert_eq!(kind_total, role_total, "every character role has a known kind");
    // Shipped-data measurements: sanity floors, not pinned counts.
    assert!(kind_count("advisor") > 3_000, "advisors");
    assert!(kind_count("country_leader") > 500, "country leaders");
    assert!(kind_count("corps_commander") > 500, "corps commanders");
    assert!(kind_count("field_marshal") > 80, "field marshals");
    assert!(kind_count("navy_leader") > 100, "navy leaders");
    // Hitler: country leader, nazism, GER_der_fuhrer, civilian portrait
    let hitler = &w.characters["GER_adolf_hitler"];
    assert_eq!(hitler.tag, "GER");
    assert_eq!(hitler.name, "GER_adolf_hitler");
    assert_eq!(hitler.roles.len(), 1);
    let role = &hitler.roles[0];
    assert_eq!(role.kind, "country_leader");
    assert_eq!(role.ideology.as_deref(), Some("nazism"));
    assert_eq!(role.traits, ["GER_der_fuhrer"]);
    assert_eq!(
        hitler.portraits.get("civilian").and_then(|p| p.get("large")),
        Some(&"GFX_portrait_GER_adolf_hitler".to_string())
    );
    // Rommel: high-command advisor + corps commander with skills
    let rommel = &w.characters["GER_erwin_rommel"];
    let adv = rommel.roles.iter().find(|r| r.kind == "advisor").expect("rommel advisor");
    assert_eq!(adv.slot.as_deref(), Some("high_command"));
    assert_eq!(adv.idea_token.as_deref(), Some("erwin_rommel"));
    let cmd = rommel
        .roles
        .iter()
        .find(|r| r.kind == "corps_commander")
        .expect("rommel corps commander");
    assert_eq!(cmd.skills.get("skill"), Some(&4));
    assert!(cmd.skills.contains_key("attack_skill"));
    assert!(cmd.skills.contains_key("logistics_skill"));
}

/// Roster differential: every `recruit_character` id in every
/// executed history resolves to a catalog entry (ZERO unresolved);
/// `create_country_leader` inline leaders parse.
#[test]
fn character_roster_resolves() {
    let mut w = World::load(&require_game_dir!()).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute");
    let mut total = 0usize;
    let mut unresolved: Vec<String> = Vec::new();
    let mut created = 0usize;
    for c in w.countries.values() {
        let st = c.state.as_ref().expect("executed");
        total += st.roster.len();
        created += st.created_leaders.len();
        for id in &st.roster {
            if !w.characters.contains_key(id) {
                unresolved.push(format!("{}: {id}", c.tag));
            }
        }
    }
    println!("roster: {total} recruits, {created} inline leaders");
    // Shipped-data measurements: sanity floors.
    assert!(total > 3_000, "recruited characters: {total}");
    assert!(created >= 50, "inline created leaders: {created}");
    assert!(unresolved.is_empty(), "unresolved: {unresolved:?}");
    // GER recruits 110 characters (the full 1936 roster)
    let ger = w.countries["GER"].state.as_ref().unwrap();
    assert_eq!(ger.roster.len(), 110, "GER roster");
    assert!(ger.roster.contains(&"GER_adolf_hitler".to_string()));
    // an inline leader with concrete facts (ALG - Algeria)
    let alg = w.countries["ALG"].state.as_ref().unwrap();
    let bella = alg
        .created_leaders
        .iter()
        .find(|l| l.name.as_deref() == Some("Ahmed Ben Bella"))
        .expect("ALG inline leader Ahmed Ben Bella");
    assert_eq!(bella.ideology.as_deref(), Some("despotism"));
}

/// S7-lite date-tick fast-forward: dated blocks fire in date order
/// when the start date reaches them — the 1939 bookmark is the
/// differential oracle (GER's shipped 1939 setup: war support
/// 0.7 − 0.05, stability 0.75 − 0.05, PP +1000, CP +80, 5 research
/// slots, 1936 ideas + 10 ministers + autarkic_economy, westwall
/// flag; focus effects honestly ledgered as unmodeled).
#[test]
fn dated_blocks_fire_for_1939_start() {
    // 1936.1.1 bookmark: none of the 1939 blocks fire
    let mut w = World::load(&require_game_dir!()).expect("world loads");
    w.execute_start_state(&ExecConfig::default()).expect("execute 1936");
    let ger = w.countries["GER"].state.as_ref().unwrap();
    assert_eq!(ger.war_support, Some(0.3), "1936: war support untouched by 1939 blocks");
    assert_eq!(ger.stability, Some(0.75));
    assert!(!ger.skipped_effects.contains_key("complete_national_focus"));
    let ideas_1936 = ger.ideas.len();

    // 1939.1.1 bookmark: the fast-forward fires the dated blocks
    let mut w = World::load(&require_game_dir!()).expect("world loads");
    let cfg = ExecConfig { start_date: GameDate { y: 1939, m: 1, d: 1 }, ..Default::default() };
    w.execute_start_state(&cfg).expect("execute 1939");
    let ger = w.countries["GER"].state.as_ref().unwrap();
    let close = |a: Option<f64>, b: f64| (a.unwrap() - b).abs() < 1e-9;
    assert!(close(ger.war_support, 0.65), "1939 war support 0.7-0.05: {:?}", ger.war_support);
    assert!(close(ger.stability, 0.7), "1939 stability 0.75-0.05: {:?}", ger.stability);
    // 1000 (block 1, line 442) − 150 (line 642, same block) = 850 —
    // the shipped file's own arithmetic
    assert!(close(Some(ger.political_power), 850.0), "PP: {}", ger.political_power);
    assert!(close(Some(ger.command_power), 80.0), "CP: {}", ger.command_power);
    assert_eq!(ger.research_slots, Some(5), "1939 research slots");
    // ideas: 4 (1936) + 10 (ministers block) + autarkic_economy
    assert_eq!(ger.ideas.len(), ideas_1936 + 11);
    for idea in ["autarkic_economy", "war_economy", "henschel", "ig_faben", "goering"] {
        assert!(ger.ideas.iter().any(|i| i == idea), "1939 idea missing: {idea}");
    }
    // the westwall flag is set in the 1939 block
    assert!(ger.country_flags.contains("GER_constructed_the_westwall"));
    assert!(ger.country_flags.contains("GER_inactivate_price_control_measures_flag"));
    // focus effects now RESOLVE (session 30: the focus database
    // loads and complete/unlock land in the executed state)
    assert!(ger.completed_focuses.len() >= 20, "GER completes: {}", ger.completed_focuses.len());
    assert!(ger.unlocked_focuses.len() >= 10, "GER unlocks: {}", ger.unlocked_focuses.len());
    assert!(!ger.skipped_effects.contains_key("complete_national_focus"));
    // the fast-forward executes for every country; the only
    // unmodeled triggers left are CHARACTER-SCOPE limits
    // (`TUR_mustafa_kemal_ataturk = { is_unit_leader = yes }`) —
    // character existence/role state is S7 character-scope work
    let mut fired_ideas = 0usize;
    let mut triggers: Vec<String> = Vec::new();
    for c in w.countries.values() {
        let st = c.state.as_ref().expect("1939 executes for all");
        for k in st.skipped_triggers.keys() {
            let char_scope = k.split('_').next().map_or(false, |p| {
                p.len() == 3 && p.chars().all(|ch| ch.is_ascii_alphabetic())
            });
            if !char_scope {
                triggers.push(format!("{}: {k}", c.tag));
            }
        }
        if st.ideas.len() > 0 {
            fired_ideas += st.ideas.len();
        }
    }
    println!("1939 fast-forward: {fired_ideas} total ideas");
    assert!(
        triggers.is_empty(),
        "the dated-block trigger surface must be fully modeled (char-scope exempt): {:?}",
        &triggers[..triggers.len().min(5)]
    );
    assert!(fired_ideas > 250, "the 1939 setup adds ideas across countries: {fired_ideas}");
    // FRA's guarantees: CZE/POL/YUG/ROM (unconditional in the 1939
    // block); BEL is `has_dlc = "Gotterdammerung"`-gated → NOT
    // guaranteed in the base game
    let fra = w.countries["FRA"].state.as_ref().unwrap();
    assert_eq!(
        fra.guarantees,
        ["CZE", "POL", "ROM", "YUG"].into_iter().map(|s| s.to_string()).collect(),
        "FRA base-game guarantees"
    );
}

/// Strategic regions: one per shipped file; their provinces form an
/// EXACT PARTITION of definition.csv minus province 0 — zero
/// duplicates, zero uncovered (measured with comments stripped). SHIPPED-DATA QUIRK (found by the differential): two
/// regions ship their whole province list COMMENTED OUT
/// (`#1014 1142 …` in 189-Burma.txt / 253-Vindhyachal.txt) → they
/// load with 0 provinces; their provinces are covered by other
/// region files. Supply data: 1 area, 727 nodes, all refs valid.
#[test]
fn strategic_regions_and_supply() {
    let dir = require_game_dir!();
    let w = World::load(&dir).expect("world loads");
    let region_files = count_txt_files(&dir.join("map/strategicregions"));
    assert_eq!(w.strategic_regions.len(), region_files, "region count");
    // region 1 = Southern England
    let r1 = w.strategic_regions.get(&1).expect("region 1");
    assert_eq!(r1.name, "STRATEGICREGION_1");
    assert!(!r1.provinces.is_empty(), "region 1 has provinces");
    assert!(r1.provinces.contains(&221));
    // exact-partition differential
    let mut union = std::collections::BTreeSet::new();
    let mut entries = 0usize;
    let mut invalid: Vec<(i64, i64)> = Vec::new();
    for r in w.strategic_regions.values() {
        entries += r.provinces.len();
        for p in &r.provinces {
            if !w.provinces.contains_key(p) {
                invalid.push((r.id, *p));
            }
            union.insert(*p);
        }
    }
    assert!(invalid.is_empty(), "unknown provinces in regions: {invalid:?}");
    println!("strategic regions: {entries} entries, {} unique", union.len());
    assert_eq!(entries, union.len(), "no province in two regions");
    let csv: std::collections::BTreeSet<i64> =
        w.provinces.keys().copied().filter(|p| *p != 0).collect();
    assert_eq!(union, csv, "regions exactly cover all map provinces");
    // the commented-out-provinces quirk
    assert_eq!(
        w.strategic_regions.get(&189).unwrap().provinces.len(),
        0,
        "Burma ships its province list commented out"
    );
    assert_eq!(
        w.strategic_regions.get(&253).unwrap().provinces.len(),
        0,
        "Vindhyachal ships its province list commented out"
    );
    // supply data
    assert_eq!(w.supply_areas.len(), 1, "shipped supply area count");
    let a = w.supply_areas.get(&1).expect("supply area 1");
    assert_eq!(a.name, "SUPPLYAREA_1");
    assert_eq!(a.value, 12);
    assert_eq!(a.states, [5, 85, 763, 807]);
    for s in &a.states {
        assert!(w.states.contains_key(s), "supply area state {s} must exist");
    }
    assert_eq!(w.supply_nodes.len(), 727, "supply node count");
    for n in &w.supply_nodes {
        assert!(w.supply_areas.contains_key(&n.area), "node area {} unknown", n.area);
        assert!(w.provinces.contains_key(&n.province), "node province {} unknown", n.province);
    }
}

/// Subunit database + the engine's template cross-validation
/// (binary-confirmed: CDivisionTemplateData::ReadMember resolves
/// every slot through CSubUnitDatabase and enforces "Subunit is of
/// support type" / "not of support type" — session-22 decompile).
/// All 780 shipped templates must satisfy: regiments contain NO
/// support-type subunits; support slots ONLY support-type; every
/// slot key resolves in common/units.
#[test]
fn subunit_cross_validation() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    // known classifications: engineer is a support company,
    // infantry is not; both exist
    let eng = w.subunits.get("engineer").expect("engineer subunit");
    assert!(eng.is_support(), "engineer types: {:?}", eng.types);
    let inf = w.subunits.get("infantry").expect("infantry subunit");
    assert!(!inf.is_support());
    let art = w.subunits.get("support_artillery").or_else(|| w.subunits.get("artillery")).unwrap();
    println!("artillery types: {:?}", art.types);

    let mut unknown: Vec<(String, String)> = Vec::new();
    let mut wrong_kind: Vec<String> = Vec::new();
    let mut slots = 0usize;
    for o in w.oobs.values() {
        for t in &o.templates {
            for r in &t.regiments {
                slots += 1;
                match w.subunits.get(&r.unit_type) {
                    None => unknown.push((o.name.clone(), r.unit_type.clone())),
                    Some(u) if u.is_support() => {
                        wrong_kind.push(format!(
                            "{}: {} regiment uses support-type {}",
                            o.name, t.name, r.unit_type
                        ))
                    }
                    Some(_) => {}
                }
            }
            for s in &t.support {
                slots += 1;
                match w.subunits.get(&s.unit_type) {
                    None => unknown.push((o.name.clone(), s.unit_type.clone())),
                    Some(u) if !u.is_support() => {
                        wrong_kind.push(format!(
                            "{}: {} support slot uses non-support {}",
                            o.name, t.name, s.unit_type
                        ))
                    }
                    Some(_) => {}
                }
            }
        }
    }
    println!("{slots} template slots checked");
    // Measurement of shipped data: sanity floor, not a pinned count.
    assert!(slots > 4_000, "slot count: {slots}");
    assert!(
        unknown.is_empty(),
        "unknown subunits (engine: ' Invalid subunit.'): {:?}",
        &unknown[..unknown.len().min(8)]
    );
    assert!(
        wrong_kind.is_empty(),
        "engine cross-validation violations: {:?}",
        &wrong_kind[..wrong_kind.len().min(8)]
    );
}

/// Differential test: every top-level effect keyword used in the ~350
/// country history scripts must exist in the extracted script-language
/// registry (analysis/effect_registry.txt) — the registry vs. real data.
/// Allowed non-registry constructs:
/// * conditionals (if/limit/else/NOT — script language constructs)
/// * date-keyed timed-event blocks (`1939.1.1 = {…}`)
/// * country-tag-keyed scope blocks (`ITA = {…}`)
/// * character/idea-name keys (`SOV_lev_trotsky = {…}`, ids of
///   country-specific data) and numeric keys
/// * OUT-OF-REGISTRY MEMBERS — RESOLVED (session 23,
///   analysis/decomp/history/0x100221630__CHistoryEntry_ReadMember.md):
///   TWO mechanisms outside the CEffectEntry registry: (a) the
///   CHistoryEntry hardcoded member switch (capital, decision, oob,
///   set_convoys, add_nuclear_bombs, revolutionary_tag,
///   starting_truck_buffer, starting_train_buffer — RTTI change
///   objects; most now EXECUTED by the evaluator); (b) scripted
///   effects resolved by name via CScriptedEffectTemplateDatabase
///   (store_core_states_on_game_start = 00_scripted_effects.txt:4288;
///   USA_recalc_congress_icon_frames = USA_scripted_effects.txt).
/// * LEGACY (out-of-registry) exceptions still skipped by the
///   evaluator:
///   `set_convoys`, `starting_train_buffer`,
///   `store_core_states_on_game_start`, `usa_recalc_congress_icon_frames`
///   have NO CEffectEntry class and no Register() call — the engine
///   handles a small legacy layer outside the CEffectEntry registry
///   (open decompilation item, see analysis/PROGRESS.md).
#[test]
fn country_history_keywords_exist_in_registry() {
    let w = World::load(&require_game_dir!()).expect("world loads");
    let reg = cw_script::Registry::load();
    const LEGACY: &[&str] = &[
        "set_convoys",
        "starting_train_buffer",
        "store_core_states_on_game_start",
        "usa_recalc_congress_icon_frames",
    ];
    // engine token lookup is CASE-INSENSITIVE (FNV over lowercase,
    // session-4 evidence) → compare case-insensitively
    fn is_registered(reg: &cw_script::Registry, k: &str) -> bool {
        reg.by_name(cw_script::KeywordKind::Effect, &k.to_ascii_lowercase()).is_some()
            || reg.by_name(cw_script::KeywordKind::Effect, k).is_some()
    }
    let mut missing: Vec<String> = Vec::new();
    let mut checked = 0usize;
    let mut sources: Vec<(String, &str, &Vec<String>)> = Vec::new();
    for c in w.countries.values() {
        // top-level effects
        sources.push((c.tag.clone(), "top", &c.effects_used));
        // date-keyed block effects (direct members)
        for (date, kws) in &c.dated_events {
            let label = format!("{}@{}.{:02}.{:02}", c.tag, date.y, date.m, date.d);
            sources.push((label, "dated", kws));
        }
    }
    for (who, src, kws) in &sources {
        for k in kws.iter() {
            let kl = k.to_ascii_lowercase();
            let is_construct =
                matches!(kl.as_str(), "if" | "limit" | "else" | "not" | "trigger_else");
            let is_date = k.split('.').count() == 3
                && k.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
            let is_tag_scope = k.len() == 3 && k.chars().all(|c| c.is_ascii_uppercase());
            let is_legacy_oob = kl == "oob";
            let is_data_key = k.chars().all(|c| c.is_ascii_digit())
                || (k.contains('_')
                    && k.split('_').next().map_or(false, |p| {
                        p.len() == 3 && p.chars().all(|c| c.is_ascii_alphabetic())
                    }));
            if is_construct || is_date || is_tag_scope || is_legacy_oob || is_data_key {
                continue;
            }
            if LEGACY.contains(&kl.as_str()) {
                continue;
            }
            checked += 1;
            if !is_registered(&reg, k) {
                missing.push(format!("{who} ({src}): {k}"));
            }
        }
    }
    println!(
        "checked {checked} keyword uses (top-level + dated) across {} countries",
        w.countries.len()
    );
    assert!(
        missing.is_empty(),
        "{} unregistered keywords, e.g. {:?}",
        missing.len(),
        &missing[..missing.len().min(10)]
    );
}

#[test]
fn load_for_gui_and_sim_parity() {
    let dir = require_game_dir!();
    let t0 = std::time::Instant::now();
    let mut gui_w = World::load_for_gui(&dir).expect("load_for_gui");
    let gui_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(!gui_w.is_sim_loaded());
    assert!(gui_w.tags.len() > 100);
    assert!(gui_w.states.len() > 700);
    assert!(gui_w.provinces.len() > 10_000);
    assert!(gui_w.countries.len() > 100);
    assert!(!gui_w.oobs.is_empty());
    assert!(!gui_w.characters.is_empty());
    assert!(gui_w.focus_db.trees.is_empty());
    assert!(gui_w.event_db.events.is_empty());

    let t1 = std::time::Instant::now();
    gui_w.ensure_sim_loaded().expect("ensure_sim_loaded");
    let sim_ms = t1.elapsed().as_secs_f64() * 1000.0;
    assert!(gui_w.is_sim_loaded());
    // idempotent second call
    gui_w.ensure_sim_loaded().expect("idempotent");

    let t2 = std::time::Instant::now();
    let full_w = World::load(&dir).expect("World::load");
    let full_ms = t2.elapsed().as_secs_f64() * 1000.0;
    assert!(full_w.is_sim_loaded());

    println!(
        "World timings: load_for_gui={gui_ms:.1}ms, ensure_sim_loaded={sim_ms:.1}ms, full World::load={full_ms:.1}ms"
    );

    assert_eq!(gui_w.tags.len(), full_w.tags.len());
    assert_eq!(gui_w.states.len(), full_w.states.len());
    assert_eq!(gui_w.provinces.len(), full_w.provinces.len());
    assert_eq!(gui_w.countries.len(), full_w.countries.len());
    assert_eq!(gui_w.oobs.len(), full_w.oobs.len());
    assert_eq!(gui_w.characters.len(), full_w.characters.len());
    assert_eq!(gui_w.strategic_regions.len(), full_w.strategic_regions.len());
    assert_eq!(gui_w.supply_areas.len(), full_w.supply_areas.len());
    assert_eq!(gui_w.supply_nodes.len(), full_w.supply_nodes.len());
    assert_eq!(gui_w.subunits.len(), full_w.subunits.len());
    assert_eq!(gui_w.focus_db.trees.len(), full_w.focus_db.trees.len());
    assert_eq!(gui_w.focus_db.shared.len(), full_w.focus_db.shared.len());
    assert_eq!(gui_w.event_db.events.len(), full_w.event_db.events.len());
    assert_eq!(gui_w.event_db.namespaces.len(), full_w.event_db.namespaces.len());
}
