//! The map view data side: the owner-colored RGBA texture (built
//! once from provinces.bmp + the states' province lists + the
//! tag colors), province lookup, live country/state metrics for the
//! UI layer, and the headless day tick.

use cw_map::{Bmp, ProvinceDef, ProvinceDefs, ProvinceType};
use cw_parser::Format;
use cw_world::{ExecConfig, GameDate, HistoryRunner, OobKind, ProvinceKind, SimDbs, World};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

pub const SEA: [u8; 3] = [43, 79, 124];
pub const LAKE: [u8; 3] = [72, 112, 152];
pub const UNOWNED: [u8; 3] = [118, 116, 104];
pub const BORDER: [u8; 3] = [12, 12, 12];

/// Live per-country metrics extracted from `World` for UI data binding
/// (`topbar`, `countrypoliticsview`, etc.) without coupling to `screens.rs`.
#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct CountryMetrics {
    pub tag: String,
    pub name: String,
    pub political_power: f64,
    pub command_power: f64,
    pub stability: f64,
    pub war_support: f64,
    pub manpower: i64,
    pub civilian_factories: i64,
    pub military_factories: i64,
    pub dockyards: i64,
    pub convoys: i64,
    pub fuel_ratio: f64,
    pub research_slots: i64,
    pub ruling_party: String,
    pub popularities: BTreeMap<String, f64>,
    pub leader_name: Option<String>,
    pub elections_allowed: Option<bool>,
    pub last_election: Option<String>,
    pub election_frequency: Option<i64>,
    pub overlord: Option<String>,
    pub faction: Option<String>,
    pub faction_leader: Option<String>,
    pub owned_states: usize,
    pub divisions: usize,
    pub ships: i64,
}

/// Live state metrics for a province's owning state (used by province/state
/// inspector panels without coupling to `screens.rs`).
#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct StateInfo {
    pub id: i64,
    pub name: String,
    pub owner: Option<String>,
    pub owner_name: Option<String>,
    pub manpower: i64,
    pub category: String,
    /// State victory points (0 until `cw_world::State` parses `victory_points`).
    pub victory_points: i64,
    pub infrastructure: i64,
    pub civilian_factories: i64,
    pub military_factories: i64,
    pub dockyards: i64,
    pub cores: Vec<String>,
    pub province_count: usize,
}

pub struct MapView {
    pub world: World,
    pub defs: ProvinceDefs,
    /// RGBA, top-down rows (ready for the wgpu upload; freed after upload
    /// via [`MapView::free_upload_pixels`]).
    pub pixels: Vec<u8>,
    /// province id per texel (top-down, matches `pixels`) — the
    /// shader's id texture + exact CPU lookup.
    pub pid_buf: Vec<u32>,
    /// per-province centroid in texel coords (top-down), computed during
    /// the parallel `provinces.bmp` pass.
    pub centroids: Vec<(f32, f32)>,
    pub width: u32,
    pub height: u32,
    province_owner: HashMap<u32, String>,
    /// tag → country color (common/countries/colors.txt) — the
    /// political colormap + the unit-marker colors.
    pub tag_colors: HashMap<String, [u8; 3]>,
    state_of_province: HashMap<u32, i64>,
    /// LUTs indexed by province id (len = max id + 1):
    /// owner index (0 = none) and state id.
    pub owner_idx_lut: Vec<u32>,
    pub state_id_lut: Vec<u32>,
    /// owner index → tag (1-based against owner_idx_lut).
    #[allow(dead_code)]
    pub owner_tags: Vec<String>,
    /// state id → a stable display color (states map mode).
    pub state_colors: Vec<[u8; 4]>,
    /// The currently selected province id (click).
    pub selected_pid: u32,
    /// Active player country tag (default `"GER"`).
    pub player_tag: String,
    pub date: GameDate,
    setup_done: bool,
    pub last_report: String,
}

