// Dump the raw members (keys + values) of ONE container path in a
// save — schema forensics (depth-limited).
// Usage: save_vals <save.hoi4> <path> [max-depth]
//   path = dot-separated member keys from the root, e.g.
//          countries.GER.focus
use hoi4tools::model::*;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let want: Vec<String> = std::env::args()
        .nth(2)
        .unwrap()
        .split('.')
        .map(|s| s.to_string())
        .collect();
    if want == ["-"] {
        let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
        for ci in doc.kids(doc.root()) {
            let c = &doc.nodes[ci];
            let k = doc.key_display(c).unwrap_or_else(|| "<bare>".into());
            if c.lex == OPEN {
                println!("  {k} = {{ ({})", c.nkids);
            } else {
                println!("  {k} = {}", val_display(&doc, c));
            }
        }
        return;
    }
    if want == ["binkeys"] {
        let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
        let mut quoted = 0usize;
        let mut unquoted = 0usize;
        let mut other = 0usize;
        for (lex, raw) in doc.binkeys.iter() {
            match lex {
                0x000f => quoted += 1,
                0x0017 => unquoted += 1,
                _ => other += 1,
            }
        }
        println!("binkeys: {} total, quoted(0xf)={quoted}, unquoted(0x17)={unquoted}, other={other}", doc.binkeys.len());
        for (lex, raw) in doc.binkeys.iter().take(15) {
            println!("  0x{lex:04x} {:?}", String::from_utf8_lossy(raw));
        }
        return;
    }
    let maxd: u32 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(want.len() as u32 + 1);
    let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
    descend(&doc, doc.root(), &want, 0, maxd);
}

fn descend(doc: &Doc, i: u32, want: &[String], d: u32, maxd: u32) {
    if d >= maxd || want.is_empty() {
        dump(doc, i, want, d);
        return;
    }    let key = want[0].to_ascii_lowercase();
    for ci in doc.kids(i) {
        let c = &doc.nodes[ci];
        let k = doc.key_display(c).unwrap_or_default().to_ascii_lowercase();
        if k == key || (want[0] == "*" && c.lex == OPEN) {
            let rest = &want[1..];
            if rest.is_empty() {
                dump(doc, ci as u32, rest, d);
            } else {
                descend(doc, ci as u32, rest, d + 1, maxd);
            }
        }
    }
    eprintln!("(no match for '{}' at this level)", want[0]);
}

fn dump(doc: &Doc, i: u32, _rest: &[String], d: u32) {
    // if the matched node is a leaf, print IT
    let n = doc.nodes[i as usize];
    if n.lex != OPEN {
        let k = doc.key_display(&n).unwrap_or_else(|| "<bare>".into());
        println!("[depth {d}] node {i}: {k} = {}", val_display(doc, &n));
        return;
    }
    println!("[depth {d}] children of node {i}:");

    for ci in doc.kids(i) {
        let c = &doc.nodes[ci];
        let k = doc.key_display(c).unwrap_or_else(|| "<bare>".into());
        match c.lex {
            OPEN => println!("  {k} = {{"),
            CLOSE => println!("  }}"),
            _ => println!("  {k} = {}", val_display(doc, c)),
        }
    }
}

fn val_display(doc: &Doc, c: &Node) -> String {
    match c.lex {
        F32 => {
            let raw = &doc.data[c.off as usize + 2..c.off as usize + 10];
            let x = i64::from_le_bytes(raw[0..8].try_into().unwrap());
            format!("{} (raw {x})", x as f64 / 100_000.0)
        }
        I32 | U32 | I64 | U64 | F64 => {
            let n = match c.lex {
                I32 | U32 => 4,
                _ => 8,
            };
            let raw = &doc.data[c.off as usize + 2..c.off as usize + 2 + n];
            let v = if n == 4 {
                i32::from_le_bytes(raw[0..4].try_into().unwrap()) as i64
            } else {
                i64::from_le_bytes(raw[0..8].try_into().unwrap())
            };
            format!("{v}")
        }
        BOOL => {
            let raw = doc.data[c.off as usize + 2];
            format!("{}", raw != 0)
        }
        QUOTED | UNQUOTED => {
            let raw = &doc.data[c.off as usize + 2..];
            let len = u16::from_le_bytes([raw[0], raw[1]]) as usize;
            let s = String::from_utf8_lossy(&raw[2..2 + len]);
            format!("\"{s}\"")
        }
        other => format!("<lex 0x{other:x}>"),
    }
}
