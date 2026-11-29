//! Integration tests against real and synthetic Clausewitz files.

use hoi4tools::binary;
use hoi4tools::main_helpers::{load, splice};
use hoi4tools::model::*;
use hoi4tools::path::resolve;
use hoi4tools::text;
use hoi4tools::tokens::Tokens;

fn pr_path() -> std::path::PathBuf {
    std::env::var("HOI4_PROFILE")
        .or_else(|_| std::env::var("HOI4_PR"))
        .map(Into::into)
        .unwrap_or_else(|_| "tests/data/career_profile.pr".into())
}

/// Embedded tokens when locally present, or a minimal synthetic token table
/// so synthetic binary tests run on clean checkouts without `data/hoi4_tokens.txt`.
fn test_tokens() -> Tokens {
    let t = Tokens::embedded();
    if t.len() > 0 {
        t
    } else {
        Tokens::parse("0x000b id\n0x0019 dir\n0x001a second\n0x001b flag\n0x2d49 countries\n")
    }
}

fn doc_from_binary(data: Vec<u8>, nodes: Vec<Node>, binkeys: Vec<(u16, Vec<u8>)>) -> Doc {
    Doc {
        path: "synth".into(),
        data,
        nodes,
        strkeys: Vec::new(),
        binkeys,
        fmt: Format::PrBinary,
        start: 0,
        tokens: test_tokens(),
    }
}

// ---------------------------------------------------------------------------
// Builder (save writer)
// ---------------------------------------------------------------------------

#[test]
fn builder_save_roundtrip() {
    let mut b = binary::Builder::new(test_tokens());
    b.str(Some("player"), "GER");
    b.str(Some("ideology"), "fascism");
    b.i32(Some("date"), 60_806_849);
    b.bool(Some("tutorial"), false);
    b.i32(Some("save_version"), 30);
    b.open(Some("countries"));
    b.open(Some("GER")); // dynamic tag → QUOTED string key
    b.open(Some("focus"));
    b.str(Some("completed"), "GER_remilitarize_the_rhineland");
    b.str(Some("completed"), "GER_anschluss");
    b.str(Some("current"), "GER_danzig_or_war");
    b.f32(Some("progress"), 10.0);
    b.bool(Some("paused"), false);
    b.close();
    b.open(Some("politics"));
    b.str(Some("ruling_party"), "fascism");
    b.f32(Some("political_power"), 1419.40304);
    b.i32(Some("last_election"), 60_734_592);
    b.i32(Some("election_frequency"), 48);
    b.bool(Some("elections_allowed"), false);
    b.open(Some("ideas"));
    b.bare(None, "war_economy");
    b.bare(None, "ger_rosenberg");
    b.close();
    b.close();
    b.close();
    b.close();
    b.f32(Some("average_major_ic"), 215.0);
    let bytes = b.to_bytes();

    // on-disk grammar: magic + body
    assert_eq!(&bytes[..7], b"HOI4bin");

    // parse back with the real parser
    let out = binary::parse(&bytes, 7).expect("built save parses");
    assert_eq!(out.end, bytes.len());
    let doc = doc_from_binary(bytes.clone(), out.nodes, out.binkeys);
    let doc = Doc { fmt: Format::SaveBinary, start: 7, ..doc };

    // byte-perfect re-encode of the BUILT tree
    assert_eq!(binary::serialize(&doc), bytes);

    // structural readback via the reader API
    let player = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("player"))
        .expect("player member");
    assert_eq!(doc.plain(player.idx), "GER");
    let countries = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("countries"))
        .expect("countries container");
    let ger = doc
        .members(ger_idx(&doc, countries.idx))
        .find(|m| m.key.as_deref() == Some("GER"))
        .expect("GER string-keyed member");
    let focus = doc
        .members(ger.idx)
        .find(|m| m.key.as_deref() == Some("focus"))
        .expect("focus container");
    let mut completed = 0;
    let mut current = None;
    let mut progress = None;
    for m in doc.members(focus.idx) {
        match m.key.as_deref() {
            Some("completed") => completed += 1,
            Some("current") => current = Some(doc.plain(m.idx)),
            Some("progress") => progress = Some(doc.plain(m.idx)),
            _ => {}
        }
    }
    assert_eq!(completed, 2);
    assert_eq!(current.as_deref(), Some("GER_danzig_or_war"));
    assert_eq!(progress.as_deref(), Some("10"));
    // the string-keyed member is a QUOTED binkey
    let ger_node = doc.nodes[ger.idx as usize];
    assert_ne!(ger_node.key & BINKEY, 0, "GER key must be a string key");
    let binkey = &doc.binkeys[(ger_node.key & !BINKEY) as usize];
    assert_eq!(binkey.0, 0x000F, "string keys use QUOTED (empirical: 389,052 of 478,253)");
    assert_eq!(binkey.1, b"GER");
}