/// Build `ProvinceDefs` directly from `world.provinces` + `world.continents`
/// without re-reading or re-parsing `map/definition.csv`.
fn defs_from_world(world: &World) -> ProvinceDefs {
    let continent_idx: HashMap<&str, u32> = world
        .continents
        .names
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i as u32 + 1))
        .collect();
    let mut defs = ProvinceDefs::default();
    defs.color_to_id.reserve(world.provinces.len());
    for (&id_i64, p) in &world.provinces {
        if id_i64 < 0 {
            continue;
        }
        let id = id_i64 as u32;
        let (r, g, b) = (p.rgb.0 as u8, p.rgb.1 as u8, p.rgb.2 as u8);
        let kind = match p.kind {
            ProvinceKind::Land => ProvinceType::Land,
            ProvinceKind::Sea => ProvinceType::Sea,
            ProvinceKind::Lake => ProvinceType::Lake,
        };
        let continent = p
            .continent
            .as_deref()
            .and_then(|c| continent_idx.get(c).copied())
            .unwrap_or(0);
        defs.color_to_id
            .entry((r as u32) << 16 | (g as u32) << 8 | b as u32)
            .or_insert(id);
        defs.provinces.insert(
            id,
            ProvinceDef {
                id,
                r,
                g,
                b,
                kind,
                coastal: p.coastal,
                terrain: p.terrain.clone(),
                continent,
            },
        );
    }
    defs
}

