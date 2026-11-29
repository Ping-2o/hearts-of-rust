// find all str members (key or value) matching a pattern inside one container path
use hoi4tools::model::*;
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let pat = std::env::args().nth(2).unwrap_or("GER_".into());
    let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
    // find GER country node
    let mut ger = 0;
    for ci in doc.kids(doc.root()) {
        let c = &doc.nodes[ci];
        if doc.key_display(c).as_deref() == Some("countries") { 
            for cj in doc.kids(ci as u32) {
                let cc = &doc.nodes[cj];
                if doc.key_display(cc).as_deref() == Some("GER") { ger = cj as u32; }
            }
        }
    }
    println!("GER node {ger}");
    walk(&doc, ger, 0, &pat);
}
fn walk(doc: &Doc, i: u32, d: u32, pat: &str) {
    if d > 3 { return; }
    for ci in doc.kids(i) {
        let c = &doc.nodes[ci];
        if c.lex == OPEN { walk(doc, ci as u32, d + 1, pat); continue; }
        if matches!(c.lex, QUOTED | UNQUOTED) {
            let raw = &doc.data[c.off as usize + 2..];
            let len = u16::from_le_bytes([raw[0], raw[1]]) as usize;
            let s = String::from_utf8_lossy(&raw[2..2+len]).to_string();
            if s.contains(pat) || (doc.key_display(c).unwrap_or_default()).contains(pat) {
                println!("d{d} {s} (key={:?})", doc.key_display(c).unwrap_or_default());
            }
        }
    }
}
