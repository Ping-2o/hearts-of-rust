//! The map view data side: the owner-colored RGBA texture (built
//! once from provinces.bmp + the states' province lists + the
//! tag colors), province lookup, live country/state metrics for the
//! UI layer, and the headless day tick.

use cw_map::{Adjacencies, Adjacency, Bmp, EdgeKind, PathCostConfig, ProvinceDef, ProvinceDefs, ProvinceType};
use cw_parser::Format;
use cw_world::war_loop::WarRuntime;
use cw_world::{
    ExecConfig, GameDate, HistoryRunnerState, OobKind, PendingEvent, PlayerCommand, ProvinceKind,
    SimDbs, TickOutcome, World,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

pub const SEA: [u8; 3] = [43, 79, 124];
pub const LAKE: [u8; 3] = [72, 112, 152];
pub const UNOWNED: [u8; 3] = [118, 116, 104];
pub const BORDER: [u8; 3] = [12, 12, 12];

/// One rectangular update to the political colormap texture produced when a
/// province changes hands during war.
#[derive(Clone, Debug, Default)]
pub struct CmapPatch {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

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
    /// Per-province political fill color (indexed by province id), kept after
    /// upload so captured provinces can be repainted without the 46 MB buffer.
    pub prov_rgb: Vec<[u8; 3]>,
    /// Per-province texel bounding box `(min_x, min_y, max_x, max_y)` inclusive
    /// in the political colormap; `max_x < min_x` means the province has no texels.
    pub prov_bbox: Vec<(u32, u32, u32, u32)>,
    /// Colormap patches waiting for the next GPU upload.
    pub pending_cmap_patches: Vec<CmapPatch>,
    /// state id → a stable display color (states map mode).
    pub state_colors: Vec<[u8; 4]>,
    /// The currently selected province id (click).
    pub selected_pid: u32,
    /// Active player country tag (default `"GER"`).
    pub player_tag: String,
    pub date: GameDate,
    /// Current hour of day (`0..=23`).
    pub hour: u8,
    setup_done: bool,
    /// Persistent simulation runner (lazily initialized via [`MapView::ensure_runner`]
    /// so history docs and runtime DBs are loaded once per campaign, never per tick).
    runner: Option<HistoryRunnerState>,
    /// Unified Milestone 2 live war runtime (units, combat, diplomacy, recruitment, war AI).
    pub war: WarRuntime,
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

        // Per-province texel bounding boxes (used to repaint captured provinces
        // cheaply without retaining the full RGBA colormap).
        let mut prov_bbox = vec![(u32::MAX, u32::MAX, 0u32, 0u32); lut_len];
        for y in 0..hu {
            let row = y * wu;
            for x in 0..wu {
                let p = pid_buf[row + x];
                if p == 0 {
                    continue;
                }
                let b = &mut prov_bbox[p as usize];
                b.0 = b.0.min(x as u32);
                b.1 = b.1.min(y as u32);
                b.2 = b.2.max(x as u32);
                b.3 = b.3.max(y as u32);
            }
        }

        let adj = build_adjacency_from_pid_buf(
            &pid_buf,
            w,
            h,
            &defs,
            &game_dir.join("map/adjacencies.csv"),
        );
        let war = WarRuntime::init(&world, adj, centroids.clone());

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
            prov_rgb,
            prov_bbox,
            pending_cmap_patches: Vec::new(),
            state_colors,
            selected_pid: 0,
            player_tag,
            date: GameDate { y: 1936, m: 1, d: 1 },
            hour: 0,
            setup_done: false,
            runner: None,
            war,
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
            .map_err(|e| e.to_string())?;
        let adj = std::mem::take(&mut self.war.adj);
        let centroids = std::mem::take(&mut self.war.centroids);
        self.war = WarRuntime::init(&self.world, adj, centroids);
        Ok(())
    }

    /// Restart the campaign at a lobby bookmark: re-execute the world start
    /// state at `date` (the bookmark's historical setup, which applies each
    /// major's ideology/ideas/focuses from its history file), rebuild the war
    /// runtime, and reset the persistent runner so the first hourly tick
    /// continues from the bookmark clock instead of the old one.
    pub fn start_campaign_at(&mut self, date: GameDate, hour: u8) -> Result<(), String> {
        for c in self.world.countries.values_mut() {
            c.state = None;
        }
        let cfg = ExecConfig {
            start_date: date,
            ..ExecConfig::default()
        };
        self.world
            .execute_start_state(&cfg)
            .map_err(|e| e.to_string())?;
        let adj = std::mem::take(&mut self.war.adj);
        let centroids = std::mem::take(&mut self.war.centroids);
        self.war = WarRuntime::init(&self.world, adj, centroids);
        self.date = date;
        self.hour = hour;
        self.runner = None;
        self.setup_done = false;
        Ok(())
    }

    /// Active player country tag (default `"GER"`).
    pub fn player_tag(&self) -> &str {
        &self.player_tag
    }

    /// Change the active player country tag.
    pub fn set_player_tag(&mut self, tag: impl Into<String>) {
        self.player_tag = tag.into();
        if let Some(r) = &mut self.runner {
            r.player_tag = Some(self.player_tag.clone());
        }
    }

    /// GUI entry point for the naval panel: plan an invasion from a port to a
    /// coastal province using the live sea graph. Returns the plan id.
    #[allow(dead_code)] // wired by the naval panel agent
    pub fn plan_naval_invasion(
        &mut self,
        origin_port: u32,
        target_coastal_prov: u32,
        div_ids: Vec<u32>,
    ) -> Option<u32> {
        let owner = self.player_tag.clone();
        self.war
            .plan_naval_invasion(&owner, origin_port, target_coastal_prov, div_ids)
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

    /// Ensure the persistent simulation runner is initialized and synced to this
    /// `MapView`'s current `date`, `hour`, and `player_tag`.
    #[allow(dead_code)]
    pub fn ensure_runner(&mut self) -> Result<&mut HistoryRunnerState, String> {
        if self.runner.is_none() {
            let mut runner = HistoryRunnerState::new(&mut self.world, &ExecConfig::default())
                .map_err(|e| e.to_string())?;
            runner.player_tag = Some(self.player_tag.clone());
            runner.date = self.date;
            runner.hour = self.hour;
            if !self.setup_done {
                if !self.world.countries.values().any(|c| c.state.is_some()) {
                    runner.run_setup(&mut self.world);
                }
                self.setup_done = true;
            }
            runner.setup_done = true;
            self.runner = Some(runner);
        }
        let r = self.runner.as_mut().expect("runner initialized");
        r.player_tag = Some(self.player_tag.clone());
        Ok(r)
    }

    #[allow(dead_code)]
    pub fn runner(&self) -> Option<&HistoryRunnerState> {
        self.runner.as_ref()
    }

    #[allow(dead_code)]
    pub fn runner_mut(&mut self) -> Option<&mut HistoryRunnerState> {
        self.runner.as_mut()
    }

    /// Advance the campaign clock by one hour via the persistent runner.
    #[allow(dead_code)]
    pub fn tick_hour(&mut self) -> Result<TickOutcome, String> {
        self.ensure_runner()?;
        let outcome = self
            .runner
            .as_mut()
            .expect("runner initialized")
            .tick_one_hour(&mut self.world);
        if let Some(r) = &self.runner {
            self.date = r.date;
            self.hour = r.hour;
        }
        let ptag = self.player_tag.clone();
        self.war
            .step_hour(&mut self.world, Some(&ptag), outcome.day_changed);
        if outcome.day_changed {
            self.last_report = format!(
                "{:04}.{:02}.{:02} {:02}:00 (events: {})",
                self.date.y,
                self.date.m,
                self.date.d,
                self.hour,
                self.pending_events().len()
            );
        }
        Ok(outcome)
    }

    /// Execute a player command for `self.player_tag` against the persistent runner.
    #[allow(dead_code)]
    pub fn apply_player_command(&mut self, cmd: PlayerCommand) -> Result<(), String> {
        self.ensure_runner()?;
        let tag = self.player_tag.clone();
        self.runner
            .as_mut()
            .expect("runner initialized")
            .apply_command(&mut self.world, &tag, cmd)
    }

    /// Pending player event popups waiting for a choice.
    #[allow(dead_code)]
    pub fn pending_events(&self) -> &[PendingEvent] {
        self.runner
            .as_ref()
            .map(|r| r.pending_events.as_slice())
            .unwrap_or(&[])
    }

    /// Available & visible decisions for `tag` evaluated against live world & decision timers.
    pub fn available_decisions(&self, tag: &str) -> Vec<cw_world::decisions_rt::DecisionView> {
        let tag_u = tag.to_ascii_uppercase();
        let default_rt = cw_world::decisions_rt::DecisionRuntimeState::default();
        let rt = self
            .runner
            .as_ref()
            .and_then(|r| r.decisions_rt.get(&tag_u))
            .unwrap_or(&default_rt);
        cw_world::decisions_rt::list_available_decisions(&self.world, rt, &tag_u)
    }

    /// Save the full sandbox state (world + runner clock/events) to `path`.
    #[allow(dead_code)]
    pub fn save_sandbox(&self, path: &Path) -> Result<(), String> {
        if let Some(r) = &self.runner {
            r.save_sandbox(&self.world, path)
        } else {
            let snap = cw_world::save::SandboxSnapshot::capture(
                &self.world,
                self.date,
                self.hour,
                Some(self.player_tag.clone()),
                &[],
                &BTreeSet::new(),
                &[],
                0,
            );
            snap.save_sandbox(path)
        }
    }

    /// Load a sandbox snapshot from `path` into the persistent runner + world.
    #[allow(dead_code)]
    pub fn load_sandbox(&mut self, path: &Path) -> Result<(), String> {
        self.ensure_runner()?;
        let snap = self
            .runner
            .as_mut()
            .expect("runner initialized")
            .load_sandbox(&mut self.world, path)?;
        self.date = snap.date;
        self.hour = snap.hour;
        if let Some(pt) = snap.player_tag {
            self.player_tag = pt;
        }
        self.setup_done = true;
        self.refresh_province_owners();
        self.last_report = format!(
            "loaded sandbox {:04}.{:02}.{:02} {:02}:00 ({})",
            self.date.y, self.date.m, self.date.d, self.hour, self.player_tag
        );
        Ok(())
    }

    fn refresh_province_owners(&mut self) {
        self.province_owner.clear();
        for st in self.world.states.values() {
            let Some(tag) = &st.owner else { continue };
            for &p in &st.provinces {
                self.province_owner.insert(p as u32, tag.clone());
            }
        }
        let mut owner_index: HashMap<String, u32> = HashMap::new();
        self.owner_tags.clear();
        self.owner_idx_lut.fill(0);
        for (&pid, owner) in &self.province_owner {
            let idx = match owner_index.get(owner) {
                Some(&i) => i,
                None => {
                    self.owner_tags.push(owner.clone());
                    let i = self.owner_tags.len() as u32;
                    owner_index.insert(owner.clone(), i);
                    i
                }
            };
            if (pid as usize) < self.owner_idx_lut.len() {
                self.owner_idx_lut[pid as usize] = idx;
            }
        }
    }

    /// Refresh `province_owner`, `owner_idx_lut`, and the political colormap
    /// patches from live `war.units.province_controllers` whenever
    /// `war.map_dirty` is set. Returns `true` if the GPU textures should be
    /// re-uploaded (owner LUT + any captured-province fill patches).
    pub fn refresh_owner_lut_from_war(&mut self) -> bool {
        if !self.war.map_dirty {
            return false;
        }
        self.war.map_dirty = false;

        let new_owner = self.war.units.province_controllers.clone();
        let mut changed: Vec<u32> = Vec::new();
        for (&pid, owner) in &new_owner {
            if self.province_owner.get(&pid) != Some(owner) {
                changed.push(pid);
            }
        }
        for &pid in self.province_owner.keys() {
            if !new_owner.contains_key(&pid) {
                changed.push(pid);
            }
        }
        changed.sort_unstable();
        changed.dedup();
        self.province_owner = new_owner;

        let mut owner_index: HashMap<String, u32> = HashMap::new();
        self.owner_tags.clear();
        self.owner_idx_lut.fill(0);
        for (&pid, owner) in &self.province_owner {
            let idx = match owner_index.get(owner) {
                Some(&i) => i,
                None => {
                    self.owner_tags.push(owner.clone());
                    let i = self.owner_tags.len() as u32;
                    owner_index.insert(owner.clone(), i);
                    i
                }
            };
            if (pid as usize) < self.owner_idx_lut.len() {
                self.owner_idx_lut[pid as usize] = idx;
            }
        }

        // Repaint the political fill for every province that changed hands.
        // Update all colors first so overlapping bounding boxes stay consistent.
        for &pid in &changed {
            let color = self
                .province_owner
                .get(&pid)
                .and_then(|t| self.tag_colors.get(t))
                .copied()
                .unwrap_or(UNOWNED);
            if let Some(slot) = self.prov_rgb.get_mut(pid as usize) {
                *slot = color;
            }
        }
        self.pending_cmap_patches.clear();
        for &pid in &changed {
            if let Some(patch) = self.build_cmap_patch(pid) {
                self.pending_cmap_patches.push(patch);
            }
        }
        true
    }

    /// Provinces currently visible to the player: friendly-controlled
    /// provinces, everything adjacent to them, and provinces holding a player
    /// division. Simple adjacency-based fog of war (no full intel model yet).
    #[allow(dead_code)] // wired by the map/units rendering agent
    pub fn player_visible_provinces(&self) -> HashSet<u32> {
        let player = self.player_tag.as_str();
        let allies: HashSet<String> = self.war.diplo.allies_in_war(player).into_iter().collect();
        let friendly = |tag: &str| tag == player || allies.contains(tag);

        let mut visible: HashSet<u32> = HashSet::new();
        for (&pid, ctrl) in &self.war.units.province_controllers {
            if friendly(ctrl) {
                visible.insert(pid);
            }
        }
        for d in &self.war.units.divisions {
            if d.owner == player {
                visible.insert(d.province);
            }
        }
        let frontier: Vec<u32> = visible.iter().copied().collect();
        for pid in frontier {
            for (n, kind) in self.war.adj.neighbors_of(pid) {
                if !matches!(kind, EdgeKind::Impassable) {
                    visible.insert(*n);
                }
            }
        }
        visible
    }

    /// Whether `prov` is visible to the player: friendly-controlled, adjacent
    /// to a friendly-controlled province, or holding a player division.
    #[allow(dead_code)] // wired by the map/units rendering agent
    pub fn is_province_visible_to_player(&self, prov: u32) -> bool {
        let player = self.player_tag.as_str();
        let allies: HashSet<String> = self.war.diplo.allies_in_war(player).into_iter().collect();
        let friendly = |tag: &str| tag == player || allies.contains(tag);

        if self.war.units.controller_of(prov).is_some_and(friendly) {
            return true;
        }
        if self
            .war
            .units
            .divisions
            .iter()
            .any(|d| d.owner == player && d.province == prov)
        {
            return true;
        }
        self.war.adj.neighbors_of(prov).iter().any(|(n, kind)| {
            !matches!(kind, EdgeKind::Impassable)
                && self.war.units.controller_of(*n).is_some_and(friendly)
        })
    }

    /// Whether `div` should be drawn for the player under fog of war. Own and
    /// allied divisions are always visible; others only in visible provinces.
    pub fn is_division_visible_to_player(&self, div: &cw_world::units::Division) -> bool {
        let player = self.player_tag.as_str();
        if div.owner == player
            || self.war.diplo.allies_in_war(player).iter().any(|a| a == &div.owner)
        {
            return true;
        }
        self.is_province_visible_to_player(div.province)
    }

    /// Build one rectangular colormap patch covering province `pid`'s texels,
    /// using the cached per-province colors for surrounding provinces.
    fn build_cmap_patch(&self, pid: u32) -> Option<CmapPatch> {
        let &(min_x, min_y, max_x, max_y) = self.prov_bbox.get(pid as usize)?;
        if max_x < min_x || max_y < min_y {
            return None;
        }
        let w = max_x - min_x + 1;
        let h = max_y - min_y + 1;
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in min_y..=max_y {
            let row = (y * self.width) as usize;
            for x in min_x..=max_x {
                let p = self.pid_buf.get(row + x as usize).copied().unwrap_or(0);
                let c = self.prov_rgb.get(p as usize).copied().unwrap_or(UNOWNED);
                data.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
        Some(CmapPatch {
            x: min_x,
            y: min_y,
            w,
            h,
            data,
        })
    }

    pub fn tick_days(&mut self, days: i64) {
        if let Err(e) = self.ensure_runner() {
            self.last_report = format!("runner init failed: {e}");
            return;
        }
        let (ticked_days, fired) = self
            .runner
            .as_mut()
            .expect("runner initialized")
            .tick_days_from_current(&mut self.world, days);
        if let Some(r) = &self.runner {
            self.date = r.date;
            self.hour = r.hour;
        }
        if days > 0 {
            let ptag = self.player_tag.clone();
            for _ in 0..days {
                for h in 0..24 {
                    self.war.step_hour(&mut self.world, Some(&ptag), h == 23);
                }
            }
        }
        self.last_report = format!("{ticked_days} days ticked, {fired} blocks fired");
    }
}

/// Fast adjacency builder directly from the already-scanned `pid_buf`, `defs`,
/// and `map/adjacencies.csv` (avoids re-scanning `provinces.bmp`).
fn build_adjacency_from_pid_buf(
    pid_buf: &[u32],
    w: u32,
    h: u32,
    defs: &ProvinceDefs,
    adj_csv: &Path,
) -> Adjacency {
    let mut adj = Adjacency::new();
    for (&id, def) in &defs.provinces {
        if id == 0 {
            continue;
        }
        adj.set_province_kind(id, def.kind);
        adj.set_terrain_cost(id, PathCostConfig::terrain_movement_cost(&def.terrain));
    }

    let wu = w as usize;
    let hu = h as usize;
    let mut edges: HashSet<(u32, u32)> = HashSet::with_capacity(defs.provinces.len() * 4);
    for y in 0..hu {
        let row = y * wu;
        for x in 0..wu {
            let p = pid_buf[row + x];
            if p == 0 {
                continue;
            }
            if x + 1 < wu {
                let r = pid_buf[row + x + 1];
                if r != 0 && r != p {
                    edges.insert((p.min(r), p.max(r)));
                } else if r == 0 && x + 2 < wu {
                    let r2 = pid_buf[row + x + 2];
                    if r2 != 0 && r2 != p {
                        edges.insert((p.min(r2), p.max(r2)));
                    }
                }
            }
            if y + 1 < hu {
                let d = pid_buf[row + wu + x];
                if d != 0 && d != p {
                    edges.insert((p.min(d), p.max(d)));
                } else if d == 0 && y + 2 < hu {
                    let d2 = pid_buf[row + wu * 2 + x];
                    if d2 != 0 && d2 != p {
                        edges.insert((p.min(d2), p.max(d2)));
                    }
                }
            }
        }
    }
    for (a, b) in edges {
        adj.add_edge(a, b, EdgeKind::Land);
    }

    if let Ok(manual) = Adjacencies::load(adj_csv) {
        for row in &manual.rows {
            if row.from == 0 || row.to == 0 {
                continue;
            }
            if row.typ.eq_ignore_ascii_case("impassable") {
                adj.set_impassable(row.from, row.to);
            } else if row.typ.eq_ignore_ascii_case("sea") {
                let is_canal = row
                    .rule
                    .as_deref()
                    .map(|r| r.to_ascii_uppercase().contains("CANAL"))
                    .unwrap_or(false);
                adj.add_edge(
                    row.from,
                    row.to,
                    if is_canal {
                        EdgeKind::Canal
                    } else {
                        EdgeKind::Strait
                    },
                );
            }
        }
    }
    adj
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_loop;
    use cw_world::{Country, CountryState, State};

    fn synthetic_map_view() -> MapView {
        let mut world = World::default();
        let mut ger_state = CountryState {
            tag: "GER".into(),
            capital: Some(64),
            political_power: 100.0,
            research_slots: Some(4),
            stability: Some(0.75),
            war_support: Some(0.50),
            ..Default::default()
        };
        ger_state.owned_states.insert(64);
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                capital: Some(64),
                state: Some(ger_state),
                ..Default::default()
            },
        );
        let mut st64 = State {
            id: 64,
            name: "STATE_64".into(),
            owner: Some("GER".into()),
            provinces: vec![6521],
            ..Default::default()
        };
        st64.buildings.insert("arms_factory".into(), 10);
        st64.buildings.insert("industrial_complex".into(), 15);
        world.states.insert(64, st64);

        let mut province_owner = HashMap::new();
        province_owner.insert(6521, "GER".to_string());
        let mut state_of_province = HashMap::new();
        state_of_province.insert(6521, 64);

        let war = WarRuntime::init(&world, Adjacency::new(), Vec::new());

        MapView {
            world,
            defs: ProvinceDefs::default(),
            pixels: Vec::new(),
            pid_buf: Vec::new(),
            centroids: Vec::new(),
            width: 0,
            height: 0,
            province_owner,
            tag_colors: HashMap::new(),
            state_of_province,
            owner_idx_lut: vec![0; 6522],
            state_id_lut: vec![0; 6522],
            owner_tags: vec!["GER".into()],
            prov_rgb: vec![[0, 0, 0]; 6522],
            prov_bbox: vec![(u32::MAX, u32::MAX, 0, 0); 6522],
            pending_cmap_patches: Vec::new(),
            state_colors: Vec::new(),
            selected_pid: 0,
            player_tag: "GER".into(),
            date: GameDate { y: 1936, m: 1, d: 1 },
            hour: 0,
            setup_done: true,
            runner: None,
            war,
            last_report: String::new(),
        }
    }

    #[test]
    fn naval_panel_entry_point_plans_overseas_invasion() {
        let mut mv = synthetic_map_view();
        mv.war.adj.set_province_kind(1, ProvinceType::Land);
        mv.war.adj.set_province_kind(2, ProvinceType::Land);
        mv.war.adj.set_province_kind(10, ProvinceType::Sea);
        mv.war.adj.add_edge(1, 10, EdgeKind::Land);
        mv.war.adj.add_edge(10, 2, EdgeKind::Land);
        mv.war.centroids = vec![(0.0, 0.0); 20];
        mv.war.centroids[1] = (0.0, 0.0);
        mv.war.centroids[2] = (10.0, 0.0);
        mv.war.centroids[10] = (5.0, 5.0);

        let id = mv.plan_naval_invasion(1, 2, vec![7, 8]);
        assert_eq!(id, Some(1));
        assert_eq!(mv.war.naval.invasions[0].owner, "GER");
        assert_eq!(mv.war.naval.invasions[0].sea_path, vec![1, 10, 2]);
    }

    #[test]
    fn fog_of_war_hides_enemy_divisions_beyond_adjacency() {
        use cw_world::units::Division;
        let mut mv = synthetic_map_view();
        mv.war.adj.add_edge(100, 101, EdgeKind::Land);
        mv.war.adj.add_edge(101, 102, EdgeKind::Land);
        mv.war.units.province_controllers.insert(100, "GER".into());

        let visible = mv.player_visible_provinces();
        assert!(visible.contains(&100), "friendly province visible");
        assert!(visible.contains(&101), "adjacent province visible");
        assert!(!visible.contains(&103), "far province hidden");

        let mut div = Division {
            id: 7,
            owner: "SOV".into(),
            name: "Enemy".into(),
            template: "Infantry".into(),
            province: 103,
            org: 60.0,
            max_org: 60.0,
            strength: 1.0,
            manpower: 9000,
            max_manpower: 9000,
            equipment_fill: 1.0,
            speed_kmh: 4.0,
            experience: 0.0,
            path: Vec::new(),
            move_progress_hours: 0.0,
            move_required_hours: 0.0,
            in_combat: None,
            retreating: false,
        };
        assert!(!mv.is_division_visible_to_player(&div), "far enemy division hidden");
        div.province = 101;
        assert!(mv.is_division_visible_to_player(&div), "adjacent enemy division visible");
        div.owner = "GER".into();
        div.province = 103;
        assert!(mv.is_division_visible_to_player(&div), "own division always visible");
    }

    #[test]
    fn captured_province_repaints_political_colormap_patch() {
        let mut mv = synthetic_map_view();
        mv.width = 2;
        mv.height = 2;
        mv.pid_buf = vec![6521, 6521, 0, 0];
        mv.prov_bbox[6521] = (0, 0, 1, 1);
        mv.prov_rgb[0] = UNOWNED;
        mv.prov_rgb[6521] = [10, 20, 30];
        mv.tag_colors.insert("GER".into(), [10, 20, 30]);
        mv.tag_colors.insert("ITA".into(), [200, 10, 10]);
        mv.province_owner.insert(6521, "GER".into());
        mv.owner_idx_lut[6521] = 1;

        // Italy captures the province.
        mv.war.units.province_controllers.insert(6521, "ITA".into());
        mv.war.map_dirty = true;
        assert!(mv.refresh_owner_lut_from_war());

        assert_eq!(mv.prov_rgb[6521], [200, 10, 10], "fill must follow controller");
        let patch = mv
            .pending_cmap_patches
            .first()
            .expect("capture must produce a colormap patch");
        assert_eq!((patch.x, patch.y, patch.w, patch.h), (0, 0, 2, 2));
        assert_eq!(&patch.data[0..4], &[200, 10, 10, 255]);
        assert_eq!(&patch.data[4..8], &[200, 10, 10, 255]);
        assert_eq!(&patch.data[8..12], &[UNOWNED[0], UNOWNED[1], UNOWNED[2], 255]);

        // No dirty flag -> no work.
        assert!(!mv.refresh_owner_lut_from_war());
    }

    #[test]
    fn persistent_runner_ticks_hours_applies_commands_and_saves_sandbox() {
        let mut mv = synthetic_map_view();
        mv.apply_player_command(PlayerCommand::SelectFocus("GER_rhineland".into()))
            .expect("select focus");
        mv.apply_player_command(PlayerCommand::AddProductionLine {
            equipment: "infantry_equipment_1".into(),
            factories: 6,
        })
        .expect("add prod line");
        mv.apply_player_command(PlayerCommand::QueueConstruction {
            state_id: 64,
            kind: "industrial_complex".into(),
        })
        .expect("queue construction");

        // Advance 23 hours: still 1936.1.1
        for h in 1..=23 {
            let out = mv.tick_hour().expect("tick hour");
            assert!(!out.day_changed);
            assert_eq!(mv.hour, h);
            assert_eq!(mv.date, GameDate { y: 1936, m: 1, d: 1 });
        }
        // 24th hour rolls over to 1936.1.2 00:00 and runs daily tick
        let out = mv.tick_hour().expect("tick day rollover");
        assert!(out.day_changed);
        assert_eq!(mv.hour, 0);
        assert_eq!(mv.date, GameDate { y: 1936, m: 1, d: 2 });

        // Focus progressed by 1 day, production accrued, construction progressed
        let ger = mv.world.countries["GER"].state.as_ref().unwrap();
        assert_eq!(ger.focus.as_deref(), Some("GER_rhineland"));
        assert_eq!(ger.focus_progress, 1.0);
        assert_eq!(ger.production_lines.len(), 1);
        assert_eq!(ger.production_lines[0].active_factories, 6);
        assert!(ger.construction_lines[0].progress > 0.0);

        // Save sandbox, mutate, then load sandbox back
        let tmp = std::env::temp_dir().join("cw_gui_mapview_sandbox_test.cwsav");
        mv.save_sandbox(&tmp).expect("save sandbox");

        mv.apply_player_command(PlayerCommand::CancelFocus).unwrap();
        mv.tick_hour().unwrap();
        assert_eq!(mv.hour, 1);
        assert!(mv.world.countries["GER"].state.as_ref().unwrap().focus.is_none());

        mv.load_sandbox(&tmp).expect("load sandbox");
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(mv.date, GameDate { y: 1936, m: 1, d: 2 });
        assert_eq!(mv.hour, 0);
        let ger2 = mv.world.countries["GER"].state.as_ref().unwrap();
        assert_eq!(ger2.focus.as_deref(), Some("GER_rhineland"));
        assert_eq!(ger2.focus_progress, 1.0);
        assert_eq!(ger2.production_lines.len(), 1);
    }

    #[test]
    fn sim_clock_drives_mapview_and_auto_pauses_on_event() {
        let mut mv = synthetic_map_view();
        mv.ensure_runner().expect("runner");
        // Register a synthetic event for GER and queue it to fire on 1936.1.2
        {
            let r = mv.runner_mut().unwrap();
            r.sim
                .register_event_script(
                    br#"
country_event = {
    id = test.1
    title = test.1.t
    desc = test.1.d
    picture = GFX_test
    is_triggered_only = yes
    option = {
        name = test.1.a
        add_political_power = 50
    }
    option = {
        name = test.1.b
        add_stability = 0.05
    }
}
"#,
                )
                .expect("register event");
            r.sim.pending.push(cw_world::runtime::PendingEvent {
                due_day: 0,
                id: "test.1".into(),
                tag: "GER".into(),
            });
        }

        let mut clock = sim_loop::SimClock::new();
        clock.set_speed(5);
        clock.max_hours_per_step = 48;
        clock.set_paused(false);

        let rep = clock.advance(std::time::Duration::from_millis(16), &mut mv).unwrap();
        assert_eq!(rep.hours_ticked, 24);
        assert_eq!(rep.days_ticked, 1);
        assert_eq!(rep.new_events, 1);
        assert!(rep.auto_paused);
        assert!(clock.is_paused());
        assert_eq!(mv.pending_events().len(), 1);
        assert_eq!(mv.pending_events()[0].id, "test.1");
        assert_eq!(mv.pending_events()[0].title, "test.1.t");
        assert_eq!(mv.pending_events()[0].options.len(), 2);

        // Player chooses option 0 -> +50 PP and event dismissed!
        let pp_before = mv.world.countries["GER"].state.as_ref().unwrap().political_power;
        assert!(
            pp_before > 100.0 && pp_before < 105.0,
            "expected ~102.10 PP after 1 day of daily economy, got {pp_before}"
        );
        mv.apply_player_command(PlayerCommand::ChooseEventOption {
            event_idx: 0,
            option_idx: 0,
        })
        .expect("choose option");
        assert!(mv.pending_events().is_empty());
        let ger = mv.world.countries["GER"].state.as_ref().unwrap();
        assert!((ger.political_power - (pp_before + 50.0)).abs() < 1e-6);
    }
}
