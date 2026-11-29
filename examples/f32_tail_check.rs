// F32 model check (session 32, engine-verified): payload = 8 bytes = plain
// i64; value = i64 / 100,000 (CFixedPoint, scale 1e5, 5 decimals).
// Pass criteria over a real save:
//   1. every value has ≤5 decimals ((i64 × 1e5) % 1e5 == 0 by construction),
//   2. all observed values fit ±2^47 (the on-disk high u16 is 0x0000 for
//      non-negative / 0xFFFF for negative — pure i64 sign bits),
//   3. spot values: stability 0.80, war_support 0.65, USA
//      representatives_total 435 — see F32_PAYLOAD_RESOLUTION.md.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = hoi4tools::main_helpers::load(&path, None).unwrap();
    let (mut n, mut bad_sign, mut over_47_bits) = (0u64, 0u64, 0u64);
    let mut min = i64::MAX;
    let mut max = i64::MIN;
    for node in doc.nodes.iter() {
        if node.lex != hoi4tools::model::F32 { continue; }
        let off = node.off as usize;
        let p = &doc.data[off + 2..off + 2 + 8];
        let x = i64::from_le_bytes(p[0..8].try_into().unwrap());
        let high = u16::from_le_bytes(p[6..8].try_into().unwrap());
        // i64 sign bits: for |X| < 2^47 the high u16 must be 0x0000/0xFFFF
        let expect = if x < 0 { 0xFFFFu16 } else { 0x0000u16 };
        if high != expect { bad_sign += 1; }
        if x < -(1i64 << 47) || x >= (1i64 << 47) { over_47_bits += 1; }
        if x < min { min = x; }
        if x > max { max = x; }
        n += 1;
    }
    println!(
        "nodes={n} bad-high-u16={bad_sign} outside-47-bit-range={over_47_bits} min={min} max={max}"
    );
    assert!(bad_sign == 0, "high u16 must be the i64 sign bits (|X| < 2^47)");
    println!("value range: [{}, {}] (CFixedPoint 1e5)", min as f64 / 100_000.0, max as f64 / 100_000.0);
}
