fn main() {
    let text = b"@tier1 = 20\nfocus = {\n\tid = f1\n\tcost = @tier1\n}\n";
    let parsed = cw_parser::text::parse(text, 0).unwrap();
    let doc = cw_parser::Doc {
        path: String::new(), data: text.to_vec(), nodes: parsed.nodes, strkeys: parsed.strkeys,
        binkeys: Vec::new(), fmt: cw_parser::Format::Text, start: 0,
        tokens: cw_tokens::Tokens::default(),
    };
    for m in doc.members(doc.root()) {
        println!("member key={:?} op={:?}", m.key, m.op);
        if m.key.is_none() { println!("  (annotation/element)"); }
    }
    // dive into focus
    let f = doc.members(doc.root()).find(|m| m.key.as_deref() == Some("focus")).unwrap();
    for c in doc.members(f.idx) {
        println!("  child key={:?} val={:?}", c.key, c.val);
    }
}
