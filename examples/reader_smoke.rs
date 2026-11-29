//! Reader-API smoke test on a real save: iterate every container's
//! members once (the GetToken view) to prove the API walks the whole
//! 8M-node arena without desync.
use hoi4tools::main_helpers::load;
fn main() {
    let path = std::env::args().nth(1).expect("usage: reader_smoke <save>");
    let doc = load(&path, None).expect("parse");
    let (mut containers, mut members, mut elems, mut eq, mut other) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for i in 0..doc.nodes.len() {
        if doc.nodes[i].lex == hoi4tools::model::OPEN {
            containers += 1;
            for m in doc.members(i as u32) {
                members += 1;
                if m.op == hoi4tools::reader::Op::Equal { eq += 1 } else { other += 1 }
            }
            elems += doc.elements(i as u32).count() as u64;
        }
    }
    println!("containers={containers} members={members} (op=={eq}, op!={other}) elements={elems}");
}
