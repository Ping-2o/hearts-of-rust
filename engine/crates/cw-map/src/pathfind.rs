//! A* land pathfinding over the HOI4 province adjacency graph.
//!
//! Movement cost constants are grounded in shipped game data and binary
//! defines (`hoi4` Mach-O x86_64, SHA-256 `5911cc…dea1`):
//!
//! * `NGame::MAP_SCALE_PIXEL_TO_KM = 7.114` (`00_defines.lua:6`, `0x103423b98`)
//! * `NMilitary::SLOWEST_SPEED = 4.0` (`00_defines.lua:946`)
//! * `common/terrain/00_terrain.txt` `movement_cost` values:
//!   plains `1.0`, desert `1.05`, urban `1.2`, forest/hills/jungle `1.5`,
//!   mountain/marsh `2.0`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use crate::{Adjacencies, Bmp, MapData, ProvinceDefs, ProvinceGraph, ProvinceType};

/// Kind of connection between two adjacent provinces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeKind {
    /// Normal contiguous land border from `provinces.bmp`.
    Land,
    /// Sea strait crossing between two land provinces (`adjacencies.csv`, `sea`).
    Strait,
    /// Canal crossing (`adjacencies.csv`, canal rule).
    Canal,
    /// Blocked border (`adjacencies.csv`, `impassable` — e.g. Himalayas, Alps).
    Impassable,
}

/// Directed-lookup view of the undirected province adjacency graph for pathfinding.
#[derive(Clone, Debug, Default)]
pub struct Adjacency {
    /// `province_id -> [(neighbor_id, EdgeKind)]` (sorted by neighbor id).
    pub neighbors: BTreeMap<u32, Vec<(u32, EdgeKind)>>,
    /// Optional province classification (`Land` / `Sea` / `Lake`).
    /// When populated, `find_land_path` automatically refuses `Sea` and `Lake`.
    pub province_kinds: HashMap<u32, ProvinceType>,
    /// Optional terrain movement-cost multiplier per province (default `1.0`).
    pub terrain_costs: HashMap<u32, f32>,
}

impl Adjacency {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or overwrite an undirected edge between `a` and `b`.
    /// Overwriting allows `EdgeKind::Impassable` from `adjacencies.csv` to
    /// supersede a bitmap-contiguous `EdgeKind::Land` edge.
    pub fn add_edge(&mut self, a: u32, b: u32, kind: EdgeKind) {
        if a == b {
            return;
        }
        Self::upsert_directed(&mut self.neighbors, a, b, kind);
        Self::upsert_directed(&mut self.neighbors, b, a, kind);
    }

    fn upsert_directed(
        map: &mut BTreeMap<u32, Vec<(u32, EdgeKind)>>,
        from: u32,
        to: u32,
        kind: EdgeKind,
    ) {
        let list = map.entry(from).or_default();
        if let Some(entry) = list.iter_mut().find(|(n, _)| *n == to) {
            entry.1 = kind;
        } else {
            list.push((to, kind));
            list.sort_by_key(|(n, _)| *n);
        }
    }

    /// Mark an edge between `a` and `b` as impassable.
    pub fn set_impassable(&mut self, a: u32, b: u32) {
        self.add_edge(a, b, EdgeKind::Impassable);
    }

    /// Record a province's `ProvinceType` (`Land`, `Sea`, or `Lake`).
    pub fn set_province_kind(&mut self, prov: u32, kind: ProvinceType) {
        self.province_kinds.insert(prov, kind);
    }

    /// Record a province's terrain movement cost multiplier.
    pub fn set_terrain_cost(&mut self, prov: u32, cost: f32) {
        self.terrain_costs.insert(prov, cost);
    }

