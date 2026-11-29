// Array-store differential: dump every `<name>^num` / `<name>^<i>`
// variable member from a real save — the engine's array model
// (numbered scoped variables, decompiled session 31) vs our executed
// history arrays.
//
// Usage: array_dump <save.hoi4> [prefix-filter]
use hoi4tools::model::*;
use std::collections::BTreeMap;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let filter = std::env::args().nth(2);
    let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    walk(&doc, doc.root(), String::new(), &filter, &mut out);
    for (scope, vars) in &out {
        println!("[{scope}]");
        for v in vars {
            println!("  {v}");
        }
    }
}

fn walk(doc: &Doc, i: u32, path: String, filter: &Option<String>, out: &mut BTreeMap<String, Vec<String>>) {
    for ci in doc.kids(i) {
        let c = &doc.nodes[ci];
        let key = doc.key_display(c);
        match c.lex {
            OPEN => {
                let p = match (&path, &key) {
                    (p, Some(k)) => format!("{p}.{k}"),
                    (p, None) => p.clone(),
                };
                walk(doc, ci as u32, p, filter, out);
            }
            F32 => {
                let Some(k) = key else { continue };
                if !k.contains('^') {
                    continue;
                }
                if let Some(f) = filter {
                    if !k.starts_with(f.as_str()) {
                        continue;
                    }
                }
                // session 32: F32 = 8-byte i64, CFixedPoint scale 1e5
                let raw = &doc.data[c.off as usize + 2..c.off as usize + 10];
                let x = i64::from_le_bytes(raw[0..8].try_into().unwrap());
                let v = x as f64 / 100_000.0;
                out.entry(path.clone()).or_default().push(format!("{k} = {v}"));
            }
            I32 => {
                let Some(k) = key else { continue };
                if !k.contains('^') {
                    continue;
                }
                if let Some(f) = filter {
                    if !k.starts_with(f.as_str()) {
                        continue;
                    }
                }
                let raw = &doc.data[c.off as usize + 2..c.off as usize + 6];
                let v = i32::from_le_bytes(raw.try_into().unwrap());
                out.entry(path.clone()).or_default().push(format!("{k} = {v}"));
            }
            _ => {}
        }
    }
}
