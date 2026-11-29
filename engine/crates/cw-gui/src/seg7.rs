//! The seven-segment date overlay: digits + dashes as colored
//! quads in NDC (the v1 text layer — a real font atlas is the
//! named follow-up).

/// segment layout (classic 7-seg):
/// ```text
///  _a_
/// f|   |b
///  |_g_|
/// e|   |c
///  |_d_|
/// ```
const SEGS: [&str; 10] = [
    "abcdef", // 0
    "bc",     // 1
    "abdeg",  // 2
    "abcdg",  // 3
    "bcfg",   // 4
    "acdfg",  // 5
    "acdefg", // 6
    "abc",    // 7
    "abcdefg",// 8
    "abcdfg", // 9
];

/// Push a rect (screen px → NDC triangles) with a color.
#[allow(clippy::too_many_arguments)]
fn push_rect(out: &mut Vec<f32>, x: f32, y: f32, w: f32, h: f32, col: [f32; 4], sw: u32, sh: u32) {
    let nx = |x: f32| x / sw as f32 * 2.0 - 1.0;
    let ny = |y: f32| 1.0 - y / sh as f32 * 2.0;
    let (x0, y0, x1, y1) = (nx(x), ny(y), nx(x + w), ny(y + h));
    let mut push = |px: f32, py: f32| {
        out.extend_from_slice(&[px, py, col[0], col[1], col[2], col[3]]);
    };
    // two triangles
    push(x0, y0);
    push(x1, y0);
    push(x0, y1);
    push(x1, y0);
    push(x1, y1);
    push(x0, y1);
}

/// One digit at (x, y) with cell size (w, h) and thickness t.
fn push_digit(out: &mut Vec<f32>, d: u8, x: f32, y: f32, w: f32, h: f32, t: f32, col: [f32; 4], sw: u32, sh: u32) {
    let on = |s: char| SEGS[d as usize].contains(s);
    // a: top, b: right-top, c: right-bottom, d: bottom, e: left-bottom, f: left-top, g: middle
    if on('a') { push_rect(out, x + t, y, w - 2.0 * t, t, col, sw, sh); }
    if on('b') { push_rect(out, x + w - t, y + t, t, (h - 3.0 * t) / 2.0, col, sw, sh); }
    if on('c') { push_rect(out, x + w - t, y + (h + t) / 2.0, t, (h - 3.0 * t) / 2.0, col, sw, sh); }
    if on('d') { push_rect(out, x + t, y + h - t, w - 2.0 * t, t, col, sw, sh); }
    if on('e') { push_rect(out, x, y + (h + t) / 2.0, t, (h - 3.0 * t) / 2.0, col, sw, sh); }
    if on('f') { push_rect(out, x, y + t, t, (h - 3.0 * t) / 2.0, col, sw, sh); }
    if on('g') { push_rect(out, x + t, y + (h - t) / 2.0, w - 2.0 * t, t, col, sw, sh); }
}

/// The date "1936-01-01" at the top-left of the screen.
pub fn date_verts(d: &cw_world::GameDate, sw: u32, sh: u32) -> Vec<f32> {
    let text = format!("{:04}-{:02}-{:02}", d.y, d.m, d.d);
    let mut out = Vec::new();
    let col = [0.9, 0.9, 0.75, 1.0];
    let (w, h, t) = (14.0, 24.0, 4.0);
    let mut x = 12.0f32;
    let y = 12.0f32;
    for c in text.bytes() {
        match c {
            b'0'..=b'9' => push_digit(&mut out, c - b'0', x, y, w, h, t, col, sw, sh),
            b'-' => push_rect(&mut out, x + 2.0, y + (h - t) / 2.0, w - 4.0, t, col, sw, sh),
            _ => {}
        }
        x += w + 6.0;
    }
    let _ = sh;
    out
}
