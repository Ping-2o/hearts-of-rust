//! The engine's day/night sun model — **a literal port of the two
//! decompiled layers** (analysis/decomp/gui/DAYNIGHT_SUN_MODEL.md):
//!
//! 1. **CWeatherManager's hourly angle law** (`sub_100ae1f50`,
//!    weathermanager.cpp; the 0x560-object at CGameState+0x628):
//!    a triangular ±5° SEASONAL wave, anchored at fixed dates derived
//!    from the engine's own month table, rotating a 1e5 fixed-point
//!    unit vector by the engine's own `CFixedPoint::Sin/Cos`
//!    (sub_1029c9a30/sub_1029c9c90 — the Taylor series with the
//!    engine's truncating integer divisions, ported verbatim below).
//!    Sun dir = (cos θ, 0, sin θ) — the engine keeps the sun
//!    EQUATORIAL (its +0x350 Y field is zeroed every call and never
//!    written; there is no seasonal elevation in HOI4's visual
//!    day/night).
//! 2. **CPdxMap's per-frame smoothing** (`sub_1019091a0`,
//!    pdxmap.cpp): both the hour fraction (hourOfDay/24) and the sun
//!    direction lerp toward the manager's targets with
//!    `clamp(dt × 12, 0.001, 1)`, snap after a ≥24h clock jump, and
//!    the sun vector is re-NORMALIZED every frame
//!    (`CVector<float,3>::Normalize`).
//!
//! The shader side (CalcGlobeNormal / DayNightFactor / NightifyColor /
//! DayNight compositing) is the SHIPPED .fx text, already ported in
//! render.rs / models.rs.

/// The engine's hour-epoch: 0001-01-01 00:00 = 0x29C55C0 hours
/// (session-29 evidence; CGameState+0x428 counts from here). The
/// day/night takes `x = counter − 0x29C55C0` — i.e. hours since
/// 0001-01-01 proleptic Gregorian; all frame math below uses that.
#[allow(dead_code)]
pub const EPOCH_HOURS: i64 = 0x29C55C0;

/// Days since 0001-01-01 (proleptic Gregorian) — the engine's own
/// base for the hour counter (JDN 1721426 anchor). Hinnant's
/// era formula, offset −306 (its raw result counts from
/// 0000-03-01; 0001-01-01 is 306 days later). The leap-agnostic
/// seasonal frame's PHASE depends on this base exactly (verified:
/// 1936.1.1 → today=468, θ=−290,055 → sun=(−0.0506, 0, 0.9987) —
/// a 1970-based count gives a different frame).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 306
}

/// NGraphics.DAY_NIGHT_FEATHER (00_graphics.lua:926) — the shader-side
/// terminator feather. sub_100ae3040 halves it into the globals
/// data_103431b38/data_103431b40 (min/max) and stores the 1e5-normalized
/// reciprocal in data_1033eb840.
#[allow(dead_code)]
pub const DAY_NIGHT_FEATHER: f32 = 0.024;
#[allow(dead_code)]
pub const FEATHER_MIN: f32 = -DAY_NIGHT_FEATHER / 2.0;
#[allow(dead_code)]
pub const FEATHER_MAX: f32 = DAY_NIGHT_FEATHER / 2.0;

/// The engine's month table (CGregorianDate::GetMonthSize::DayOfMonthTable
/// @ 0x1033e9240, byte-verified): Jan..Nov, no December entry.
#[allow(dead_code)]
pub const DAY_OF_MONTH_TABLE: [i64; 11] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30];

// ---- the anchors (sub_100ae1f50's two fixed dates, verbatim math) ----
// The engine builds both anchors the same way: the sum of the first N
// month entries (+365, ÷365-magic), the month walk, ×24 + 504 hours.
// These are CONSTANTS; the test recomputes them from the table.

/// Anchor A ("summer", hours) = 485×24 + 504 = day 506 of the 365-frame.
pub const ANCHOR_A_HOURS: i64 = 12144;
/// Anchor B ("winter", hours) = 669×24 + 504 = day 690 of the 365-frame.
pub const ANCHOR_B_HOURS: i64 = 16560;

// ---- the engine's CFixedPoint::Sin/Cos (1e5 scaled radians) — verbatim ----

