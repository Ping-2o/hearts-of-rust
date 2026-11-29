// Gap census: the residue classes from the reward_census —
// (a) what triggers/effects live INSIDE tag-scope blocks
//     (GER = {…}) in reward/event if-limits;
// (b) `else`/`else_if` occurrences by depth;
// (c) what effects live INSIDE random-state iterator blocks.
use std::collections::BTreeMap;

fn is_tag(k: &str) -> bool {
    k.len() == 3 && k.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

#[allow(clippy::too_many_arguments)]
fn walk(
    doc: &cw_parser::Doc,
    idx: u32,
    depth: u32,
    mode_tag: bool,
    mode_rand: bool,
    tag_inner: &mut BTreeMap<String, usize>,
    rand_inner: &mut BTreeMap<String, usize>,
    else_hits: &mut BTreeMap<String, usize>,
) {
    for m in doc.members(idx) {
        let key = m.key.clone().unwrap_or_default();
        let kl = key.to_ascii_lowercase();
        if mode_tag {
            *tag_inner.entry(kl.clone()).or_default() += 1;
        }
        if mode_rand {
            *rand_inner.entry(kl.clone()).or_default() += 1;
        }
        if (kl == "else" || kl == "else_if") && depth <= 6 {
            *else_hits.entry(format!("depth {depth}")).or_default() += 1;
        }
        if matches!(m.val, cw_parser::model::Val::Container(_)) {
            let this_tag = mode_tag || is_tag(&key);
            let this_rand = mode_rand
                || matches!(
                    kl.as_str(),
                    "random_owned_controlled_state"
                        | "random_core_state"
                        | "random_state"
                        | "every_owned_state"
                );
            walk(doc, m.idx, depth + 1, this_tag, this_rand, tag_inner, rand_inner, else_hits);
        }
    }
}

fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let p = std::path::Path::new(&dir);
    let (_fdb, fdocs) = cw_world::load_focus_db_with_docs(p).unwrap();
    let (_edb, edocs) = cw_world::load_event_db_with_docs(p).unwrap();
    let mut tag_inner = BTreeMap::new();
    let mut rand_inner = BTreeMap::new();
    let mut else_hits = BTreeMap::new();
    for doc in fdocs.iter().chain(edocs.iter()) {
        walk(doc, 0, 0, false, false, &mut tag_inner, &mut rand_inner, &mut else_hits);
    }
    println!("== triggers/effects inside TAG-scope blocks (GER = {{…}}) ==");
    let mut v: Vec<_> = tag_inner.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in v.iter().take(22) {
        println!("  {k}: {n}");
    }
    println!("== effects inside random-state iterator blocks ==");
    let mut v: Vec<_> = rand_inner.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in v.iter().take(16) {
        println!("  {k}: {n}");
    }
    println!("== else/else_if by depth ==");
    for (k, n) in &else_hits {
        println!("  {k}: {n}");
    }
}
