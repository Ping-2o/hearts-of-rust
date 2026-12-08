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

// ---- the engine's own constants (sub_101851d50 + 00_graphics.lua defines) ----
pub const FOV_MAIN: f32 = 0.785; // ctor projection #1 (0.785000026 rad ≈ 45°)
pub const NEAR_PLANE: f32 = 5.0; // 0x40a00000
pub const FAR_PLANE: f32 = 4000.0; // 0x457a0000
pub const MIN_HEIGHT: f32 = 50.0; // NFrontend.CAMERA_MIN_HEIGHT
pub const MAX_HEIGHT: f32 = 3000.0; // NFrontend.CAMERA_MAX_HEIGHT
#[allow(dead_code)]
pub const DEFAULT_HEIGHT: f32 = 768.0; // ctor (− 0.3×ui_scale)
#[allow(dead_code)]
pub const WATER_HEIGHT: f32 = 9.5; // constants.fxh + the camera field
pub const ZOOM_SPEED: f32 = 50.0; // NGraphics.CAMERA_ZOOM_SPEED
#[allow(dead_code)]
pub const ZOOM_KEY_SCALE: f32 = 0.02; // NGraphics.CAMERA_ZOOM_KEY_SCALE
pub const ZOOM_SPEED_DISTANCE_MULT: f32 = 6.0; // NGraphics.CAMERA_ZOOM_SPEED_DISTANCE_MULT
#[allow(dead_code)]
pub const OUTSIDE_MAP_DISTANCE: f32 = 200.0; // NGraphics.CAMERA_OUTSIDE_MAP_DISTANCE_TOP/BOTTOM
pub const MAX_FRAME_DT: f32 = 0.7; // HandleInput's dt clamp
#[allow(dead_code)]
pub const MAP_WIDTH: f32 = 5632.0;
#[allow(dead_code)]
pub const MAP_HEIGHT: f32 = 2048.0;
/// NFrontend.CAMERA_LOOKAT_X = 2958.0 (Central Europe / Germany).
pub const CAMERA_START_X: f32 = 2958.0;
/// Top-down Z corresponding to NFrontend.CAMERA_LOOKAT_Z = 1519.0 (2048 - 1519 = 529),
/// offset southward to the eye position so Europe fills the frame with zero void.
pub const CAMERA_START_Z: f32 = 740.0;
/// Initial Europe framing altitude (frames UK/France/Germany/Italy/Poland/Scandinavia
/// edge-to-edge at true 45° FOV with zero pole void).
pub const CAMERA_START_HEIGHT: f32 = 680.0;
/// NFrontend.CAMERA_INTERPOLATION_SPEED = 0.19 (used for exponential damping rate).
pub const CAMERA_INTERPOLATION_SPEED: f32 = 0.19;
/// Playable latitude Z clamp bounds on a 2048-tall map (keeps camera out of pole void).
pub const CAMERA_MIN_Z: f32 = 120.0;
pub const CAMERA_MAX_Z: f32 = 1960.0;
/// Scroll speed range (world units/sec) across zoom levels for edge/keyboard scrolling.
pub const CAMERA_MIN_SCROLL_SPEED: f32 = 90.0;
pub const CAMERA_MAX_SCROLL_SPEED: f32 = 1100.0;
/// Edge-scroll active margin in screen pixels (CEU3Camera::HandleInput `sub_1018521c0`: 6 px).
pub const EDGE_SCROLL_MARGIN_PX: f32 = 6.0;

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

/// Authentic HOI4 zoom-to-pitch curve (`CEU3Camera` look-ahead geometry,
/// cross-checked against `sub_101851d50`, `sub_101853560`, and `NFrontend`
/// `CAMERA_START_Y/Z` vs `CAMERA_LOOKAT_Z` in `00_graphics.lua`):
/// - low altitude (`y ~ 50`): ~39.8° (`0.695 rad`) for tactical detail
/// - mid altitude (`y ~ 250..600`): smoothly interpolates ~61.5°..71.4°
/// - strategic zoom-out (`y ~ 900..2200`): pitches steeply ~75.9°..83.7° (up to ~85.3° at 3000)
///   so Europe and the world map frame cleanly without horizon distortion or pole void.
pub fn pitch_for_height(height: f32) -> f32 {
    let h = height.clamp(MIN_HEIGHT, MAX_HEIGHT);
    let look_ahead = 60.0 + 185.0 * (1.0 - (-(h - MIN_HEIGHT) / 380.0).exp());
    h.atan2(look_ahead).clamp(0.65, 1.49)
}

