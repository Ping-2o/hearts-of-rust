//! cw-script integration tests — the extracted surfaces against the
//! binary-derived data files.

use cw_script::{loc_member_index, scopes, KeywordKind, Registry};

#[test]
fn keyword_registry_sizes() {
    let r = Registry::load();
    // 527 effect + 556 trigger keyword registrations (data/effects.txt, data/triggers.txt)
    let e = r.len(KeywordKind::Effect);
    let t = r.len(KeywordKind::Trigger);
    println!("effects={e} triggers={t}");
    assert!((520..=535).contains(&e), "effect registry size {e}");
    assert!((550..=565).contains(&t), "trigger registry size {t}");
}

#[test]
fn known_keywords_resolve() {
    let r = Registry::load();
    // ground truth from the decompiled registration code:
    let k = r.by_name(KeywordKind::Effect, "add_political_power")
        .expect("add_political_power must be registered");
    assert_eq!(k.token, 0x301b);
    let k = r.by_name(KeywordKind::Effect, "load_focus_tree")
        .expect("load_focus_tree must be registered");
    assert_eq!(k.token, 0x3913);
    let k = r.by_name(KeywordKind::Effect, "create_country_leader")
        .expect("create_country_leader must be registered");
    assert_eq!(k.token, 0x28be);
    // triggers (found via their token immediates):
    let k = r.by_name(KeywordKind::Trigger, "always").expect("always");
    assert_eq!(k.token, 0x2bef);
    let k = r.by_name(KeywordKind::Trigger, "has_war").expect("has_war");
    assert_eq!(k.token, 0x3019);
}

#[test]
fn documentation_stripped_from_embedded_data() {
    let r = Registry::load();
    let k = r.by_name(KeywordKind::Effect, "create_country_leader").unwrap();
    assert!(
        k.doc.is_none(),
        "embedded keyword table must not include proprietary doc prose"
    );
}

#[test]
fn scope_members_and_loc_indices() {
    // decompiled ground truth (Country scope):
    assert_eq!(loc_member_index("Country", "GetName").map(|(_, i)| i), Some(0));
    assert_eq!(loc_member_index("Country", "GetLeader").map(|(_, i)| i), Some(10));
    assert_eq!(loc_member_index("Country", "GetRulingParty").map(|(_, i)| i), Some(11));
    // Ace scope (mod_init_func_8, machine-code-verified store pairs:
    // Owner head→0 in the head namespace; members GetName→0,
    // GetSurname→1, GetCallsign→2 in the member namespace):
    assert_eq!(loc_member_index("Ace", "GetSurname").map(|(_, i)| i), Some(1));
    // all scopes parse
    let s = scopes();
    assert!(s.len() >= 10, "expected >= 10 scope groups, got {}", s.len());
}
