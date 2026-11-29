//! The CGuiObject layout law — **instruction-exact port of the
//! engine's own `NGui::CalculateOrientedPosition` /
//! `NGui::CalculateOriginatedPosition` (sub_102658930) + the size
//! law (sub_102658bd0)**, decompiled 2026-11-15 (the session-51
//! approximation is retired).
//!
//! The anchored-rect law (sub_102658930, both switch tables
//! verbatim — the enum values are the switch cases):
//!
//! | orientation | oriented(self) | originated(parent) |
//! |---|---|---|
//! | 0 UPPER_LEFT | (0, 0) | (0, 0) |
//! | 1 UPPER_RIGHT | (−w, 0) | (Pw, 0) |
//! | 2 LOWER_LEFT | (0, −h) | (0, Ph) |
//! | 3 LOWER_RIGHT | (−w, −h) | (Pw, Ph) |
//! | 4 CENTER | (−w/2, −h/2) | (Pw/2, Ph/2) |
//! | 5 CENTER_LEFT | (0, −h/2) | (0, Ph/2) |
//! | 6 CENTER_RIGHT | (−w, −h/2) | (Pw, Ph/2) |
//! | 7 CENTER_UP | (−w/2, 0) | (Pw/2, 0) |
//! | 8 CENTER_DOWN | (−w/2, −h) | (Pw/2, Ph) |
//!
//! `top_left = position + oriented(self_size) + originated(parent_size)`
//! (the halves are arithmetic `>> 1` — floor toward −∞).
//!
//! The size law (sub_102658bd0): per axis, `%%` members scale as
//! `round_ties_even(v × parent × 0.01)` (the engine's exact
//! `_mm_round_ss` half-even emulation), then min-clamp (`if (min >
//! v) v = min`), then max-clamp (`if (max < v) v = max`) — each
//! clamp disabled by its `0x10`-style flag. The SAME oriented math
//! applies to the widget SIZE for off-axis orientations (the ctor
//! passes the size vector through sub_102658930 too).

/// The engine's EGuiOrientationType (sub_1026b47b0's parse order,
/// pinned by sub_102658930's switch cases).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    UpperLeft = 0,
    UpperRight = 1,
    LowerLeft = 2,
    LowerRight = 3,
    Center = 4,
    CenterLeft = 5,
    CenterRight = 6,
    CenterUp = 7,
    CenterDown = 8,
}

impl Orientation {
    /// The .gui string parse (sub_1026b47b0's table, case-insensitive
    /// matching against the exact 9 orientations in WIDGET_LAYOUT_CONSUMER.md
    /// §2.2; "Not a valid orientation" → UpperLeft).
    pub fn parse(s: &str) -> Orientation {
        let t = s.trim();
        if t.eq_ignore_ascii_case("UPPER_LEFT") {
            Orientation::UpperLeft
        } else if t.eq_ignore_ascii_case("UPPER_RIGHT") {
            Orientation::UpperRight
        } else if t.eq_ignore_ascii_case("LOWER_LEFT") {
            Orientation::LowerLeft
        } else if t.eq_ignore_ascii_case("LOWER_RIGHT") {
            Orientation::LowerRight
        } else if t.eq_ignore_ascii_case("CENTER") {
            Orientation::Center
        } else if t.eq_ignore_ascii_case("CENTER_LEFT") {
            Orientation::CenterLeft
        } else if t.eq_ignore_ascii_case("CENTER_RIGHT") {
            Orientation::CenterRight
        } else if t.eq_ignore_ascii_case("CENTER_UP") {
            Orientation::CenterUp
        } else if t.eq_ignore_ascii_case("CENTER_DOWN") {
            Orientation::CenterDown
        } else {
            Orientation::UpperLeft
        }
    }
}

/// `NGui::CalculateOrientedPosition` — the self-size component
/// (sub_102658930's first switch, verbatim; the halving is the
/// decompiled arithmetic `>> 1`).
pub fn oriented(self_size: (i32, i32), o: Orientation) -> (i32, i32) {
    let (w, h) = self_size;
    let half = |v: i32| (v as i64 >> 1) as i32; // arithmetic >>1 (the asm shr/adc pattern)
    match o {
        Orientation::UpperLeft => (0, 0),
        Orientation::UpperRight => (-w, 0),
        Orientation::LowerLeft => (0, -h),
        Orientation::LowerRight => (-w, -h),
        Orientation::Center => (-half(w), -half(h)),
        Orientation::CenterLeft => (0, -half(h)),
        Orientation::CenterRight => (-w, -half(h)),
        Orientation::CenterUp => (-half(w), 0),
        Orientation::CenterDown => (-half(w), -h),
    }
}

