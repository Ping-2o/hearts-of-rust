//! Real-time campaign clock accumulator (`SimClock`) for the GUI event loop.
//!
//! Speed intervals match HOI4's shipped `NDefines::NGame::GAME_SPEED_SECONDS`
//! (`common/defines/00_defines.lua:12`): `{ 2.0, 0.5, 0.2, 0.1, 0.0 }` seconds
//! per game hour.
//!
//! Binary evidence (`hoi4` Mach-O x86_64, Binary Ninja `view_1`):
//! * `sub_1003015f0` (`defines_game.h:0x1d`) loads `NGame.GAME_SPEED_SECONDS`
//!   into `data_103423d18` and enforces exactly 5 elements (`0x10030176e`,
//!   `0x100301a2c`), where entry 5 (`0.0`) means unbound / as fast as possible.

use crate::mapview::MapView;
use cw_world::TickOutcome;
use std::time::Duration;

/// Real HOI4 `NDefines::NGame::GAME_SPEED_SECONDS` (seconds per game hour)
/// for speeds 1..=5 (`0.0` at speed 5 = unbound).
pub const GAME_SPEED_SECONDS: [f64; 5] = [2.0, 0.5, 0.2, 0.1, 0.0];

/// Default upper bound on hours ticked in a single frame step (caps speed 5
/// bursts and large `dt` spikes so UI input stays responsive).
pub const MAX_HOURS_PER_STEP: u32 = 24;

/// Summary of work performed during one [`SimClock::advance`] call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClockStepReport {
    pub hours_ticked: u32,
    pub days_ticked: u32,
    pub new_events: usize,
    pub auto_paused: bool,
    pub focus_completed: Option<String>,
    pub techs_completed: Vec<String>,
}

/// Real-time accumulator driving [`MapView::tick_hour`] at HOI4 speeds 1..=5.
#[derive(Clone, Debug)]
pub struct SimClock {
    pub paused: bool,
    /// Current speed level (`1..=5`).
    pub speed: u8,
    /// Accumulated real-time seconds toward the next hour tick.
    accum: f64,
    /// Automatically pause when new player events arrive (default `true`).
    pub auto_pause_on_event: bool,
    /// Maximum hours executed in a single `advance` call (default `24`).
    pub max_hours_per_step: u32,
}

impl Default for SimClock {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl SimClock {
    /// Create a paused clock at speed 3 (0.2 s/hour).
    pub fn new() -> Self {
        SimClock {
            paused: true,
            speed: 3,
            accum: 0.0,
            auto_pause_on_event: true,
            max_hours_per_step: MAX_HOURS_PER_STEP,
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        if paused {
            self.accum = 0.0;
        }
    }

    pub fn toggle_pause(&mut self) -> bool {
        let next = !self.paused;
        self.set_paused(next);
        next
    }

    pub fn speed(&self) -> u8 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: u8) {
        self.speed = speed.clamp(1, 5);
        let interval = self.seconds_per_hour();
        if interval > 0.0 && self.accum > interval {
            self.accum = interval;
        }
    }

    pub fn adjust_speed(&mut self, delta: i8) -> u8 {
        let next = (self.speed as i16 + delta as i16).clamp(1, 5) as u8;
        self.set_speed(next);
        self.speed
    }

    /// Seconds of real time per simulated game hour for the current speed
    /// (`0.0` at speed 5 = unbound).
    pub fn seconds_per_hour(&self) -> f64 {
        GAME_SPEED_SECONDS[(self.speed.clamp(1, 5) - 1) as usize]
    }

    pub fn reset_accumulator(&mut self) {
        self.accum = 0.0;
    }

    /// How long the event loop should wait before the next simulation tick:
    /// * `None` when paused -> caller should use `ControlFlow::Wait` (**0% idle CPU**).
    /// * `Some(Duration::ZERO)` at speed 5 -> wake immediately for the next bounded burst.
    /// * `Some(rem)` at speeds 1..=4 -> `ControlFlow::WaitUntil(now + rem)`.
    pub fn next_tick_wait(&self) -> Option<Duration> {
        if self.paused {
            return None;
        }
        let interval = self.seconds_per_hour();
        if interval <= 0.0 {
            return Some(Duration::ZERO);
        }
        let remaining = (interval - self.accum).max(0.0);
        Some(Duration::from_secs_f64(remaining))
    }

    /// Advance the clock by real-time delta `dt`, invoking `MapView::tick_hour`
    /// for each elapsed game hour. Auto-pauses if new player events arrive.
    pub fn advance(&mut self, dt: Duration, view: &mut MapView) -> Result<ClockStepReport, String> {
        self.advance_with(dt, || view.tick_hour())
    }

    /// Generic advancement core used by [`SimClock::advance`] and unit tests.
    pub fn advance_with<F>(
        &mut self,
        dt: Duration,
        mut tick_fn: F,
    ) -> Result<ClockStepReport, String>
    where
        F: FnMut() -> Result<TickOutcome, String>,
    {
        let mut report = ClockStepReport::default();
        if self.paused {
            return Ok(report);
        }

        let cap = self.max_hours_per_step.max(1);
        let interval = self.seconds_per_hour();

        if interval <= 0.0 {
            // Speed 5: as fast as possible, cleanly capped to `max_hours_per_step`.
            for _ in 0..cap {
                let out = tick_fn()?;
                self.record_outcome(&mut report, out);
                if report.auto_paused {
                    break;
                }
            }
            return Ok(report);
        }

        self.accum += dt.as_secs_f64().max(0.0);
        while self.accum + 1e-12 >= interval && report.hours_ticked < cap {
            self.accum = (self.accum - interval).max(0.0);
            let out = tick_fn()?;
            self.record_outcome(&mut report, out);
            if report.auto_paused {
                return Ok(report);
            }
        }
        // If we hit the per-step cap, discard excess backlog so the loop cannot spiral.
        if report.hours_ticked >= cap && self.accum >= interval {
            self.accum = self.accum.rem_euclid(interval);
        }
        Ok(report)
    }