    /// All outgoing edges from `prov`.
    pub fn neighbors_of(&self, prov: u32) -> &[(u32, EdgeKind)] {
        self.neighbors.get(&prov).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Look up the `EdgeKind` between `a` and `b`, if connected.
    pub fn edge_kind(&self, a: u32, b: u32) -> Option<EdgeKind> {
        self.neighbors_of(a)
            .iter()
            .find(|(n, _)| *n == b)
            .map(|(_, k)| *k)
    }

    /// Returns `true` if `prov` is known to be `Sea` or `Lake`.
    pub fn is_water(&self, prov: u32) -> bool {
        matches!(
            self.province_kinds.get(&prov),
            Some(ProvinceType::Sea | ProvinceType::Lake)
        )
    }

    /// Terrain movement cost for `prov` (defaults to `1.0`).
    pub fn terrain_cost(&self, prov: u32) -> f32 {
        self.terrain_costs.get(&prov).copied().unwrap_or(1.0)
    }

    /// Build a pathfinding adjacency graph from `ProvinceGraph`, `ProvinceDefs`,
    /// and manual `Adjacencies` (`map/adjacencies.csv`).
    pub fn from_graph(
        graph: &ProvinceGraph,
        defs: &ProvinceDefs,
        manual: &Adjacencies,
    ) -> Self {
        let mut adj = Self::new();
        for (&id, def) in &defs.provinces {
            if id == 0 {
                continue;
            }
            adj.province_kinds.insert(id, def.kind);
            adj.terrain_costs
                .insert(id, PathCostConfig::terrain_movement_cost(&def.terrain));
        }
        let mut impassable: HashSet<(u32, u32)> = HashSet::new();
        for row in &manual.rows {
            if row.typ.eq_ignore_ascii_case("impassable") {
                let pair = (row.from.min(row.to), row.from.max(row.to));
                impassable.insert(pair);
            }
        }
        for &(a, b, _) in &graph.edges {
            let pair = (a.min(b), a.max(b));
            let kind = if impassable.contains(&pair) {
                EdgeKind::Impassable
            } else {
                EdgeKind::Land
            };
            adj.add_edge(a, b, kind);
        }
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
                let kind = if is_canal {
                    EdgeKind::Canal
                } else {
                    EdgeKind::Strait
                };
                adj.add_edge(row.from, row.to, kind);
            }
        }
        adj
    }

    /// Build an `Adjacency` directly from a loaded [`MapData`] (requires `map.graph.is_some()`).
    pub fn from_map_data(map: &MapData) -> Option<Self> {
        let graph = map.graph.as_ref()?;
        Some(Self::from_graph(graph, &map.defs, &map.adjacencies))
    }
}

/// Configuration for land movement path costs (grounded in `00_defines.lua` & `00_terrain.txt`).
#[derive(Clone, Debug)]
pub struct PathCostConfig {
    /// `NGame::MAP_SCALE_PIXEL_TO_KM` (`00_defines.lua:6`).
    pub pixel_to_km: f32,
    /// Minimum possible terrain movement cost (`plains = 1.0`, `00_terrain.txt:109`).
    pub min_terrain_cost: f32,
    /// Extra cost multiplier when crossing a land-to-land sea strait.
    pub strait_cost_multiplier: f32,
    /// Default base infantry speed in km/h (`NMilitary::SLOWEST_SPEED = 4.0`).
    pub default_speed_kmh: f32,
    /// Whether land units may traverse `EdgeKind::Strait` links.
    pub allow_straits: bool,
}

impl Default for PathCostConfig {
    fn default() -> Self {
        Self {
            pixel_to_km: 7.114,
            min_terrain_cost: 1.0,
            strait_cost_multiplier: 1.5,
            default_speed_kmh: 4.0,
            allow_straits: true,
        }
    }
}

impl PathCostConfig {
    /// Exact `movement_cost` values from `common/terrain/00_terrain.txt`.
    pub fn terrain_movement_cost(terrain: &str) -> f32 {
        match terrain {
            "plains" => 1.0,
            "desert" => 1.05,
            "urban" => 1.2,
            "forest" | "hills" | "jungle" => 1.5,
            "mountain" | "marsh" => 2.0,
            _ => 1.0,
        }
    }

    /// Euclidean pixel distance between two province centroids.
    #[inline]
    pub fn distance_px(centroids: &[(f32, f32)], a: u32, b: u32) -> f32 {
        match (centroids.get(a as usize), centroids.get(b as usize)) {
            (Some(&(ax, ay)), Some(&(bx, by))) => (ax - bx).hypot(ay - by),
            _ => 0.0,
        }
    }

