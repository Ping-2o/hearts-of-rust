//! cw-combat — land combat, ported from the decompiled hourly round.
//!
//! Evidence: `analysis/decomp/combat/LAND_COMBAT_ROUND.md` (Binary
//! Ninja decompilation of combatland.cpp / combat.cpp /
//! combattactics.cpp, session 51; binary hash 5911cc…dea1).
//!
//! ## What is engine-exact here
//!
//! * [`rng`] — the combat RNG: the SAME seeded cascade as the
//!   event scope (session 35) and the weather generator (session
//!   34): `h = counter·0xb5297a4d + seed` → `(+0x68e31da4)<<8^` →
//!   `·0x1b56c4e9` → `·0x92d68ca2`, plus the second stream at
//!   `h − 0x4ad685b3` (sub_100108a70) and the %100 Bernoulli
//!   (sub_100108e00, combatland.cpp:0x9c4).
//! * [`damage`] — the per-hit law (sub_100108e00 + the dice-split
//!   sub_100108a70): hits = whole + Bernoulli(fraction); the two
//!   band tables (PIERCING_THRESHOLDS /
//!   PIERCING_THRESHOLD_DAMAGE_VALUES); the band-switched dice
//!   faces (LAND_COMBAT_{ORG,STR}_DICE_SIZE and the
//!   _ARMOR_ON_SOFT pair).
//! * [`tactics`] — the tactic weight evaluation (sub_10010d720,
//!   combatland.cpp:0xd3e): base weights × the four
//!   preferred/counter multipliers, chance = weight/total.
//! * [`round`] — the round ORDER (CCombat::Round =
//!   sub_1000ff4a0): stat pass for both sides → damage pass for
//!   both sides → the post phases.
//!
//! ## What is modeled (input, not yet ported)
//!
//! The per-division STAT collection (sub_100103e00, 518 blocks —
//! frontage shares, recon/fort/river/night/weather/CAS slots) is
//! decompiled but its inputs (the 78-slot division stat recompute
//! = CArmy::CalculateActiveUnitStats, sub_100080f00, session 36)
//! are not yet wired into a round; until then a [`Division`]
//! carries its computed stats as inputs. The combat manager's
//! hourly iteration and the reserve-feed law are ledgered open
//! (LAND_COMBAT_ROUND.md §9).

pub mod damage;
pub mod manager;
pub mod rng;
pub mod round;
pub mod stats;
pub mod tactics;

pub use damage::{armor_band, dice_faces, ArmorDice, CombatDefines};
pub use manager::{ActiveBattle, BattleHourOutcome, BattleId, LandCombatManager};
pub use round::{round_hour, Combat, Combatant, Division};
pub use stats::{
    calculate_active_unit_stats, default_armor_battalion, default_artillery_battalion,
    default_infantry_battalion, ActiveUnitStats, BattalionSpec, UnitStatModifiers,
};
pub use tactics::{Tactic, TacticCatalog, TacticContext, TacticDb, TacticWeightFactors};

/// The engine's fixed-point scale: **100,000** (CFixedPoint, 5
/// decimals — session-3/32 evidence; every combat value below is
/// an integer in this scale).
pub const SCALE: i64 = 100_000;

/// `1e10` = SCALE² — the per-hit raw-damage normalize
/// (`rcx_12 / 0x2540be400` in sub_100108e00).
pub const SCALE2: i64 = 10_000_000_000;