/// sub_1029c9a30 (CFixedPoint::Sin): input = radians ×1e5; output = sin ×1e5.
/// Taylor x − x³/6 + x⁵/120 with the engine's TRUNCATING integer divisions
/// and the mod-2π / fold-to-[0,π/2] pipeline, exact.
pub fn sin_1e5(x_in: i64) -> i64 {
    // ((x % 628319); + 628319 if negative
    let mut x = x_in % 628_319;
    if x < 0 {
        x += 628_319;
    }
    // if x >= 314160: x -= 314159, negate the result
    // (the engine's compare is 0x4cb30, the subtract 0x4cb2f — both kept)
    let neg = x >= 314_160;
    if neg {
        x -= 314_159;
    }
    // mirror to [0, π/2]: u = x if x < 157081 else 314160 − x
    let u = if x >= 157_081 { 314_160 - x } else { x };
    let x2 = u * u;
    let t = x2 / 100_000 * u;
    let mut result =
        u - t / 600_000 + t / 100_000 * u / 100_000 * u / 100_000 * 100_000 / 12_000_000;
    if neg {
        result = -result;
    }
    result
}

/// sub_1029c9c90 (CFixedPoint::Cos) = Sin(x + π/2), verbatim.
pub fn cos_1e5(x: i64) -> i64 {
    sin_1e5((0x26598 + x) % 628_319)
}

// ---- the manager law (sub_100ae1f50) ----

/// The engine's "today" in the leap-agnostic 365-frame — the
/// 0x100ae2336 construction: `x mod 8760` (hours into a 365-day
/// frame-year, leap days counted as ordinary days — the SAME
/// drift-by-design as the weather windows, session-34), ÷24, +365.
/// My arithmetic identity (x/24 − 365·(x/8760) + 365) matches it
/// exactly for x ≥ 0 (8760·q is always divisible by 24).
pub fn today_365frame(hours_since_epoch: i64) -> i64 {
    hours_since_epoch / 24 - 365 * (hours_since_epoch / 8760) + 365
}

/// The manager's target sun state for a game hour. Returns
/// `(sun_dir (normalized, [x,y,z]), season_blend)`. All the integer
/// math is the engine's, verbatim (truncating division order kept).
pub fn manager_target(hours_since_epoch: i64) -> ([f32; 3], f32) {
    let today = today_365frame(hours_since_epoch);
    let a = ANCHOR_A_HOURS / 24;
    let b = ANCHOR_B_HOURS / 24;

    // the angle law (degrees ×1e5):
    //   in-window:            −500000 + 1e6×frac
    //   before A / after B:   +500000 − 1e6×frac  (year-wrapped windows)
    let theta: i64 = if today >= a && today <= b {
        // 0x100ae23e3: rax = (10e9×delta) / (window×1e5) [idiv], ×2, ×5
        let window = b - a;
        if window != 0 {
            let rax = 10_000_000_000i64 * (today - a) / (window * 100_000);
            -500_000 + rax * 2 * 5
        } else {
            // sentinel 0x9fffffff6 (unreachable with the shipped constants)
            0x9fffffff6u64 as i64
        }
    } else if today > b {
        // after B: window = (A + 365 days) − B
        let a_next = (ANCHOR_A_HOURS + 8760) / 24;
        let window = a_next - b;
        if window != 0 {
            let rax = 10_000_000_000i64 * (today - b) / (window * 100_000);
            500_000 - rax * 2 * 5
        } else {
            0xfffffff60007a12au64 as i64 // sentinel (unreachable)
        }
    } else {
        // before A: window = A − (B − 365 days)
        let b_prev = (ANCHOR_B_HOURS - 8760) / 24;
        let window = a - b_prev;
        if window != 0 {
            let rax = 10_000_000_000i64 * (today - b_prev) / (window * 100_000);
            500_000 - rax * 2 * 5
        } else {
            0xfffffff60007a12au64 as i64 // sentinel (unreachable)
        }
    };

    // the season blend (+0x368): (1e10 + (θ/5)×1e5)/2e5 = 0.5 + θ/1e6
    // → sweeps 0.0 at the summer anchor → 1.0 at the winter anchor
    let blend = (10_000_000_000i64 + (theta / 5) * 100_000) / 200_000;

    // sin/cos input: (θ/180)×314159/100000 = radians×1e5
    let rad = (theta / 180) * 314_159 / 100_000;
    let s = sin_1e5(rad).clamp(-100_000, 100_000);
    let c = cos_1e5(rad).clamp(-100_000, 100_000);

    // THE ROTATION (the final stores, raw-asm-verified):
    //   sunX(+0x358) = SIN·B/1e5 + COS·A/1e5 = sin θ
    //   sunZ(+0x360) = SIN·A/1e5 + COS·B/1e5 = cos θ
    // where (A, B) = the previous (+0x358, +0x360) = (0, 1e5).
    // So sun = (sin θ, 0, cos θ) — at θ≈0 the vector points +z, and
    // the SHADER's DayNightFactor(dot(globe, .yzw)) is maximized on
    // that meridian → the uniform is effectively the ANTI-SUN /
    // midnight direction (night where dot is max): at hourOfDay 0
    // the NIGHT centers on GMT (midnight at Greenwich, civil-correct
    // — verified: Berlin dot +0.77 at h=0, −0.77 at h=12).
    let sun_x = s;
    let sun_z = c;

    ([sun_x as f32 / 100_000.0, 0.0, sun_z as f32 / 100_000.0], blend as f32 / 100_000.0)
}