impl MapView {
    pub fn load(game_dir: &Path) -> Result<MapView, String> {
        let bmp_path = game_dir.join("map/provinces.bmp");
        let colors_path = game_dir.join("common/countries/colors.txt");

        // Load GUI-essential World data, provinces.bmp, and country colors in parallel.
        let (world_res, bmp_res, tag_color) = std::thread::scope(|s| {
            let h_bmp = s.spawn(|| Bmp::load(&bmp_path));
            let h_col = s.spawn(|| load_tag_colors(&colors_path));
            let world_res = World::load_for_gui(game_dir).map_err(|e| e.to_string());
            (
                world_res,
                h_bmp.join().expect("provinces.bmp loader panicked"),
                h_col.join().expect("colors.txt loader panicked"),
            )
        });
        let world = world_res?;
        let bmp = bmp_res?;
        let defs = defs_from_world(&world);

        let mut province_owner = HashMap::new();
        let mut state_of_province = HashMap::new();
        for (sid, st) in &world.states {
            for p in &st.provinces {
                let pid = *p as u32;
                if province_owner.contains_key(&pid) {
                    continue;
                }
                state_of_province.insert(pid, *sid);
                if let Some(tag) = &st.owner {
                    province_owner.insert(pid, tag.clone());
                }
            }
        }

        let (w, h) = (bmp.width, bmp.height);
        let max_id = defs.color_to_id.values().copied().max().unwrap_or(0);
        let lut_len = max_id as usize + 1;
        let mut owner_idx_lut = vec![0u32; lut_len];
        let mut state_id_lut = vec![0u32; lut_len];
        let mut owner_tags: Vec<String> = Vec::new();
        let mut owner_index: HashMap<String, u32> = HashMap::new();
        for (pid, owner) in &province_owner {
            let idx = match owner_index.get(owner) {
                Some(i) => *i,
                None => {
                    owner_tags.push(owner.clone());
                    let i = owner_tags.len() as u32;
                    owner_index.insert(owner.clone(), i);
                    i
                }
            };
            if (*pid as usize) < lut_len {
                owner_idx_lut[*pid as usize] = idx;
            }
        }
        for (pid, sid) in &state_of_province {
            if (*pid as usize) < lut_len {
                state_id_lut[*pid as usize] = *sid as u32;
            }
        }
        let max_state = world.states.keys().copied().max().unwrap_or(1);
        let mut state_colors = vec![[128u8, 128, 128, 255]; max_state as usize + 1];
        for (&sid, _st) in &world.states {
            // a stable pastel per state (the engine shades by
            // owner in the states view; a deterministic state hue
            // is the readable v1 — LEDGERED)
            let hue = (sid as f64) * 0.618033988749895;
            let [r, g, b] = hsv_to_rgb(hue.fract(), 0.45, 0.85);
            state_colors[sid as usize] = [r, g, b, 255];
        }

        // Precompute flat province-id -> RGB table (~40 KB, L1/L2 resident)
        // to avoid HashMap lookups per pixel in the 11.53M-pixel loop.
        let mut prov_rgb = vec![UNOWNED; lut_len];
        prov_rgb[0] = BORDER;
        for (&id, def) in &defs.provinces {
            if id == 0 || id as usize >= lut_len {
                continue;
            }
            prov_rgb[id as usize] = match def.kind {
                ProvinceType::Sea => SEA,
                ProvinceType::Lake => LAKE,
                ProvinceType::Land => province_owner
                    .get(&id)
                    .and_then(|t| tag_color.get(t).copied())
                    .unwrap_or(UNOWNED),
            };
        }

        // Parallelize the 11.53M-pixel scan across row bands with a per-band
        // horizontal neighbor delta-cache (>96% hit rate in provinces.bmp)
        // and deterministic per-band integer centroid accumulation.
        let wu = w as usize;
        let hu = h as usize;
        let mut pixels = vec![0u8; wu * hu * 4];
        let mut pid_buf = vec![0u32; wu * hu];
        let mut centroid_sums = vec![(0u64, 0u64, 0u64); lut_len];

        if hu > 0 && wu > 0 {
            let workers = std::thread::available_parallelism()
                .map(|c| c.get())
                .unwrap_or(4)
                .clamp(1, 16)
                .min(hu);
            let band_rows = (hu + workers - 1) / workers;
            let color_to_id = &defs.color_to_id;
            let prov_rgb_ref = prov_rgb.as_slice();
            let bmp_ref = &bmp;

            let locals: Vec<Vec<(u64, u64, u64)>> = std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(workers);
                let mut pix_rest = pixels.as_mut_slice();
                let mut pid_rest = pid_buf.as_mut_slice();
                let mut y0 = 0usize;
                while y0 < hu {
                    let rows = band_rows.min(hu - y0);
                    let (pix_band, pix_next) = pix_rest.split_at_mut(rows * wu * 4);
                    let (pid_band, pid_next) = pid_rest.split_at_mut(rows * wu);
                    pix_rest = pix_next;
                    pid_rest = pid_next;
                    let start_y = y0;
                    handles.push(s.spawn(move || {
                        let mut local_sum = vec![(0u64, 0u64, 0u64); lut_len];
                        // Impossible RGB24 sentinel forces lookup on the first pixel.
                        let mut prev_key = u32::MAX;
                        let mut prev_id = 0u32;
                        let mut prev_col = BORDER;
                        for ry in 0..rows {
                            let y = (start_y + ry) as u32;
                            let y64 = (start_y + ry) as u64;
                            let pix_row = &mut pix_band[ry * wu * 4..(ry + 1) * wu * 4];
                            let pid_row = &mut pid_band[ry * wu..(ry + 1) * wu];
                            for x in 0..wu {
                                let key = bmp_ref.color_key(x as u32, y);
                                if key != prev_key {
                                    prev_key = key;
                                    prev_id = color_to_id.get(&key).copied().unwrap_or(0);
                                    prev_col = prov_rgb_ref[prev_id as usize];
                                }
                                let off = x * 4;
                                pix_row[off] = prev_col[0];
                                pix_row[off + 1] = prev_col[1];
                                pix_row[off + 2] = prev_col[2];
                                pix_row[off + 3] = 255;
                                pid_row[x] = prev_id;
                                if prev_id != 0 {
                                    let acc = &mut local_sum[prev_id as usize];
                                    acc.0 += x as u64;
                                    acc.1 += y64;
                                    acc.2 += 1;
                                }
                            }
                        }
                        local_sum
                    }));
                    y0 += rows;
                }
                handles
                    .into_iter()
                    .map(|h| h.join().expect("provinces.bmp band thread panicked"))
                    .collect()
            });