/// `NGui::CalculateOriginatedPosition` — the parent anchor
/// (sub_102658930's second switch, verbatim).
pub fn originated(parent_size: (i32, i32), o: Orientation) -> (i32, i32) {
    let (pw, ph) = parent_size;
    let half = |v: i32| (v as i64 >> 1) as i32;
    match o {
        Orientation::UpperLeft => (0, 0),
        Orientation::UpperRight => (pw, 0),
        Orientation::LowerLeft => (0, ph),
        Orientation::LowerRight => (pw, ph),
        Orientation::Center => (half(pw), half(ph)),
        Orientation::CenterLeft => (0, half(ph)),
        Orientation::CenterRight => (pw, half(ph)),
        Orientation::CenterUp => (half(pw), 0),
        Orientation::CenterDown => (half(pw), ph),
    }
}

/// The widget's top-left in parent space — **the engine's two-member
/// split** (sub_102658930, session-54 evidence):
///   `topLeft = position + oriented(self, origo) + originated(parent, orientation)`
/// `orientation` (token 0xc2) anchors to the PARENT; `origo` (token 0x66)
/// offsets by the widget's OWN size. They are independent members and
/// `origo` defaults to UpperLeft (`(0,0)`), so `UPPER_RIGHT` alone yields
/// `x = parent.w + position.x` — NOT `parent.w − w + x`. Only 4 of 465
/// shipped widgets set `origo`.
pub fn anchored_pos(
    position: (i32, i32),
    self_size: (i32, i32),
    parent_size: (i32, i32),
    o: Orientation,
    origo: Orientation,
) -> (i32, i32) {
    let a = oriented(self_size, origo);
    let b = originated(parent_size, o);
    (position.0 + a.0 + b.0, position.1 + a.1 + b.1)
}

/// The `%%` scaling law: `round_half_away_from_zero(v × parent × 0.01)` —
/// the engine's exact float math (0.00999999978f) with `roundss` mode 0x9
/// (ceil) / 0xa (floor) selected on sign; `f == 0 → 0`. The earlier
/// `round_ties_even` was wrong (session-54 evidence).
pub fn percent(v: i32, parent: i32) -> i32 {
    let x = v as f32 * parent as f32 * 0.009_999_999_78;
    if x == 0.0 {
        return 0;
    }
    // roundss with mode ceil for x>0 and floor for x<0 == round-half-away
    if x > 0.0 {
        (x + 0.5).floor() as i32
    } else {
        (x - 0.5).ceil() as i32
    }
}

/// One axis of the size law (sub_102658bd0, verbatim):
/// percentage scaling, then the min clamp, then the max clamp.
/// `is_percent` mirrors the member's flag bit; `min`/`max` are
/// `Option` because the 0x10/0x20 flags disable absent clamps.
pub fn size_axis(
    size: i32,
    parent: i32,
    size_is_percent: bool,
    min: Option<(i32, bool)>,
    max: Option<(i32, bool)>,
) -> i32 {
    let mut v = if size_is_percent { percent(size, parent) } else { size };
    if let Some((mn, mn_pct)) = min {
        let mn = if mn_pct { percent(mn, parent) } else { mn };
        if mn > v {
            v = mn;
        }
    }
    if let Some((mx, mx_pct)) = max {
        let mx = if mx_pct { percent(mx, parent) } else { mx };
        if mx < v {
            v = mx;
        }
    }
    v
}