    fn record_outcome(&mut self, report: &mut ClockStepReport, out: TickOutcome) {
        report.hours_ticked += 1;
        if out.day_changed {
            report.days_ticked += 1;
        }
        report.new_events += out.new_events;
        if out.focus_completed.is_some() {
            report.focus_completed = out.focus_completed;
        }
        if !out.tech_completed.is_empty() {
            report.techs_completed.extend(out.tech_completed);
        }
        if self.auto_pause_on_event && (out.should_pause || out.new_events > 0) {
            self.paused = true;
            self.accum = 0.0;
            report.auto_paused = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_clock_never_ticks_and_requests_infinite_wait() {
        let mut clock = SimClock::new();
        assert!(clock.is_paused());
        assert_eq!(clock.next_tick_wait(), None);

        let mut calls = 0u32;
        let rep = clock
            .advance_with(Duration::from_secs(10), || {
                calls += 1;
                Ok(TickOutcome::default())
            })
            .expect("advance");
        assert_eq!(calls, 0);
        assert_eq!(rep.hours_ticked, 0);
        assert_eq!(clock.next_tick_wait(), None);
    }

    #[test]
    fn speed_table_matches_hoi4_defines() {
        let mut clock = SimClock::new();
        clock.set_paused(false);
        let expected = [(1u8, 2.0), (2, 0.5), (3, 0.2), (4, 0.1), (5, 0.0)];
        for (spd, secs) in expected {
            clock.set_speed(spd);
            assert_eq!(clock.seconds_per_hour(), secs, "speed {spd}");
        }
        // Clamping out-of-range speeds
        clock.set_speed(0);
        assert_eq!(clock.speed(), 1);
        clock.set_speed(99);
        assert_eq!(clock.speed(), 5);
        assert_eq!(clock.adjust_speed(1), 5);
        assert_eq!(clock.adjust_speed(-2), 3);
    }

    #[test]
    fn accumulator_ticks_exact_hours_and_reports_wait() {
        let mut clock = SimClock::new();
        clock.set_speed(1); // 2.0s per hour
        clock.set_paused(false);
        assert_eq!(clock.next_tick_wait(), Some(Duration::from_secs(2)));

        let mut calls = 0u32;
        // 1.5s elapsed -> 0 hours, 0.5s remaining
        let r1 = clock
            .advance_with(Duration::from_millis(1500), || {
                calls += 1;
                Ok(TickOutcome::default())
            })
            .unwrap();
        assert_eq!(r1.hours_ticked, 0);
        assert_eq!(calls, 0);
        let rem = clock.next_tick_wait().unwrap().as_secs_f64();
        assert!((rem - 0.5).abs() < 1e-6, "remaining {rem}");

        // Another 2.6s elapsed -> total 4.1s -> 2 hours ticked, 0.1s banked
        let r2 = clock
            .advance_with(Duration::from_millis(2600), || {
                calls += 1;
                Ok(TickOutcome::default())
            })
            .unwrap();
        assert_eq!(r2.hours_ticked, 2);
        assert_eq!(calls, 2);
        let rem2 = clock.next_tick_wait().unwrap().as_secs_f64();
        assert!((rem2 - 1.9).abs() < 1e-6, "remaining {rem2}");
    }

    #[test]
    fn speed5_runs_bounded_burst_and_requests_immediate_wake() {
        let mut clock = SimClock::new();
        clock.set_speed(5);
        clock.max_hours_per_step = 12;
        clock.set_paused(false);
        assert_eq!(clock.next_tick_wait(), Some(Duration::ZERO));

        let mut hour = 0u32;
        let rep = clock
            .advance_with(Duration::from_millis(16), || {
                hour += 1;
                Ok(TickOutcome {
                    day_changed: hour % 24 == 0,
                    ..Default::default()
                })
            })
            .unwrap();
        assert_eq!(rep.hours_ticked, 12);
        assert!(!clock.is_paused());
    }

    #[test]
    fn auto_pauses_immediately_when_player_event_arrives() {
        let mut clock = SimClock::new();
        clock.set_speed(4); // 0.1s per hour
        clock.set_paused(false);

        let mut tick = 0u32;
        let rep = clock
            .advance_with(Duration::from_secs(1), || {
                tick += 1;
                if tick == 3 {
                    Ok(TickOutcome {
                        day_changed: true,
                        new_events: 1,
                        should_pause: true,
                        ..Default::default()
                    })
                } else {
                    Ok(TickOutcome::default())
                }
            })
            .unwrap();

        assert_eq!(tick, 3, "must stop ticking immediately upon event arrival");
        assert_eq!(rep.hours_ticked, 3);
        assert_eq!(rep.days_ticked, 1);
        assert_eq!(rep.new_events, 1);
        assert!(rep.auto_paused);
        assert!(clock.is_paused());
        assert_eq!(clock.next_tick_wait(), None);
    }
}
