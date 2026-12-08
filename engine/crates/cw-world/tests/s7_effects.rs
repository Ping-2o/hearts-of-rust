//! S7 top-effect sweep differentials (session 34): every shipped
//! `create_unit`, `add_building_construction` and
//! `add_equipment_to_stockpile` block across events/, common/ and
//! history/ validated against the S5 typed databases.
//!
//! * `create_unit`: the inline `division = "…"` string (the OOB
//!   division grammar — CCreateUnitEffect::Execute 0x100fe4de0)
//!   parses; `division_template` refs resolve against the OOB
//!   template UNION (session-17 finding) or same-file inline
//!   `division_template = {…}` definitions.
//! * `add_building_construction`: `type` resolves in the S5
//!   buildings db.
//! * `add_equipment_to_stockpile`: `type` resolves in the S5
//!   equipment catalog (archetypes included — the engine accepts
//!   archetype stockpiles).

use std::collections::BTreeSet;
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

/// Walk every .txt under the given dirs, parse, and invoke the
/// callback with (doc, member) for each matching top-of-member key.
fn sweep(root: &std::path::Path, dirs: &[&str], keys: &[&str], mut f: impl FnMut(&cw_parser::model::Doc, &cw_parser::reader::Member, &PathBuf)) {
    for d in dirs {
        let base = root.join(d);
        let mut stack = vec![base.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().map_or(true, |x| x != "txt") {
                    continue;
                }
                let Ok(doc) = cw_world::text_doc(&p) else { continue };
                // walk ALL container members recursively (effects
                // nest arbitrarily deep)
                fn walk(
                    doc: &cw_parser::model::Doc,
                    idx: u32,
                    keys: &[&str],
                    f: &mut impl FnMut(&cw_parser::model::Doc, &cw_parser::reader::Member, &PathBuf),
                    path: &PathBuf,
                ) {
                    for m in doc.members(idx) {
                        if let Some(k) = m.key.as_deref() {
                            let kl = k.to_ascii_lowercase();
                            if keys.contains(&kl.as_str()) {
                                f(doc, &m, path);
                            }
                        }
                        if let cw_parser::Val::Container(_) = m.val {
                            walk(doc, m.idx, keys, f, path);
                        }
                    }
                }
                walk(&doc, 0, keys, &mut f, &p);
            }
        }
    }
}

fn member_text(doc: &cw_parser::model::Doc, idx: u32, key: &str) -> Option<String> {
    for f in doc.members(idx) {
        if f.key.as_deref().map(|k| k.eq_ignore_ascii_case(key)).unwrap_or(false) {
            return match &f.val {
                cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) => Some(s.clone()),
                _ => None,
            };
        }
    }
    None
}