    /// Real-map distance in kilometers (`distance_px * pixel_to_km`).
    #[inline]
    pub fn distance_km(&self, centroids: &[(f32, f32)], a: u32, b: u32) -> f32 {
        Self::distance_px(centroids, a, b) * self.pixel_to_km
    }

    /// Travel hours between adjacent provinces `from -> to` at `speed_kmh`.
    pub fn edge_travel_hours(
        &self,
        adj: &Adjacency,
        centroids: &[(f32, f32)],
        from: u32,
        to: u32,
        speed_kmh: f32,
    ) -> f32 {
        let edge_kind = adj.edge_kind(from, to).unwrap_or(EdgeKind::Land);
        if edge_kind == EdgeKind::Impassable
            || edge_kind == EdgeKind::Canal
            || (!self.allow_straits && edge_kind == EdgeKind::Strait)
        {
            return f32::INFINITY;
        }
        let strait_mult = if edge_kind == EdgeKind::Strait {
            self.strait_cost_multiplier
        } else {
            1.0
        };
        let dist_km = self.distance_km(centroids, from, to).max(1e-3);
        let terrain_mult = adj.terrain_cost(to).max(self.min_terrain_cost);
        dist_km * terrain_mult * strait_mult / speed_kmh.max(0.1)
    }

    /// Run A* using exact travel hours as edge cost and an admissible time heuristic.
    pub fn find_fastest_land_path<F>(
        &self,
        adj: &Adjacency,
        centroids: &[(f32, f32)],
        start: u32,
        goal: u32,
        speed_kmh: f32,
        can_enter: F,
    ) -> Option<Vec<u32>>
    where
        F: Fn(u32) -> bool,
    {
        let h_scale = self.pixel_to_km * self.min_terrain_cost / speed_kmh.max(0.1);
        find_land_path_scaled(
            adj,
            centroids,
            start,
            goal,
            h_scale,
            can_enter,
            |u, v| self.edge_travel_hours(adj, centroids, u, v, speed_kmh),
        )
    }
}

/// Compute per-province pixel centroids `(mean_x, mean_y)` from `provinces.bmp`.
/// Returned vector is indexed directly by province ID (`0..=max_id`).
pub fn compute_province_centroids(bmp: &Bmp, defs: &ProvinceDefs) -> Vec<(f32, f32)> {
    let max_id = defs.provinces.keys().copied().max().unwrap_or(0) as usize;
    let mut sum_x = vec![0.0f64; max_id + 1];
    let mut sum_y = vec![0.0f64; max_id + 1];
    let mut count = vec![0u64; max_id + 1];
    for y in 0..bmp.height {
        let fy = y as f64;
        for x in 0..bmp.width {
            let key = bmp.color_key(x, y);
            if let Some(&id) = defs.color_to_id.get(&key) {
                let idx = id as usize;
                if idx <= max_id {
                    sum_x[idx] += x as f64;
                    sum_y[idx] += fy;
                    count[idx] += 1;
                }
            }
        }
    }
    let mut centroids = vec![(0.0f32, 0.0f32); max_id + 1];
    for i in 0..=max_id {
        if count[i] > 0 {
            let c = count[i] as f64;
            centroids[i] = ((sum_x[i] / c) as f32, (sum_y[i] / c) as f32);
        }
    }
    centroids
}

#[derive(Clone, Copy, Debug)]
struct OpenNode {
    f_score: f32,
    g_score: f32,
    prov: u32,
}

impl PartialEq for OpenNode {
    fn eq(&self, other: &Self) -> bool {
        self.prov == other.prov
            && self.f_score.to_bits() == other.f_score.to_bits()
            && self.g_score.to_bits() == other.g_score.to_bits()
    }
}

impl Eq for OpenNode {}

impl Ord for OpenNode {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse order for min-heap on f_score; tie-break by larger g_score
        // (prefer deeper nodes near goal) then smaller province id for determinism.
        other
            .f_score
            .total_cmp(&self.f_score)
            .then_with(|| self.g_score.total_cmp(&other.g_score))
            .then_with(|| other.prov.cmp(&self.prov))
    }
}

