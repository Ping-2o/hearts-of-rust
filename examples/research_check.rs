// Research-cost differential: every completed tech in a real save
// vs NTechnology.BASE_TECH_COST (110) × the tech file's
// `research_cost` coefficient.
//
// Usage: research_check <game-dir> <save.hoi4> [more saves...]
use cw_world::typed;
use hoi4tools::model::*;
use std::collections::BTreeMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let game = std::path::PathBuf::from(&args[1]);
    let techs = typed::load_technologies(&game.join("common/technologies"))
        .expect("load tech db");
    println!("tech db: {} technologies", techs.len());

    for path in &args[2..] {
        let doc = hoi4tools::main_helpers::load(path, None).unwrap();
        let mut exact = 0usize;
        let mut total = 0usize;
        let mut mismatches: Vec<String> = Vec::new();
        for country in doc.members(doc.root()) {
            if country.key.as_deref() != Some("countries") {
                continue;
            }
            for c in doc.members(country.idx) {
                let Some(tag) = c.key.clone() else { continue };
                for m in doc.members(c.idx) {
                    if m.key.as_deref() != Some("technology") {
                        continue;
                    }
                    for t in doc.members(m.idx) {
                        if t.key.as_deref() != Some("technologies") {
                            continue;
                        }
                        for tech in doc.members(t.idx) {
                            let Some(name) = tech.key.clone() else { continue };
                            let mut rp = None;
                            let mut date = None;
                            for d in doc.members(tech.idx) {
                                match d.key.as_deref() {
                                    Some("research_points") => {
                                        if let Val::F32(v) = d.val {
                                            rp = Some(v);
                                        }
                                    }
                                    Some("date") => {
                                        if let Val::I32(v) = d.val {
                                            date = Some(v);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(rp) = rp {
                                total += 1;
                                let expect = techs
                                    .get(&name)
                                    .map(|t| 110.0 * t.research_cost.unwrap_or(1.0));
                                match expect {
                                    Some(e) if (e - rp).abs() < 0.001 => exact += 1,
                                    Some(e) => {
                                        if mismatches.len() < 8 {
                                            mismatches.push(format!(
                                                "{tag} {name}: save {rp} vs 110×cost {e}"
                                            ));
                                        }
                                    }
                                    None => {
                                        if mismatches.len() < 8 {
                                            mismatches.push(format!(
                                                "{tag} {name}: NOT IN TECH DB (save {rp})"
                                            ));
                                        }
                                    }
                                }
                                let _ = date;
                            }
                        }
                    }
                }
            }
        }
        println!(
            "{}: {}/{} completed techs match 110×research_cost exactly",
            std::path::Path::new(path)
                .file_name()
                .unwrap()
                .to_string_lossy(),
            exact,
            total
        );
        for m in &mismatches {
            println!("  MISS {m}");
        }
        // slot shapes across the save
        let mut slots = BTreeMap::new();
        let mut n = 0usize;
        for country in doc.members(doc.root()) {
            if country.key.as_deref() != Some("countries") {
                continue;
            }
            for c in doc.members(country.idx) {
                for m in doc.members(c.idx) {
                    if m.key.as_deref() != Some("technology") {
                        continue;
                    }
                    for t in doc.members(m.idx) {
                        if t.key.as_deref() != Some("slots") {
                            continue;
                        }
                        for slot in doc.members(t.idx) {
                            let Some(tech) = slot.key.clone() else { continue };
                            let mut pf = None;
                            let mut usp = None;
                            for d in doc.members(slot.idx) {
                                match d.key.as_deref() {
                                    Some("points_factor") => {
                                        if let Val::F32(v) = d.val {
                                            pf = Some(v);
                                        }
                                    }
                                    Some("used_saved_points") => {
                                        if let Val::F32(v) = d.val {
                                            usp = Some(v);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            n += 1;
                            let key = format!(
                                "{tech} pf={} usp={}",
                                pf.unwrap_or(-1.0),
                                usp.unwrap_or(-1.0)
                            );
                            *slots.entry(key).or_insert(0usize) += 1;
                        }
                    }
                }
            }
        }
        println!("  slots in progress: {n}, distinct shapes:");
        let mut v: Vec<_> = slots.into_iter().collect();
        v.sort();
        v.reverse();
        for (k, c) in v.iter().take(12) {
            println!("    {c}× {k}");
        }
    }
}
