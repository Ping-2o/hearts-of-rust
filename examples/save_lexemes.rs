//! Token census on a real save: which float/int lexemes do saves use?
//! (F32 0x000D 8-byte 48-bit fixed point vs F64 0x0167 / U64 0x029C / I64 0x0317 8-byte)

use cw_parser::model::*;
use std::collections::BTreeMap;

fn main() {
    let path = std::env::args().nth(1).expect("usage: save_lexemes <save.hoi4>");
    let data = std::fs::read(&path).expect("read save");
    let (fmt, start) = Format::sniff(&data);
    println!("format: {fmt:?}, start: {start:#x}, size: {}", data.len());
    assert_eq!(fmt, Format::SaveBinary, "expected a save");
    let out = cw_parser::binary::parse(&data, start).expect("parse");
    let doc = Doc {
        path: path.clone(),
        data,
        nodes: out.nodes,
        strkeys: Vec::new(),
        binkeys: out.binkeys,
        fmt,
        start,
        tokens: cw_tokens::Tokens::embedded(),
    };
    let mut counts: BTreeMap<u16, usize> = BTreeMap::new();
    for n in &doc.nodes {
        if n.lex != 0 && n.lex != OPEN && n.lex != CLOSE {
            *counts.entry(n.lex).or_default() += 1;
        }
    }
    println!("value-lexeme histogram:");
    for (lex, n) in counts {
        let name = match lex {
            I32 => "I32 (0x000C, 4B)",
            F32 => "F32 (0x000D, 8B: 48-bit fp sign-extended)",
            BOOL => "BOOL (0x000E, 1B)",
            U32 => "U32 (0x0014, 4B)",
            F64 => "F64 (0x0167, 8B)",
            U64 => "U64 (0x029C, 8B)",
            I64 => "I64 (0x0317, 8B)",
            0x000F => "QUOTED (len-pref)",
            _ => "other",
        };
        println!("  {lex:#06x}  {n:>9}  {name}");
    }
}