/// `Doc::members` skips bare elements; tags are keyed members.
fn ger_idx(_doc: &Doc, countries: u32) -> u32 {
    countries
}


// ---------------------------------------------------------------------------
#[test]
fn tokens_embedded_loads() {
    let t = Tokens::embedded();
    // lexeme ids (0x0001 EQUAL etc.) are not token-table entries: fallback
    assert_eq!(t.name_or_hex(0x0001), "0x0001");
    assert_eq!(t.name_or_hex(0xABCD), "0xabcd");
    if t.len() == 0 {
        eprintln!("skipping full embedded token assertions: no local data/hoi4_tokens.txt");
        let synth = Tokens::parse("0x2789 sample_tok\n0x445d rangers\n");
        assert_eq!(synth.len(), 2);
        assert_eq!(synth.get(0x445d), Some("rangers"));
        assert_eq!(synth.id_of("rangers"), Some(0x445d));
        return;
    }
    assert!(t.len() > 10_000, "expected >10k tokens, got {}", t.len());
    // ids observed in the real tokens file
    assert_eq!(t.get(0x2789), Some("additional_collateral_damage"));
    assert_eq!(t.get(0x40bc), Some("unlocked_subunits"));
    assert_eq!(t.get(0x445d), Some("rangers"));
    assert!(t.id_of("rangers").is_some());
}

// ---------------------------------------------------------------------------
// Binary format: synthetic doc
// ---------------------------------------------------------------------------
fn synth_binary() -> Vec<u8> {
    let mut b = Vec::new();
    let member = |b: &mut Vec<u8>, key: u16, val: &[u8]| {
        b.extend_from_slice(&key.to_le_bytes());
        b.extend_from_slice(&EQUAL.to_le_bytes());
        b.extend_from_slice(val);
    };
    // id="GER"
    let mut v = QUOTED.to_le_bytes().to_vec();
    v.extend_from_slice(&3u16.to_le_bytes());
    v.extend_from_slice(b"GER");
    member(&mut b, 0x000b, &v);
    // count=42 (I32)
    let mut v = I32.to_le_bytes().to_vec();
    v.extend_from_slice(&42i32.to_le_bytes());
    member(&mut b, 0x0019, &v);
    // data={ flag=yes }  (container)
    b.extend_from_slice(&0x001au16.to_le_bytes());
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&OPEN.to_le_bytes());
    let mut v = BOOL.to_le_bytes().to_vec();
    v.push(1);
    member(&mut b, 0x001b, &v);
    b.extend_from_slice(&CLOSE.to_le_bytes());
    // bare array element: 7 (U32)
    b.extend_from_slice(&U32.to_le_bytes());
    b.extend_from_slice(&7u32.to_le_bytes());
    b
}

#[test]
fn binary_synthetic_parse_and_roundtrip() {
    let data = synth_binary();
    let out = binary::parse(&data, 0).expect("parse");
    let nodes = &out.nodes;
    assert_eq!(out.end, data.len(), "must consume the whole buffer");
    assert_eq!(nodes.len(), 6); // root + 4 items + 1 nested

    // root has 4 children
    assert_eq!(nodes[0].nkids, 4);

    // first member: key=0x000b, QUOTED "GER"
    let n = &nodes[1];
    assert_eq!(n.key, 0x000b);
    assert_eq!(n.lex, QUOTED);
    assert_eq!(&data[(n.off + 4) as usize..(n.off + n.len) as usize], b"GER");

    // container child: BOOL yes
    let cont = &nodes[3];
    assert_eq!(cont.lex, OPEN);
    assert_eq!(cont.nkids, 1);
    let flag = &nodes[4];
    assert_eq!(flag.key, 0x001b);
    assert_eq!(data[(flag.off + 2) as usize], 1);

    // bare element: U32 7
    let bare = &nodes[5];
    assert_eq!(bare.key, NONE);
    assert_eq!(bare.lex, U32);

    // full-document round trip through the serializer
    let doc = doc_from_binary(data.clone(), out.nodes, out.binkeys);
    let rt = binary::serialize(&doc);
    assert_eq!(rt, data, "round-trip must be byte-perfect");
}

