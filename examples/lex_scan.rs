//! Scan a Clausewitz binary file for lexeme values and print them
//! under competing interpretations:
//!   0x0167 (F64): plain i64 (engine binary-script display) vs
//!                 raw/32768 (save fixed-point)
//!   0x000D (F32): 8-byte payload [i32][u16 tail][u16 sign] — evidence tool for
//!                 the save F32 tail semantics question
//! (analysis/decomp/core/0x1029fd0f0__CFixedPoint_ToString.md)
//!
//! Usage: cargo run --release --example lex_scan -- <file.hoi4> [lexeme]
//!        (default lexeme 0x0167; pass `d` or `0x000d` for F32)

use hoi4tools::main_helpers::load;
use hoi4tools::model::{F32, F64};

fn main() {
    let path = std::env::args().nth(1).expect("usage: lex_scan <file> [lexeme]");
    let lex: u16 = std::env::args()
        .nth(2)
        .map(|s| u16::from_str_radix(s.trim_start_matches("0x"), 16).unwrap())
        .unwrap_or(F64);
    let doc = load(&path, None).expect("parse");
    let mut n = 0usize;
    for (i, node) in doc.nodes.iter().enumerate() {
        if node.lex != lex {
            continue;
        }
        n += 1;
        let off = node.off as usize;
        let raw_end = (node.off + node.len) as usize;
        let payload = &doc.data[off + 2..raw_end];
        if n % 4000 == 0 {
            let key = doc.key_display(node).unwrap_or_default();
            if lex == F32 && payload.len() == 6 {
                let v = i32::from_le_bytes(payload[0..4].try_into().unwrap());
                let tail = u16::from_le_bytes(payload[4..6].try_into().unwrap());
                let val = doc.decode(i as u32);
                println!(
                    "{n:>3} @{off:#010x} key={key:<24} i32={v:>12} tail={tail:>6} (0x{tail:04x}) v/1000={} +tail/65536k={} plain={val:?}",
                    v as f64 / 1000.0,
                    v as f64 / 1000.0 + (tail as f64) / 65536.0 / 1000.0,
                );
            } else {
                let val = doc.decode(i as u32);
                let raw = i64::from_le_bytes(payload.try_into().unwrap());
                let fl = raw as f64 / 32768.0;
                let l = node.len;
                println!("{n:>3} @{off:#010x} len={l:<2} key={key:<24} raw={raw:>12} /32768={fl:<10.3} plain={val:?}");
            }
        }
    }
    println!("total lexeme 0x{lex:04x} nodes: {n}");
}