// ---- the map-side per-frame state (sub_1019091a0) ----

/// The CPdxMap day/night state: the smoothed hour fraction
/// (`DayNight_Hour_SunDir.x`) and the smoothed, normalized sun
/// direction (`.yzw`).
#[derive(Clone, Copy, Debug)]
pub struct DayNight {
    /// map+0x5ce8 — the hour fraction (hourOfDay/24 target).
    pub hour_frac: f32,
    /// map+0x5cf8 — the normalized sun direction (x, 0, z).
    pub sun_dir: [f32; 3],
    /// the manager's season blend (+0x368), for follow-up consumers.
    pub season_blend: f32,
    /// map+0x5cf0 — the last game hour seen (the ≥24h snap).
    last_hours: i64,
    /// true until the first update (the ctor snaps instead of lerping).
    primed: bool,
}

impl DayNight {
    pub fn new(hours_since_epoch: i64) -> DayNight {
        let (sun, blend) = manager_target(hours_since_epoch);
        let hod = (hours_since_epoch % 24 + 24) % 24;
        DayNight {
            hour_frac: hod as f32 / 24.0,
            sun_dir: normalize(sun),
            season_blend: blend,
            last_hours: hours_since_epoch,
            primed: true,
        }
    }

    /// Per-frame update: lerp toward the manager's targets with
    /// `clamp(dt × 12, 0.001, 1)`, snap after a ≥24h clock jump
    /// (sub_1019091a0's `rax_14 > 0x17` gate), wrap the hour fraction
    /// across midnight, re-normalize the sun vector.
    pub fn update(&mut self, dt: f32, hours_since_epoch: i64) {
        self.season_blend = manager_target(hours_since_epoch).1;
        let hours_since_last = hours_since_epoch - self.last_hours;
        self.last_hours = hours_since_epoch;
        let blend = (dt * 12.0).clamp(0.001, 1.0); // the 0x3a83126f floor

        let hod = (hours_since_epoch % 24 + 24) % 24;
        let target = hod as f32 / 24.0;

        if !self.primed || hours_since_last > 24 {
            self.hour_frac = target;
            let (sun, _) = manager_target(hours_since_epoch);
            self.sun_dir = normalize(sun);
            return;
        }

        // the hour fraction: lerp with the +1 wrap when crossing midnight
        let mut hf = self.hour_frac;
        if hf <= target {
            hf += (target - hf) * blend;
        } else {
            hf += (target + 1.0 - hf) * blend;
            if hf >= 1.0 {
                hf -= 1.0;
            }
        }
        self.hour_frac = hf;

        // the sun dir: lerp each component, then Normalize
        let (sun, _) = manager_target(hours_since_epoch);
        self.sun_dir = normalize([
            self.sun_dir[0] + (sun[0] - self.sun_dir[0]) * blend,
            self.sun_dir[1] + (sun[1] - self.sun_dir[1]) * blend,
            self.sun_dir[2] + (sun[2] - self.sun_dir[2]) * blend,
        ]);
    }

    /// `DayNight_Hour_SunDir` — the float4 uniform (hour frac, sun xyz).
    pub fn hour_sun_dir(&self) -> [f32; 4] {
        [self.hour_frac, self.sun_dir[0], self.sun_dir[1], self.sun_dir[2]]
    }