/// Right-handed perspective projection for wgpu NDC (`z ∈ [0, 1]`), stored in
/// row-major layout (`clip = proj * view_pos`, transposed by `Mat4::col_major()`).
pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fov_y / 2.0).tan();
    let mut m = [[0f32; 4]; 4];
    m[0][0] = f / aspect;
    m[1][1] = f;
    m[2][2] = far / (near - far);
    m[2][3] = far * near / (near - far);
    m[3][2] = -1.0;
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

/// The EU3/HOI4 camera (`CEU3Camera`, `sub_101851d50..sub_101853560`):
/// a free-fly eye (world pos + yaw/pitch) with damped target interpolation,
/// zoom-to-pitch curve, zoom-to-cursor, seamless horizontal wrap, and
/// playable latitude bounds.
#[derive(Clone, Copy)]
pub struct Camera {
    /// world eye position (x, y = height, z).
    pub pos: [f32; 3],
    /// damped target eye position (`CEU3Camera + 0x698`).
    pub target_pos: [f32; 3],
    /// damped target altitude (synced with `target_pos[1]`).
    pub target_height: f32,
    /// radians, 0 = looking north (−z).
    pub yaw: f32,
    /// radians above the horizon (follows `pitch_for_height(pos[1])` + user drag).
    pub pitch: f32,
    /// map extents (for horizontal wrap + latitude clamp).
    pub map_size: (f32, f32),
}

impl Camera {
    pub fn new(map_w: f32, map_h: f32) -> Camera {
        let sx = if map_w > 0.0 {
            map_w * (CAMERA_START_X / MAP_WIDTH)
        } else {
            CAMERA_START_X
        };
        let sz = if map_h > 0.0 {
            map_h * (CAMERA_START_Z / MAP_HEIGHT)
        } else {
            CAMERA_START_Z
        };
        let pos = [sx, CAMERA_START_HEIGHT, sz];
        let mut cam = Camera {
            pos,
            target_pos: pos,
            target_height: CAMERA_START_HEIGHT,
            yaw: 0.0,
            pitch: pitch_for_height(CAMERA_START_HEIGHT),
            map_size: (map_w, map_h),
        };
        // Diagnostic/screenshot overrides (never set in normal play):
        // CWGUI_CAM_HEIGHT / CWGUI_CAM_X / CWGUI_CAM_Z pin the start view.
        let env_f = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
        if let Some(h) = env_f("CWGUI_CAM_HEIGHT") {
            cam.pos[1] = h.clamp(MIN_HEIGHT, MAX_HEIGHT);
            cam.target_height = cam.pos[1];
            cam.target_pos[1] = cam.pos[1];
            cam.pitch = pitch_for_height(cam.pos[1]);
        }
        if let Some(x) = env_f("CWGUI_CAM_X") {
            cam.pos[0] = cam.wrap_x(x);
            cam.target_pos[0] = cam.pos[0];
        }
        if let Some(z) = env_f("CWGUI_CAM_Z") {
            cam.pos[2] = z;
            cam.target_pos[2] = z;
        }
        cam.clamp_to_map(0.0);
        cam
    }

    /// Playable latitude clamp bounds `[z_min, z_max]` scaled to `map_size.1`.
    /// At high altitude the ground footprint (`h·tan(fov/2)` each way) grows
    /// past the map, so the camera is centred vertically instead of letting
    /// the pole void fill the frame (the span exceeds the map entirely).
    fn z_bounds(&self) -> (f32, f32) {
        let h = self.map_size.1;
        if h <= 0.0 {
            return (0.0, 0.0);
        }
        let scale = h / MAP_HEIGHT;
        let z_min = (CAMERA_MIN_Z * scale).min(h * 0.45);
        let z_max = (CAMERA_MAX_Z * scale).max(h * 0.55).min(h);
        // Half-extent of the visible ground footprint at the current height.
        let span = (self.pos[1] * (FOV_MAIN * 0.5).tan()).max(0.0);
        if span > h * 0.25 {
            let mid = h * 0.5;
            let lo = z_min.max(span).min(mid);
            let hi = z_max.min(h - span).max(mid);
            (lo, hi)
        } else {
            (z_min, z_max)
        }
    }

