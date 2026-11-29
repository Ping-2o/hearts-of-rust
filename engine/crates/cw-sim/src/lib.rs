//! cw-sim — S9: the simulation tick, ported from the decompiled
//! `gamestate.cpp` pipeline (evidence: `analysis/decomp/sim/
//! S9_TICK_PIPELINE.md`, Binary Ninja decompilation of
//! `sub_1006b8740` = CGameState::TickHour and its Update callees).
//!
//! The engine's clock is an **hour counter** (`CGameState+0x428`,
//! saved as the `date` member, token 0x284A) with epoch
//! [`EPOCH_HOURS`] = 0x29C55C0 = 0001-01-01 00:00 **proleptic
//! Gregorian** — empirically confirmed against 36 real ironman
//! saves (see the `tests` fixtures and the evidence file).
//!
//! Every game hour runs [`tick_hour`]: the engine-ordered phase
//! pipeline — hourly phases always; daily/weekly/monthly/yearly
//! behind the binary-verified gates.

pub mod clock;
pub mod pipeline;

pub use clock::{civil_from_days, days_from_civil, month_length, EPOCH_HOURS, GameDate};
pub use pipeline::{tick_hours, Phase, SimState, DAY, DAILY_PHASES, HOUR_PHASES};