            // Deterministic band-order merge of integer centroid accumulators.
            for local in locals {
                for (dst, src) in centroid_sums.iter_mut().zip(local.into_iter()) {
                    dst.0 += src.0;
                    dst.1 += src.1;
                    dst.2 += src.2;
                }
            }
        }

        let centroids: Vec<(f32, f32)> = centroid_sums
            .iter()
            .map(|s| {
                if s.2 > 0 {
                    ((s.0 as f64 / s.2 as f64) as f32, (s.1 as f64 / s.2 as f64) as f32)
                } else {
                    (0.0, 0.0)
                }
            })
            .collect();

        let player_tag = if world.countries.contains_key("GER") {
            "GER".to_string()
        } else {
            world
                .countries
                .keys()
                .next()
                .cloned()
                .unwrap_or_else(|| "GER".to_string())
        };

        Ok(MapView {
            world,
            defs,
            pixels,
            pid_buf,
            centroids,
            width: w,
            height: h,
            province_owner,
            tag_colors: tag_color,
            state_of_province,
            owner_idx_lut,
            state_id_lut,
            owner_tags,
            state_colors,
            selected_pid: 0,
            player_tag,
            date: GameDate { y: 1936, m: 1, d: 1 },
            setup_done: false,
            last_report: String::new(),
        })
    }

    /// Release the CPU-side RGBA political colormap buffer (~46 MB)
    /// immediately after it has been uploaded to a wgpu texture.
    pub fn free_upload_pixels(&mut self) {
        self.pixels = Vec::new();
    }

    /// Attach background-loaded simulation databases into `self.world`.
    pub fn apply_sim_dbs(&mut self, dbs: SimDbs) {
        self.world.apply_sim_dbs(dbs);
    }

    /// Execute the 1936 start-state country history scripts if not already run.
    /// Automatically loads `SimDbs` if they were not attached yet.
    pub fn ensure_start_state(&mut self) -> Result<(), String> {
        if self.world.countries.values().any(|c| c.state.is_some()) {
            return Ok(());
        }
        self.world
            .execute_start_state(&ExecConfig::default())
            .map_err(|e| e.to_string())
    }

    /// Active player country tag (default `"GER"`).
    pub fn player_tag(&self) -> &str {
        &self.player_tag
    }

    /// Change the active player country tag.
    pub fn set_player_tag(&mut self, tag: impl Into<String>) {
        self.player_tag = tag.into();
    }

    /// Extract live country metrics from `self.world` for `tag`.
    /// Works both immediately after [`World::load_for_gui`] (state factories,
    /// manpower, OOB divisions/ships, catalog leader) and after start-state /
    /// tick execution (PP, CP, stability, war support, convoys, fuel, politics,
    /// popularities, elections, overlord, faction).
    pub fn country_metrics(&self, tag: &str) -> Option<CountryMetrics> {
        let ctry = self.world.countries.get(tag)?;
        let mut manpower = 0i64;
        let mut civilian_factories = 0i64;
        let mut military_factories = 0i64;
        let mut dockyards = 0i64;
        let mut owned_states = 0usize;
        for st in self.world.states.values() {
            if st.owner.as_deref() == Some(tag) {
                owned_states += 1;
                manpower += st.manpower;
                civilian_factories += st.buildings.get("industrial_complex").copied().unwrap_or(0);
                military_factories += st.buildings.get("arms_factory").copied().unwrap_or(0);
                dockyards += st.buildings.get("dockyard").copied().unwrap_or(0);
            }
        }

        let mut divisions = 0usize;
        for r in &ctry.oobs {
            if r.kind == OobKind::Air || r.kind == OobKind::Naval {
                continue;
            }
            if let Some(oob) = self.world.oobs.get(&r.name) {
                divisions += oob.divisions.len();
            }
        }
        let ships = self.world.oob_ship_count(tag);

        let (
            political_power,
            command_power,
            stability,
            war_support,
            convoys,
            fuel_ratio,
            research_slots,
            ruling_party,
            popularities,
            leader_name,
            elections_allowed,
            last_election,
            election_frequency,
            overlord,
            faction,
            faction_leader,
        ) = if let Some(cs) = &ctry.state {
            divisions += cs.created_units.len();
            let ruling = cs
                .politics
                .as_ref()
                .map(|p| p.ruling_party.clone())
                .unwrap_or_default();
            let mut pops = cs.popularities.clone();
            for (k, &delta) in &cs.popularity_deltas {
                let entry = pops.entry(k.clone()).or_insert(0.0);
                *entry = (*entry + delta).max(0.0);
            }
            let leader = self.resolve_leader_name(tag, Some(cs), &ruling);
            let faction_name = cs
                .faction
                .clone()
                .or_else(|| {
                    cs.faction_leader.as_ref().and_then(|lead| {
                        self.world
                            .countries
                            .get(lead)
                            .and_then(|lc| lc.state.as_ref())
                            .and_then(|ls| ls.faction.clone())
                    })
                })
                .or_else(|| cs.faction_leader.clone());
            (
                cs.political_power,
                cs.command_power,
                cs.stability.unwrap_or(0.5),
                cs.war_support.unwrap_or(0.5),
                cs.convoys.unwrap_or(0),
                cs.fuel_ratio.unwrap_or(1.0),
                cs.research_slots.unwrap_or(0),
                ruling,
                pops,
                leader,
                cs.politics.as_ref().and_then(|p| p.elections_allowed),
                cs.politics.as_ref().and_then(|p| p.last_election.clone()),
                cs.politics.as_ref().and_then(|p| p.election_frequency),
                cs.overlord.clone(),
                faction_name,
                cs.faction_leader.clone(),
            )
        } else {
            let leader = self.resolve_leader_name(tag, None, "");
            (
                0.0,
                0.0,
                0.5,
                0.5,
                0,
                1.0,
                0,
                String::new(),
                BTreeMap::new(),
                leader,
                None,
                None,
                None,
                None,
                None,
                None,
            )
        };

        Some(CountryMetrics {
            tag: ctry.tag.clone(),
            name: ctry.name.clone(),
            political_power,
            command_power,
            stability,
            war_support,
            manpower,
            civilian_factories,
            military_factories,
            dockyards,
            convoys,
            fuel_ratio,
            research_slots,
            ruling_party,
            popularities,
            leader_name,
            elections_allowed,
            last_election,
            election_frequency,
            overlord,
            faction,
            faction_leader,
            owned_states,
            divisions,
            ships,
        })
    }

    fn resolve_leader_name(
        &self,
        tag: &str,
        cs: Option<&cw_world::CountryState>,
        ruling_party: &str,
    ) -> Option<String> {
        if let Some(cs) = cs {
            // 1) Inline `create_country_leader` entries
            if !ruling_party.is_empty() {
                if let Some(l) = cs.created_leaders.iter().find(|l| {
                    l.ideology
                        .as_deref()
                        .map(|i| i.eq_ignore_ascii_case(ruling_party))
                        .unwrap_or(false)
                }) {
                    if let Some(name) = l.name.as_deref().filter(|s| !s.is_empty()) {
                        return Some(name.to_string());
                    }
                }
            }
            // 2) Recruited character roster with `country_leader` role
            let mut first_roster_leader: Option<String> = None;
            for cid in &cs.roster {
                let Some(ch) = self.world.characters.get(cid) else { continue };
                let label = if ch.name.is_empty() { &ch.id } else { &ch.name };
                for role in &ch.roles {
                    if role.kind == "country_leader" {
                        if !ruling_party.is_empty()
                            && role
                                .ideology
                                .as_deref()
                                .map(|i| i.eq_ignore_ascii_case(ruling_party))
                                .unwrap_or(false)
                        {
                            return Some(label.clone());
                        }
                        if first_roster_leader.is_none() {
                            first_roster_leader = Some(label.clone());
                        }
                    }
                }
            }
            if let Some(name) = first_roster_leader {
                return Some(name);
            }
            if let Some(l) = cs.created_leaders.first() {
                if let Some(name) = l.name.as_deref().filter(|s| !s.is_empty()) {
                    return Some(name.to_string());
                }
            }
        }
        // 3) Fallback before history execution: first `country_leader` in character catalog for `tag`.
        for ch in self.world.characters.values() {
            if ch.tag == tag && ch.roles.iter().any(|r| r.kind == "country_leader") {
                return Some(if ch.name.is_empty() {
                    ch.id.clone()
                } else {
                    ch.name.clone()
                });
            }
        }
        None
    }

    /// Extract live state info for the state containing province `pid`.
    pub fn state_info_for_province(&self, pid: u32) -> Option<StateInfo> {
        let &sid = self.state_of_province.get(&pid)?;
        let st = self.world.states.get(&sid)?;
        let owner_name = st.owner.as_deref().and_then(|tag| {
            self.world
                .countries
                .get(tag)
                .map(|c| c.name.clone())
        });
        Some(StateInfo {
            id: st.id,
            name: st.name.clone(),
            owner: st.owner.clone(),
            owner_name,
            manpower: st.manpower,
            category: st.category.clone(),
            victory_points: 0,
            infrastructure: st.buildings.get("infrastructure").copied().unwrap_or(0),
            civilian_factories: st.buildings.get("industrial_complex").copied().unwrap_or(0),
            military_factories: st.buildings.get("arms_factory").copied().unwrap_or(0),
            dockyards: st.buildings.get("dockyard").copied().unwrap_or(0),
            cores: st.cores.clone(),
            province_count: st.provinces.len(),
        })
    }

    /// Map coordinate → province id (0 = border).
    pub fn province_at(&self, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        self.pid_buf[(y as usize) * self.width as usize + x as usize]
    }

    /// The selected province's owner tag (click a country → its
    /// tag; water/unowned → None).
    pub fn selected_owner(&self) -> Option<&str> {
        let pid = self.selected_pid;
        if pid == 0 {
            return None;
        }
        self.province_owner.get(&pid).map(|s| s.as_str())
    }

    /// The selected province's owner index (the shader's
    /// country-wide highlight input; 0 = none).
    pub fn selected_owner_idx(&self) -> u32 {
        let pid = self.selected_pid;
        if pid == 0 || pid as usize >= self.owner_idx_lut.len() {
            return 0;
        }
        self.owner_idx_lut[pid as usize]
    }

    /// The selected province's state id (0 = none).
    pub fn selected_state(&self) -> u32 {
        let pid = self.selected_pid;
        if pid == 0 || pid as usize >= self.state_id_lut.len() {
            return 0;
        }
        self.state_id_lut[pid as usize]
    }

    /// Console report for a selection (the v1 "inspector" — the
    /// on-screen text layer is the named follow-up).
    pub fn select(&mut self, x: u32, y: u32) {
        let pid = self.province_at(x, y);
        self.selected_pid = pid;
        let id = pid;
        let mut rep = format!("province {id}");
        if let Some(d) = self.defs.provinces.get(&id) {
            rep.push_str(&format!(
                " {:?} {}{}",
                d.kind,
                d.terrain,
                if d.coastal { " coastal" } else { "" }
            ));
        }
        if let Some(sid) = self.state_of_province.get(&id) {
            if let Some(st) = self.world.states.get(sid) {
                rep.push_str(&format!(" · state {} ({})", st.id, st.name));
                match &st.owner {
                    Some(tag) => rep.push_str(&format!(
                        " · owner {tag} ({})",
                        self.world
                            .countries
                            .get(tag)
                            .map(|c| c.name.as_str())
                            .unwrap_or("?")
                    )),
                    None => rep.push_str(" · unowned"),
                }
            }
        }
        self.last_report = rep;
    }

    pub fn tick_days(&mut self, days: i64) {
        let end = next_date(&self.date, days);
        let mut runner = HistoryRunner::new(&mut self.world, &ExecConfig::default())
            .expect("runner");
        if !self.setup_done {
            runner.run_setup();
            self.setup_done = true;
        }
        let (hours, fired) = runner.tick_to(end);
        self.date = end;
        self.last_report = format!("{hours} hours ticked, {fired} blocks fired");
    }
}