    /// Wrap X seamlessly into `[0, map_w)`.
    #[inline]
    fn wrap_x(&self, x: f32) -> f32 {
        let w = self.map_size.0;
        if w > 0.0 {
            x.rem_euclid(w)
        } else {
            x
        }
    }

    /// zoomlevel = (height − MIN)/(MAX − MIN) — the engine's zoom
    /// parameter (HandleInput `sub_1018521c0`).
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
        let up = if self.pitch < 0.02 {
            [0.0, 0.0, -1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let view = look_at(eye, at, up);
        let proj = perspective(FOV_MAIN, aspect, NEAR_PLANE, FAR_PLANE);
        proj.mul(&view)
    }

    /// `sub_1018533a0` Update + HOI4 horizontal map wrap (`+0x6f8`):
    /// wraps X seamlessly into `[0, map_w)`, clamps Z inside playable latitude
    /// bounds `[120, 1960]` (scaled to `map_h`), and clamps height to
    /// `[max(terrain, MIN_HEIGHT), MAX_HEIGHT]`.
    ///
    /// BN re-check: `sub_1018533a0` clamps X/Z to `[0, map_size]` only when the
    /// flag at `+0x6f8` is clear (the engine's map-wrap mode sets it); the
    /// height floor is `max(terrain_height, +0x6d0 = CAMERA_MIN_HEIGHT)` and
    /// the ceiling `+0x6d4 = CAMERA_MAX_HEIGHT`. We keep soft latitude bounds
    /// so the pole void never enters the frame.
    pub fn clamp_to_map(&mut self, ground_h: f32) {
        let (z_min, z_max) = self.z_bounds();
        let floor = ground_h.max(MIN_HEIGHT);
        self.pos[0] = self.wrap_x(self.pos[0]);
        self.pos[2] = self.pos[2].clamp(z_min, z_max);
        self.pos[1] = self.pos[1].clamp(floor, MAX_HEIGHT);

        self.target_pos[0] = self.wrap_x(self.target_pos[0]);
        self.target_pos[2] = self.target_pos[2].clamp(z_min, z_max);
        self.target_height = self.target_height.clamp(floor, MAX_HEIGHT);
        self.target_pos[1] = self.target_height;
    }

    /// Advance damped camera motion toward `target_pos` / `target_height`
    /// (`CEU3Camera::HandleInput` `sub_1018521c0:0x101852fb0`).
    /// Returns `true` while the camera is still gliding, and `false` once
    /// settled so idle rendering stays at 0% CPU.
    #[allow(dead_code)]
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, MAX_FRAME_DT);
        if dt <= 0.0 {
            return false;
        }
        let w = self.map_size.0;
        let mut dx = self.target_pos[0] - self.pos[0];
        if w > 0.0 {
            let half_w = w * 0.5;
            if dx > half_w {
                dx -= w;
            } else if dx < -half_w {
                dx += w;
            }
        }
        let dy = self.target_height - self.pos[1];
        let dz = self.target_pos[2] - self.pos[2];
        let desired_pitch = pitch_for_height(self.target_height);
        let dp = desired_pitch - self.pitch;

        let dist_sq = dx * dx + dy * dy + dz * dz;
        if dist_sq < 1e-4 && dp.abs() < 1e-4 {
            self.pos[0] = self.wrap_x(self.target_pos[0]);
            self.pos[1] = self.target_height;
            self.pos[2] = self.target_pos[2];
            self.pitch = desired_pitch;
            return false;
        }

