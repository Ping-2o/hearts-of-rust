//! cw-sim tests. Clock fixtures are REAL ironman save `date`
//! members (token 0x284A) — the empirical epoch validation from
//! analysis/decomp/sim/S9_TICK_PIPELINE.md §6.

use cw_sim::{civil_from_days, days_from_civil, month_length, GameDate, EPOCH_HOURS};

fn gd(counter: i64) -> (i64, u32, u32, u32) {
    let g = GameDate::from_counter(counter);
    (g.year(), g.month(), g.day(), g.hour())
}

#[test]
fn epoch_is_0001_01_01_monday() {
    let g = GameDate::from_counter(EPOCH_HOURS);
    assert_eq!((g.year(), g.month(), g.day(), g.hour()), (1, 1, 1, 0));
    assert_eq!(g.day_of_week(), 0, "epoch day 0 = Monday (weekly gate anchor)");
}

#[test]
fn real_save_clock_fixtures() {
    // Counter values read from the actual save files' date members.
    assert_eq!(gd(0x039F27C0), (1936, 1, 10, 0));  // Ironman Turkey 1 (exact midnight)
    assert_eq!(gd(0x039F1D4B), (1935, 9, 20, 11)); // Ironman France 2
    assert_eq!(gd(0x039FB381), (1940, 2, 8, 17));  // Ironman United States 2
    assert_eq!(gd(0x039FAEAD), (1939, 12, 19, 5)); // Ironman United Kingdom 1
    assert_eq!(gd(0x039FD6C1), (1941, 2, 18, 17)); // Ironman German Reich 11
    assert_eq!(gd(0x03A07597), (1945, 10, 9, 23)); // Ironman Soviet Union 3
    assert_eq!(gd(0x03A0ABED), (1947, 5, 12, 13)); // Ironman United Kingdom 2
}

#[test]
fn game_start_1936_counter_roundtrip() {
    // 1936-01-01 00:00 bookmark start.
    let g = GameDate::from_ymd_h(1936, 1, 1, 0);
    // Turkey's 1936-01-10 00:00 save is exactly 9 days (216 h) later.
    assert_eq!(
        GameDate::from_ymd_h(1936, 1, 10, 0).counter() - g.counter(),
        216
    );
    assert_eq!(g.day_of_week(), 2, "1936-01-01 was a Wednesday (real calendar)");
}

#[test]
fn leap_year_1936_has_feb_29() {
    assert_eq!(month_length(1936, 2), 29);
    assert_eq!(month_length(1937, 2), 28);
    let g = GameDate::from_ymd_h(1936, 2, 29, 12);
    assert_eq!((g.year(), g.month(), g.day(), g.hour()), (1936, 2, 29, 12));
    // 1900 is NOT a leap year in the (proleptic) Gregorian rule.
    assert_eq!(month_length(1900, 2), 28);
    assert_eq!(month_length(2000, 2), 29);
}

#[test]
fn civil_roundtrip_sweep() {
    // Every day 1935..1938 round-trips through days/civil.
    let start = days_from_civil(1935, 1, 1);
    let end = days_from_civil(1939, 1, 1);
    for z in start..end {
        let (y, m, d) = civil_from_days(z);
        assert_eq!(days_from_civil(y, m, d), z);
    }
}

#[test]
fn counter_roundtrip_vs_fixtures() {
    for (counter, y, m, d, h) in [
        (0x039F27C0i64, 1936i64, 1u32, 10u32, 0u32),
        (0x039FD6C1, 1941, 2, 18, 17),
        (0x03A0ABED, 1947, 5, 12, 13),
    ] {
        assert_eq!(GameDate::from_ymd_h(y, m, d, h).counter(), counter);
    }
}

// ---- pipeline ----

use cw_sim::{SimState, DAY, DAILY_PHASES, HOUR_PHASES};

fn start_1936() -> SimState {
    SimState::new(GameDate::from_ymd_h(1936, 1, 1, 0)).with_log_capacity(None)
}

#[test]
fn hourly_phases_fire_every_tick_in_engine_order() {
    let mut s = start_1936();
    s.tick_hour();
    let tags: Vec<&str> = s.phases.iter().map(|p| p.tag).collect();
    assert_eq!(tags, HOUR_PHASES.to_vec());
    assert_eq!(s.clock.hour(), 1);
}

#[test]
fn daily_fires_once_at_midnight_crossing() {
    let mut s = start_1936();
    s.tick_days(1);
    let counts = s.phase_counts();
    assert_eq!(counts["preHourlyUpdate"], DAY as u64);
    assert_eq!(counts["gamestate.daily"], 1);
    assert_eq!(counts["daily.strategic_region_update"], 1);
    assert_eq!(counts["country.post_daily_parallel"], 1);
    // No weekly/monthly/yearly in the first day.
    assert!(!counts.contains_key("gamestate.weekly"));
    assert!(!counts.contains_key("gamestate.monthly"));
    assert!(!counts.contains_key("gamestate.yearly"));
}

#[test]
fn weekly_fires_on_mondays_only() {
    let mut s = start_1936();
    // January 1936: Mondays are the 6th, 13th, 20th, 27th.
    s.tick_days(31);
    assert_eq!(s.phase_counts()["gamestate.weekly"], 4);
    assert_eq!(s.clock.month(), 2);
}

#[test]
fn monthly_and_yearly_gate_on_rollover() {
    let mut s = SimState::new(GameDate::from_ymd_h(1936, 12, 31, 23)).with_log_capacity(None);
    s.tick_hour();
    let tail: Vec<&str> = s.phases.iter().map(|p| p.tag).collect::<Vec<_>>()
        [HOUR_PHASES.len()..].to_vec();
    // One midnight tick: daily phases, then monthly, then yearly
    // (engine gate order — evidence §5).
    let mut expected: Vec<&str> = DAILY_PHASES.to_vec();
    expected.push("gamestate.monthly");
    expected.push("gamestate.yearly");
    assert_eq!(tail, expected);
    assert_eq!(s.clock.year(), 1937);
}

#[test]
fn tick_days_equals_24_hours() {
    let mut a = start_1936();
    let mut b = start_1936();
    a.tick_days(3);
    for _ in 0..3 * DAY as u64 {
        b.tick_hour();
    }
    assert_eq!(a.clock, b.clock);
    assert_eq!(a.phases.len(), b.phases.len());
}

#[test]
fn months_have_correct_daily_counts() {
    // February 1936 (leap): 29 days.
    let mut s = SimState::new(GameDate::from_ymd_h(1936, 2, 1, 0)).with_log_capacity(None);
    s.tick_days(29);
    assert_eq!(s.clock.month(), 3);
    assert_eq!(s.clock.day(), 1);
    assert_eq!(s.phase_counts()["gamestate.daily"], 29);
}