/// A .gui length member: value + the percent marker. The shipped
/// files use BOTH `100%` and `100%%` (even mixed within one member:
/// `size = { width = 100% height = 100%% }`) — the engine's lexer
/// eats the marker run, so every trailing `%` is the percent flag.
pub fn len_of(s: &str) -> (i32, bool) {
    let t = s.trim();
    let stripped = t.trim_end_matches('%');
    let is_pct = stripped.len() != t.len();
    (stripped.trim().parse().unwrap_or(0), is_pct)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switch tables verbatim (sub_102658930).
    #[test]
    fn oriented_table() {
        let s = (10, 20);
        assert_eq!(oriented(s, Orientation::UpperLeft), (0, 0));
        assert_eq!(oriented(s, Orientation::UpperRight), (-10, 0));
        assert_eq!(oriented(s, Orientation::LowerLeft), (0, -20));
        assert_eq!(oriented(s, Orientation::LowerRight), (-10, -20));
        assert_eq!(oriented(s, Orientation::Center), (-5, -10));
        assert_eq!(oriented(s, Orientation::CenterLeft), (0, -10));
        assert_eq!(oriented(s, Orientation::CenterRight), (-10, -10));
        assert_eq!(oriented(s, Orientation::CenterUp), (-5, 0));
        assert_eq!(oriented(s, Orientation::CenterDown), (-5, -20));
    }

    #[test]
    fn originated_table() {
        let p = (100, 40);
        assert_eq!(originated(p, Orientation::UpperLeft), (0, 0));
        assert_eq!(originated(p, Orientation::UpperRight), (100, 0));
        assert_eq!(originated(p, Orientation::LowerLeft), (0, 40));
        assert_eq!(originated(p, Orientation::LowerRight), (100, 40));
        assert_eq!(originated(p, Orientation::Center), (50, 20));
        assert_eq!(originated(p, Orientation::CenterLeft), (0, 20));
        assert_eq!(originated(p, Orientation::CenterRight), (100, 20));
        assert_eq!(originated(p, Orientation::CenterUp), (50, 0));
        assert_eq!(originated(p, Orientation::CenterDown), (50, 40));
    }

    /// The full composition, **with the engine's two-member split**
    /// (session-54): `orientation` anchors to the parent, `origo` offsets
    /// by the widget's own size and DEFAULTS to UpperLeft.
    #[test]
    fn anchored_composition() {
        // UPPER_RIGHT with the default origo: x = parent.w + position.x
        // (real data: close buttons ship `x = -50` with UPPER_RIGHT)
        let pos = anchored_pos(
            (-50, 3),
            (30, 12),
            (2346, 87),
            Orientation::UpperRight,
            Orientation::UpperLeft,
        );
        assert_eq!(pos, (2346 - 50, 3));
        // with origo = UPPER_RIGHT the widget's own width is subtracted
        let pos = anchored_pos(
            (2, 3),
            (30, 12),
            (2346, 87),
            Orientation::UpperRight,
            Orientation::UpperRight,
        );
        assert_eq!(pos, (2346 - 30 + 2, 3));
        // CENTER anchoring alone does not subtract the half size
        let c = anchored_pos(
            (0, 0),
            (30, 12),
            (1000, 100),
            Orientation::Center,
            Orientation::UpperLeft,
        );
        assert_eq!(c, (500, 50));
        // CENTER + origo CENTER is the classic "centered box"
        let c = anchored_pos(
            (0, 0),
            (30, 12),
            (1000, 100),
            Orientation::Center,
            Orientation::Center,
        );
        assert_eq!(c, (500 - 15, 50 - 6));
    }

    /// The odd-size halving is arithmetic `>> 1` (floor toward
    /// −∞) — the decompiled `(x>>31 + x) >> 1` pattern.
    #[test]
    fn odd_halves_floor() {
        assert_eq!(oriented((11, 7), Orientation::Center), (-5, -3));
        assert_eq!(originated((101, 51), Orientation::Center), (50, 25));
    }

    /// The percentage law: round-HALF-AWAY-FROM-ZERO (roundss 0x9/0xa),
    /// NOT half-to-even (session-54 correction).
    #[test]
    fn percent_rounds_half_away() {
        assert_eq!(percent(100, 1920), 1920);
        assert_eq!(percent(50, 100), 50);
        // 33.66 → 34
        assert_eq!(percent(33, 102), 34);
        // exact halves go AWAY from zero
        assert_eq!(percent(5, 110), 6); // 5.5 → 6
        assert_eq!(percent(15, 110), 17); // 16.5 → 17 (away, not even)
        assert_eq!(percent(25, 110), 28); // 27.5 → 28
        assert_eq!(percent(-5, 110), -6); // −5.5 → −6
        assert_eq!(percent(0, 110), 0);
    }

    /// The size law: % then min then max.
    #[test]
    fn size_clamps() {
        assert_eq!(size_axis(50, 1000, true, None, None), 500);
        assert_eq!(size_axis(40, 1000, false, Some((50, false)), None), 50);
        assert_eq!(size_axis(900, 1000, false, None, Some((800, false))), 800);
        assert_eq!(size_axis(900, 1000, false, Some((500, false)), Some((800, false))), 800);
    }
}
