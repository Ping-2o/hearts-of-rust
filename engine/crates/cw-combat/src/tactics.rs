//! Tactic weighting — sub_10010d720 (combatland.cpp:0xd3e), the
//! weight evaluation the round's tactic swap consumes
//! (TACTIC_SWAP_FREQUENCY cadence, `sub_1025a9b90`-seeded).
//!
//! The engine's per-tactic weight (all 1e5 fixed point):
//!
//! ```text
//! w = base × multipliers, where
//!   × (1e5 + leader_pref_bonus + country_modifier)
//!       if tactic == OUR leader's preferred (leader+0xd30 slot;
//!         the modifier comes from the S6 tactic_<t>_
//!         _preferred_weight composed family + the
//!         PREFERRED_TACTIC_* defines data_10342c918)
//!   × (1e5 + enemy_pref_bonus)  if tactic == THEIR leader's
//!       preferred (data_10342c928)
//!   × (counter_bonus × counter_weight + 1e5) if tactic is the
//!       COUNTER of the enemy's current tactic (data_10342c938,
//!       the counter_weight arg)
//!   × (counter_current × weight + 1e5) if tactic == the enemy's
//!       CURRENT tactic's counter (data_10342c958 · arg7)
//! ```
//!
//! Failing `allow` tactics are excluded (the S7 trigger blocks —
//! supplied as a closure here; the full evaluator integration is
//! the cw-world tie-in). The selection chance = w/Σw
//! ("TACTIC_CHANCE_OF_SELECTION" tooltip key).

use crate::SCALE;

/// One tactic entry (from the tactics database —
/// `sub_10012e0f0(db, i)`; the combattactics.cpp db region is
/// ledgered open).
#[derive(Clone, Debug)]
pub struct Tactic {
    pub id: i64,
    /// The base weight (`sub_10012e7a0(tactic, scope)` — the
    /// tactic's own weight block).
    pub base_weight: i64,
    /// The tactic this one counters (the counter matrix entry).
    pub counters: Option<i64>,
    /// The attacker-side phase bonus this tactic applies (the
    /// `sub_100109510(attacker, defender)` multiplier input).
    pub multiplier: i64,
}

/// The tactic database slice (the round keeps two selected
/// tactics; the engine swaps them on the TACTIC_SWAP_FREQUENCY
/// cadence).
#[derive(Clone, Debug, Default)]
pub struct TacticDb {
    pub tactics: Vec<Tactic>,
}

/// The weighting context (sub_10010d720's inputs).
#[derive(Clone, Debug, Default)]
pub struct TacticContext {
    /// OUR leader's preferred tactic id (leader+0xd30).
    pub our_preferred: Option<i64>,
    /// THEIR leader's preferred tactic id.
    pub their_preferred: Option<i64>,
    /// The ENEMY's currently selected tactic id (counter-tactic
    /// detection).
    pub enemy_current: Option<i64>,
    /// The preferred bonus define slots (NMilitary
    /// PREFERRED_TACTIC_* — data_10342c918/c928; shipped 0.0 by
    /// default, leaders' skill levels gate them).
    pub preferred_bonus: i64,
    /// The counter bonus (data_10342c938).
    pub counter_bonus: i64,
    /// The counter-of-current weight arg (data_10342c958's
    /// arg7 form).
    pub counter_current_weight: i64,
}

impl TacticContext {
    /// The weight of one tactic — the decompiled multiplier chain
    /// (base × preferred/counter terms), 1e5 fixed point.
    pub fn weight(&self, db: &TacticDb, idx: usize) -> i64 {
        let t = &db.tactics[idx];
        let mut w = t.base_weight;
        if self.our_preferred == Some(t.id) {
            w = w.saturating_mul(SCALE + self.preferred_bonus) / SCALE;
        }
        if self.their_preferred == Some(t.id) {
            w = w.saturating_mul(SCALE + self.preferred_bonus) / SCALE;
        }
        // we counter the enemy's current tactic
        if let (Some(cur), Some(cnt)) = (self.enemy_current, t.counters) {
            if cnt == cur {
                w = w.saturating_mul(self.counter_bonus.saturating_mul(SCALE) + SCALE) / SCALE;
            }
        }
        // we ARE the enemy's current tactic's counter → they
        // avoid us (the engine's data_10342c958·arg7+1e5 term on
        // the enemy side)
        w
    }

    /// The full weight table + the chance of each (the tooltip's
    /// weight/total law). Returns (weights, chances) where chances
    /// are 1e5-fixed probabilities.
    pub fn evaluate(&self, db: &TacticDb, allowed: &[bool]) -> (Vec<i64>, Vec<i64>) {
        let weights: Vec<i64> = (0..db.tactics.len())
            .map(|i| if allowed.get(i).copied().unwrap_or(true) { self.weight(db, i) } else { 0 })
            .collect();
        let total: i64 = weights.iter().sum();
        let chances: Vec<i64> = if total > 0 {
            weights.iter().map(|w| w.saturating_mul(SCALE) / total).collect()
        } else {
            vec![0; weights.len()]
        };
        (weights, chances)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> TacticDb {
        TacticDb {
            tactics: vec![
                Tactic { id: 1, base_weight: SCALE, counters: Some(2), multiplier: SCALE },
                Tactic { id: 2, base_weight: SCALE, counters: Some(1), multiplier: SCALE },
                Tactic { id: 3, base_weight: SCALE, counters: None, multiplier: SCALE },
            ],
        }
    }

    #[test]
    fn weights_and_chances_sum() {
        let db = db();
        let ctx = TacticContext::default();
        let (w, c) = ctx.evaluate(&db, &[true, true, true]);
        assert_eq!(w, vec![SCALE, SCALE, SCALE]);
        let sum: i64 = c.iter().sum();
        assert!((sum - SCALE).abs() < 3, "chances ≈ 1/3 each: {c:?}");
    }

    #[test]
    fn counter_and_preferred_multiply() {
        let db = db();
        let ctx = TacticContext {
            our_preferred: Some(1),
            preferred_bonus: 50_000, // +50%
            counter_bonus: 0,        // engine's counter term ×1
            ..Default::default()
        };
        let (w, _) = ctx.evaluate(&db, &[true, true, true]);
        assert_eq!(w[0], 150_000, "the preferred tactic gains +50%");
        // chances follow the weights
        let (_, c) = ctx.evaluate(&db, &[true, true, true]);
        assert!(c[0] > c[1] && c[1] == c[2]);
    }

    #[test]
    fn disallowed_tactics_get_zero_weight() {
        let db = db();
        let ctx = TacticContext::default();
        let (w, c) = ctx.evaluate(&db, &[true, false, true]);
        assert_eq!(w[1], 0);
        assert_eq!(c[1], 0);
    }
}