    /// True once the smoothed hour fraction and sun direction match the
    /// target for `game_hours` within tight tolerances (`< 1e-4` / `< 1e-7`),
    /// so the renderer can stop scheduling continuous redraws at idle.
    pub fn is_settled(&self, game_hours: i64) -> bool {
        if !self.primed {
            return false;
        }
        let hod = (game_hours % 24 + 24) % 24;
        let target_hf = hod as f32 / 24.0;
        let mut dh = (self.hour_frac - target_hf).abs();
        if dh > 0.5 {
            dh = 1.0 - dh;
        }
        if dh >= 1e-4 {
            return false;
        }
        let (sun_raw, _) = manager_target(game_hours);
        let target_sun = normalize(sun_raw);
        let dx = self.sun_dir[0] - target_sun[0];
        let dy = self.sun_dir[1] - target_sun[1];
        let dz = self.sun_dir[2] - target_sun[2];
        dx * dx + dy * dy + dz * dz < 1e-7
    }
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l == 0.0 {
        return v;
    }
    [v[0] / l, v[1] / l, v[2] / l]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sin/cos: the fixed-point Taylor matches libm within ~0.005
    /// (the ENGINE's own precision budget — the Taylor lacks the
    /// x⁷ term, so values near π/2 run ~+0.0045 hot; the day/night
    /// caller clamps to ±1.0, which is why the clamp exists).
    #[test]
    fn fixed_point_sin_cos() {
        for deg in [0i64, 1, 5, 30, 45, 90, 135, 179, 180, 181, 270, 355, 359] {
            let rad = deg as f64 * std::f64::consts::PI / 180.0;
            let s = sin_1e5((rad * 100_000.0) as i64) as f64 / 100_000.0;
            let c = cos_1e5((rad * 100_000.0) as i64) as f64 / 100_000.0;
            assert!((s - rad.sin()).abs() < 0.006, "sin {deg}°: {s} vs {}", rad.sin());
            assert!((c - rad.cos()).abs() < 0.006, "cos {deg}°: {c} vs {}", rad.cos());
        }
        // negative angles (the sunrise side of the wave)
        let rad = -5.0f64 * std::f64::consts::PI / 180.0;
        assert!((sin_1e5((rad * 100_000.0) as i64) as f64 / 100_000.0 - rad.sin()).abs() < 0.006);
        assert!((cos_1e5((rad * 100_000.0) as i64) as f64 / 100_000.0 - rad.cos()).abs() < 0.006);
        // the engine's own hot-by-construction value at π/2 (the
        // caller's ±100000 clamp exists for exactly this)
        assert!(cos_1e5(0) > 100_000);
    }

    /// The anchors recomputed from the engine's own month table, the
    /// engine's own way (sum → +365 → ÷365 → −367×q → +365 → month walk
    /// → ×24 + 504).
    #[test]
    fn anchor_constants() {
        let build = |months: usize| -> i64 {
            let sum: i64 = DAY_OF_MONTH_TABLE[..months].iter().sum();
            let q = (sum + 365) / 365;
            let day = sum - 367 * q + 365;
            let mut months_before = 0i64;
            let mut d = day;
            for m in DAY_OF_MONTH_TABLE.iter() {
                if d < *m {
                    break;
                }
                d -= m;
                months_before += m;
            }
            (q.abs() * 365 + months_before) * 24 + 504
        };
        assert_eq!(build(5), ANCHOR_A_HOURS); // 12144 (day 506)
        assert_eq!(build(11), ANCHOR_B_HOURS); // 16560 (day 690)
    }