#[test]
fn s7_top_effects_resolve_against_s5_dbs() {
    let dir = require_game_dir!();

    // ---- the reference databases
    let buildings = cw_world::typed::load_buildings(&dir.join("common/buildings")).unwrap();
    let equipment = cw_world::typed::load_equipment(&dir.join("common/units/equipment")).unwrap();
    let mut template_union: BTreeSet<String> = BTreeSet::new();
    for oob in cw_world::load_oobs(&dir.join("history/units")).unwrap().values() {
        for t in &oob.templates {
            template_union.insert(t.name.to_ascii_lowercase());
        }
    }
    assert!(!template_union.is_empty(), "OOB template union loaded");
    // The ENGINE resolves create_unit templates against the
    // country's runtime template space (Execute decompile:
    // sub_10059fb60 collects existing templates): any template
    // defined by a prior effect counts. Statically = every
    // `division_template = { name = … }` block game-wide.
    sweep(&dir, &["events", "common", "history"], &["division_template"], |doc, m, _path| {
        if let cw_parser::Val::Container(_) = m.val {
            if let Some(n) = member_text(doc, m.idx, "name") {
                template_union.insert(n.to_ascii_lowercase());
            }
        }
    });
    eprintln!("global template definition space: {} names", template_union.len());

    // ---- create_unit sweep
    let mut blocks = 0usize;
    let mut with_template = 0usize;
    let mut unresolved: Vec<(String, String)> = Vec::new();
    let mut bad_strings = 0usize;
    sweep(
        &dir,
        &["events", "common", "history"],
        &["create_unit"],
        |doc, m, path| {
            blocks += 1;
            let cw_parser::Val::Container(_) = m.val else { return };
            // same-file inline template definitions — events/focus
            // files define their own `division_template = {…}`
            // blocks, NESTED arbitrarily deep (found by the sweep:
            // national_focus files carry them inside focus bodies)
            let mut inline: BTreeSet<String> = BTreeSet::new();
            fn collect_inline(
                doc: &cw_parser::model::Doc,
                idx: u32,
                out: &mut BTreeSet<String>,
            ) {
                for mm in doc.members(idx) {
                    if mm.key.as_deref().map(|k| k.eq_ignore_ascii_case("division_template")).unwrap_or(false) {
                        if let cw_parser::Val::Container(_) = mm.val {
                            if let Some(n) = member_text(doc, mm.idx, "name") {
                                out.insert(n.to_ascii_lowercase());
                            }
                        }
                    }
                    if let cw_parser::Val::Container(_) = mm.val {
                        collect_inline(doc, mm.idx, out);
                    }
                }
            }
            collect_inline(doc, 0, &mut inline);
            if let Some(div) = member_text(doc, m.idx, "division") {
                let parsed = cw_world::parse_division_string_public(&div);
                if parsed.is_none() {
                    bad_strings += 1;
                    eprintln!("unparseable division string in {}: {div}", path.display());
                } else {
                    let (name, template, _e, _q) = parsed.unwrap();
                    let _ = name;
                    if let Some(t) = template {
                        with_template += 1;
                        let tl = t.to_ascii_lowercase();
                        if !template_union.contains(&tl) {
                            unresolved.push((path.display().to_string(), t));
                        }
                    }
                }
            }
        },
    );
    eprintln!(
        "create_unit: {blocks} blocks, {with_template} with division_template, {bad_strings} unparseable strings, {} unresolved",
        unresolved.len()
    );
    assert!(blocks > 100, "expected a large create_unit sweep, got {blocks}");
    assert_eq!(bad_strings, 0, "some division strings failed to parse");
    // Some shipped refs point at templates defined NOWHERE in the game
    // files (e.g. zz_debug_effects.txt's nightly-test blocks, and
    // indonesia.txt's "Communist Revolutionary Division"). The ENGINE
    // tolerates this: CCreateUnitEffect::Execute's fake-unit fallback
    // picks a random EXISTING template when the ref is missing
    // (sub_10059fb60, "no existing templates for creating fake units").
    // We tolerate exactly those, but flag anything that looks like OUR
    // lookup/parsing bug: a ref that is not an exact match yet
    // normalizes onto a template that DOES exist.
    let normalize = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let normalized_known: BTreeSet<String> = template_union.iter().map(|t| normalize(t)).collect();
    let mut suspicious: Vec<(String, String)> = Vec::new();
    let mut legitimately_missing: Vec<(String, String)> = Vec::new();
    for (p, t) in &unresolved {
        if normalized_known.contains(&normalize(t)) {
            suspicious.push((p.clone(), t.clone()));
        } else {
            legitimately_missing.push((p.clone(), t.clone()));
        }
    }
    for (p, t) in &legitimately_missing {
        eprintln!(
            "legitimately missing division_template (engine fake-unit fallback): {t:?} <- {p}"
        );
    }
    assert!(
        suspicious.is_empty(),
        "division_template refs that normalize onto a known template (likely lookup bug): {suspicious:?}"
    );
    // Sanity cap: a big jump means new dangling refs or a collector
    // regression, not just shipped-data drift.
    assert!(
        legitimately_missing.len() <= 16,
        "unexpectedly many dangling division_template refs ({}): {legitimately_missing:?}",
        legitimately_missing.len()
    );

    // ---- add_building_construction sweep
    let mut b_blocks = 0usize;
    let mut b_unresolved: Vec<(String, String)> = Vec::new();
    sweep(
        &dir,
        &["events", "common", "history"],
        &["add_building_construction"],
        |doc, m, path| {
            b_blocks += 1;
            let cw_parser::Val::Container(_) = m.val else { return };
            let typ = member_text(doc, m.idx, "type")
                .or_else(|| member_text(doc, m.idx, "building"));
            if let Some(t) = typ {
                if !buildings.contains_key(&t.to_ascii_lowercase()) {
                    b_unresolved.push((path.display().to_string(), t));
                }
            }
        },
    );
    eprintln!("add_building_construction: {b_blocks} blocks, {} unresolved", b_unresolved.len());
    assert!(b_blocks > 500, "expected a large sweep, got {b_blocks}");
    assert!(
        b_unresolved.is_empty(),
        "building types not in the S5 db: {b_unresolved:?}"
    );

    // ---- add_equipment_to_stockpile sweep
    let mut e_blocks = 0usize;
    let mut e_unresolved: Vec<(String, String)> = Vec::new();
    // The equipment resolution space beyond the static db — three
    // engine classes (characterized by this sweep):
    // * designer-generated VARIANTS: the NSB/BBA tank & plane
    //   designers emit names like `<...>_airframe_<N>` /
    //   `<...>_chassis_<N>` / `cv_<...>` at runtime;
    // * `var:`-prefixed refs resolve through the scopedvariable
    //   resolver (sub_1009300c0, session-30 evidence);
    // * the legacy `CAS_equipment_1` (dangling in shipped focus/
    //   decision files; the engine's stockpile is a no-op for
    //   unknown types).
    let runtime_or_ref = |t: &str| {
        t.starts_with("var:")
            || t.contains("_airframe")
            || t.contains("_chassis_")
            || t.contains("_hull_")
            || t.starts_with("cv_")
            || t == "cas_equipment_1"
    };
    sweep(
        &dir,
        &["events", "common", "history"],
        &["add_equipment_to_stockpile"],
        |doc, m, path| {
            e_blocks += 1;
            let cw_parser::Val::Container(_) = m.val else { return };
            let typ = member_text(doc, m.idx, "type");
            if let Some(t) = typ {
                let tl = t.to_ascii_lowercase();
                if !equipment.contains_key(&tl) && !runtime_or_ref(&tl) {
                    e_unresolved.push((path.display().to_string(), t));
                }
            }
        },
    );
    eprintln!("add_equipment_to_stockpile: {e_blocks} blocks, {} unresolved", e_unresolved.len());
    assert!(e_blocks > 300, "expected a large sweep, got {e_blocks}");
    assert!(
        e_unresolved.is_empty(),
        "equipment types not in the S5 db or the characterized classes: {e_unresolved:?}"
    );
}

