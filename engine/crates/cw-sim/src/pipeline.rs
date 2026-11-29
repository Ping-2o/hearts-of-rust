//! The day-tick phase pipeline — ported from the decompiled
//! CGameState::TickHour (sub_1006b8740) and its Update callees.
//!
//! Phase tags are the ENGINE'S OWN scoped-timer strings (binary
//! 0x102f78366–0x102f785f4), in the engine's execution order.
//! Each phase is currently a typed skeleton: the pipeline
//! structure, ordering and gates are binary-verified; the
//! per-phase semantics (weather, unit movement, AI …) are the
//! open decompilation targets listed in the evidence file §7.

use crate::clock::GameDate;
use std::collections::HashMap;

/// One engine tick = 24 hours (AdvanceDays loops n * 0x18).
pub const DAY: u32 = 24;

/// Hourly phases — engine order (HourlyUpdate 0x1006ba7e0 +
/// HourlyTickSerial 0x1006c0ed0). Tags verbatim from the binary.
pub const HOUR_PHASES: &[&str] = &[
    "preHourlyUpdate",
    "hourly_parallel",
    "countryHourlyUpdateOnlyChangeSafePrivateAndCache", // DoCountryHourlyUpdates
    "HourlyUpdateSerial",
    "hourlyUpdateUnits",
    "postHourlyUpdate",
    "ai_update",
    "CGameState.ProcessDeferredTargetedDecisions",
];

/// Daily phases — engine order (DailyUpdate 0x1006bba80).
pub const DAILY_PHASES: &[&str] = &[
    "gamestate.daily", // strategic air / navy / railway manager dailies
    "state.daily_parallel",
    "daily.strategic_region_update", // weather per strategic region
    "daily.occupation_update",
    "states.daily",
    "tech_share.daily",
    "country.daily_parallel",
    "country.post_daily_parallel",
];

/// A phase invocation (tag + tick number it fired on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phase {
    pub tag: &'static str,
    pub tick: u64,
}

/// The simulation driver state (the tick-orchestration slice of
/// CGameState; the world it mutates is cw-world's job).
#[derive(Debug, Clone)]
pub struct SimState {
    /// CGameState+0x428 — the hour clock.
    pub clock: GameDate,
    /// Total TickHour invocations.
    pub ticks: u64,
    /// Ordered log of every phase invocation (bounded by
    /// `log_capacity`; the engine logs these through its scoped
    /// timers/profiler — sub_1029e9ad0 et al).
    pub phases: Vec<Phase>,
    log_capacity: Option<usize>,
}

impl SimState {
    pub fn new(clock: GameDate) -> Self {
        SimState { clock, ticks: 0, phases: Vec::new(), log_capacity: Some(4096) }
    }

    /// Override the phase-log bound (`None` = unbounded — for
    /// tests and offline census runs).
    pub fn with_log_capacity(mut self, cap: Option<usize>) -> Self {
        self.log_capacity = cap;
        self
    }

    fn fire(&mut self, tag: &'static str) {
        if self.log_capacity.map_or(false, |c| self.phases.len() >= c) {
            self.phases.remove(0);
        }
        self.phases.push(Phase { tag, tick: self.ticks });
    }

    /// Advance exactly one game hour — the engine's TickHour:
    ///
    /// 1. clock += 1; recompute date fields
    /// 2. hourly phases (always)
    /// 3. day changed   → daily phases
    /// 4. days % 7 == 0  → weekly (Mondays)
    /// 5. month changed  → monthly
    /// 6. year changed   → yearly
    ///
    /// Gate order verified against the TickHour decompile
    /// (evidence file §5).
    pub fn tick_hour(&mut self) {
        let before_day = self.clock.days_since_epoch();
        let before = (self.clock.year(), self.clock.month());
        self.clock.advance_hour();
        self.ticks += 1;

        for tag in HOUR_PHASES {
            self.fire(tag);
        }

        let after_day = self.clock.days_since_epoch();
        let (after_year, after_month) = (self.clock.year(), self.clock.month());

        if after_day != before_day {
            for tag in DAILY_PHASES {
                self.fire(tag);
            }
        }
        // Weekly gate: days_since_epoch % 7 == 0 (Monday).
        if after_day != before_day && self.clock.is_weekly_day() {
            self.fire("gamestate.weekly");
        }
        if after_month != before.1 {
            self.fire("gamestate.monthly");
        }
        if after_year != before.0 {
            self.fire("gamestate.yearly");
        }
    }

    /// Advance n whole days (the engine's AdvanceDays(n) driver:
    /// n * 0x18 sequential TickHours — sub_100719990).
    pub fn tick_days(&mut self, days: u64) {
        for _ in 0..days * DAY as u64 {
            self.tick_hour();
        }
    }

    /// Phase invocation counts by tag.
    pub fn phase_counts(&self) -> HashMap<&'static str, u64> {
        let mut m = HashMap::new();
        for p in &self.phases {
            *m.entry(p.tag).or_insert(0) += 1;
        }
        m
    }
}

/// Convenience: a fresh sim starting at a date, advanced one hour.
pub fn tick_hours(start: GameDate, hours: u64) -> SimState {
    let mut s = SimState::new(start);
    for _ in 0..hours {
        s.tick_hour();
    }
    s
}