    /// The seasonal wave: −5° at the summer anchor, +5° at the winter
    /// anchor, 0 mid-window, and CONTINUOUS across the year wrap
    /// (today = 365 vs 730 must agree — the engine's Dec-31/Jan-1
    /// seam, verified in the disassembly's three windows). The sun
    /// is checked against the engine's OWN sin/cos at the exact wave
    /// angle (the rotation law: sun = (cos θ, 0, sin θ)).
    #[test]
    fn seasonal_wave() {
        let sun_at = |today: i64| {
            // hours since epoch for a given 365-frame "today":
            // dayOfYear365 = today − 365; any year with the same frame
            let day = today - 365;
            // pick hour 0 of the day: x = (years×8760 + day×24)
            let x = 100 * 8760 + day * 24;
            manager_target(x).0
        };
        // the engine's sun at the exact wave angle θ:
        // sun = (clamp(sin(θ_rad)), 0, clamp(cos(θ_rad)))
        let expect = |theta: i64| -> (f32, f32) {
            let rad = (theta / 180) * 314_159 / 100_000;
            let s = sin_1e5(rad).clamp(-100_000, 100_000) as f32 / 100_000.0;
            let c = cos_1e5(rad).clamp(-100_000, 100_000) as f32 / 100_000.0;
            (s, c) // (x, z)
        };
        // at anchor A: θ = −5° → sun = (sin(−5°), 0, cos(−5°))
        let (es, ec) = expect(-500_000);
        let s = sun_at(ANCHOR_A_HOURS / 24);
        assert!((s[2] - ec).abs() < 1e-6, "summer cos: {} vs {ec}", s[2]);
        assert!((s[0] - es).abs() < 1e-6, "summer sin: {} vs {es}", s[0]);
        // at anchor B: θ = +5°
        let (es, ec) = expect(500_000);
        let s = sun_at(ANCHOR_B_HOURS / 24);
        assert!((s[2] - ec).abs() < 1e-6, "winter cos: {} vs {ec}", s[2]);
        assert!((s[0] - es).abs() < 1e-6, "winter sin: {} vs {es}", s[0]);
        // mid-window: θ = 0 → sun = (0, 0, 1) — the +z midnight vector
        let mid = (ANCHOR_A_HOURS / 24 + ANCHOR_B_HOURS / 24) / 2;
        let s = sun_at(mid);
        assert!(s[0].abs() < 1e-6, "mid: {:?}", s);
        assert!((s[2] - 1.0).abs() < 1e-6);
        // the sun stays equatorial (y = 0, the +0x350 finding)
        assert_eq!(sun_at(mid)[1], 0.0);
        // year-wrap continuity: Jan 1 (365) vs Dec 31 (730)
        let jan1 = sun_at(365);
        let dec31 = sun_at(730);
        assert!(
            (jan1[0] - dec31[0]).abs() < 1e-6 && (jan1[2] - dec31[2]).abs() < 1e-6,
            "seam: {jan1:?} vs {dec31:?}"
        );
    }

    /// THE CIVIC PHASE — the engine's day/night is civil-correct:
    /// at hourOfDay 0 the night centers on the GMT meridian
    /// (midnight at Greenwich), at h=12 the day does. The 1936
    /// campaign start lands at engine today=468 (the leap-agnostic
    /// frame's phase — verified against the engine's construction).
    #[test]
    fn campaign_start_and_civic_phase() {
        // 1936.1.1 00:00 in engine hours (days since 0001-01-01):
        // 1935 years × 365 + 468 leap days = 706,743 days
        assert_eq!(days_from_civil(1936, 1, 1), 706_743);
        let x = 706_743 * 24;
        assert_eq!(today_365frame(x), 468);
        // θ = −290,055 (before-A window: +500000 − 1e6×(468−325)/181)
        // → sun = (−0.0506, 0, 0.9987)
        let (sun, _) = manager_target(x);
        assert!((sun[0] - (-0.0506)).abs() < 0.002, "sun.x: {}", sun[0]);
        assert!((sun[2] - 0.9987).abs() < 0.002, "sun.z: {}", sun[2]);
        // Berlin (≈50km east of GMT = 50 world units, mid-latitude):
        // dot(globe, sun) at h=0 ≈ +0.78 → FULL NIGHT (midnight at GMT)
        // at h=12 → −0.78 → FULL DAY
        let berlin_globe = |h: f32| {
            let x = ((50.0 / 5616.0) + h) * 2.0 * std::f32::consts::PI;
            [x.sin() * 0.78, -0.218, x.cos() * 0.78]
        };
        let g0 = berlin_globe(0.0);
        let dot0 = g0[0] * sun[0] + g0[2] * sun[2];
        assert!(dot0 > 0.5, "midnight dot: {dot0}");
        let g12 = berlin_globe(0.5);
        let dot12 = g12[0] * sun[0] + g12[2] * sun[2];
        assert!(dot12 < -0.5, "noon dot: {dot12}");
    }