#[test]
fn s7_executor_records_new_effects() {
    // Executor-level oracle: DEN 1936 ships
    // add_equipment_to_stockpile (train_equipment_1 x7) and POL's
    // history exercises building construction? — check what the
    // executed 1936 state records.
    let dir = require_game_dir!();
    let mut w = cw_world::World::load(&dir).unwrap();
    w.execute_start_state(&cw_world::ExecConfig::default()).unwrap();

    // equipment stockpile records exist and reference real types
    let equipment = cw_world::typed::load_equipment(&dir.join("common/units/equipment")).unwrap();
    let mut total = 0i64;
    for c in w.countries.values() {
        let Some(st) = c.state.as_ref() else { continue };
        for (t, n) in &st.equipment_stockpile {
            assert!(equipment.contains_key(t), "unknown equipment type {t} (country {})", c.tag);
            total += n;
        }
    }
    // DEN's train stockpile is in there
    let den = w.countries.get("DEN").and_then(|c| c.state.as_ref());
    assert_eq!(
        den.unwrap().equipment_stockpile.get("train_equipment_1"),
        Some(&7),
        "DEN trains at 1936"
    );
    assert!(total >= 7);

    // building construction records validate against the S5 db
    let buildings = cw_world::typed::load_buildings(&dir.join("common/buildings")).unwrap();
    let mut n_bc = 0usize;
    for c in w.countries.values() {
        let Some(st) = c.state.as_ref() else { continue };
        for b in &st.building_construction {
            n_bc += 1;
            if let Some(name) = &b.building {
                assert!(
                    buildings.contains_key(&name.to_ascii_lowercase()),
                    "unknown building {name} (country {})",
                    c.tag
                );
            }
        }
    }
    eprintln!("executor building_construction records: {n_bc}");

    // create_unit records: history execution exercises them; events
    // don't (event db is not executed) — assert the field parses
    // wherever present
    let mut n_cu = 0usize;
    for c in w.countries.values() {
        let Some(st) = c.state.as_ref() else { continue };
        for u in &st.created_units {
            n_cu += 1;
            if let Some(t) = &u.division_template {
                assert!(!t.is_empty());
            }
        }
    }
    eprintln!("executor create_unit records: {n_cu}");
}
