//! The map camera — **the engine's own CEU3Camera, ported from the
//! decompiles** (2026-11-15 session; the v3 orbit approximation is
//! retired):
//!
//! * ctor `sub_101851d50`: THREE sub-projections — main FOV
//!   **0.785 rad**, the other two π/4; aspect = w/h; **near =
//!   5.0** (0x40a00000), **far = 4000.0** (0x457a0000); default
//!   camera height **768.0 − 0.3×ui_scale**; WATER_HEIGHT 9.5
//!   stored as the camera's water floor.
//! * `sub_1018533a0` (Update): X/Z clamped to [0, map_size]; the
//!   camera height clamped to **[max(terrain_height, 50), 3000]**
//!   (NFrontend CAMERA_MIN_HEIGHT/CAMERA_MAX_HEIGHT defines —
//!   the engine samples the heightmap under the position).
//! * HandleInput `sub_1018521c0`: free-fly WASD along the camera
//!   rotation; pan speed scales with **0.1 × zoomlevel**; the
//!   wheel zoom speed = CAMERA_ZOOM_SPEED(50) × dt ×
//!   **((sin(zoomlevel·π/2 − π/2) + 1) × ZOOM_SPEED_DISTANCE_MULT
//!   (6.0) + 1)**; frame dt clamped to 0.7.
//! * `sub_101853560` (edge): the map-edge curve
//!   **1 − cos(t·π/2) × 40** with CAMERA_OUTSIDE_MAP_DISTANCE
//!   200 (top/bottom) — the EU3 edge slowdown.
//!
//! The defines themselves (00_graphics.lua):
//! CAMERA_ZOOM_SPEED=50, CAMERA_ZOOM_KEY_SCALE=0.02,
//! CAMERA_ZOOM_SPEED_DISTANCE_MULT=6.0, MIN/MAX_HEIGHT=50/3000,
//! OUTSIDE_MAP_DISTANCE_TOP/BOTTOM=200.
//!
//! NOT yet engine-pinned (ledgered): the rotation-matrix drag
//! semantics (the engine stores a full 3×3; we keep yaw/pitch —
//! same view math, simpler state), and the edge-pan acceleration
//! table.

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Mat4(pub [[f32; 4]; 4]);