impl PartialOrd for OpenNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Core A* land pathfinder with configurable Euclidean heuristic scale factor.
///
/// * Returns `Some(vec![])` when `start == goal`.
/// * Returns `Some(vec![next_prov, ..., goal])` (excluding `start`) when reachable.
/// * Returns `None` when `goal` is unenterable, water, or unreachable.
/// * Automatically skips `EdgeKind::Impassable`, `EdgeKind::Canal`, and any
///   province known to be `ProvinceType::Sea` or `ProvinceType::Lake` in `adj`.
pub fn find_land_path_scaled<F>(
    adj: &Adjacency,
    centroids: &[(f32, f32)],
    start: u32,
    goal: u32,
    heuristic_scale: f32,
    can_enter: F,
    edge_cost: impl Fn(u32, u32) -> f32,
) -> Option<Vec<u32>>
where
    F: Fn(u32) -> bool,
{
    if start == goal {
        return Some(Vec::new());
    }
    if adj.is_water(goal) || !can_enter(goal) {
        return None;
    }

    let h_scale = heuristic_scale.max(0.0);
    let heuristic = |p: u32| -> f32 { PathCostConfig::distance_px(centroids, p, goal) * h_scale };

    let mut open = BinaryHeap::new();
    let mut g_scores: HashMap<u32, f32> = HashMap::new();
    let mut came_from: HashMap<u32, u32> = HashMap::new();

    g_scores.insert(start, 0.0);
    open.push(OpenNode {
        f_score: heuristic(start),
        g_score: 0.0,
        prov: start,
    });

    while let Some(current) = open.pop() {
        if current.prov == goal {
            let mut path = Vec::new();
            let mut cur = goal;
            while cur != start {
                path.push(cur);
                cur = *came_from.get(&cur)?;
            }
            path.reverse();
            return Some(path);
        }

        // Skip stale heap entries superseded by a shorter path to `current.prov`.
        if let Some(&best_g) = g_scores.get(&current.prov) {
            if current.g_score > best_g {
                continue;
            }
        }

        for &(next, kind) in adj.neighbors_of(current.prov) {
            if matches!(kind, EdgeKind::Impassable | EdgeKind::Canal) {
                continue;
            }
            if adj.is_water(next) || !can_enter(next) {
                continue;
            }
            let step = edge_cost(current.prov, next);
            if !step.is_finite() || step < 0.0 {
                continue;
            }
            let tentative_g = current.g_score + step;
            let is_better = g_scores
                .get(&next)
                .map(|&prev| tentative_g < prev)
                .unwrap_or(true);
            if is_better {
                came_from.insert(next, current.prov);
                g_scores.insert(next, tentative_g);
                open.push(OpenNode {
                    f_score: tentative_g + heuristic(next),
                    g_score: tentative_g,
                    prov: next,
                });
            }
        }
    }

    None
}

/// A* land pathfinding using Euclidean centroid distance as the heuristic.
///
/// Admissible whenever `edge_cost(u, v) >= distance_px(u, v)` (such as pixel
/// distance × terrain movement cost, or travel hours at speeds ≤ `7.114` km/h).
/// Returns `Some(vec![next_prov, ..., goal])` (excluding `start`, empty if
/// `start == goal`), or `None` if unreachable.
pub fn find_land_path<F>(
    adj: &Adjacency,
    centroids: &[(f32, f32)],
    start: u32,
    goal: u32,
    can_enter: F,
    edge_cost: impl Fn(u32, u32) -> f32,
) -> Option<Vec<u32>>
where
    F: Fn(u32) -> bool,
{
    find_land_path_scaled(adj, centroids, start, goal, 1.0, can_enter, edge_cost)
}

