// Save-surface dump: the top-level + per-country member layout of a
// real save — the empirical schema for the save writer and the
// runtime state model (focus/research/production/events).
//
// Usage: save_surface <save.hoi4> [depth] [path-prefix-filter]
use hoi4tools::model::*;
use std::collections::BTreeMap;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let depth: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(2);
    let prefix = std::env::args().nth(3);
    let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
    println!("format: {:?}, {} nodes, {} bytes", doc.fmt, doc.nodes.len(), doc.data.len());
    let mut counts: BTreeMap<String, (u32, u32)> = BTreeMap::new(); // path -> (count, leaf-count)
    walk(&doc, doc.root(), 0, depth, &prefix, String::new(), &mut counts);
    for (p, (n, _l)) in &counts {
        println!("{p} × {n}");
    }
}

fn lexname(l: u16) -> &'static str {
    match l {
        OPEN => "C",
        CLOSE => "}",
        I32 => "i32",
        F32 => "f32",
        BOOL => "bool",
        QUOTED | UNQUOTED => "str",
        U32 => "u32",
        I64 => "i64",
        _ => "?",
    }
}

fn walk(doc: &Doc, i: u32, d: u32, max: u32, prefix: &Option<String>, path: String, out: &mut BTreeMap<String, (u32, u32)>) {
    if d > max {
        return;
    }
    for ci in doc.kids(i) {
        let c = &doc.nodes[ci];
        let key = doc.key_display(c).unwrap_or_else(|| "<bare>".into());
        let p = format!("{}.{}[{}]", path, key, lexname(c.lex));
        if let Some(f) = prefix {
            // recurse while the path is still a prefix-match candidate
            if !f.starts_with(p.as_str()) && !p.starts_with(f.as_str()) {
                continue;
            }
        }
        if c.lex == OPEN {
            let e = out.entry(p.clone()).or_insert((0, 0));
            e.0 += 1;
            walk(doc, ci as u32, d + 1, max, prefix, p, out);
        } else {
            let e = out.entry(p.clone()).or_insert((0, 0));
            e.0 += 1;
        }
    }
}