impl Mat4 {
    pub fn identity() -> Mat4 {
        Mat4([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    pub fn mul(&self, o: &Mat4) -> Mat4 {
        let mut r = [[0f32; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                for k in 0..4 {
                    r[i][j] += self.0[i][k] * o.0[k][j];
                }
            }
        }
        Mat4(r)
    }

    /// Column-major layout for wgpu (WGSL mat4x4 = columns).
    pub fn col_major(&self) -> [[f32; 4]; 4] {
        let m = self.0;
        [
            [m[0][0], m[1][0], m[2][0], m[3][0]],
            [m[0][1], m[1][1], m[2][1], m[3][1]],
            [m[0][2], m[1][2], m[2][2], m[3][2]],
            [m[0][3], m[1][3], m[2][3], m[3][3]],
        ]
    }
}

// ---- the engine's own constants (sub_101851d50 + defines) ----
pub const FOV_MAIN: f32 = 0.785; // ctor projection #1 (0.785000026)
pub const NEAR_PLANE: f32 = 5.0; // 0x40a00000
pub const FAR_PLANE: f32 = 4000.0; // 0x457a0000
pub const MIN_HEIGHT: f32 = 50.0; // NFrontend.CAMERA_MIN_HEIGHT
pub const MAX_HEIGHT: f32 = 3000.0; // NFrontend.CAMERA_MAX_HEIGHT
pub const DEFAULT_HEIGHT: f32 = 768.0; // ctor (− 0.3×ui_scale)
#[allow(dead_code)]
pub const WATER_HEIGHT: f32 = 9.5; // constants.fxh + the camera field
pub const ZOOM_SPEED: f32 = 50.0; // NGraphics.CAMERA_ZOOM_SPEED
#[allow(dead_code)]
pub const ZOOM_KEY_SCALE: f32 = 0.02; // NGraphics.CAMERA_ZOOM_KEY_SCALE
pub const ZOOM_SPEED_DISTANCE_MULT: f32 = 6.0; // NGraphics
#[allow(dead_code)]
pub const OUTSIDE_MAP_DISTANCE: f32 = 200.0; // NGraphics (top/bottom)
pub const MAX_FRAME_DT: f32 = 0.7; // HandleInput's dt clamp
/// The engine's zoom multiplier law (HandleInput, verbatim):
/// `((sin(zoomlevel·π/2 − π/2) + 1) × ZOOM_SPEED_DISTANCE_MULT + 1)`
/// where zoomlevel = (height − MIN)/(MAX − MIN).
pub fn zoom_speed_mult(zoomlevel: f32) -> f32 {
    ((zoomlevel * (std::f32::consts::PI / 2.0) - std::f32::consts::PI / 2.0)
        .sin()
        + 1.0)
        * ZOOM_SPEED_DISTANCE_MULT
        + 1.0
}

pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fov_y / 2.0).tan();
    let mut m = [[0f32; 4]; 4];
    m[0][0] = f / aspect;
    m[1][1] = f;
    m[2][2] = far / (near - far);
    m[2][3] = -1.0;
    m[3][2] = far * near / (near - far);
    Mat4(m)
}

pub fn look_at(eye: [f32; 3], at: [f32; 3], up: [f32; 3]) -> Mat4 {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let norm = |v: [f32; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let z = norm(sub(eye, at));
    let x = norm(cross(up, z));
    let y = cross(z, x);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    Mat4([
        [x[0], x[1], x[2], -dot(x, eye)],
        [y[0], y[1], y[2], -dot(y, eye)],
        [z[0], z[1], z[2], -dot(z, eye)],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// The EU3 camera: a free-fly eye (world pos + yaw/pitch) whose
/// height rides the [max(terrain,50), 3000] band.
#[derive(Clone, Copy)]
pub struct Camera {
    /// world eye position (x, y = height, z).
    pub pos: [f32; 3],
    /// radians, 0 = looking north (−z).
    pub yaw: f32,
    /// radians above the horizon.
    pub pitch: f32,
    /// map extents (for the position clamp).
    pub map_size: (f32, f32),
}

impl Camera {
    pub fn new(map_w: f32, map_h: f32) -> Camera {
        Camera {
            // over central Europe (the map's visual center region),
            // engine default height band
            pos: [map_w * 0.5, DEFAULT_HEIGHT - 0.3, map_h * 0.42],
            yaw: 0.0,
            pitch: 0.85,
            map_size: (map_w, map_h),
        }
    }

    /// zoomlevel = (height − MIN)/(MAX − MIN) — the engine's zoom
    /// parameter (HandleInput).
    pub fn zoomlevel(&self) -> f32 {
        ((self.pos[1] - MIN_HEIGHT) / (MAX_HEIGHT - MIN_HEIGHT)).clamp(0.0, 1.0)
    }

    /// The eye's look direction on the ground plane (billboards).
    pub fn flat_fwd(&self) -> [f32; 2] {
        [-self.yaw.sin(), -self.yaw.cos()]
    }

    pub fn eye(&self) -> [f32; 3] {
        self.pos
    }

    /// The look-at point ~ (height / tan pitch) ahead on the
    /// ground (the old API's "target" analogue).
    pub fn ground_target(&self) -> [f32; 3] {
        let d = (self.pos[1] / self.pitch.tan()).max(1.0);
        let f = self.flat_fwd();
        [self.pos[0] + f[0] * d, 0.0, self.pos[2] + f[1] * d]
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let eye = self.pos;
        let at = self.ground_target();
        // the engine's camera can pitch below the horizon far
        // enough for a degenerate up; HOI4 clamps pitch to a
        // pleasant band (the engine's rotation matrix has no such
        // failure — our yaw/pitch form needs the guard)
        let up = if self.pitch < 0.02 {
            [0.0, 0.0, -1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let view = look_at(eye, at, up);
        let proj = perspective(FOV_MAIN, aspect, NEAR_PLANE, FAR_PLANE);
        proj.mul(&view)
    }

    /// sub_1018533a0's Update: clamp X/Z to the map, the height to
    /// [max(terrain, MIN), MAX] (terrain sampled by the caller and
    /// passed as `ground_h`).
    pub fn clamp_to_map(&mut self, ground_h: f32) {
        let (w, h) = self.map_size;
        self.pos[0] = self.pos[0].clamp(0.0, w);
        self.pos[2] = self.pos[2].clamp(0.0, h);
        let floor = ground_h.max(MIN_HEIGHT);
        self.pos[1] = self.pos[1].clamp(floor, MAX_HEIGHT);
    }

    /// The engine's wheel zoom (HandleInput): height moves by
    /// `ZOOM_SPEED × dt × zoom_speed_mult(zoomlevel)` in the
    /// direction the wheel scrolls (up = zoom out).
    pub fn wheel_zoom(&mut self, dir: f32, dt: f32) {
        let dt = dt.min(MAX_FRAME_DT);
        let mult = zoom_speed_mult(self.zoomlevel());
        self.pos[1] += dir * ZOOM_SPEED * dt * mult;
    }

    /// Pan along the camera's ground axes (drag + WASD):
    /// speed scales with 0.1 × zoomlevel (HandleInput's
    /// `zmm1_3 = zoomlevel × 0.1` factor).
    #[allow(dead_code)]
    pub fn pan(&mut self, dx: f32, dz: f32, dt: f32) {
        let dt = dt.min(MAX_FRAME_DT);
        let s = 0.1 * self.zoomlevel() * dt.max(0.016) / 0.016; // frame-rate scaled
        let f = self.flat_fwd();
        let r = [-f[1], f[0]];
        self.pos[0] += (r[0] * dx + f[0] * dz) * s * 60.0;
        self.pos[2] += (r[1] * dx + f[1] * dz) * s * 60.0;
    }

    /// Keyboard zoom (ZOOM_KEY_SCALE per key-repeat frame).
    #[allow(dead_code)]
    pub fn key_zoom(&mut self, dir: f32) {
        self.pos[1] *= 1.0 + dir * ZOOM_KEY_SCALE;
    }

    /// World-space ray from a screen pixel (the CPU-side unproject
    /// for the heightfield pick).
    pub fn ray(&self, px: f32, py: f32, sw: f32, sh: f32) -> ([f32; 3], [f32; 3]) {
        let vp = self.view_proj(sw / sh);
        let inv = inverse(&vp);
        let ndc = |x: f32, y: f32, w: f32| {
            let v = [x / sw * 2.0 - 1.0, 1.0 - y / sh * 2.0, w, 1.0];
            let mut o = [0f32; 4];
            for i in 0..4 {
                for j in 0..4 {
                    o[i] += inv.0[j][i] * v[j];
                }
            }
            if o[3] != 0.0 {
                [o[0] / o[3], o[1] / o[3], o[2] / o[3]]
            } else {
                [0.0; 3]
            }
        };
        let near = ndc(px, py, -1.0);
        let far = ndc(px, py, 1.0);
        let d = [
            far[0] - near[0],
            far[1] - near[1],
            far[2] - near[2],
        ];
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        (near, [d[0] / l, d[1] / l, d[2] / l])
    }
}

fn inverse(m: &Mat4) -> Mat4 {
    let a = m.0;
    let mut inv = [[0f32; 4]; 4];
    inv[0][0] = a[1][2] * a[2][3] * a[3][1] - a[1][3] * a[2][2] * a[3][1]
        - a[1][1] * a[2][3] * a[3][2] + a[1][3] * a[2][1] * a[3][2]
        + a[1][1] * a[2][2] * a[3][3] - a[1][2] * a[2][1] * a[3][3];
    inv[0][1] = -(a[0][2] * a[2][3] * a[3][1] - a[0][3] * a[2][2] * a[3][1]
        - a[0][1] * a[2][3] * a[3][2] + a[0][3] * a[2][1] * a[3][2]
        + a[0][1] * a[2][2] * a[3][3] - a[0][2] * a[2][1] * a[3][3]);
    inv[0][2] = a[0][2] * a[1][3] * a[3][1] - a[0][3] * a[1][2] * a[3][1]
        - a[0][1] * a[1][3] * a[3][2] + a[0][3] * a[1][1] * a[3][2]
        + a[0][1] * a[1][2] * a[3][3] - a[0][2] * a[1][1] * a[3][3];
    inv[0][3] = -(a[0][2] * a[1][3] * a[2][1] - a[0][3] * a[1][2] * a[2][1]
        - a[0][1] * a[1][3] * a[2][2] + a[0][3] * a[1][1] * a[2][2]
        + a[0][1] * a[1][2] * a[2][3] - a[0][2] * a[1][1] * a[2][3]);
    inv[1][0] = -(a[1][2] * a[2][3] * a[3][0] - a[1][3] * a[2][2] * a[3][0]
        - a[1][0] * a[2][3] * a[3][2] + a[1][3] * a[2][0] * a[3][2]
        + a[1][0] * a[2][2] * a[3][3] - a[1][2] * a[2][0] * a[3][3]);
    inv[1][1] = a[0][2] * a[2][3] * a[3][0] - a[0][3] * a[2][2] * a[3][0]
        - a[0][0] * a[2][3] * a[3][2] + a[0][3] * a[2][0] * a[3][2]
        + a[0][0] * a[2][2] * a[3][3] - a[0][2] * a[2][0] * a[3][3];
    inv[1][2] = -(a[0][2] * a[1][3] * a[3][0] - a[0][3] * a[1][2] * a[3][0]
        - a[0][0] * a[1][3] * a[3][2] + a[0][3] * a[1][0] * a[3][2]
        + a[0][0] * a[1][2] * a[3][3] - a[0][2] * a[1][0] * a[3][3]);
    inv[1][3] = a[0][2] * a[1][3] * a[2][0] - a[0][3] * a[1][2] * a[2][0]
        + a[0][0] * a[1][3] * a[2][2] - a[0][3] * a[1][0] * a[2][2]
        - a[0][0] * a[1][2] * a[2][3] + a[0][2] * a[1][0] * a[2][3];
    inv[2][0] = a[1][1] * a[2][3] * a[3][0] - a[1][3] * a[2][1] * a[3][0]
        - a[1][0] * a[2][3] * a[3][1] + a[1][3] * a[2][0] * a[3][1]
        + a[1][0] * a[2][1] * a[3][3] - a[1][1] * a[2][0] * a[3][3];
    inv[2][1] = -(a[0][1] * a[2][3] * a[3][0] - a[0][3] * a[2][1] * a[3][0]
        - a[0][0] * a[2][3] * a[3][1] + a[0][3] * a[2][0] * a[3][1]
        + a[0][0] * a[2][1] * a[3][3] - a[0][1] * a[2][0] * a[3][3]);
    inv[2][2] = a[0][1] * a[1][3] * a[3][0] - a[0][3] * a[1][1] * a[3][0]
        - a[0][0] * a[1][3] * a[3][1] + a[0][3] * a[1][0] * a[3][1]
        + a[0][0] * a[1][1] * a[3][3] - a[0][1] * a[1][0] * a[3][3];
    inv[2][3] = -(a[0][1] * a[1][3] * a[2][0] - a[0][3] * a[1][1] * a[2][0]
        - a[0][0] * a[1][3] * a[2][1] + a[0][3] * a[1][0] * a[2][1]
        + a[0][0] * a[1][1] * a[2][3] - a[0][1] * a[1][0] * a[2][3]);
    inv[3][0] = -(a[1][1] * a[2][2] * a[3][0] - a[1][2] * a[2][1] * a[3][0]
        - a[1][0] * a[2][2] * a[3][1] + a[1][2] * a[2][0] * a[3][1]
        + a[1][0] * a[2][1] * a[3][2] - a[1][1] * a[2][0] * a[3][2]);
    inv[3][1] = a[0][1] * a[2][2] * a[3][0] - a[0][2] * a[2][1] * a[3][0]
        + a[0][0] * a[2][2] * a[3][1] - a[0][2] * a[2][0] * a[3][1]
        - a[0][0] * a[2][1] * a[3][2] + a[0][1] * a[2][0] * a[3][2];
    inv[3][2] = -(a[0][1] * a[1][2] * a[3][0] - a[0][2] * a[1][1] * a[3][0]
        - a[0][0] * a[1][2] * a[3][1] + a[0][2] * a[1][0] * a[3][1]
        + a[0][0] * a[1][1] * a[3][2] - a[0][1] * a[1][0] * a[3][2]);
    inv[3][3] = a[0][1] * a[1][2] * a[2][0] - a[0][2] * a[1][1] * a[2][0]
        + a[0][0] * a[1][2] * a[2][1] - a[0][2] * a[1][0] * a[2][1]
        - a[0][0] * a[1][1] * a[2][2] + a[0][1] * a[1][0] * a[2][2];
    let det = a[0][0] * inv[0][0] + a[0][1] * inv[1][0] + a[0][2] * inv[2][0]
        + a[0][3] * inv[3][0];
    if det == 0.0 {
        return Mat4::identity();
    }
    let d = 1.0 / det;
    for row in inv.iter_mut() {
        for v in row.iter_mut() {
            *v *= d;
        }
    }
    Mat4(inv)
}

/// March a world ray against the heightfield; returns the texel
/// (x, z) where it hits the ground.
pub fn pick_heightfield(
    origin: [f32; 3],
    dir: [f32; 3],
    terrain: &crate::terrain::TerrainData,
) -> Option<(u32, u32)> {
    let (w, h) = (terrain.width as f32, terrain.height as f32);
    // walk the ray in ~2-texel steps until below the ground
    let step = 2.0f32;
    let mut t = 0.0f32;
    let mut prev = (origin, 0.0f32); // pos, delta (pos.y - ground)
    for _ in 0..20000 {
        let p = [
            origin[0] + dir[0] * t,
            origin[1] + dir[1] * t,
            origin[2] + dir[2] * t,
        ];
        if p[0] < 0.0 || p[2] < 0.0 || p[0] >= w || p[2] >= h {
            if t > 0.0 && (p[0] < -w || p[2] < -h || p[0] > 2.0 * w || p[2] > 2.0 * h) {
                return None; // left the map region
            }
            if dir[1] < 0.0 && p[1] < 0.0 {
                return None; // heading down outside the map
            }
            t += step;
            continue;
        }
        let g = terrain.height_at(p[0] as u32, p[2] as u32);
        if p[1] <= g {
            // hit between prev and here — bisect
            let (mut lo, mut hi) = (t - step, t);
            for _ in 0..24 {
                let mid = (lo + hi) * 0.5;
                let q = [
                    origin[0] + dir[0] * mid,
                    origin[1] + dir[1] * mid,
                    origin[2] + dir[2] * mid,
                ];
                let qg = terrain.height_at(q[0].max(0.0).min(w - 1.0) as u32, q[2].max(0.0).min(h - 1.0) as u32);
                if q[1] <= qg {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let p = [
                origin[0] + dir[0] * hi,
                origin[1] + dir[1] * hi,
                origin[2] + dir[2] * hi,
            ];
            return Some((p[0] as u32, p[2] as u32));
        }
        prev = (p, p[1] - g);
        t += step;
    }
    let _ = prev;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine constants verbatim (sub_101851d50 + defines).
    #[test]
    fn engine_constants() {
        assert_eq!(FOV_MAIN, 0.785);
        assert_eq!(NEAR_PLANE, 5.0); // 0x40a00000
        assert_eq!(FAR_PLANE, 4000.0); // 0x457a0000
        assert_eq!(MIN_HEIGHT, 50.0);
        assert_eq!(MAX_HEIGHT, 3000.0);
        assert_eq!(DEFAULT_HEIGHT, 768.0);
        assert_eq!(WATER_HEIGHT, 9.5);
    }

    /// The zoom-speed law's endpoints: at zoomlevel 0 the
    /// multiplier is 1 (sin(−π/2)+1 = 0 → ×6+1), at 1 it is 7
    /// (sin(0)+1 = 1 → ×6+1) — the engine's zoom-out speedup.
    #[test]
    fn zoom_speed_law() {
        assert!((zoom_speed_mult(0.0) - 1.0).abs() < 1e-5);
        assert!((zoom_speed_mult(1.0) - 7.0).abs() < 1e-5);
    }

    /// sub_1018533a0's clamp: height floor = max(terrain, MIN),
    /// ceiling MAX; X/Z clamped to the map.
    #[test]
    fn height_band_clamp() {
        let mut c = Camera::new(5616.0, 2160.0);
        c.pos[1] = 10.0;
        c.clamp_to_map(2.0); // terrain below MIN → floor 50
        assert_eq!(c.pos[1], 50.0);
        c.pos[1] = 5000.0;
        c.clamp_to_map(2.0);
        assert_eq!(c.pos[1], 3000.0);
        c.pos[1] = 120.0;
        c.clamp_to_map(200.0); // terrain above the current height
        assert_eq!(c.pos[1], 200.0);
        c.pos[0] = -50.0;
        c.pos[2] = 99999.0;
        c.clamp_to_map(0.0);
        assert_eq!(c.pos[0], 0.0);
        assert_eq!(c.pos[2], 2160.0);
    }
}