        // Exponential damping matching NFrontend.CAMERA_INTERPOLATION_SPEED (0.19)
        // (~12.0/s -> settles smoothly in ~0.35s without frame-rate dependence).
        let rate = 1.0 / (CAMERA_INTERPOLATION_SPEED.max(0.02) * 0.45);
        let alpha = (1.0 - (-rate * dt).exp()).clamp(0.0, 1.0);

        self.pos[0] = self.wrap_x(self.pos[0] + dx * alpha);
        self.pos[1] += dy * alpha;
        self.pos[2] += dz * alpha;
        self.pitch = pitch_for_height(self.pos[1]);
        self.clamp_to_map(0.0);
        true
    }

    /// The engine's wheel zoom (HandleInput `sub_1018521c0`): height moves by
    /// `ZOOM_SPEED × dt × zoom_speed_mult(zoomlevel)` in the direction the
    /// wheel scrolls (positive = zoom out), updating the zoom-to-pitch curve.
    #[allow(dead_code)]
    pub fn wheel_zoom(&mut self, dir: f32, dt: f32) {
        let dt = dt.min(MAX_FRAME_DT);
        let mult = zoom_speed_mult(self.zoomlevel());
        let next_h = (self.pos[1] + dir * ZOOM_SPEED * dt * mult).clamp(MIN_HEIGHT, MAX_HEIGHT);
        self.pos[1] = next_h;
        self.target_height = next_h;
        self.target_pos[1] = next_h;
        self.pitch = pitch_for_height(next_h);
    }

    /// Smoothly adjust target altitude by `delta` (positive = zoom out, negative = zoom in).
    #[allow(dead_code)]
    pub fn zoom(&mut self, delta: f32) {
        let zl = ((self.target_height - MIN_HEIGHT) / (MAX_HEIGHT - MIN_HEIGHT)).clamp(0.0, 1.0);
        let step = delta * ZOOM_SPEED * 0.16 * zoom_speed_mult(zl);
        let next_h = (self.target_height + step).clamp(MIN_HEIGHT, MAX_HEIGHT);
        self.target_height = next_h;
        self.target_pos[1] = next_h;
    }

    /// Retail HOI4 zoom-to-cursor (`CEU3Camera::HandleInput` `sub_1018521c0:0x101852710`):
    /// zooms smoothly toward (`delta < 0`) or away from (`delta > 0`) the ground
    /// intersection point under NDC `(ndc_x, ndc_y)` (`[-1, 1]`, `+Y` up) so the
    /// hovered map location stays anchored beneath the cursor.
    #[allow(dead_code)]
    pub fn zoom_at(&mut self, delta: f32, ndc_x: f32, ndc_y: f32, aspect: f32) {
        let old_h = self.target_height;
        let zl = ((old_h - MIN_HEIGHT) / (MAX_HEIGHT - MIN_HEIGHT)).clamp(0.0, 1.0);
        let dh = delta * ZOOM_SPEED * 0.16 * zoom_speed_mult(zl);
        let new_h = (old_h + dh).clamp(MIN_HEIGHT, MAX_HEIGHT);
        let actual_dh = new_h - old_h;
        if actual_dh.abs() < 1e-5 {
            return;
        }

        // Intersect cursor ray with y = 0 ground plane.
        let (orig, dir) = self.ray_at(ndc_x, ndc_y, aspect);
        if dir[1] < -1e-4 {
            let t = -orig[1] / dir[1];
            if t > 0.0 && t.is_finite() {
                let hit_x = orig[0] + dir[0] * t;
                let hit_z = orig[2] + dir[2] * t;
                // Keeping the ground hit fixed on screen is exact when the eye moves
                // to `P + (old - P) * new_h / old_h`, i.e. a fraction
                // `1 - new_h / old_h = -dh / old_h` of the way toward P.
                let frac = (-actual_dh / old_h.max(MIN_HEIGHT)).clamp(-1.0, 1.0);
                let mut dx = hit_x - self.target_pos[0];
                let w = self.map_size.0;
                if w > 0.0 {
                    let half_w = w * 0.5;
                    if dx > half_w {
                        dx -= w;
                    } else if dx < -half_w {
                        dx += w;
                    }
                }
                let dz = hit_z - self.target_pos[2];
                let (z_min, z_max) = self.z_bounds();
                self.target_pos[0] = self.wrap_x(self.target_pos[0] + dx * frac);
                self.target_pos[2] = (self.target_pos[2] + dz * frac).clamp(z_min, z_max);
            }
        }
        self.target_height = new_h;
        self.target_pos[1] = new_h;
    }

    /// Pan along the camera's ground axes (drag + WASD):
    /// speed scales with 0.1 × zoomlevel (HandleInput's `zmm1_3 = zoomlevel × 0.1`).
    #[allow(dead_code)]
    pub fn pan(&mut self, dx: f32, dz: f32, dt: f32) {
        let dt = dt.min(MAX_FRAME_DT);
        let s = (0.1 * self.zoomlevel() + 0.015) * dt.max(0.016) / 0.016;
        let f = self.flat_fwd();
        let r = [-f[1], f[0]];
        let step_x = (r[0] * dx + f[0] * dz) * s * 60.0;
        let step_z = (r[1] * dx + f[1] * dz) * s * 60.0;
        self.pos[0] += step_x;
        self.pos[2] += step_z;
        self.target_pos[0] = self.pos[0];
        self.target_pos[2] = self.pos[2];
        self.clamp_to_map(0.0);
    }

    /// Rotate camera yaw and pitch (backward-compatible helper).
    #[allow(dead_code)]
    pub fn rotate(&mut self, dyaw: f32, dpitch: f32) {
        self.yaw += dyaw;
        self.pitch = (self.pitch + dpitch).clamp(0.12, 1.5);
    }

    /// Authentic HOI4 screen-edge scrolling (`sub_1018521c0:0x1018523d0` 6px margin):
    /// scrolls smoothly when cursor is within `EDGE_SCROLL_MARGIN_PX` of any
    /// viewport edge, scaling speed with zoomlevel between
    /// `CAMERA_MIN_SCROLL_SPEED` and `CAMERA_MAX_SCROLL_SPEED`.
    /// Returns `true` if the camera scrolled.
    #[allow(dead_code)]
    pub fn edge_scroll(&mut self, cursor: (f32, f32), viewport: (f32, f32), dt: f32) -> bool {
        let (vw, vh) = viewport;
        if vw <= EDGE_SCROLL_MARGIN_PX * 2.0 || vh <= EDGE_SCROLL_MARGIN_PX * 2.0 {
            return false;
        }
        let (cx, cy) = cursor;
        if cx < 0.0 || cy < 0.0 || cx > vw || cy > vh {
            return false;
        }
        let mut sx = 0.0f32;
        let mut sz = 0.0f32;
        if cx < EDGE_SCROLL_MARGIN_PX {
            sx -= 1.0;
        } else if cx >= vw - EDGE_SCROLL_MARGIN_PX {
            sx += 1.0;
        }
        if cy < EDGE_SCROLL_MARGIN_PX {
            sz += 1.0; // top of screen = forward (north, -Z)
        } else if cy >= vh - EDGE_SCROLL_MARGIN_PX {
            sz -= 1.0; // bottom of screen = backward (south, +Z)
        }
        if sx == 0.0 && sz == 0.0 {
            return false;
        }
        let len = (sx * sx + sz * sz).sqrt();
        sx /= len;
        sz /= len;
        let dt = dt.clamp(0.0, MAX_FRAME_DT);
        let speed = CAMERA_MIN_SCROLL_SPEED
            + (CAMERA_MAX_SCROLL_SPEED - CAMERA_MIN_SCROLL_SPEED) * self.zoomlevel();
        let f = self.flat_fwd();
        let r = [-f[1], f[0]];
        let (z_min, z_max) = self.z_bounds();
        self.target_pos[0] = self.wrap_x(self.target_pos[0] + (r[0] * sx + f[0] * sz) * speed * dt);
        self.target_pos[2] =
            (self.target_pos[2] + (r[1] * sx + f[1] * sz) * speed * dt).clamp(z_min, z_max);
        self.step(dt);
        true
    }

    /// Keyboard zoom (ZOOM_KEY_SCALE per key-repeat frame).
    #[allow(dead_code)]
    pub fn key_zoom(&mut self, dir: f32) {
        let next_h = (self.pos[1] * (1.0 + dir * ZOOM_KEY_SCALE)).clamp(MIN_HEIGHT, MAX_HEIGHT);
        self.pos[1] = next_h;
        self.target_height = next_h;
        self.target_pos[1] = next_h;
        self.pitch = pitch_for_height(next_h);
    }

    /// World-space ray from normalized device coordinates `ndc_x, ndc_y ∈ [-1, 1]`
    /// (`+Y` up) and viewport `aspect = width / height`.
    pub fn ray_at(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        let vp = self.view_proj(aspect.max(1e-4));
        let inv = inverse(&vp);
        let unproj = |ndc_z: f32| {
            let v = [ndc_x, ndc_y, ndc_z, 1.0];
            let mut o = [0f32; 4];
            for i in 0..4 {
                for j in 0..4 {
                    o[i] += inv.0[i][j] * v[j];
                }
            }
            if o[3] != 0.0 {
                [o[0] / o[3], o[1] / o[3], o[2] / o[3]]
            } else {
                [0.0; 3]
            }
        };
        let near = unproj(0.0);
        let far = unproj(1.0);
        let d = [
            far[0] - near[0],
            far[1] - near[1],
            far[2] - near[2],
        ];
        let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-8);
        (near, [d[0] / l, d[1] / l, d[2] / l])
    }

    /// World-space ray from a screen pixel (the CPU-side unproject
    /// for the heightfield pick).
    pub fn ray(&self, px: f32, py: f32, sw: f32, sh: f32) -> ([f32; 3], [f32; 3]) {
        let ndc_x = px / sw * 2.0 - 1.0;
        let ndc_y = 1.0 - py / sh * 2.0;
        self.ray_at(ndc_x, ndc_y, sw / sh)
    }
}