/// Convenience A* wrapper using pixel distance × terrain movement cost
/// (with a 1.5× multiplier for strait crossings).
pub fn find_shortest_land_path<F>(
    adj: &Adjacency,
    centroids: &[(f32, f32)],
    start: u32,
    goal: u32,
    can_enter: F,
) -> Option<Vec<u32>>
where
    F: Fn(u32) -> bool,
{
    let cfg = PathCostConfig::default();
    find_land_path(adj, centroids, start, goal, can_enter, |u, v| {
        let dist = PathCostConfig::distance_px(centroids, u, v).max(1e-3);
        let terrain = adj.terrain_cost(v).max(1.0);
        let strait = if adj.edge_kind(u, v) == Some(EdgeKind::Strait) {
            cfg.strait_cost_multiplier
        } else {
            1.0
        };
        dist * terrain * strait
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid_3x3() -> (Adjacency, Vec<(f32, f32)>) {
        // 3x3 grid of land provinces, ids 1..=9:
        //  7 - 8 - 9
        //  |   |   |
        //  4 - 5 - 6
        //  |   |   |
        //  1 - 2 - 3
        let mut adj = Adjacency::new();
        let mut centroids = vec![(0.0, 0.0); 10];
        for r in 0..3u32 {
            for c in 0..3u32 {
                let id = r * 3 + c + 1;
                centroids[id as usize] = ((c as f32) * 10.0, (r as f32) * 10.0);
                adj.set_province_kind(id, ProvinceType::Land);
                if c + 1 < 3 {
                    adj.add_edge(id, id + 1, EdgeKind::Land);
                }
                if r + 1 < 3 {
                    adj.add_edge(id, id + 3, EdgeKind::Land);
                }
            }
        }
        (adj, centroids)
    }

    #[test]
    fn start_equals_goal_returns_empty_path() {
        let (adj, centroids) = grid_3x3();
        let path = find_shortest_land_path(&adj, &centroids, 5, 5, |_| true);
        assert_eq!(path, Some(vec![]));
    }

    #[test]
    fn straight_line_path_excludes_start() {
        let (adj, centroids) = grid_3x3();
        let path = find_shortest_land_path(&adj, &centroids, 1, 3, |_| true).unwrap();
        assert_eq!(path, vec![2, 3]);
    }

    #[test]
    fn blocked_obstacle_forces_detour() {
        let (adj, centroids) = grid_3x3();
        // Block center (5) and bottom-mid (2) so 1 -> 3 must detour via 4 -> 7 -> 8 -> 9 -> 6 -> 3
        let path = find_shortest_land_path(&adj, &centroids, 1, 3, |p| p != 2 && p != 5).unwrap();
        assert_eq!(path, vec![4, 7, 8, 9, 6, 3]);
    }

    #[test]
    fn impassable_edge_cannot_be_crossed() {
        let (mut adj, centroids) = grid_3x3();
        // Cut direct 1-2 edge with an impassable mountain wall; must detour 1 -> 4 -> 5 -> 2
        adj.set_impassable(1, 2);
        let path = find_shortest_land_path(&adj, &centroids, 1, 2, |_| true).unwrap();
        assert_eq!(path, vec![4, 5, 2]);
        // Seal off province 3 completely with impassable edges
        adj.set_impassable(2, 3);
        adj.set_impassable(6, 3);
        assert_eq!(find_shortest_land_path(&adj, &centroids, 1, 3, |_| true), None);
    }

    #[test]
    fn skips_sea_and_lake_provinces_and_detects_unreachable_island() {
        let (mut adj, mut centroids) = grid_3x3();
        // Make middle column water (sea/lake) so left side cannot reach right side
        adj.set_province_kind(2, ProvinceType::Sea);
        adj.set_province_kind(5, ProvinceType::Lake);
        adj.set_province_kind(8, ProvinceType::Sea);
        assert_eq!(find_shortest_land_path(&adj, &centroids, 1, 3, |_| true), None);

        // Isolated island province 10 surrounded by sea 11
        centroids.push((100.0, 100.0)); // 10
        centroids.push((90.0, 100.0)); // 11
        adj.set_province_kind(10, ProvinceType::Land);
        adj.set_province_kind(11, ProvinceType::Sea);
        adj.add_edge(10, 11, EdgeKind::Land);
        adj.add_edge(11, 9, EdgeKind::Land);
        assert_eq!(find_shortest_land_path(&adj, &centroids, 9, 10, |_| true), None);

        // Adding a strait connects the island
        adj.add_edge(9, 10, EdgeKind::Strait);
        assert_eq!(
            find_shortest_land_path(&adj, &centroids, 9, 10, |_| true),
            Some(vec![10])
        );
    }

    #[test]
    fn terrain_cost_prefers_cheaper_detour_when_faster() {
        // 1 --(mountain 2, cost 2.0, len 20)--> 4
        // 1 --(plains 3, cost 1.0, len 11+11)--> 4
        let mut adj = Adjacency::new();
        let centroids = vec![
            (0.0, 0.0),   // 0
            (0.0, 0.0),   // 1 start
            (10.0, 0.0),  // 2 mountain (dist 10 + 10 = 20, weighted: 10*2 + 10*1 = 30)
            (10.0, 4.0),  // 3 plains (dist 10.77 + 10.77 = 21.54, weighted: 21.54)
            (20.0, 0.0),  // 4 goal
        ];
        for p in 1..=4 {
            adj.set_province_kind(p, ProvinceType::Land);
        }
        adj.set_terrain_cost(2, PathCostConfig::terrain_movement_cost("mountain"));
        adj.set_terrain_cost(3, PathCostConfig::terrain_movement_cost("plains"));
        adj.add_edge(1, 2, EdgeKind::Land);
        adj.add_edge(2, 4, EdgeKind::Land);
        adj.add_edge(1, 3, EdgeKind::Land);
        adj.add_edge(3, 4, EdgeKind::Land);

        let path = find_shortest_land_path(&adj, &centroids, 1, 4, |_| true).unwrap();
        assert_eq!(path, vec![3, 4]);
    }

    #[test]
    fn real_map_berlin_to_warsaw_and_rome_to_milan() {
        let Some(game_dir) = std::env::var("HOI4_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            eprintln!("skipping: set HOI4_DIR to run real-map pathfinding test");
            return;
        };
        let map_dir = game_dir.join("map");
        let defs = ProvinceDefs::load(&map_dir.join("definition.csv")).expect("defs");
        let manual = Adjacencies::load(&map_dir.join("adjacencies.csv")).expect("adjacencies");
        let bmp = Bmp::load(&map_dir.join("provinces.bmp")).expect("provinces.bmp");
        let graph = ProvinceGraph::from_bmp(&bmp, &defs);
        let adj = Adjacency::from_graph(&graph, &defs, &manual);
        let centroids = compute_province_centroids(&bmp, &defs);

        // Berlin (6521) -> Warsaw (3544)
        let berlin_warsaw =
            find_shortest_land_path(&adj, &centroids, 6521, 3544, |_| true)
                .expect("Berlin -> Warsaw land path must exist");
        assert!(!berlin_warsaw.is_empty());
        assert_eq!(berlin_warsaw.last(), Some(&3544));
        assert!(!berlin_warsaw.contains(&6521));
        assert!(berlin_warsaw.iter().all(|&p| !adj.is_water(p)));
        assert!(
            berlin_warsaw.len() >= 5 && berlin_warsaw.len() <= 30,
            "unexpected Berlin->Warsaw hop count: {}",
            berlin_warsaw.len()
        );

        // Rome (9904) -> Milan (3780)
        let cfg = PathCostConfig::default();
        let rome_milan = cfg
            .find_fastest_land_path(&adj, &centroids, 9904, 3780, 4.0, |_| true)
            .expect("Rome -> Milan land path must exist");
        assert_eq!(rome_milan.last(), Some(&3780));
        assert!(rome_milan.iter().all(|&p| !adj.is_water(p)));
        assert!(
            rome_milan.len() >= 4 && rome_milan.len() <= 25,
            "unexpected Rome->Milan hop count: {}",
            rome_milan.len()
        );

        // Verify impassable Alps edge (611 <-> 3612 from adjacencies.csv:193) is marked Impassable
        assert_eq!(adj.edge_kind(611, 3612), Some(EdgeKind::Impassable));

        eprintln!(
            "real-map A*: Berlin->Warsaw={} hops, Rome->Milan={} hops",
            berlin_warsaw.len(),
            rome_milan.len()
        );
    }
}