    /// The season blend (+0x368): (1e10 + (θ/5)×1e5)/2e5 = 0.5 + θ/1e6
    /// → 0.0 at the summer anchor, 1.0 at the winter anchor, 0.5 mid.
    #[test]
    fn season_blend_band() {
        let blend = |today: i64| {
            let day = today - 365;
            manager_target(100 * 8760 + day * 24).1
        };
        assert!((blend(ANCHOR_A_HOURS / 24) - 0.0).abs() < 1e-4);
        assert!((blend(ANCHOR_B_HOURS / 24) - 1.0).abs() < 1e-4);
        assert!((blend((ANCHOR_A_HOURS / 24 + ANCHOR_B_HOURS / 24) / 2) - 0.5).abs() < 1e-4);
    }

    /// The 365-frame "today" law: hours → dayOfYear365 + 365 (the
    /// engine's x/24 − 365×(x/8760), leap-agnostic by construction).
    #[test]
    fn today_frame() {
        // 0001-01-01 00:00 → 365; +24h → 366; a full 365-day year → wraps
        assert_eq!(today_365frame(0), 365);
        assert_eq!(today_365frame(24), 366);
        assert_eq!(today_365frame(365 * 24), 365); // the frame wraps
        assert_eq!(today_365frame(8760 + 0), 365);
    }

    /// The map-side smoothing: the 12/s lerp rate, the 0.001 floor,
    /// the ≥24h snap, and the midnight wrap.
    #[test]
    fn map_smoothing() {
        // start of 1936: midnight, hour_frac target 0
        let x0 = (1936 - 1) as i64 * 8760 + 0 * 24; // leap-agnostic frame hour
        let mut dn = DayNight::new(x0);
        assert_eq!(dn.hour_frac, 0.0);

        // +6 hours of game time, 60 fps frames: hour_frac approaches
        // 6/24 = 0.25 exponentially at rate 12/s
        let x1 = x0 + 6;
        for _ in 0..(60 * 10) {
            dn.update(1.0 / 60.0, x1);
        }
        assert!((dn.hour_frac - 0.25).abs() < 0.01, "frac: {}", dn.hour_frac);

        // crossing midnight wraps through +1 (23h → 0h)
        let x2 = x0 + 23;
        for _ in 0..(60 * 10) {
            dn.update(1.0 / 60.0, x2);
        }
        let f23 = dn.hour_frac;
        let x3 = x0 + 24; // midnight: target 0.0
        dn.update(1.0 / 60.0, x3);
        assert!(dn.hour_frac > f23 || dn.hour_frac < 0.1, "wrap: {f23} → {}", dn.hour_frac);

        // a ≥24h clock jump snaps instead of lerping
        let mut dn2 = DayNight::new(x0);
        dn2.update(1.0 / 60.0, x0 + 24 * 7);
        assert_eq!(dn2.hour_frac, 0.0); // snapped to the new hour's target

        // the sun vector stays normalized through the lerp
        let n = dn2.sun_dir;
        assert!((n[0] * n[0] + n[1] * n[1] + n[2] * n[2] - 1.0).abs() < 1e-5);

        // is_settled: true immediately after construction, false on hour jump,
        // true again once the smoothing converges.
        let mut dn3 = DayNight::new(x0);
        assert!(dn3.is_settled(x0));
        assert!(!dn3.is_settled(x0 + 6));
        for _ in 0..120 {
            dn3.update(1.0 / 60.0, x0 + 6);
        }
        assert!(dn3.is_settled(x0 + 6));
    }

    #[test]
    fn is_settled_tracks_hour_wrap_and_sun_dir() {
        let x0 = (1936 - 1) as i64 * 8760 + 23; // 23:00
        let mut dn = DayNight::new(x0);
        assert!(dn.is_settled(x0));

        // 1-hour step across midnight (23h -> 0h): unsettled until lerped
        let x1 = x0 + 1;
        assert!(!dn.is_settled(x1));
        for _ in 0..120 {
            dn.update(1.0 / 60.0, x1);
        }
        assert!(dn.is_settled(x1));

        // Same hour of day on a different season: sun_dir mismatch keeps it unsettled
        let x_summer = x1 + 24 * 120;
        assert!(!dn.is_settled(x_summer));
        dn.update(1.0 / 60.0, x_summer); // >24h jump snaps both hour and sun
        assert!(dn.is_settled(x_summer));
    }
}
