//! S5 typed-reader differentials: ideas / idea_tags / technologies /
//! buildings against the real shipped game data.
//!
//! * counts cross-checked against measured shipped-data invariants;
//! * spot checks (GER aircraft manufacturers, basic_machine_tools,
//!   infrastructure);
//! * referential integrity: tech `leads_to_tech` links resolve,
//!   tech categories exist in technology_tags, idea slots exist in
//!   idea_tags, tech/building modifier names exist in the S6
//!   modifier registry (composed families resolve).

use std::path::PathBuf;

fn hoi4() -> Option<PathBuf> {
    std::env::var("HOI4_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

#[test]
fn ideas_idea_tags_buildings_technologies_load_and_cross_check() {
    let Some(dir) = hoi4() else {
        eprintln!("skipping: set HOI4_DIR to run game-data tests");
        return;
    };

    // ---- ideas
    let ideas = cw_world::typed::load_ideas(&dir.join("common/ideas")).unwrap();
    let total: usize = ideas.values().map(|v| v.len()).sum();
    assert!(total > 500, "expected a large idea catalog, got {total}");
    // slot census
    let slots: Vec<&String> = ideas.keys().collect();
    for expected in ["aircraft_manufacturer", "tank_manufacturer", "political_advisor"] {
        assert!(
            slots.iter().any(|s| s.as_str() == expected),
            "missing slot {expected}: {slots:?}"
        );
    }
    // GER spot check: CSA.txt ships designers with research_bonus
    let ger = ideas.get("aircraft_manufacturer").unwrap();
    assert!(ger.iter().any(|i| i.research_bonus.contains_key("air_equipment")),
        "no air_equipment research bonus among aircraft manufacturers");
    let with_picture = ger.iter().filter(|i| i.picture.is_some()).count();
    assert!(with_picture > 0);
    // every idea has a slot + a name
    for (slot, list) in &ideas {
        for i in list {
            assert_eq!(&i.slot, slot);
            assert!(!i.name.is_empty());
        }
    }

    // ---- idea tags: every idea GROUP key is either a defined slot
    // (slot/character_slot member of a category) or a category name
    // itself (shipped files group e.g. national spirits under
    // `country = {…}`)
    let tags = cw_world::typed::load_idea_tags(&dir.join("common/idea_tags")).unwrap();
    assert!(!tags.is_empty());
    let tag_slots = cw_world::typed::idea_tag_slots(&tags);
    for slot in ideas.keys() {
        assert!(
            tag_slots.contains(slot) || tags.contains_key(slot),
            "idea group {slot} is neither a slot nor a category of idea_categories"
        );
    }

    // ---- technologies
    let techs = cw_world::typed::load_technologies(&dir.join("common/technologies")).unwrap();
    assert!(techs.len() > 500, "expected a large tech tree, got {}", techs.len());
    let bmt = techs.get("basic_machine_tools").expect("basic_machine_tools");
    assert_eq!(bmt.start_year, Some(1936));
    assert_eq!(bmt.research_cost, Some(1.5));
    assert_eq!(
        bmt.folder.as_ref().map(|f| f.0.as_str()),
        Some("industry_folder")
    );
    assert_eq!(bmt.folder.as_ref().map(|f| (f.1, f.2)), Some((0, 0)));
    assert!(bmt.categories.contains(&"industry".to_string()));
    assert!(bmt.categories.contains(&"cat_production".to_string()));
    assert_eq!(bmt.paths.len(), 3, "basic_machine_tools has 3 path links");
    assert!(bmt.modifiers.contains_key("production_factory_max_efficiency_factor"));
    // referential integrity: every leads_to_tech resolves
    let mut dangling = 0;
    for t in techs.values() {
        for p in &t.paths {
            if !techs.contains_key(&p.leads_to) {
                dangling += 1;
            }
        }
    }
    assert_eq!(dangling, 0, "dangling leads_to_tech links");

    // tech categories exist in technology_tags
    let tt = std::fs::read_to_string(dir.join("common/technology_tags/00_technology.txt"))
        .unwrap()
        .to_ascii_lowercase();
    for t in techs.values() {
        for c in &t.categories {
            assert!(tt.contains(&c.to_ascii_lowercase()), "tech category {c} not in technology_tags");
        }
    }

    // ---- buildings
    let buildings = cw_world::typed::load_buildings(&dir.join("common/buildings")).unwrap();
    assert!(buildings.len() >= 10, "expected the building set, got {}", buildings.len());
    let infra = buildings.get("infrastructure").expect("infrastructure");
    assert_eq!(infra.base_cost, Some(6000.0));
    assert_eq!(infra.state_max, Some(5));
    assert!(!infra.provincial);
    // provincial buildings exist
    assert!(
        buildings.values().any(|b| b.provincial),
        "no provincial buildings parsed"
    );
    // S6 composed-family cross-check: production_speed_<building>_factor
    // must resolve for every building
    let fam = cw_modifier::ComposedFamilies::load(&dir).unwrap();
    let mut cw_mod = cw_modifier::Registry::new();
    for b in buildings.keys() {
        let composed = format!("production_speed_{b}_factor");
        assert!(
            cw_mod.resolve(&composed, &fam).is_some(),
            "S6 composed family does not resolve: {composed}"
        );
    }

    // tech modifier names resolve in the S6 registry (static or
    // composed). The differential CHARACTERIZES the non-modifier
    // scalar members: XP-cost fields (xp_boost_cost /
    // xp_research_bonus / xp_unlock_cost), sub_tech_index (sub-tech
    // ordering), and the sp_* family (special-project runtime
    // modifiers — S6's runtime registrar, session 33). Anything
    // outside those classes must resolve.
    let mut unresolved = Vec::new();
    let known_non_modifier = |m: &str| {
        m.starts_with("xp_") || m == "sub_tech_index" || m.starts_with("sp_")
            // BBA naval-support modifiers — used in shipped techs +
            // doctrines but present in NO definition file nor the
            // hardcoded 652: registered via the S6 RUNTIME registrar
            // (sub_1007eb3f0 family, session 33) — decompile-queued.
            || matches!(
                m,
                "naval_repair_support_factor"
                    | "naval_repair_support_value_factor"
                    | "naval_general_support_factor"
                    | "naval_general_support_value_factor"
                    // TT/TTBE resource modifiers shipped in
                    // common/technologies/industry.txt but present in
                    // NO loaded modifier definition file (engine
                    // hardcoded/runtime family, like sp_*).
                    | "energy_gain_factor"
                    | "local_resources_coal_factor"
            )
    };
    for t in techs.values() {
        for m in t.modifiers.keys() {
            if !known_non_modifier(m) && cw_mod.resolve(m, &fam).is_none() {
                unresolved.push((t.id.clone(), m.clone()));
            }
        }
    }
    assert!(unresolved.is_empty(), "unresolved tech modifiers: {unresolved:?}");
}