// ---------------------------------------------------------------------------
// Binary format: STRING KEYS (the HOI4 save quirk)
// ---------------------------------------------------------------------------
/// `countries = { "GER" = { id=1 } "0" = 5 }` — string keys including the
/// critical length-1 case, where the string's length prefix (0x0001) is
/// byte-identical to EQUAL.
#[test]
fn binary_string_keys_parse_roundtrip_and_resolve() {
    let mut b = Vec::new();
    // countries = {
    b.extend_from_slice(&0x2d49u16.to_le_bytes());
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&OPEN.to_le_bytes());
    // "GER" = { id = 1 }
    b.extend_from_slice(&QUOTED.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes());
    b.extend_from_slice(b"GER");
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&OPEN.to_le_bytes());
    b.extend_from_slice(&0x000bu16.to_le_bytes());
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&U32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&CLOSE.to_le_bytes());
    // "0" = 5   (length-1 string key!)
    b.extend_from_slice(&QUOTED.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.push(b'0');
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&U32.to_le_bytes());
    b.extend_from_slice(&5u32.to_le_bytes());
    // }
    b.extend_from_slice(&CLOSE.to_le_bytes());

    let out = binary::parse(&b, 0).expect("parse with string keys");
    assert_eq!(out.end, b.len(), "must consume the whole buffer");
    let doc = doc_from_binary(b.clone(), out.nodes, out.binkeys);

    // countries container has exactly 2 children (the string-keyed members)
    let countries = resolve(&doc, "countries").expect("countries resolves");
    assert_eq!(doc.nodes[countries as usize].nkids, 2);

    // resolve through the string keys
    let v = resolve(&doc, r#"countries."GER".id"#).expect(r#"countries."GER".id resolves"#);
    assert_eq!(doc.plain(v), "1");
    let v = resolve(&doc, r#"countries."0""#).expect(r#"countries."0" resolves"#);
    assert_eq!(doc.plain(v), "5");

    // byte-perfect round trip (string keys re-emitted from raw arena bytes)
    let rt = binary::serialize(&doc);
    assert_eq!(rt, b, "string-keyed doc must round-trip byte-perfect");
}

// ---------------------------------------------------------------------------
// Binary format: real career profile
// ---------------------------------------------------------------------------
#[test]
fn pr_roundtrip_byte_perfect() {
    let p = pr_path();
    if !p.exists() {
        eprintln!("skipping: no .pr test file at {}", p.display());
        return;
    }
    let doc = load(p.to_str().unwrap(), None).expect("parse .pr");
    assert_eq!(doc.fmt, Format::PrBinary);
    let rt = binary::serialize(&doc);
    assert_eq!(rt, doc.data, "real .pr must round-trip byte-perfect");
}

#[test]
fn pr_paths_resolve() {
    let p = pr_path();
    if !p.exists() {
        eprintln!("skipping: no .pr test file at {}", p.display());
        return;
    }
    if Tokens::embedded().len() == 0 {
        eprintln!("skipping: no embedded token table for named .pr path resolution");
        return;
    }
    let doc = load(p.to_str().unwrap(), None).expect("parse .pr");
    // paths documented in hoi4_pr_editor.py
    let ok = resolve(&doc, "base_game_stats").is_ok();
    assert!(ok, "base_game_stats should resolve in a career profile");
    let v = resolve(&doc, "base_game_stats.data[0].first.most_factories_built");
    assert!(v.is_ok(), "documented example path must resolve");
}

// ---------------------------------------------------------------------------
// Text format
// ---------------------------------------------------------------------------
fn synth_text() -> Vec<u8> {
    b"id=\"GER\"\ncount=42\ndata={ flag=yes name=\"x\\\"y\" }\n5\n".to_vec()
}

#[test]
fn text_parse_and_paths() {
    let data = synth_text();
    let out = text::parse(&data, 0).expect("parse text");
    assert_eq!(out.end, data.len());
    let doc = Doc {
        path: "synth.txt".into(),
        data: data.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    assert_eq!(doc.nodes[0].nkids, 4);

    let id = resolve(&doc, "id").expect("id resolves");
    assert_eq!(doc.plain(id), "GER");

    let count = resolve(&doc, "count").expect("count resolves");
    assert_eq!(doc.plain(count), "42");

    let name = resolve(&doc, "data.name").expect("data.name resolves");
    assert_eq!(doc.plain(name), "x\"y", "escapes must be decoded");

    let bare = resolve(&doc, "[0]").expect("bare element [0]");
    assert_eq!(doc.plain(bare), "5");

    let flag = resolve(&doc, "data.flag").expect("data.flag resolves");
    assert_eq!(doc.plain(flag), "yes");
}

/// Engine-faithful comment handling: `#`, `;` and `!` each start a
/// line comment (decompiled text lexer sub_1029ac340, switch cases
/// 0/2/0x1a — see analysis/decomp/parser/0x1029ac340__Lexer_TextTokenizer.md).
#[test]
fn text_line_comments_all_three_markers() {
    let data = b"# header comment\n\
                 id=\"GER\"\n\
                 ; semicolon comment\n\
                 ! bang comment\n\
                 count=42 # trailing comment\n\
                 data={ flag=yes }\n\
                 5\n"
        .to_vec();
    let out = text::parse(&data, 0).expect("parse text with comments");
    assert_eq!(out.end, data.len());
    let doc = Doc {
        path: "c.txt".into(),
        data: data.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    assert_eq!(doc.nodes[0].nkids, 4, "comments must not become nodes");
    let v = resolve(&doc, "id").expect("id resolves");
    assert_eq!(doc.plain(v), "GER");
    let v = resolve(&doc, "count").expect("count resolves");
    assert_eq!(doc.plain(v), "42");
    let v = resolve(&doc, "data.flag").expect("data.flag resolves");
    assert_eq!(doc.plain(v), "yes");
    let v = resolve(&doc, "[0]").expect("bare element survives");
    assert_eq!(doc.plain(v), "5");
}

/// Engine-faithful operators: `>`, `<` and `?=` are not in ordinary
/// HOI4 data; the engine reader accepts `key > { … }` / `key < { … }`
/// (GetToken operators 0x1d3/0x1d4) and reads the value like `=`.
#[test]
fn text_collection_operators() {
    let data = b"foo > { a b }\nbar < { c }\nbaz = { d }\n".to_vec();
    let out = text::parse(&data, 0).expect("parse");
    let doc = Doc {
        path: "op.txt".into(),
        data: data.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    assert_eq!(doc.nodes[0].nkids, 3);
    for key in ["foo", "bar", "baz"] {
        let v = resolve(&doc, key).expect("key resolves");
        let n = &doc.nodes[v as usize];
        assert_eq!(n.lex, OPEN, "{key} must own a container value");
        assert!(n.nkids >= 1, "{key} container must keep its elements");
    }
    assert_eq!(doc.plain(resolve(&doc, "foo[0]").unwrap()), "a");
    assert_eq!(doc.plain(resolve(&doc, "bar[0]").unwrap()), "c");
}

/// Engine-faithful reader API (GetToken protocol): members iterate
/// as (key, op, value) triples with the engine's operator lexemes;
/// '@'-annotation members are discarded (engine SkipAnnotation).
#[test]
fn reader_api_members_and_operators() {
    use hoi4tools::reader::{Op, Member};

    // text document exercising all three operators + an annotation
    let data = b"@hidden = yes\nfoo = 1\nbar > { a b }\nbaz < { c }\n".to_vec();
    let out = text::parse(&data, 0).expect("parse");
    let doc = Doc {
        path: "r.txt".into(),
        data: data.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    let root = doc.root();
    let members: Vec<Member> = doc.members(root).collect();
    assert_eq!(members.len(), 3, "'@hidden' must be discarded");
    assert_eq!(members[0].key.as_deref(), Some("foo"));
    assert_eq!(members[0].op, Op::Equal);
    assert_eq!(members[1].key.as_deref(), Some("bar"));
    assert_eq!(members[1].op, Op::GreaterThan);
    assert!(members[1].is_container());
    assert_eq!(members[2].key.as_deref(), Some("baz"));
    assert_eq!(members[2].op, Op::LessThan);
    // elements() walks bare children of the `bar` container
    let bar = members[1].idx;
    let elems: Vec<_> = doc.elements(bar).map(|m| doc.plain(m.idx)).collect();
    assert_eq!(elems, vec!["a", "b"]);

    // binary document: members always carry EQUAL
    let bdata = synth_binary();
    let bout = binary::parse(&bdata, 0).expect("parse");
    let bdoc = doc_from_binary(bdata.clone(), bout.nodes, bout.binkeys);
    let bm: Vec<Member> = bdoc.members(bdoc.root()).collect();
    assert!(bm.iter().all(|m| m.op == Op::Equal));
}

/// Engine-faithful bareword terminators: `#` mid-line starts a
/// comment even directly after a value (engine: word ends at '#',
/// comment runs to '\n').
#[test]
fn text_bareword_terminates_at_hash_comment() {
    let data = b"foo=bar#comment\nbaz=2\n".to_vec();
    let out = text::parse(&data, 0).expect("parse");
    let doc = Doc {
        path: "t.txt".into(),
        data: data.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    let v = resolve(&doc, "foo").expect("foo resolves");
    assert_eq!(doc.plain(v), "bar", "'#' must end the bareword, not join it");
    let v = resolve(&doc, "baz").expect("baz resolves");
    assert_eq!(doc.plain(v), "2");
}

#[test]
fn text_save_roundtrip() {
    let raw = b"HOI4txt\nplayer=\"GER\"\nideology=fascism\nsave_version=30\ncountries={\n\tGER={\n\t\tpolitical_power=125.5\n\t\truling_party=fascism\n\t}\n}\n".to_vec();
    assert_eq!(Format::sniff(&raw), (Format::Text, 7));
    let out = text::parse(&raw, 7).expect("parse HOI4txt save");
    assert_eq!(out.end, raw.len());
    let mut doc = Doc {
        path: "synth_save.hoi4".into(),
        data: raw.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 7,
        tokens: test_tokens(),
    };
    assert_eq!(doc.plain(resolve(&doc, "player").unwrap()), "GER");
    assert_eq!(doc.plain(resolve(&doc, "save_version").unwrap()), "30");
    assert_eq!(
        doc.plain(resolve(&doc, "countries.GER.political_power").unwrap()),
        "125.5"
    );
    let pp = resolve(&doc, "countries.GER.political_power").unwrap();
    apply_edit(&mut doc, pp, "250.0").expect("edit political_power");
    assert_eq!(&doc.data[..7], b"HOI4txt");
    let out2 = text::parse(&doc.data, 7).expect("re-parse edited HOI4txt save");
    assert_eq!(out2.end, doc.data.len());
    assert_eq!(
        doc.plain(resolve(&doc, "countries.GER.political_power").unwrap()),
        "250.0"
    );
}

#[test]
fn text_set_splice_is_surgical() {
    let data = synth_text();
    let out = text::parse(&data, 0).expect("parse text");
    let doc = Doc {
        path: "synth.txt".into(),
        data: data.clone(),
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    let idx = resolve(&doc, "count").expect("count resolves");
    let node = doc.nodes[idx as usize];
    let new = text::encode_value(node.lex, "43").expect("encode");
    let spliced = splice(&doc, node.off, node.len, &new);
    // only the value's bytes change; everything else stays identical
    assert_eq!(&spliced[..node.off as usize], &data[..node.off as usize]);
    assert_eq!(
        &spliced[(node.off as usize + new.len())..],
        &data[(node.off + node.len) as usize..]
    );
    assert_eq!(spliced.len(), data.len());

    // re-parse proves the edit keeps the file valid
    let out2 = text::parse(&spliced, 0).expect("re-parse after edit");
    assert_eq!(out2.end, spliced.len());
    let doc2 = Doc {
        path: "synth2.txt".into(),
        data: spliced,
        nodes: out2.nodes,
        strkeys: out2.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    assert_eq!(
        doc2.plain(resolve(&doc2, "count").unwrap()),
        "43",
        "edited value must read back"
    );
}

#[test]
fn binary_set_splice_is_surgical() {
    let data = synth_binary();
    let out = binary::parse(&data, 0).expect("parse");
    let doc = doc_from_binary(data.clone(), out.nodes, out.binkeys);
    let idx = resolve(&doc, "0x0019").expect("member by raw id resolves");
    let node = doc.nodes[idx as usize];
    assert_eq!(node.lex, I32);
    let new = binary::encode_scalar_payload(I32, "43").expect("encode");
    assert_eq!(new.len(), 4, "I32 payload is 4 bytes");
    // payload-level splice: lexeme id is preserved verbatim
    let spliced = splice(&doc, node.off + 2, 4, &new);
    assert_eq!(spliced.len(), data.len());
    // round-trip of the edited file must still be byte-perfect
    let out2 = binary::parse(&spliced, 0).expect("re-parse after edit");
    assert_eq!(out2.end, spliced.len());
    let doc2 = doc_from_binary(spliced.clone(), out2.nodes, out2.binkeys);
    assert_eq!(binary::serialize(&doc2), spliced);
    assert_eq!(doc2.plain(idx), "43");
}

/// F32 (lexeme 0x000d) carries an **8-byte** payload in HOI4 binary data
/// (ENGINE-VERIFIED: CBinLexer::advance, sub_1029ad190 case token==0xD,
/// reads 8 bytes): a plain i64 = the CFixedPoint value × 100,000
/// (scale 1e5, 5 decimals — see F32_PAYLOAD_RESOLUTION.md).
#[test]
fn binary_f32_eight_byte_payload() {
    let mut b = Vec::new();
    b.extend_from_slice(&0x0019u16.to_le_bytes()); // some key
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&F32.to_le_bytes());
    // stability-style value 0.42384 → i64 = 42,384 (5 decimals);
    // bytes 03 00 of a 10600.52-style value would look like OPEN — the
    // payload is value bits, not structure.
    let x: i64 = 42_384;
    b.extend_from_slice(&x.to_le_bytes());
    // a second member right after — no bare token between them
    b.extend_from_slice(&0x001au16.to_le_bytes());
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&U32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    let out = binary::parse(&b, 0).expect("parse");
    assert_eq!(out.end, b.len());
    let doc = doc_from_binary(b.clone(), out.nodes, out.binkeys);
    let v = resolve(&doc, "0x0019").expect("member resolves");
    assert_eq!(doc.plain(v), "0.42384");
    let v2 = resolve(&doc, "0x001a").expect("second member resolves");
    assert_eq!(doc.plain(v2), "1");
    // round trip byte-perfect
    assert_eq!(binary::serialize(&doc), b);
    // payload splice: the full 8-byte payload is replaced
    let node = doc.nodes[v as usize];
    assert_eq!(node.len, 10, "F32 node = [lexeme u16][8-byte payload]");
    let new = binary::encode_scalar_payload(F32, "42.5").expect("encode");
    assert_eq!(new.len(), 8);
    assert_eq!(new, ((42.5f64 * 100_000.0).round() as i64).to_le_bytes());
    let spliced = splice(&doc, node.off + 2, 8, &new);
    assert_eq!(spliced.len(), b.len());
    assert_eq!(&spliced[..(node.off + 2) as usize], &b[..(node.off + 2) as usize]);
    let out3 = binary::parse(&spliced, 0).expect("re-parse");
    let doc3 = doc_from_binary(spliced.clone(), out3.nodes, out3.binkeys);
    let v3 = resolve(&doc3, "0x0019").expect("member resolves");
    assert_eq!(doc3.plain(v3), "42.5");
    assert_eq!(binary::serialize(&doc3), spliced);
}

/// Negative F32 values are plain negative i64s (the observed high u16
/// 0xFFFF in saves is just the i64's own sign bits — 9,967 occurrences in
/// the reference ironman save, see F32_PAYLOAD_RESOLUTION.md).
#[test]
fn binary_f32_negative_sign_extension() {
    let mut b = Vec::new();
    b.extend_from_slice(&0x0019u16.to_le_bytes());
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&F32.to_le_bytes());
    // war-support-style value -0.5 → i64 = -50,000
    let x: i64 = -50_000;
    b.extend_from_slice(&x.to_le_bytes()); // high u16 = 0xFFFF (sign bits)
    b.extend_from_slice(&0x001au16.to_le_bytes());
    b.extend_from_slice(&EQUAL.to_le_bytes());
    b.extend_from_slice(&U32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    let out = binary::parse(&b, 0).expect("parse");
    assert_eq!(out.end, b.len());
    let doc = doc_from_binary(b.clone(), out.nodes, out.binkeys);
    let v = resolve(&doc, "0x0019").expect("member resolves");
    assert_eq!(doc.plain(v), "-0.5");
    // the sign bits are present on disk
    let off = doc.nodes[v as usize].off as usize;
    assert_eq!(u16::from_le_bytes(doc.data[off + 8..off + 10].try_into().unwrap()), 0xFFFF);
    assert_eq!(binary::serialize(&doc), b);
}

// ---------------------------------------------------------------------------
// apply_edit (the GUI editing engine)
// ---------------------------------------------------------------------------
use hoi4tools::main_helpers::apply_edit;

#[test]
fn apply_edit_scalar_in_place() {
    let data = synth_binary();
    let out = binary::parse(&data, 0).expect("parse");
    let mut doc = doc_from_binary(data.clone(), out.nodes, out.binkeys);
    let idx = resolve(&doc, "0x0019").unwrap();
    assert_eq!(doc.plain(idx), "42");
    apply_edit(&mut doc, idx, "43").expect("edit");
    // fixed-width scalar: edited in place, no reparse, no length change
    assert_eq!(doc.data.len(), data.len());
    assert_eq!(doc.plain(idx), "43", "spans stay valid without re-parse");
    // the edited in-memory document re-encodes byte-perfectly against itself
    assert_eq!(binary::serialize(&doc), doc.data);
    // and differs from the original in exactly one byte (the payload)
    let diffs = data
        .iter()
        .zip(doc.data.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(diffs, 1);
}

#[test]
fn apply_edit_string_reparse_binary() {
    let data = synth_binary();
    let out = binary::parse(&data, 0).expect("parse");
    let mut doc = doc_from_binary(data.clone(), out.nodes, out.binkeys);
    let idx = resolve(&doc, "0x000b").expect("id member resolves");
    assert_eq!(doc.plain(idx), "GER");
    apply_edit(&mut doc, idx, "\"GERMANY\"").expect("edit");
    // string edit: token replaced, document re-parsed, length changed
    assert!(doc.data.len() > data.len());
    // node indices changed after the re-parse: use paths, not indices
    let idx2 = resolve(&doc, "0x000b").expect("id member still resolves");
    assert_eq!(doc.plain(idx2), "GERMANY");
    assert_eq!(binary::serialize(&doc), doc.data, "re-parsed doc round-trips");
}

#[test]
fn apply_edit_text() {
    let data = synth_text();
    let out = text::parse(&data, 0).expect("parse text");
    let mut doc = Doc {
        path: "synth.txt".into(),
        data,
        nodes: out.nodes,
        strkeys: out.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: Tokens::embedded(),
    };
    let c = resolve(&doc, "count").unwrap();
    apply_edit(&mut doc, c, "43").expect("edit");
    assert_eq!(doc.plain(resolve(&doc, "count").unwrap()), "43");
    let i = resolve(&doc, "id").unwrap();
    apply_edit(&mut doc, i, "FIN").expect("edit");
    assert_eq!(doc.plain(resolve(&doc, "id").unwrap()), "FIN");
    // full re-parse of the edited text is still structurally valid
    let out2 = text::parse(&doc.data, 0).expect("re-parse");
    assert_eq!(out2.end, doc.data.len());
}

#[test]
fn find_collect_matches() {
    let data = synth_binary();
    let out = binary::parse(&data, 0).expect("parse");
    let doc = doc_from_binary(data, out.nodes, out.binkeys);
    // 0x0019 displays as its token-table name ("dir"); search finds it
    let res = hoi4tools::render::find_collect(&doc, "dir", 10);
    assert!(res.iter().any(|(p, _)| p == "dir"),
        "expected the 0x0019 member (display name 'dir'): {res:?}");
    let res2 = hoi4tools::render::find_collect(&doc, "id", 10);
    assert!(res2.iter().any(|(p, _)| p == "id"), "0x000b displays as 'id'");
}

// ---------------------------------------------------------------------------
// Real save (opt-in: HOI4_SAVE=/path/to/save.hoi4, or `cargo test -- --ignored`)
// ---------------------------------------------------------------------------
#[test]
#[ignore]
fn save_roundtrip_byte_perfect() {
    let path = std::env::var("HOI4_SAVE")
        .expect("set HOI4_SAVE=<path to .hoi4> and run with -- --ignored");
    let doc = load(&path, None).expect("parse save");
    assert_eq!(doc.fmt, Format::SaveBinary);
    let rt = binary::serialize(&doc);
    assert_eq!(
        rt, doc.data,
        "ironman save must round-trip byte-perfect ({} bytes)",
        doc.data.len()
    );
}