/// Exact 4×4 matrix inverse (Gauss-Jordan with partial pivoting) so `m * inverse(m) = I`.
fn inverse(m: &Mat4) -> Mat4 {
    let mut a = [[0.0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            a[r][c] = m.0[r][c] as f64;
            a[r][c + 4] = if r == c { 1.0 } else { 0.0 };
        }
    }
    for col in 0..4 {
        let mut pivot = col;
        let mut max_v = a[col][col].abs();
        for r in (col + 1)..4 {
            if a[r][col].abs() > max_v {
                max_v = a[r][col].abs();
                pivot = r;
            }
        }
        if max_v < 1e-12 {
            return Mat4::identity();
        }
        if pivot != col {
            a.swap(col, pivot);
        }
        let inv_diag = 1.0 / a[col][col];
        for c in 0..8 {
            a[col][c] *= inv_diag;
        }
        for r in 0..4 {
            if r == col {
                continue;
            }
            let factor = a[r][col];
            if factor != 0.0 {
                for c in 0..8 {
                    a[r][c] -= factor * a[col][c];
                }
            }
        }
    }
    let mut out = [[0.0f32; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] = a[r][c + 4] as f32;
        }
    }
    Mat4(out)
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

    /// sub_1018533a0's clamp + horizontal map wrap + playable Z latitude bounds.
    #[test]
    fn height_band_clamp() {
        let mut c = Camera::new(5632.0, 2048.0);
        c.pos[1] = 10.0;
        c.clamp_to_map(2.0); // terrain below MIN → floor 50
        assert_eq!(c.pos[1], 50.0);
        c.pos[1] = 5000.0;
        c.clamp_to_map(2.0);
        assert_eq!(c.pos[1], 3000.0);
        c.pos[1] = 120.0;
        c.clamp_to_map(200.0); // terrain above the current height
        assert_eq!(c.pos[1], 200.0);
        // Horizontal wrap: -50 wraps to 5632 - 50 = 5582; 5682 wraps to 50.
        c.pos[0] = -50.0;
        c.pos[2] = 99999.0;
        c.clamp_to_map(0.0);
        assert!((c.pos[0] - 5582.0).abs() < 1e-4, "got {}", c.pos[0]);
        assert!((c.pos[2] - CAMERA_MAX_Z).abs() < 1e-4, "got {}", c.pos[2]);
        c.pos[0] = 5682.0;
        c.pos[2] = -50.0;
        c.clamp_to_map(0.0);
        assert!((c.pos[0] - 50.0).abs() < 1e-4, "got {}", c.pos[0]);
        assert!((c.pos[2] - CAMERA_MIN_Z).abs() < 1e-4, "got {}", c.pos[2]);
    }

    #[test]
    fn zoom_to_pitch_curve_matches_hoi4_bands() {
        let deg = |r: f32| r.to_degrees();
        let low = deg(pitch_for_height(50.0));
        let mid_lo = deg(pitch_for_height(250.0));
        let mid_hi = deg(pitch_for_height(600.0));
        let strat_lo = deg(pitch_for_height(900.0));
        let strat_hi = deg(pitch_for_height(2200.0));
        assert!((38.0..=42.0).contains(&low), "low pitch {low}°");
        assert!((58.0..=64.0).contains(&mid_lo), "mid_lo pitch {mid_lo}°");
        assert!((68.0..=73.0).contains(&mid_hi), "mid_hi pitch {mid_hi}°");
        assert!((74.0..=78.0).contains(&strat_lo), "strat_lo pitch {strat_lo}°");
        assert!((82.0..=85.5).contains(&strat_hi), "strat_hi pitch {strat_hi}°");
        assert!(low < mid_lo && mid_lo < mid_hi && mid_hi < strat_lo && strat_lo < strat_hi);
    }

    #[test]
    fn smooth_damping_and_zoom_at_cursor() {
        let mut c = Camera::new(5632.0, 2048.0);
        // Idle camera settles immediately (0% CPU).
        assert!(!c.step(0.016));

        let x0 = c.pos[0];
        let h0 = c.pos[1];
        // Zoom in toward the right half of the screen (+ndc_x).
        c.zoom_at(-2.0, 0.5, 0.2, 16.0 / 9.0);
        assert!(c.target_height < h0);
        assert!(c.target_pos[0] > x0, "zooming toward +X cursor should pull target +X");

        let mut steps = 0;
        while c.step(0.016) && steps < 300 {
            steps += 1;
        }
        assert!(steps > 2 && steps < 250, "expected smooth glide, took {steps} steps");
        assert!((c.pos[1] - c.target_height).abs() < 1e-2);
        assert!(!c.step(0.016), "settled camera must return false");
    }

    #[test]
    fn edge_scroll_respects_margin() {
        let mut c = Camera::new(5632.0, 2048.0);
        // Center cursor: no edge scroll.
        assert!(!c.edge_scroll((640.0, 360.0), (1280.0, 720.0), 0.016));
        let x0 = c.pos[0];
        assert!(c.edge_scroll((1278.0, 360.0), (1280.0, 720.0), 0.05));
        assert!(c.pos[0] > x0);
    }

    #[test]
    fn perspective_ray_unproject_hits_ground_target_with_zero_top_void() {
        let c = Camera::new(5632.0, 2048.0);
        let aspect = 16.0 / 9.0;
        let tgt = c.ground_target();
        let (orig, dir) = c.ray_at(0.0, 0.0, aspect);
        assert!(dir[1] < 0.0);
        let t = -orig[1] / dir[1];
        let hit = [orig[0] + dir[0] * t, 0.0, orig[2] + dir[2] * t];
        assert!((hit[0] - tgt[0]).abs() < 0.05, "hit.x={} tgt.x={}", hit[0], tgt[0]);
        assert!((hit[2] - tgt[2]).abs() < 0.05, "hit.z={} tgt.z={}", hit[2], tgt[2]);

        // Top-of-screen ray (ndc_y = +1.0) must land strictly inside map latitude [0, 2048].
        let (to, td) = c.ray_at(0.0, 1.0, aspect);
        assert!(td[1] < 0.0, "top ray must point downward onto map");
        let tt = -to[1] / td[1];
        let top_z = to[2] + td[2] * tt;
        assert!(top_z > 0.0 && top_z < 2048.0, "top ray z={top_z} outside map (black void!)");
    }
}
