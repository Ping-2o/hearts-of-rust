//! CGameDate (CGregorianDate) — the engine's hour clock.
//!
//! Binary evidence (sub_1006b8740, BN decompile):
//! * `CGameState+0x428` = i32 hour counter; `counter += 1` per tick.
//! * Epoch constant 0x29C55C0 (= 43,800,000 hours = 1,825,000 days)
//!   is subtracted before the date ladders; days via the
//!   `(h * 0x2AAAAAB) >> 34` ÷24 magic.
//! * Year/month/day-of-month via subtraction over
//!   `CGregorianDate::GetMonthSize::DayOfMonthTable`
//!   (0x1033e9240) with leap-year handling.
//! * Weekly gate: `days_since_epoch % 7 == 0` — epoch day 0 is a
//!   Monday (proleptic Gregorian), so weekly ticks are Mondays.
//!
//! Empirical confirmation: 36 real ironman saves' `date` members
//! (token 0x284A) decode to plausible campaign dates 1935-09-20 …
//! 1947-05-12 — zero outliers (evidence file §6).

/// Epoch of the hour counter: 0001-01-01 00:00 proleptic Gregorian.
pub const EPOCH_HOURS: i64 = 0x29C55C0;

/// Hours in a day (the engine's ÷24 magic constant base).
pub const HOURS_PER_DAY: i64 = 24;

/// days_from_civil (Howard Hinnant) — days since 0001-01-01 in the
/// proleptic Gregorian calendar. Matches the engine's epoch exactly:
/// civil(1,1,1) == 0.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m > 2 { y } else { y - 1 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = (m as i64 + 9) % 12; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d as i64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    // Hinnant's era calendar counts from 0000-03-01; shift the
    // origin to 0001-01-01 (306 days later).
    era * 146_097 + doe - 306
}

/// civil_from_days — inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 306; // back to the 0000-03-01 era origin
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Gregorian month length (engine: GetMonthSize::DayOfMonthTable).
pub fn month_length(year: i64, month: u32) -> u32 {
    const LEN: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    debug_assert!((1..=12).contains(&month));
    if month == 2 && is_leap_year(year) {
        29
    } else {
        LEN[(month - 1) as usize]
    }
}

/// Proleptic Gregorian leap year.
pub fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// The engine's game clock: absolute hour counter (CGameState+0x428).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GameDate {
    counter: i64,
}

impl GameDate {
    /// Wrap an engine hour counter (e.g. the save `date` member).
    pub fn from_counter(counter: i64) -> Self {
        GameDate { counter }
    }

    /// Absolute hour counter, as saved in the `date` member.
    pub fn counter(&self) -> i64 {
        self.counter
    }

    /// Build from a (proleptic Gregorian) date and hour.
    pub fn from_ymd_h(year: i64, month: u32, day: u32, hour: u32) -> Self {
        debug_assert!((1..=12).contains(&month) && day >= 1 && day <= month_length(year, month));
        GameDate {
            counter: EPOCH_HOURS + days_from_civil(year, month, day) * HOURS_PER_DAY + hour as i64,
        }
    }

    /// One engine tick: counter += 1 (TickHour step 2).
    pub fn advance_hour(&mut self) {
        self.counter += 1;
    }

    /// Whole days since the 0001-01-01 epoch.
    pub fn days_since_epoch(&self) -> i64 {
        // Engine: (h * 0x2AAAAAB) >> 34 — division by 24.
        (self.counter - EPOCH_HOURS) / HOURS_PER_DAY
    }

    pub fn year(&self) -> i64 {
        civil_from_days(self.days_since_epoch()).0
    }

    pub fn month(&self) -> u32 {
        civil_from_days(self.days_since_epoch()).1
    }

    pub fn day(&self) -> u32 {
        civil_from_days(self.days_since_epoch()).2
    }

    pub fn hour(&self) -> u32 {
        ((self.counter - EPOCH_HOURS) % HOURS_PER_DAY) as u32
    }

    /// Day of the week, 0 = Monday … 6 = Sunday.
    /// Engine weekly gate: `days_since_epoch % 7 == 0` (Mondays).
    pub fn day_of_week(&self) -> u32 {
        (self.days_since_epoch() % 7) as u32
    }

    /// The engine's weekly gate — fires on Mondays.
    pub fn is_weekly_day(&self) -> bool {
        self.days_since_epoch() % 7 == 0
    }
}

impl std::fmt::Display for GameDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}.{}.{:02} {:02}:00",
            self.year(),
            self.month(),
            self.day(),
            self.hour()
        )
    }
}
