//! The engine RNG — the combat call-site form of the shared
//! cascade (evidence: sub_10010afc0, sub_100108e00:0x9c4,
//! sub_100108a70; combatland.cpp:0xb11 seeds
//! `sub_1025a9b90("…/combatland.cpp", line) & 0x7fffffff`).
//!
//! The cascade is the SAME family instruction-verified for the
//! event scope (session 35: scope+0xc counter, scope+0x10 seed)
//! and the weather generator (session 34, cw-world::weather_gen).
//! Combat uses it with a per-CALL-SITE seed derived from the
//! source line, and a per-combat counter that every roll advances.

/// One RNG instance = (counter, seed). The engine keeps the
/// counter inside the combat round state and the seed is the
/// call-site constant (`sub_1025a9b90(path, line) & 0x7fffffff`).
#[derive(Clone, Debug)]
pub struct CombatRng {
    /// The rolling counter (`*arg6` in the decompiles; +1 per
    /// scalar roll, +2 for the paired org/str rolls).
    pub counter: i32,
    /// The per-site seed.
    pub seed: i32,
}

#[inline]
fn shr8(x: i32) -> i32 {
    (x as u32 >> 8) as i32
}

impl CombatRng {
    pub fn new(seed: i32) -> Self {
        CombatRng { counter: 0, seed }
    }

    /// The raw cascade output for `(counter, seed)`:
    /// `h = c·0xb5297a4d + s; u = (h>>8 ^ h) + 0x68e31da4;
    /// p = (u<<8 ^ u)·0x1b56c4e9; out = (p>>8 ^ p)·0x92d68ca2`
    /// (all wrapping i32; the >>8 shifts are LOGICAL — session-34
    /// instruction evidence, same in the combat form).
    #[inline]
    pub fn cascade(counter: i32, seed: i32) -> i32 {
        let h = counter.wrapping_mul(0xb5297a4d_u32 as i32).wrapping_add(seed);
        let u = shr8(h) ^ h;
        let p = (u.wrapping_add(0x68e31da4) << 8 ^ (u.wrapping_add(0x68e31da4)))
            .wrapping_mul(0x1b56c4e9);
        let q = shr8(p) ^ p;
        q.wrapping_mul(0x92d68ca2_u32 as i32)
    }

    /// The second stream at the same counter:
    /// `h − 0x4ad685b3` (sub_100108a70's twist offset — two
    /// independent-looking rolls per hit from one counter).
    #[inline]
    pub fn cascade_twist(counter: i32, seed: i32) -> i32 {
        let h = counter
            .wrapping_mul(0xb5297a4d_u32 as i32)
            .wrapping_add(seed)
            .wrapping_sub(0x4ad685b3);
        let u = shr8(h) ^ h;
        let p = (u.wrapping_add(0x68e31da4) << 8 ^ (u.wrapping_add(0x68e31da4)))
            .wrapping_mul(0x1b56c4e9);
        let q = shr8(p) ^ p;
        q.wrapping_mul(0x92d68ca2_u32 as i32)
    }

    /// The raw dice value `(j & 0x7ffffffe) ^ (j >>> 8)` —
    /// non-negative (sub_100108e00 / weather_gen's dice_raw).
    #[inline]
    pub fn raw(cascade_out: i32) -> i64 {
        let j = cascade_out;
        ((j & 0x7ffffffe) as i64) ^ ((j as u32 >> 8) as i64)
    }

    /// One uniform roll on `[0, n)` — the engine's `dice % n`
    /// pattern (weather: `dice % province_count`; the round's
    /// Fisher–Yates `sub_10003c860(rng, 0, i)` is `raw % (i+1)`
    /// — inclusive; see [`shuffle`]).
    pub fn roll_range(&mut self, n: i64) -> i64 {
        let d = Self::raw(Self::cascade(self.counter, self.seed)) % n;
        self.counter = self.counter.wrapping_add(1);
        d
    }

    /// The %100 Bernoulli of the per-hit law
    /// (`rsi_17 % 100 < threshold`, sub_100108e00:0x9c4+).
    /// `threshold` is already in percentage points (frac/100 —
    /// see [`crate::damage`]).
    pub fn roll_percent(&mut self, threshold: i64) -> bool {
        let j = Self::cascade(self.counter, self.seed);
        self.counter = self.counter.wrapping_add(1);
        let d = Self::raw(j);
        d - (d / 100) * 100 < threshold
    }

    /// A damage-die roll: `(raw % face) + 1` on the TWIST stream —
    /// sub_100108a70's org damage die; the str die uses the plain
    /// cascade at the same counter (the counter then advances by 2).
    pub fn roll_dice_pair(&mut self, org_face: i64, str_face: i64) -> (i64, i64) {
        let j1 = Self::cascade_twist(self.counter, self.seed);
        let j2 = Self::cascade(self.counter, self.seed);
        self.counter = self.counter.wrapping_add(2);
        let org = Self::raw(j1) % org_face + 1;
        let str = Self::raw(j2) % str_face + 1;
        (org, str)
    }

    /// The Fisher–Yates shuffle of the damage pass
    /// (sub_10010afc0: `for i in 1..n: swap(i, rand(0..=i))`).
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in 1..v.len() {
            let pick = (Self::raw(Self::cascade(self.counter, self.seed)) % (i as i64 + 1)) as usize;
            self.counter = self.counter.wrapping_add(1);
            if pick != i {
                v.swap(i, pick);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascade_is_deterministic_and_streams_differ() {
        assert_eq!(CombatRng::cascade(1, 42), CombatRng::cascade(1, 42));
        assert_eq!(CombatRng::cascade(2, 42), CombatRng::cascade(2, 42));
        // different counters give different outputs (not a proof,
        // a smoke check on the avalanche)
        assert_ne!(CombatRng::cascade(1, 42), CombatRng::cascade(2, 42));
        // the twist stream differs from the plain one
        assert_ne!(CombatRng::cascade(1, 42), CombatRng::cascade_twist(1, 42));
        // raw is non-negative for a spread of counters
        for c in 0..1000 {
            assert!(CombatRng::raw(CombatRng::cascade(c, 0xb11)) >= 0);
        }
    }

    #[test]
    fn rolls_are_in_range_and_counter_advances() {
        let mut r = CombatRng::new(0x7fffb11);
        for _ in 0..200 {
            let d = r.roll_range(100);
            assert!((0..100).contains(&d));
        }
        assert_eq!(r.counter, 200);
        let (o, s) = r.roll_dice_pair(4, 2);
        assert!((1..=4).contains(&o) && (1..=2).contains(&s));
        assert_eq!(r.counter, 202);
    }

    #[test]
    fn shuffle_is_a_deterministic_permutation() {
        let mut r = CombatRng::new(0xb35);
        let mut v: Vec<usize> = (0..50).collect();
        r.shuffle(&mut v);
        let mut sorted = v.clone();
        sorted.sort();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>(), "a permutation");
        // deterministic
        let mut r2 = CombatRng::new(0xb35);
        let mut w: Vec<usize> = (0..50).collect();
        r2.shuffle(&mut w);
        assert_eq!(v, w);
    }
}