/// Build the river ribbon mesh from `map/rivers.bmp` — the engine's
/// `river.shader` vertex stream: `POSITION float4 (xyz + fade)`,
/// `UV_TANGENT float4 (uv.x along, uv.y across, zw = tangent)`.
///
/// `rivers.bmp` encodes rivers as **blue-ramp palette indices**
/// (0 = none/green marker, 1 = source, 2.. = width/direction ladder,
/// 12..15 = the second green ramp). The engine's generator is
/// `sub_101912010`; until that is ported we rasterise each river
/// pixel as a quad on the water plane with a width from its ramp
/// position — a *faithful* geometry (rivers live on the map, at
/// WATER_HEIGHT, fading at their ends: `RIVER_FADE_FROM 20`,
/// `RIVER_FADE_TO 3`) but a simplified width law, marked here.
pub fn build_river_mesh(game_dir: &Path) -> Result<(Vec<f32>, Vec<u32>), String> {
    let bmp = cw_map::Bmp8::load(&game_dir.join("map/rivers.bmp"))?;
    let (w, h) = (bmp.width as usize, bmp.height as usize);
    let stride = (w + 3) & !3;
    // river bytes per the shipped palette: 1-2 = river source/flow,
    // 3..15 = the blue ramp (bigger index = wider/further along).
    let width_of = |v: u8| -> f32 {
        // the ramp ladder; the exact law is sub_101912010's (unported)
        match v {
            1 => 1.2,
            2 => 1.6,
            3..=6 => 1.1 + (v as f32 - 3.0) * 0.15,
            7..=11 => 1.6 + (v as f32 - 7.0) * 0.10,
            12..=15 => 1.4,
            _ => 1.2,
        }
    };
    // per-pixel quads, merged into runs along x for fewer vertices
    let mut verts: Vec<f32> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    for y in 0..h {
        let row = &bmp.idx[y * stride..y * stride + w];
        let yf = y as f32;
        let mut x = 0usize;
        while x < w {
            let v = row[x];
            if v == 0 || v > 15 {
                x += 1;
                continue;
            }
            let start = x;
            let mut maxv = v;
            x += 1;
            while x < w {
                let nv = row[x];
                if nv == 0 || nv > 15 {
                    break;
                }
                if nv > maxv {
                    maxv = nv;
                }
                x += 1;
            }
            let end = x; // exclusive
            let half = width_of(maxv) * 0.5;
            let base = (verts.len() / 8) as u32;
            let (y0, y1) = (yf - half, yf + half);
            // 4 verts: (start,y0) (end,y0) (start,y1) (end,y1)
            for (px, py, u, vv) in [
                (start as f32, y0, 0.0f32, 0.0f32),
                (end as f32, y0, 1.0, 0.0),
                (start as f32, y1, 0.0, 1.0),
                (end as f32, y1, 1.0, 1.0),
            ] {
                verts.extend_from_slice(&[px, 9.55, py, 1.0, u, vv, 1.0, 0.0]);
            }
            idx.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
    }
    Ok((verts, idx))
}

/// Advance a date by `days` (calendar-correct).
fn next_date(d: &GameDate, days: i64) -> GameDate {
    let mut doy = days_since_jan1(d) + days;
    let mut y = d.y;
    loop {
        let year_len: i64 = (1..=12).map(|m| month_len(y, m) as i64).sum();
        if doy < year_len {
            break;
        }
        doy -= year_len;
        y += 1;
    }
    let mut m = 1u32;
    loop {
        let ml = month_len(y, m) as i64;
        if doy < ml {
            break;
        }
        doy -= ml;
        m += 1;
    }
    GameDate { y, m, d: (doy + 1) as u32 }
}

fn days_since_jan1(d: &GameDate) -> i64 {
    let mut day = 0i64;
    for m in 1..d.m {
        day += month_len(d.y, m) as i64;
    }
    day + d.d as i64 - 1
}

fn month_len(y: i64, m: u32) -> u32 {
    const LEN: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if m == 2 && is_leap(y) {
        29
    } else {
        LEN[(m - 1) as usize]
    }
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// `common/countries/colors.txt`: `TAG = { color = rgb { r g b } |
/// HSV { h s v } ; color_ui = … }` — the keyword-tagged container
/// form (session-10 evidence: the keyword is dropped, elements
/// remain). The FIRST `color` member wins (HSV values are
/// fractions, rgb are integers — the engine keeps both readers).
fn load_tag_colors(path: &Path) -> HashMap<String, [u8; 3]> {
    let mut out = HashMap::new();
    let Ok(data) = std::fs::read(path) else { return out };
    let Ok(parsed) = cw_parser::text::parse(&data, 0) else { return out };
    let doc = cw_parser::Doc {
        path: path.to_string_lossy().into_owned(),
        data,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    };
    for m in doc.members(doc.root()) {
        let Some(tag) = m.key.clone() else { continue };
        let mut col: Option<[u8; 3]> = None;
        for cm in doc.members(m.idx) {
            if cm.key.as_deref() != Some("color") || col.is_some() {
                continue;
            }
            let vals: Vec<f64> = doc
                .elements(cm.idx)
                .filter_map(|e| doc.plain(e.idx).parse::<f64>().ok())
                .collect();
            if vals.len() == 3 {
                if vals.iter().all(|v| *v > 1.5 || *v < 0.0) {
                    col = Some([vals[0] as u8, vals[1] as u8, vals[2] as u8]);
                } else {
                    col = Some(hsv_to_rgb(vals[0], vals[1], vals[2]));
                }
            }
        }
        if let Some(c) = col {
            out.insert(tag, c);
        }
    }
    out
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [u8; 3] {
    let i = (h * 6.0).floor() as i32 % 6;
    let f = h * 6.0 - (h * 6.0).floor();
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8]
}
