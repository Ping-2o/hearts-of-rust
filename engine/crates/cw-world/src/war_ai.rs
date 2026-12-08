//! Minimum Viable War AI (Milestone 2, `m2/war-ai`).
//!
//! Pure, deterministic theater-level war AI decoupled from live unit and
//! diplomacy storage via read-only view structs ([`AiTheaterSnapshot`]).
//! Callers project their live state into a snapshot, invoke
//! [`compute_war_ai_orders`], and translate the returned [`WarAiOrder`]s into
//! movement, retreat, and production commands.
//!
//! # Engine Define Anchors (`hoi4` Mach-O x86_64, BN `view_1`)
//! * `NAI::ATTACK_HEAVILY_DEFENDED_LIMIT` (`0x102e799f6`) — minimum local
//!   combat-power advantage before assaulting defended enemy tiles.
//! * `NAI::ORG_UNIT_STRONG` (`0x102e70b1c`) / `NAI::ORG_UNIT_NORMAL`
//!   (`0x102e70e0e`) / `NAI::ORG_UNIT_WEAK` (`0x102e70cdc`) — organization
//!   thresholds governing attack readiness vs. pullback.
//! * `NAI::GARRISON_FRACTION` (`0x102e63866`) — capital/key-VP garrison
//!   reservation on threatened home tiles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

/// Read-only view of a single land division on the theater.
#[derive(Clone, Debug, PartialEq)]
pub struct AiDivisionView {
    pub id: u32,
    pub owner: String,
    pub province: u32,
    /// Current organization ratio in `0.0..=1.0`.
    pub org_ratio: f32,
    /// Current strength (HP/equipment) ratio in `0.0..=1.0`.
    pub strength_ratio: f32,
    /// Abstracted combat power (soft + hard attack + defense).
    pub combat_power: f32,
    pub is_moving: bool,
    pub in_combat: bool,
    pub retreating: bool,
}

impl AiDivisionView {
    /// Effective combat power contributing to local attack/defense comparisons.
    ///
    /// Retreating divisions contribute `0.0`; non-retreating divisions scale
    /// their sanitized `combat_power` by `strength_ratio.clamp(0.0, 1.0)`.
    #[inline]
    pub fn effective_power(&self) -> f32 {
        if self.retreating {
            return 0.0;
        }
        let base = if self.combat_power.is_finite() {
            self.combat_power.max(0.0)
        } else {
            0.0
        };
        let str_ratio = if self.strength_ratio.is_finite() {
            self.strength_ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        base * str_ratio
    }

    #[inline]
    fn sanitized_org(&self) -> f32 {
        if self.org_ratio.is_finite() {
            self.org_ratio.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    #[inline]
    fn is_idle(&self) -> bool {
        !self.is_moving && !self.in_combat && !self.retreating
    }
}

/// Read-only view of a single map province on the theater.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiProvinceView {
    pub id: u32,
    pub controller: String,
    pub is_land: bool,
    pub vp: u32,
    pub is_capital: bool,
    pub neighbors: Vec<u32>,
}

/// Pure theater snapshot consumed by [`compute_war_ai_orders`].
#[derive(Clone, Debug, Default)]
pub struct AiTheaterSnapshot {
    pub tag: String,
    pub enemies: HashSet<String>,
    pub allies: HashSet<String>,
    /// Friendly and enemy divisions present on the theater.
    pub divisions: Vec<AiDivisionView>,
    pub provinces: HashMap<u32, AiProvinceView>,
}

/// Order emitted by [`compute_war_ai_orders`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WarAiOrder {
    /// Move a friendly division either to an assigned reachable friendly front
    /// province (Step 3 / Step 4) or into an adjacent enemy front province to
    /// attack/capture it (Step 5).
    MoveUnit { div_id: u32, target_province: u32 },
    /// Pull an exhausted friendly division off a front tile onto an adjacent
    /// safe non-front friendly province (Step 2).
    RetreatUnit { div_id: u32, safe_province: u32 },
    /// Ensure critical war equipment production lines are active while at war
    /// (Step 6).
    PrioritizeEquipment {
        equipment: String,
        desired_factories: u32,
    },
}

/// Tunable thresholds controlling war AI aggression, retreat, and garrisons.
#[derive(Clone, Debug, PartialEq)]
pub struct WarAiConfig {
    /// Minimum `org_ratio` required for a division to join an attack.
    pub min_org_to_attack: f32,
    /// Frontline divisions below this `org_ratio` retreat to a safe rear tile.
    pub low_org_retreat: f32,
    /// Minimum `attacking_power / enemy_power` ratio required to assault a
    /// defended enemy province (`enemy_power == 0.0` is always walk-in eligible).
    pub attack_strength_ratio: f32,
    /// Minimum divisions reserved on a threatened capital / top-VP tile when
    /// enemies are within 2 hops.
    pub garrison_capital_min: usize,
    /// Minimum divisions reserved on a threatened high-VP `(vp > 0)` tile.
    pub garrison_vp_min: usize,
    /// Minimum divisions reserved on a threatened port province.
    pub garrison_port_min: usize,
    /// Hard cap on divisions committed to a single enemy target tile.
    pub max_attackers_per_target: usize,
    /// Combat width consumed by one division when checking a province's capacity.
    pub width_per_division: f32,
    /// Pull a division off a front tile when its supply level is below this and
    /// a better-supplied safe neighbor exists.
    pub low_supply_retreat: f32,
    /// Fraction of committed divisions kept in reserve behind the line
    /// (`NAI::RESERVE_TO_COMMITTED_BALANCE`).
    pub reserve_ratio: f32,
}

impl Default for WarAiConfig {
    fn default() -> Self {
        Self {
            min_org_to_attack: 0.45,
            low_org_retreat: 0.15,
            attack_strength_ratio: 1.25,
            garrison_capital_min: 1,
            garrison_vp_min: 1,
            garrison_port_min: 1,
            max_attackers_per_target: 3,
            width_per_division: 20.0,
            low_supply_retreat: 0.35,
            reserve_ratio: 0.3,
        }
    }
}

/// Terrain class of a province, used to weight attack feasibility and combat width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum TerrainClass {
    #[default]
    Open,
    Forest,
    Hills,
    Mountain,
    Marsh,
    Urban,
}

impl TerrainClass {
    /// Attack effectiveness multiplier (`1.0` = no penalty). Anchored to
    /// `NAI::FRONT_TERRAIN_ATTACK_FACTOR` (5.0) as the weight terrain gets in a
    /// front's attack score; the values below are the relative hardness of each
    /// class.
    pub fn attack_effectiveness(self) -> f32 {
        match self {
            TerrainClass::Open => 1.0,
            TerrainClass::Forest => 0.85,
            TerrainClass::Hills => 0.75,
            TerrainClass::Mountain => 0.6,
            TerrainClass::Marsh => 0.65,
            TerrainClass::Urban => 0.7,
        }
    }

    /// Relative combat-width cost of a division fighting in this terrain
    /// (`NAI::PLAN_STEP_COST_LIMIT` treats hard terrain as more expensive).
    pub fn width_cost(self) -> f32 {
        match self {
            TerrainClass::Open => 1.0,
            TerrainClass::Forest => 1.1,
            TerrainClass::Hills => 1.2,
            TerrainClass::Mountain => 1.4,
            TerrainClass::Marsh => 1.3,
            TerrainClass::Urban => 1.25,
        }
    }
}

/// Optional theater context that cannot be derived from [`AiTheaterSnapshot`]
/// alone (ports, terrain, supply, width capacity). The base
/// [`compute_war_ai_orders`] uses [`WarAiContext::default`], which leaves the
/// classic behavior unchanged; callers with richer state use
/// [`compute_war_ai_orders_with_context`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WarAiContext {
    /// Key port provinces (coastal supply hubs) that deserve a garrison.
    pub ports: BTreeSet<u32>,
    /// Terrain class per province (absent = [`TerrainClass::Open`]).
    pub terrain: BTreeMap<u32, TerrainClass>,
    /// Supply level per province in `0.0..=1.0` (absent = fully supplied).
    pub supply: BTreeMap<u32, f32>,
    /// Combat width capacity per province (absent = unlimited).
    pub combat_width_capacity: BTreeMap<u32, f32>,
}

/// Compute the deterministic shortest path (excluding `from`, ending at `to`)
/// traversing only friendly-controlled land provinces (`tag` or `allies`).
///
/// Returns `Some(Vec::new())` when `from == to` on a friendly land province,
/// or `None` if either endpoint is not friendly land or no friendly path exists.
pub fn shortest_friendly_path(
    snap: &AiTheaterSnapshot,
    from: u32,
    to: u32,
) -> Option<Vec<u32>> {
    let is_friendly = |pid: u32| -> bool {
        snap.provinces.get(&pid).is_some_and(|p| {
            p.is_land && (p.controller == snap.tag || snap.allies.contains(&p.controller))
        })
    };
    if !is_friendly(from) || !is_friendly(to) {
        return None;
    }
    if from == to {
        return Some(Vec::new());
    }
    let mut parent: BTreeMap<u32, u32> = BTreeMap::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    parent.insert(from, from);
    queue.push_back(from);

    while let Some(cur) = queue.pop_front() {
        let Some(prov) = snap.provinces.get(&cur) else {
            continue;
        };
        let mut nbrs: Vec<u32> = prov
            .neighbors
            .iter()
            .copied()
            .filter(|&n| n != cur && is_friendly(n))
            .collect();
        nbrs.sort_unstable();
        nbrs.dedup();
        for n in nbrs {
            if parent.contains_key(&n) {
                continue;
            }
            parent.insert(n, cur);
            if n == to {
                let mut path = Vec::new();
                let mut step = to;
                while step != from {
                    path.push(step);
                    step = parent[&step];
                }
                path.reverse();
                return Some(path);
            }
            queue.push_back(n);
        }
    }
    None
}

/// Deterministic normalized view over an [`AiTheaterSnapshot`].
struct TheaterIndex<'a> {
    provinces: BTreeMap<u32, &'a AiProvinceView>,
    land_neighbors: BTreeMap<u32, Vec<u32>>,
    friendly_land: BTreeSet<u32>,
    own_land: BTreeSet<u32>,
    enemy_land: BTreeSet<u32>,
    own_divs: Vec<&'a AiDivisionView>,
    own_divs_at: BTreeMap<u32, Vec<&'a AiDivisionView>>,
    allied_stationary_at: BTreeMap<u32, usize>,
    enemy_power_at: BTreeMap<u32, f32>,
}

impl<'a> TheaterIndex<'a> {
    fn build(snap: &'a AiTheaterSnapshot) -> Self {
        let mut provinces: BTreeMap<u32, &'a AiProvinceView> = BTreeMap::new();
        for (&pid, p) in &snap.provinces {
            provinces.insert(pid, p);
        }

        let mut friendly_land = BTreeSet::new();
        let mut own_land = BTreeSet::new();
        let mut enemy_land = BTreeSet::new();
        for (&pid, p) in &provinces {
            if !p.is_land {
                continue;
            }
            if p.controller == snap.tag {
                own_land.insert(pid);
                friendly_land.insert(pid);
            } else if snap.allies.contains(&p.controller) {
                friendly_land.insert(pid);
            } else if snap.enemies.contains(&p.controller) {
                enemy_land.insert(pid);
            }
        }

        let mut land_neighbors: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&pid, p) in &provinces {
            if !p.is_land {
                continue;
            }
            let mut nbrs: Vec<u32> = p
                .neighbors
                .iter()
                .copied()
                .filter(|&n| n != pid && provinces.get(&n).is_some_and(|np| np.is_land))
                .collect();
            nbrs.sort_unstable();
            nbrs.dedup();
            land_neighbors.insert(pid, nbrs);
        }

        let mut own_divs: Vec<&'a AiDivisionView> = Vec::new();
        let mut own_divs_at: BTreeMap<u32, Vec<&'a AiDivisionView>> = BTreeMap::new();
        let mut allied_stationary_at: BTreeMap<u32, usize> = BTreeMap::new();
        let mut enemy_power_at: BTreeMap<u32, f32> = BTreeMap::new();

        for d in &snap.divisions {
            if !provinces.get(&d.province).is_some_and(|p| p.is_land) {
                continue;
            }
            if d.owner == snap.tag {
                own_divs.push(d);
            } else if snap.allies.contains(&d.owner) {
                if !d.is_moving && !d.retreating {
                    *allied_stationary_at.entry(d.province).or_insert(0) += 1;
                }
            } else if snap.enemies.contains(&d.owner) {
                let pwr = d.effective_power();
                if pwr > 0.0 {
                    *enemy_power_at.entry(d.province).or_insert(0.0) += pwr;
                }
            }
        }

        own_divs.sort_by_key(|d| d.id);
        for &d in &own_divs {
            own_divs_at.entry(d.province).or_default().push(d);
        }

        Self {
            provinces,
            land_neighbors,
            friendly_land,
            own_land,
            enemy_land,
            own_divs,
            own_divs_at,
            allied_stationary_at,
            enemy_power_at,
        }
    }

    #[inline]
    fn neighbors(&self, pid: u32) -> &[u32] {
        self.land_neighbors.get(&pid).map(Vec::as_slice).unwrap_or(&[])
    }

    #[inline]
    fn enemy_power(&self, pid: u32) -> f32 {
        self.enemy_power_at.get(&pid).copied().unwrap_or(0.0)
    }

    /// Shortest hop distances from `start` over friendly-controlled land.
    fn friendly_bfs_distances(&self, start: u32) -> BTreeMap<u32, u32> {
        let mut dist: BTreeMap<u32, u32> = BTreeMap::new();
        if !self.friendly_land.contains(&start) {
            return dist;
        }
        let mut q: VecDeque<u32> = VecDeque::new();
        dist.insert(start, 0);
        q.push_back(start);
        while let Some(cur) = q.pop_front() {
            let d = dist[&cur];
            for &n in self.neighbors(cur) {
                if self.friendly_land.contains(&n) && !dist.contains_key(&n) {
                    dist.insert(n, d + 1);
                    q.push_back(n);
                }
            }
        }
        dist
    }

    /// Multi-source BFS from all `sources` over friendly-controlled land.
    /// Returns `(distance_to_nearest_source, connected_component_id)`.
    fn multi_source_front_bfs(
        &self,
        sources: &BTreeMap<u32, f32>,
    ) -> (BTreeMap<u32, u32>, BTreeMap<u32, u32>) {
        let mut dist: BTreeMap<u32, u32> = BTreeMap::new();
        let mut q: VecDeque<u32> = VecDeque::new();
        for &src in sources.keys() {
            dist.insert(src, 0);
            q.push_back(src);
        }
        while let Some(cur) = q.pop_front() {
            let d = dist[&cur];
            for &n in self.neighbors(cur) {
                if self.friendly_land.contains(&n) && !dist.contains_key(&n) {
                    dist.insert(n, d + 1);
                    q.push_back(n);
                }
            }
        }

        // Connected components over friendly land (for reachability filtering).
        let mut comp: BTreeMap<u32, u32> = BTreeMap::new();
        let mut next_comp = 0u32;
        for &pid in &self.friendly_land {
            if comp.contains_key(&pid) {
                continue;
            }
            let cid = next_comp;
            next_comp += 1;
            let mut cq: VecDeque<u32> = VecDeque::new();
            comp.insert(pid, cid);
            cq.push_back(pid);
            while let Some(cur) = cq.pop_front() {
                for &n in self.neighbors(cur) {
                    if self.friendly_land.contains(&n) && !comp.contains_key(&n) {
                        comp.insert(n, cid);
                        cq.push_back(n);
                    }
                }
            }
        }
        (dist, comp)
    }

    /// True if any enemy-controlled land province is within `max_hops` land steps of `origin`.
    fn enemy_within_hops(&self, origin: u32, max_hops: u32) -> bool {
        let mut visited: BTreeSet<u32> = BTreeSet::new();
        let mut q: VecDeque<(u32, u32)> = VecDeque::new();
        visited.insert(origin);
        q.push_back((origin, 0));
        while let Some((cur, depth)) = q.pop_front() {
            if depth >= max_hops {
                continue;
            }
            for &n in self.neighbors(cur) {
                if self.enemy_land.contains(&n) {
                    return true;
                }
                if visited.insert(n) {
                    q.push_back((n, depth + 1));
                }
            }
        }
        false
    }
}

/// Compute a deterministic set of war orders for `snap.tag` on the given theater.
///
/// Executes six sequential passes, never issuing more than one order per division:
/// 1. Classify friendly border tiles (`front_friendly`) and adjacent enemy border tiles (`enemy_front`).
/// 2. Retreat exhausted frontline divisions (`org_ratio < cfg.low_org_retreat`) to safe rear tiles.
/// 3. Reserve/reinforce up to `cfg.garrison_capital_min` divisions on a threatened capital / top-VP tile.
/// 4. Assign idle rear divisions to under-garrisoned `front_friendly` tiles via multi-source BFS.
/// 5. Launch opportunistic walk-ins and strength-ratio local/coordinated attacks on `enemy_front` tiles.
/// 6. Emit war-equipment production priorities when at war.
pub fn compute_war_ai_orders(
    snap: &AiTheaterSnapshot,
    cfg: &WarAiConfig,
) -> Vec<WarAiOrder> {
    compute_war_ai_orders_with_context(snap, cfg, &WarAiContext::default())
}

/// Context-aware variant of [`compute_war_ai_orders`]: adds port/VP garrisons,
/// terrain- and width-aware attacks, supply avoidance, and reserve keeping on
/// top of the six base passes. Deterministic and order-invariant exactly like
/// the base function.
pub fn compute_war_ai_orders_with_context(
    snap: &AiTheaterSnapshot,
    cfg: &WarAiConfig,
    ctx: &WarAiContext,
) -> Vec<WarAiOrder> {
    if snap.enemies.is_empty() {
        return Vec::new();
    }

    let idx = TheaterIndex::build(snap);
    let supply_at = |pid: u32| -> f32 {
        ctx.supply
            .get(&pid)
            .copied()
            .filter(|s| s.is_finite())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0)
    };
    let terrain_at = |pid: u32| -> TerrainClass {
        ctx.terrain.get(&pid).copied().unwrap_or_default()
    };
    let width_cap_at = |pid: u32| -> Option<f32> {
        ctx.combat_width_capacity
            .get(&pid)
            .copied()
            .filter(|c| c.is_finite() && *c > 0.0)
    };
    let mut orders: Vec<WarAiOrder> = Vec::new();
    let mut assigned: BTreeSet<u32> = BTreeSet::new();
    let mut retreating_from: BTreeMap<u32, usize> = BTreeMap::new();

    // ------------------------------------------------------------------
    // Step 1 — Classify Provinces
    // ------------------------------------------------------------------
    let mut front_friendly: BTreeMap<u32, f32> = BTreeMap::new();
    for &pid in &idx.friendly_land {
        let mut has_enemy_nbr = false;
        let mut adj_enemy_power = 0.0f32;
        for &n in idx.neighbors(pid) {
            if idx.enemy_land.contains(&n) {
                has_enemy_nbr = true;
                adj_enemy_power += idx.enemy_power(n);
            }
        }
        if has_enemy_nbr {
            let prov = idx.provinces[&pid];
            let threat = adj_enemy_power
                + (prov.vp as f32) * 2.0
                + if prov.is_capital { 50.0 } else { 0.0 };
            front_friendly.insert(pid, threat);
        }
    }

    let mut enemy_front: BTreeMap<u32, f32> = BTreeMap::new();
    for &pid in &idx.enemy_land {
        let adj_friendly = idx
            .neighbors(pid)
            .iter()
            .any(|n| idx.friendly_land.contains(n));
        if adj_friendly {
            let prov = idx.provinces[&pid];
            let enemy_pwr = idx.enemy_power(pid);
            let undefended_bonus = if enemy_pwr == 0.0 { 40.0 } else { 0.0 };
            let value = (prov.vp as f32) * 5.0
                + if prov.is_capital { 100.0 } else { 0.0 }
                + undefended_bonus;
            enemy_front.insert(pid, value);
        }
    }

    // Helper: stationary non-retreating friendly division count currently holding `pid`.
    let stationary_friendly_count =
        |pid: u32, retreating_from: &BTreeMap<u32, usize>| -> usize {
            let own = idx
                .own_divs_at
                .get(&pid)
                .map(|v| v.iter().filter(|d| !d.is_moving && !d.retreating).count())
                .unwrap_or(0);
            let allied = idx.allied_stationary_at.get(&pid).copied().unwrap_or(0);
            let leaving = retreating_from.get(&pid).copied().unwrap_or(0);
            (own + allied).saturating_sub(leaving)
        };

    // ------------------------------------------------------------------
    // Step 2 — Retreat Exhausted Units
    // ------------------------------------------------------------------
    let mut retreat_dest_load: BTreeMap<u32, usize> = BTreeMap::new();
    for &d in &idx.own_divs {
        if !d.is_idle() || !front_friendly.contains_key(&d.province) {
            continue;
        }
        let low_org = d.sanitized_org() < cfg.low_org_retreat;
        let here_supply = supply_at(d.province);
        let low_supply = here_supply < cfg.low_supply_retreat;
        if !low_org && !low_supply {
            continue;
        }
        let best_safe = idx
            .neighbors(d.province)
            .iter()
            .copied()
            .filter(|n| idx.friendly_land.contains(n) && !front_friendly.contains_key(n))
            // Supply-driven pulls only move uphill in supply.
            .filter(|&n| !low_supply || low_org || supply_at(n) > here_supply)
            .min_by_key(|&n| {
                let not_own = if idx.own_land.contains(&n) { 0u8 } else { 1u8 };
                let load = stationary_friendly_count(n, &retreating_from)
                    + retreat_dest_load.get(&n).copied().unwrap_or(0);
                let supply_rank = -((supply_at(n) * 1000.0) as i32);
                (not_own, load, supply_rank, n)
            });
        if let Some(safe_province) = best_safe {
            orders.push(WarAiOrder::RetreatUnit {
                div_id: d.id,
                safe_province,
            });
            assigned.insert(d.id);
            *retreating_from.entry(d.province).or_insert(0) += 1;
            *retreat_dest_load.entry(safe_province).or_insert(0) += 1;
        }
    }

    // ------------------------------------------------------------------
    // Step 3 — Capital & High-VP Defense
    // ------------------------------------------------------------------
    let key_home_tile: Option<u32> = idx
        .own_land
        .iter()
        .copied()
        .find(|pid| idx.provinces[pid].is_capital)
        .or_else(|| {
            idx.own_land
                .iter()
                .copied()
                .filter(|pid| idx.provinces[pid].vp > 0)
                .max_by(|&a, &b| {
                    idx.provinces[&a]
                        .vp
                        .cmp(&idx.provinces[&b].vp)
                        .then_with(|| b.cmp(&a))
                })
        });

    let mut capital_reinforcements: BTreeMap<u32, usize> = BTreeMap::new();
    if let Some(cap_id) = key_home_tile {
        if cfg.garrison_capital_min > 0 && idx.enemy_within_hops(cap_id, 2) {
            // Reserve idle divisions already on the threatened capital/top-VP tile.
            let mut on_cap_idle: Vec<&AiDivisionView> = idx
                .own_divs_at
                .get(&cap_id)
                .map(|v| {
                    v.iter()
                        .copied()
                        .filter(|d| d.is_idle() && !assigned.contains(&d.id))
                        .collect()
                })
                .unwrap_or_default();
            on_cap_idle.sort_by(|a, b| {
                b.sanitized_org()
                    .total_cmp(&a.sanitized_org())
                    .then_with(|| b.effective_power().total_cmp(&a.effective_power()))
                    .then_with(|| a.id.cmp(&b.id))
            });

            let already_holding = stationary_friendly_count(cap_id, &retreating_from);
            let non_idle_holding = already_holding.saturating_sub(on_cap_idle.len());
            let need_reserve = cfg.garrison_capital_min.saturating_sub(non_idle_holding);
            for d in on_cap_idle.into_iter().take(need_reserve) {
                assigned.insert(d.id);
            }

            // If still under-garrisoned, pull closest eligible idle rear divisions.
            let deficit = cfg.garrison_capital_min.saturating_sub(already_holding);
            if deficit > 0 {
                let dist_to_cap = idx.friendly_bfs_distances(cap_id);
                let mut candidates: Vec<(u32, &AiDivisionView)> = idx
                    .own_divs
                    .iter()
                    .copied()
                    .filter(|d| {
                        d.is_idle()
                            && !assigned.contains(&d.id)
                            && d.province != cap_id
                            && !front_friendly.contains_key(&d.province)
                            && d.sanitized_org() >= cfg.low_org_retreat
                    })
                    .filter_map(|d| dist_to_cap.get(&d.province).map(|&dist| (dist, d)))
                    .collect();
                candidates.sort_by(|(da, a), (db, b)| {
                    da.cmp(db)
                        .then_with(|| b.effective_power().total_cmp(&a.effective_power()))
                        .then_with(|| a.id.cmp(&b.id))
                });
                for (_, d) in candidates.into_iter().take(deficit) {
                    orders.push(WarAiOrder::MoveUnit {
                        div_id: d.id,
                        target_province: cap_id,
                    });
                    assigned.insert(d.id);
                    *capital_reinforcements.entry(cap_id).or_insert(0) += 1;
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Step 3b — VP & Port Garrisons
    // ------------------------------------------------------------------
    // `NAI::AREA_DEFENSE_*` weights home/capital VP and coast defence above
    // other provinces, so threatened high-VP tiles and ports get a garrison
    // before any rear division is sent to the front.
    let mut key_garrison_targets: BTreeSet<u32> = BTreeSet::new();
    for &pid in &ctx.ports {
        if idx.own_land.contains(&pid) {
            key_garrison_targets.insert(pid);
        }
    }
    for &pid in &idx.own_land {
        if idx.provinces[&pid].vp > 0 {
            key_garrison_targets.insert(pid);
        }
    }
    if let Some(cap) = key_home_tile {
        key_garrison_targets.remove(&cap);
    }

    for target in key_garrison_targets {
        let is_port = ctx.ports.contains(&target);
        let min_need = if is_port {
            cfg.garrison_port_min
        } else {
            cfg.garrison_vp_min
        };
        if min_need == 0 || !idx.enemy_within_hops(target, 2) {
            continue;
        }
        let holding = stationary_friendly_count(target, &retreating_from);
        let deficit = min_need.saturating_sub(holding);
        if deficit == 0 {
            continue;
        }
        let dist = idx.friendly_bfs_distances(target);
        let mut candidates: Vec<(u32, &AiDivisionView)> = idx
            .own_divs
            .iter()
            .copied()
            .filter(|d| {
                d.is_idle()
                    && !assigned.contains(&d.id)
                    && d.province != target
                    && !front_friendly.contains_key(&d.province)
                    && d.sanitized_org() >= cfg.low_org_retreat
                    && supply_at(d.province) >= cfg.low_supply_retreat
            })
            .filter_map(|d| dist.get(&d.province).map(|&hop| (hop, d)))
            .collect();
        candidates.sort_by(|(da, a), (db, b)| {
            da.cmp(db)
                .then_with(|| b.effective_power().total_cmp(&a.effective_power()))
                .then_with(|| a.id.cmp(&b.id))
        });
        for (_, d) in candidates.into_iter().take(deficit) {
            orders.push(WarAiOrder::MoveUnit {
                div_id: d.id,
                target_province: target,
            });
            assigned.insert(d.id);
        }
    }

    // ------------------------------------------------------------------
    // Step 4 — Frontline Assignment (BFS from rear to border)
    // ------------------------------------------------------------------
    let mut front_assigned_count: BTreeMap<u32, usize> = BTreeMap::new();
    for &f in front_friendly.keys() {
        let base = stationary_friendly_count(f, &retreating_from)
            + capital_reinforcements.get(&f).copied().unwrap_or(0);
        front_assigned_count.insert(f, base);
    }

    if !front_friendly.is_empty() {
        let (dist_to_front, friendly_comp) = idx.multi_source_front_bfs(&front_friendly);
        let mut front_by_comp: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for &f in front_friendly.keys() {
            if let Some(&cid) = friendly_comp.get(&f) {
                front_by_comp.entry(cid).or_default().push(f);
            }
        }

        let mut rear_idle: Vec<(u32, &AiDivisionView)> = idx
            .own_divs
            .iter()
            .copied()
            .filter(|d| {
                d.is_idle()
                    && !assigned.contains(&d.id)
                    && !front_friendly.contains_key(&d.province)
                    && d.sanitized_org() >= cfg.low_org_retreat
            })
            .filter_map(|d| dist_to_front.get(&d.province).map(|&dist| (dist, d)))
            .collect();

        rear_idle.sort_by(|(da, a), (db, b)| {
            da.cmp(db)
                .then_with(|| b.effective_power().total_cmp(&a.effective_power()))
                .then_with(|| a.id.cmp(&b.id))
        });

        // Reserve keeping (`NAI::RESERVE_TO_COMMITTED_BALANCE`): hold back a
        // fraction of committed strength, but never at the cost of an
        // ungarrisoned front. Farthest/lowest-priority rear divisions are the
        // ones kept, which is exactly the tail of the sorted list.
        let committed_estimate = idx
            .own_divs
            .iter()
            .filter(|d| !d.is_idle() || front_friendly.contains_key(&d.province))
            .count();
        let reserve_keep = ((committed_estimate as f32 * cfg.reserve_ratio).ceil() as usize)
            .min(rear_idle.len().saturating_sub(front_friendly.len()));
        let assignable_rear = rear_idle.len().saturating_sub(reserve_keep);

        let front_cap = |f: u32| -> usize {
            width_cap_at(f)
                .map(|cap| {
                    ((cap / cfg.width_per_division.max(1.0)).floor() as usize).max(1)
                })
                .unwrap_or(usize::MAX)
        };

        // Cache exact friendly-land BFS distances per unique rear source province.
        let mut rear_dist_cache: BTreeMap<u32, BTreeMap<u32, u32>> = BTreeMap::new();
        for (_, d) in rear_idle.into_iter().take(assignable_rear) {
            let Some(&cid) = friendly_comp.get(&d.province) else {
                continue;
            };
            let Some(comp_fronts) = front_by_comp.get(&cid) else {
                continue;
            };
            let dists = rear_dist_cache
                .entry(d.province)
                .or_insert_with(|| idx.friendly_bfs_distances(d.province));

            let mut best_target: Option<(f32, u32, u32)> = None;
            for &f in comp_fronts {
                let Some(&hop_dist) = dists.get(&f) else {
                    continue;
                };
                let threat = front_friendly[&f];
                let count = front_assigned_count.get(&f).copied().unwrap_or(0);
                if count >= front_cap(f) {
                    continue;
                }
                let base_need = (threat + 10.0) / (count as f32 + 1.0);
                let score = base_need / (1.0 + 0.15 * hop_dist as f32);

                let better = match best_target {
                    None => true,
                    Some((best_score, best_dist, best_f)) => {
                        match score.total_cmp(&best_score) {
                            std::cmp::Ordering::Greater => true,
                            std::cmp::Ordering::Less => false,
                            std::cmp::Ordering::Equal => {
                                (hop_dist, f) < (best_dist, best_f)
                            }
                        }
                    }
                };
                if better {
                    best_target = Some((score, hop_dist, f));
                }
            }

            if let Some((_, _, target_province)) = best_target {
                orders.push(WarAiOrder::MoveUnit {
                    div_id: d.id,
                    target_province,
                });
                assigned.insert(d.id);
                *front_assigned_count.entry(target_province).or_insert(0) += 1;
            }
        }
    }

    // ------------------------------------------------------------------
    // Step 5 — Opportunistic & Coordinated Attacks
    // ------------------------------------------------------------------
    let mut attacked_from: BTreeMap<u32, usize> = BTreeMap::new();
    let mut claimed_targets: BTreeSet<u32> = BTreeSet::new();

    let mut sorted_targets: Vec<(u32, f32, f32)> = enemy_front
        .iter()
        .map(|(&pid, &val)| (pid, val, idx.enemy_power(pid)))
        .collect();
    sorted_targets.sort_by(|&(id_a, val_a, pwr_a), &(id_b, val_b, pwr_b)| {
        val_b
            .total_cmp(&val_a)
            .then_with(|| pwr_a.total_cmp(&pwr_b))
            .then_with(|| id_a.cmp(&id_b))
    });

    let attack_ratio = if cfg.attack_strength_ratio.is_finite() {
        cfg.attack_strength_ratio.max(0.0)
    } else {
        1.25
    };

    for (target, _val, enemy_pwr) in sorted_targets {
        // Terrain hardness raises the power needed to win; width capacity and
        // the configured cap limit how many divisions can pile onto one tile.
        let terrain_eff = terrain_at(target).attack_effectiveness().max(0.1);
        let width_limit = width_cap_at(target)
            .map(|cap| ((cap / cfg.width_per_division.max(1.0)).floor() as usize).max(1))
            .unwrap_or(usize::MAX);
        let target_commit_cap = cfg.max_attackers_per_target.min(width_limit).max(1);

        // Gather adjacent friendly front tiles with available ready attackers.
        let mut candidates: Vec<(u32, Vec<&AiDivisionView>, f32, bool)> = Vec::new();
        for &p in idx.neighbors(target) {
            if !front_friendly.contains_key(&p) {
                continue;
            }
            let mut ready: Vec<&AiDivisionView> = idx
                .own_divs_at
                .get(&p)
                .map(|v| {
                    v.iter()
                        .copied()
                        .filter(|d| {
                            d.is_idle()
                                && !assigned.contains(&d.id)
                                && d.sanitized_org() >= cfg.min_org_to_attack
                        })
                        .collect()
                })
                .unwrap_or_default();
            if ready.is_empty() {
                continue;
            }
            ready.sort_by(|a, b| {
                b.effective_power()
                    .total_cmp(&a.effective_power())
                    .then_with(|| b.sanitized_org().total_cmp(&a.sanitized_org()))
                    .then_with(|| a.id.cmp(&b.id))
            });

            let other_enemy_threat: f32 = idx
                .neighbors(p)
                .iter()
                .copied()
                .filter(|&n| n != target && idx.enemy_land.contains(&n))
                .map(|n| idx.enemy_power(n))
                .sum();
            let remaining_on_p = stationary_friendly_count(p, &retreating_from)
                .saturating_sub(attacked_from.get(&p).copied().unwrap_or(0));
            let other_staying = remaining_on_p.saturating_sub(ready.len());

            let max_commit = if other_enemy_threat > 0.0 && other_staying == 0 {
                ready.len().saturating_sub(1)
            } else {
                ready.len()
            };
            if max_commit == 0 {
                continue;
            }
            ready.truncate(max_commit);
            let avail_pwr: f32 = ready.iter().map(|d| d.effective_power()).sum();
            let has_other_unclaimed = idx.neighbors(p).iter().any(|&n| {
                n != target && enemy_front.contains_key(&n) && !claimed_targets.contains(&n)
            });
            candidates.push((p, ready, avail_pwr, has_other_unclaimed || other_enemy_threat > 0.0));
        }

        if candidates.is_empty() {
            continue;
        }

        if enemy_pwr == 0.0 {
            // Walk straight into undefended enemy province.
            candidates.sort_by(|a, b| {
                b.1.len()
                    .cmp(&a.1.len())
                    .then_with(|| b.2.total_cmp(&a.2))
                    .then_with(|| a.0.cmp(&b.0))
            });
            let (p, ready, _, hold_surplus) = &candidates[0];
            let commit_n = if *hold_surplus {
                1
            } else {
                ready.len()
            }
            .min(target_commit_cap);
            for d in ready.iter().take(commit_n) {
                orders.push(WarAiOrder::MoveUnit {
                    div_id: d.id,
                    target_province: target,
                });
                assigned.insert(d.id);
                *attacked_from.entry(*p).or_insert(0) += 1;
            }
            claimed_targets.insert(target);
        } else {
            let required_pwr = enemy_pwr * attack_ratio / terrain_eff;
            // Prefer a single friendly tile that can win on its own before coordinating.
            let single_best = candidates
                .iter()
                .enumerate()
                .filter(|(_, (_, _, pwr, _))| *pwr >= required_pwr)
                .max_by(|(_, a), (_, b)| a.2.total_cmp(&b.2).then_with(|| b.0.cmp(&a.0)))
                .map(|(i, _)| i);

            if let Some(best_idx) = single_best {
                let (p, ready, _, has_other) = &candidates[best_idx];
                let mut committed_pwr = 0.0f32;
                let mut committed_count = 0usize;
                for d in ready {
                    if committed_count >= target_commit_cap {
                        break;
                    }
                    orders.push(WarAiOrder::MoveUnit {
                        div_id: d.id,
                        target_province: target,
                    });
                    assigned.insert(d.id);
                    *attacked_from.entry(*p).or_insert(0) += 1;
                    committed_pwr += d.effective_power();
                    committed_count += 1;
                    if *has_other && committed_pwr >= required_pwr {
                        break;
                    }
                }
                claimed_targets.insert(target);
            } else {
                // Coordinated multi-province assault when combined neighbors exceed ratio.
                let total_pwr: f32 = candidates.iter().map(|(_, _, pwr, _)| *pwr).sum();
                if total_pwr >= required_pwr {
                    candidates.sort_by_key(|(p, _, _, _)| *p);
                    let mut committed_count = 0usize;
                    'coordinated: for (p, ready, _, _) in &candidates {
                        for d in ready {
                            if committed_count >= target_commit_cap {
                                break 'coordinated;
                            }
                            orders.push(WarAiOrder::MoveUnit {
                                div_id: d.id,
                                target_province: target,
                            });
                            assigned.insert(d.id);
                            *attacked_from.entry(*p).or_insert(0) += 1;
                            committed_count += 1;
                        }
                    }
                    claimed_targets.insert(target);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Step 6 — War Production Priority
    // ------------------------------------------------------------------
    let own_count = idx.own_divs.len() as u32;
    let under_strength = idx
        .own_divs
        .iter()
        .any(|d| d.strength_ratio.is_finite() && d.strength_ratio < 0.85);
    let mut inf_factories = (own_count / 3).clamp(3, 15);
    if under_strength {
        inf_factories = (inf_factories + 2).min(15);
    }
    let sup_factories = (own_count / 10).clamp(1, 5);

    orders.push(WarAiOrder::PrioritizeEquipment {
        equipment: "infantry_equipment".to_string(),
        desired_factories: inf_factories,
    });
    orders.push(WarAiOrder::PrioritizeEquipment {
        equipment: "support_equipment".to_string(),
        desired_factories: sup_factories,
    });
    if under_strength {
        orders.push(WarAiOrder::PrioritizeEquipment {
            equipment: "artillery_equipment".to_string(),
            desired_factories: (own_count / 8).clamp(1, 4),
        });
    }

    orders
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prov(
        id: u32,
        controller: &str,
        vp: u32,
        is_capital: bool,
        neighbors: &[u32],
    ) -> AiProvinceView {
        AiProvinceView {
            id,
            controller: controller.to_string(),
            is_land: true,
            vp,
            is_capital,
            neighbors: neighbors.to_vec(),
        }
    }

    fn sea_prov(id: u32, neighbors: &[u32]) -> AiProvinceView {
        AiProvinceView {
            id,
            controller: String::new(),
            is_land: false,
            vp: 0,
            is_capital: false,
            neighbors: neighbors.to_vec(),
        }
    }

    fn div(id: u32, owner: &str, province: u32, org_ratio: f32, combat_power: f32) -> AiDivisionView {
        AiDivisionView {
            id,
            owner: owner.to_string(),
            province,
            org_ratio,
            strength_ratio: 1.0,
            combat_power,
            is_moving: false,
            in_combat: false,
            retreating: false,
        }
    }

    fn snap_from(
        tag: &str,
        enemies: &[&str],
        allies: &[&str],
        provs: Vec<AiProvinceView>,
        divisions: Vec<AiDivisionView>,
    ) -> AiTheaterSnapshot {
        AiTheaterSnapshot {
            tag: tag.to_string(),
            enemies: enemies.iter().map(|s| (*s).to_string()).collect(),
            allies: allies.iter().map(|s| (*s).to_string()).collect(),
            divisions,
            provinces: provs.into_iter().map(|p| (p.id, p)).collect(),
        }
    }

    #[test]
    fn peacetime_emits_no_orders() {
        let snap = snap_from(
            "ITA",
            &[],
            &[],
            vec![prov(1, "ITA", 5, true, &[2]), prov(2, "ETH", 5, true, &[1])],
            vec![div(1, "ITA", 1, 1.0, 100.0)],
        );
        assert!(compute_war_ai_orders(&snap, &WarAiConfig::default()).is_empty());
    }

    #[test]
    fn rear_divisions_march_to_hostile_border_via_bfs() {
        // 1 (rear) -- 2 (mid) -- 3 (front, high threat) -- 10 (enemy, 80 pwr)
        //                     \-- 4 (front, low threat)  -- 11 (enemy, 0 pwr)
        // 99 (isolated island separated by sea 50)
        let snap = snap_from(
            "ITA",
            &["ETH"],
            &[],
            vec![
                prov(1, "ITA", 0, false, &[2]),
                prov(2, "ITA", 0, false, &[1, 3, 4, 50]),
                prov(3, "ITA", 5, false, &[2, 10]),
                prov(4, "ITA", 0, false, &[2, 11]),
                prov(10, "ETH", 5, false, &[3]),
                prov(11, "ETH", 0, false, &[4]),
                sea_prov(50, &[2, 99]),
                prov(99, "ITA", 0, false, &[50]),
            ],
            vec![
                div(1, "ITA", 1, 0.9, 50.0),
                div(2, "ITA", 1, 0.9, 50.0),
                div(3, "ITA", 99, 0.9, 50.0), // island: unreachable over land
                div(100, "ETH", 10, 0.9, 80.0),
            ],
        );

        let orders = compute_war_ai_orders(&snap, &WarAiConfig::default());
        // Div 1 & 2 both march toward the high-threat border tile 3 (or balance across 3 & 4).
        let moves: BTreeMap<u32, u32> = orders
            .iter()
            .filter_map(|o| match *o {
                WarAiOrder::MoveUnit {
                    div_id,
                    target_province,
                } => Some((div_id, target_province)),
                _ => None,
            })
            .collect();
        assert_eq!(moves.get(&1), Some(&3), "first rear div should reinforce high-threat front 3");
        assert!(
            matches!(moves.get(&2), Some(&3) | Some(&4)),
            "second rear div should reinforce reachable border tile"
        );
        assert!(
            !moves.contains_key(&3),
            "island division separated by sea must not be assigned across water"
        );
        assert_eq!(shortest_friendly_path(&snap, 1, 3), Some(vec![2, 3]));
        assert_eq!(shortest_friendly_path(&snap, 99, 3), None);
        assert!(orders.iter().any(|o| matches!(
            o,
            WarAiOrder::PrioritizeEquipment { equipment, desired_factories }
                if equipment == "infantry_equipment" && *desired_factories >= 3
        )));
    }

    #[test]
    fn strong_attacker_captures_undefended_and_weaker_enemy_tiles() {
        // 1 (ITA front, 2 strong divs) borders:
        //   2 (ETH undefended, 0 pwr)
        //   3 (ETH defended, 40 pwr)
        let snap = snap_from(
            "ITA",
            &["ETH"],
            &[],
            vec![
                prov(1, "ITA", 0, false, &[2, 3]),
                prov(2, "ETH", 0, false, &[1]),
                prov(3, "ETH", 5, false, &[1]),
            ],
            vec![
                div(1, "ITA", 1, 0.85, 80.0),
                div(2, "ITA", 1, 0.85, 80.0),
                div(10, "ETH", 3, 0.9, 40.0),
            ],
        );
        let cfg = WarAiConfig {
            garrison_capital_min: 0,
            ..Default::default()
        };
        let orders = compute_war_ai_orders(&snap, &cfg);
        let moves: Vec<(u32, u32)> = orders
            .iter()
            .filter_map(|o| match *o {
                WarAiOrder::MoveUnit {
                    div_id,
                    target_province,
                } => Some((div_id, target_province)),
                _ => None,
            })
            .collect();
        // Prov 2 (undefended: value 40) outranks prov 3 (vp 5 defended: value 25):
        // Div 1 walks into undefended 2 while Div 2 stays/attacks 3 (80 >= 40 * 1.25 = 50)!
        assert!(
            moves.iter().any(|&(_, t)| t == 2),
            "should walk into undefended tile 2; moves={moves:?}"
        );
        assert!(
            moves.iter().any(|&(_, t)| t == 3),
            "should attack weaker defended tile 3 (80 >= 50); moves={moves:?}"
        );
    }

    #[test]
    fn weak_outnumbered_divisions_hold_the_line() {
        // 1 (ITA front, 50 pwr) vs 2 (ETH front, 80 pwr -> need 100 to attack)
        // 3 (ITA front, 200 pwr but low org 0.30 < 0.45) vs 4 (ETH front, 10 pwr)
        let snap = snap_from(
            "ITA",
            &["ETH"],
            &[],
            vec![
                prov(1, "ITA", 0, false, &[2]),
                prov(2, "ETH", 5, false, &[1]),
                prov(3, "ITA", 0, false, &[4]),
                prov(4, "ETH", 5, false, &[3]),
            ],
            vec![
                div(1, "ITA", 1, 0.9, 50.0),
                div(2, "ETH", 2, 0.9, 80.0),
                div(3, "ITA", 3, 0.30, 200.0),
                div(4, "ETH", 4, 0.9, 10.0),
            ],
        );
        let orders = compute_war_ai_orders(&snap, &WarAiConfig::default());
        assert!(
            !orders.iter().any(|o| matches!(o, WarAiOrder::MoveUnit { .. })),
            "outnumbered and low-org divisions must hold instead of suiciding; got {orders:?}"
        );
    }

    #[test]
    fn low_org_division_retreats_to_safe_rear_province() {
        // 1 (safe rear) -- 2 (front) -- 3 (enemy)
        let snap = snap_from(
            "ITA",
            &["ETH"],
            &[],
            vec![
                prov(1, "ITA", 0, false, &[2]),
                prov(2, "ITA", 0, false, &[1, 3]),
                prov(3, "ETH", 0, false, &[2]),
            ],
            vec![
                div(7, "ITA", 2, 0.08, 60.0), // exhausted (< 0.15)
                div(8, "ITA", 1, 0.10, 60.0), // already recovering on rear tile (< 0.15)
                div(9, "ETH", 3, 0.9, 50.0),
            ],
        );
        let orders = compute_war_ai_orders(&snap, &WarAiConfig::default());
        assert!(
            orders.contains(&WarAiOrder::RetreatUnit {
                div_id: 7,
                safe_province: 1,
            }),
            "exhausted front div 7 must retreat to safe rear tile 1; got {orders:?}"
        );
        assert!(
            !orders.iter().any(|o| matches!(o, WarAiOrder::MoveUnit { div_id: 8, .. })),
            "exhausted rear div 8 must recover rather than oscillating back to front"
        );
    }

    #[test]
    fn capital_garrison_reserved_when_threatened_within_two_hops() {
        // 1 (capital, 2 hops from enemy 3) -- 2 (front) -- 3 (enemy, undefended)
        // Plus 4 (rear, 1 hop from capital 1) with an idle division when capital is empty.
        let snap_guard = snap_from(
            "ETH",
            &["ITA"],
            &[],
            vec![
                prov(1, "ETH", 15, true, &[2]),
                prov(2, "ETH", 0, false, &[1, 3]),
                prov(3, "ITA", 0, false, &[2]),
            ],
            vec![div(1, "ETH", 1, 0.9, 50.0)],
        );
        let orders = compute_war_ai_orders(&snap_guard, &WarAiConfig::default());
        assert!(
            !orders.iter().any(|o| matches!(o, WarAiOrder::MoveUnit { div_id: 1, .. })),
            "single division on threatened capital must stay reserved as garrison; got {orders:?}"
        );

        // If capital is empty and rear tile 4 has a division, pull it to defend capital 1.
        let snap_pull = snap_from(
            "ETH",
            &["ITA"],
            &[],
            vec![
                prov(4, "ETH", 0, false, &[1]),
                prov(1, "ETH", 15, true, &[4, 2]),
                prov(2, "ETH", 0, false, &[1, 3]),
                prov(3, "ITA", 0, false, &[2]),
            ],
            vec![div(2, "ETH", 4, 0.9, 50.0), div(9, "ITA", 3, 0.9, 50.0)],
        );
        let pull_orders = compute_war_ai_orders(&snap_pull, &WarAiConfig::default());
        assert!(
            pull_orders.contains(&WarAiOrder::MoveUnit {
                div_id: 2,
                target_province: 1,
            }),
            "rear div 2 should reinforce empty threatened capital 1; got {pull_orders:?}"
        );
    }

    #[test]
    fn coordinated_multi_province_attack_breaks_strong_defender() {
        // 1 (ITA, 70 pwr) and 2 (ITA, 70 pwr) both border 3 (ETH, 100 pwr -> need 125).
        // Neither alone can break 3 (70 < 125), but together 140 >= 125!
        let snap = snap_from(
            "ITA",
            &["ETH"],
            &[],
            vec![
                prov(1, "ITA", 0, false, &[3]),
                prov(2, "ITA", 0, false, &[3]),
                prov(3, "ETH", 10, false, &[1, 2]),
            ],
            vec![
                div(1, "ITA", 1, 0.9, 70.0),
                div(2, "ITA", 2, 0.9, 70.0),
                div(10, "ETH", 3, 0.9, 100.0),
            ],
        );
        let orders = compute_war_ai_orders(&snap, &WarAiConfig::default());
        assert!(orders.contains(&WarAiOrder::MoveUnit {
            div_id: 1,
            target_province: 3,
        }));
        assert!(orders.contains(&WarAiOrder::MoveUnit {
            div_id: 2,
            target_province: 3,
        }));
    }

    #[test]
    fn determinism_across_repeated_calls_and_shuffled_inputs() {
        let base_provs = vec![
            prov(1, "ITA", 3, false, &[2, 3]),
            prov(2, "ITA", 5, false, &[1, 3, 4]),
            prov(3, "ITA", 2, false, &[1, 2, 5]),
            prov(4, "ETH", 3, false, &[2, 5, 6]),
            prov(5, "ETH", 5, false, &[3, 4, 6]),
            prov(6, "ETH", 15, true, &[4, 5]),
        ];
        let base_divs = vec![
            div(1, "ITA", 1, 0.85, 50.0),
            div(2, "ITA", 1, 0.80, 45.0),
            div(3, "ITA", 2, 0.10, 45.0),
            div(4, "ITA", 2, 0.90, 60.0),
            div(5, "ITA", 3, 0.90, 60.0),
            div(20, "ETH", 4, 0.80, 30.0),
            div(21, "ETH", 6, 0.80, 40.0),
        ];
        let cfg = WarAiConfig::default();
        let snap_a = snap_from("ITA", &["ETH"], &[], base_provs.clone(), base_divs.clone());
        let first = compute_war_ai_orders(&snap_a, &cfg);

        // Repeated calls on the same snapshot must be bit-identical.
        for _ in 0..8 {
            assert_eq!(compute_war_ai_orders(&snap_a, &cfg), first);
        }

        // Reversed province, neighbor, and division insertion order must produce identical orders.
        let rev_provs: Vec<AiProvinceView> = base_provs
            .into_iter()
            .rev()
            .map(|mut p| {
                p.neighbors.reverse();
                p
            })
            .collect();
        let rev_divs: Vec<AiDivisionView> = base_divs.into_iter().rev().collect();
        let snap_b = snap_from("ITA", &["ETH"], &[], rev_provs, rev_divs);
        assert_eq!(compute_war_ai_orders(&snap_b, &cfg), first);
    }

    #[test]
    fn multi_turn_italy_ethiopia_skirmish_captures_capital() {
        // Simplified 1936 East African theater:
        // 1 Massawa (ITA rear) -- 2 Asmara (ITA front) -- 4 Tigray (ETH) -- 6 Addis Ababa (ETH cap)
        //                      \-- 3 Assab  (ITA front) -- 5 Harar  (ETH) --/
        let mut provinces: HashMap<u32, AiProvinceView> = vec![
            prov(1, "ITA", 3, false, &[2, 3]),
            prov(2, "ITA", 5, false, &[1, 3, 4]),
            prov(3, "ITA", 2, false, &[1, 2, 5]),
            prov(4, "ETH", 3, false, &[2, 5, 6]),
            prov(5, "ETH", 5, false, &[3, 4, 6]),
            prov(6, "ETH", 15, true, &[4, 5]),
        ]
        .into_iter()
        .map(|p| (p.id, p))
        .collect();

        let mut divisions = vec![
            // Italian Expeditionary Force (2 rear at Massawa + 3 on the Eritrean border)
            div(1, "ITA", 1, 0.90, 45.0),
            div(2, "ITA", 1, 0.90, 45.0),
            div(3, "ITA", 2, 0.90, 45.0),
            div(4, "ITA", 2, 0.90, 45.0),
            div(5, "ITA", 3, 0.90, 45.0),
            // Ethiopian defenders (weaker border militias + Imperial Guard in Addis Ababa)
            div(101, "ETH", 4, 0.80, 20.0),
            div(102, "ETH", 5, 0.80, 20.0),
            div(103, "ETH", 6, 0.85, 30.0),
        ];

        let cfg = WarAiConfig::default();
        let mut rear_marched = false;
        let mut eth_suicided = false;

        for _turn in 0..15 {
            if provinces[&6].controller == "ITA" {
                break;
            }
            // Compute orders for both belligerents on the shared theater state.
            let ita_snap = AiTheaterSnapshot {
                tag: "ITA".to_string(),
                enemies: HashSet::from(["ETH".to_string()]),
                allies: HashSet::new(),
                divisions: divisions.clone(),
                provinces: provinces.clone(),
            };
            let eth_snap = AiTheaterSnapshot {
                tag: "ETH".to_string(),
                enemies: HashSet::from(["ITA".to_string()]),
                allies: HashSet::new(),
                divisions: divisions.clone(),
                provinces: provinces.clone(),
            };
            let ita_orders = compute_war_ai_orders(&ita_snap, &cfg);
            let eth_orders = compute_war_ai_orders(&eth_snap, &cfg);

            // Check Ethiopia doesn't suicide into Italian-held tiles.
            for ord in &eth_orders {
                if let WarAiOrder::MoveUnit { target_province, .. } = ord {
                    if provinces[target_province].controller == "ITA" {
                        eth_suicided = true;
                    }
                }
            }

            // Apply retreats for both sides first.
            for ord in ita_orders.iter().chain(eth_orders.iter()) {
                if let WarAiOrder::RetreatUnit {
                    div_id,
                    safe_province,
                } = *ord
                {
                    if let Some(d) = divisions.iter_mut().find(|d| d.id == div_id) {
                        d.province = safe_province;
                    }
                }
            }

            // Apply Italian friendly marches (1 hop per turn along friendly BFS path)
            // and collect attacks against enemy tiles.
            let mut attacks_by_target: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for ord in &ita_orders {
                if let WarAiOrder::MoveUnit {
                    div_id,
                    target_province,
                } = *ord
                {
                    let cur = divisions.iter().find(|d| d.id == div_id).unwrap().province;
                    if provinces[&target_province].controller == "ITA" {
                        if let Some(path) = shortest_friendly_path(&ita_snap, cur, target_province)
                        {
                            if let Some(&next_hop) = path.first() {
                                if cur == 1 {
                                    rear_marched = true;
                                }
                                divisions.iter_mut().find(|d| d.id == div_id).unwrap().province =
                                    next_hop;
                            }
                        }
                    } else if provinces[&target_province].controller == "ETH" {
                        attacks_by_target.entry(target_province).or_default().push(div_id);
                    }
                }
            }

            // Resolve deterministic mock battles.
            for (target, atk_ids) in attacks_by_target {
                let atk_pwr: f32 = atk_ids
                    .iter()
                    .filter_map(|id| divisions.iter().find(|d| d.id == *id))
                    .map(|d| d.effective_power())
                    .sum();
                let def_pwr: f32 = divisions
                    .iter()
                    .filter(|d| d.owner == "ETH" && d.province == target)
                    .map(|d| d.effective_power())
                    .sum();

                if def_pwr == 0.0 || atk_pwr >= def_pwr * cfg.attack_strength_ratio {
                    // Attackers win the engagement: damage defenders' org; if broken, capture tile!
                    for d in divisions
                        .iter_mut()
                        .filter(|d| d.owner == "ETH" && d.province == target)
                    {
                        d.org_ratio = (d.org_ratio - 0.50).max(0.0);
                    }
                    for &aid in &atk_ids {
                        if let Some(d) = divisions.iter_mut().find(|d| d.id == aid) {
                            d.org_ratio = (d.org_ratio - 0.12).max(0.0);
                        }
                    }
                    let defenders_broken = divisions
                        .iter()
                        .filter(|d| d.owner == "ETH" && d.province == target)
                        .all(|d| d.org_ratio < cfg.low_org_retreat);
                    if defenders_broken {
                        // Retreat broken defenders to any remaining ETH neighbor, or shatter them.
                        let retreat_tile = provinces[&target]
                            .neighbors
                            .iter()
                            .copied()
                            .find(|n| provinces[n].controller == "ETH");
                        for d in divisions
                            .iter_mut()
                            .filter(|d| d.owner == "ETH" && d.province == target)
                        {
                            if let Some(rt) = retreat_tile {
                                d.province = rt;
                            } else {
                                d.strength_ratio = 0.0;
                                d.retreating = true;
                            }
                        }
                        provinces.get_mut(&target).unwrap().controller = "ITA".to_string();
                        for &aid in &atk_ids {
                            if let Some(d) = divisions.iter_mut().find(|d| d.id == aid) {
                                d.province = target;
                            }
                        }
                    }
                }
            }

            // Passive daily org recovery for all stationary units.
            for d in &mut divisions {
                if !d.retreating {
                    d.org_ratio = (d.org_ratio + 0.08).min(1.0);
                }
            }
        }

        assert!(rear_marched, "Italian rear divisions in Massawa must march to the border");
        assert!(!eth_suicided, "outnumbered Ethiopian divisions must not suicide into Italian tiles");
        assert_eq!(
            provinces[&6].controller, "ITA",
            "Italian War AI should advance across the border and capture Addis Ababa"
        );
    }

    fn ctx_with(ports: &[u32], terrain: &[(u32, TerrainClass)], supply: &[(u32, f32)], width: &[(u32, f32)]) -> WarAiContext {
        WarAiContext {
            ports: ports.iter().copied().collect(),
            terrain: terrain.iter().copied().collect(),
            supply: supply.iter().copied().collect(),
            combat_width_capacity: width.iter().copied().collect(),
        }
    }

    #[test]
    fn terrain_and_width_gate_attacks() {
        // 1 (GER front with 2x70 pwr) borders 2 (POL, 100 pwr).
        let snap = snap_from(
            "GER",
            &["POL"],
            &[],
            vec![prov(1, "GER", 0, false, &[2]), prov(2, "POL", 10, false, &[1])],
            vec![
                div(1, "GER", 1, 0.9, 70.0),
                div(2, "GER", 1, 0.9, 70.0),
                div(10, "POL", 2, 0.9, 100.0),
            ],
        );
        let cfg = WarAiConfig::default();
        let attacks = |ctx: &WarAiContext| -> usize {
            compute_war_ai_orders_with_context(&snap, &cfg, ctx)
                .iter()
                .filter(|o| matches!(o, WarAiOrder::MoveUnit { target_province: 2, .. }))
                .count()
        };

        // Open terrain: 140 combined >= 100 * 1.25 = 125 -> coordinated assault.
        assert_eq!(attacks(&WarAiContext::default()), 2);

        // Mountain: need 100 * 1.25 / 0.6 = 208 -> hold.
        let mountain = ctx_with(&[], &[(2, TerrainClass::Mountain)], &[], &[]);
        assert_eq!(attacks(&mountain), 0);

        // Width 20 / 20 per division -> only one division fits.
        let narrow = ctx_with(&[], &[], &[], &[(2, 20.0)]);
        assert_eq!(attacks(&narrow), 1);
    }

    #[test]
    fn threatened_port_is_garrisoned_before_the_front() {
        // 3 (GER rear) -- 5 (GER port) -- 2 (GER front) -- 4 (POL enemy).
        // Enemy is within 2 hops of port 5, so a rear division must hold it.
        let snap = snap_from(
            "GER",
            &["POL"],
            &[],
            vec![
                prov(3, "GER", 0, false, &[5]),
                prov(5, "GER", 0, false, &[3, 2]),
                prov(2, "GER", 0, false, &[5, 4]),
                prov(4, "POL", 5, false, &[2]),
            ],
            vec![div(20, "GER", 3, 0.9, 50.0), div(30, "POL", 4, 0.9, 30.0)],
        );
        let cfg = WarAiConfig {
            garrison_capital_min: 0,
            ..Default::default()
        };
        let port_ctx = ctx_with(&[5], &[], &[], &[]);
        let orders = compute_war_ai_orders_with_context(&snap, &cfg, &port_ctx);
        assert!(
            orders.contains(&WarAiOrder::MoveUnit {
                div_id: 20,
                target_province: 5,
            }),
            "rear division should garrison threatened port 5; got {orders:?}"
        );
        // Without a port context the same division goes to the front instead.
        let plain = compute_war_ai_orders_with_context(&snap, &cfg, &WarAiContext::default());
        assert!(!plain.iter().any(|o| matches!(
            o,
            WarAiOrder::MoveUnit { target_province: 5, .. }
        )));
    }

    #[test]
    fn low_supply_front_division_falls_back_only_if_rear_is_better() {
        // 1 (rear) -- 2 (front) -- 3 (enemy).
        let snap = snap_from(
            "GER",
            &["POL"],
            &[],
            vec![
                prov(1, "GER", 0, false, &[2]),
                prov(2, "GER", 0, false, &[1, 3]),
                prov(3, "POL", 0, false, &[2]),
            ],
            vec![div(7, "GER", 2, 0.9, 50.0), div(9, "POL", 3, 0.9, 20.0)],
        );
        let cfg = WarAiConfig::default();
        let low_supply = ctx_with(&[], &[], &[(1, 0.9), (2, 0.1)], &[]);
        assert!(compute_war_ai_orders_with_context(&snap, &cfg, &low_supply).contains(
            &WarAiOrder::RetreatUnit {
                div_id: 7,
                safe_province: 1,
            }
        ));
        // If the rear is just as starved, stay put rather than oscillate.
        let all_low = ctx_with(&[], &[], &[(1, 0.05), (2, 0.1)], &[]);
        assert!(!compute_war_ai_orders_with_context(&snap, &cfg, &all_low)
            .iter()
            .any(|o| matches!(o, WarAiOrder::RetreatUnit { .. })));
        // With no supply data at all, nothing changes.
        assert!(!compute_war_ai_orders_with_context(&snap, &cfg, &WarAiContext::default())
            .iter()
            .any(|o| matches!(o, WarAiOrder::RetreatUnit { .. })));
    }

    #[test]
    fn reserve_ratio_keeps_a_tail_of_rear_divisions_uncommitted() {
        // 2 is the only front; five idle divisions hold it, ten idle reserves sit at 1.
        let mut provs = vec![prov(1, "GER", 0, false, &[2]), prov(2, "GER", 0, false, &[1, 3]), prov(3, "POL", 0, false, &[2])];
        let mut divs = vec![div(99, "POL", 3, 0.9, 1000.0)];
        for id in 1..=5 {
            divs.push(div(id, "GER", 2, 0.9, 10.0));
        }
        for id in 100..110 {
            divs.push(div(id, "GER", 1, 0.9, 10.0));
        }
        let snap = snap_from("GER", &["POL"], &[], std::mem::take(&mut provs), divs);
        let cfg = WarAiConfig::default();
        let moves = compute_war_ai_orders_with_context(&snap, &cfg, &WarAiContext::default())
            .into_iter()
            .filter(|o| matches!(o, WarAiOrder::MoveUnit { target_province: 2, .. }))
            .count();
        // committed estimate 5 -> reserve = ceil(1.5) = 2 -> 8 of 10 rear divisions move.
        assert_eq!(moves, 8);
    }

    #[test]
    fn context_aware_orders_are_deterministic() {
        let snap = snap_from(
            "GER",
            &["POL"],
            &[],
            vec![
                prov(1, "GER", 3, false, &[2, 4]),
                prov(2, "GER", 0, false, &[1, 3]),
                prov(3, "POL", 5, false, &[2]),
                prov(4, "GER", 0, false, &[1]),
            ],
            vec![
                div(1, "GER", 1, 0.9, 60.0),
                div(2, "GER", 4, 0.9, 40.0),
                div(10, "POL", 3, 0.9, 50.0),
            ],
        );
        let cfg = WarAiConfig::default();
        let ctx_a = ctx_with(
            &[4],
            &[(3, TerrainClass::Forest)],
            &[(1, 0.8), (2, 0.6)],
            &[(3, 60.0)],
        );
        let mut ctx_b = ctx_a.clone();
        // Re-insert in reverse; BTreeMap/BTreeSet canonicalize anyway.
        ctx_b.ports = ctx_a.ports.iter().rev().copied().collect();
        ctx_b.terrain = ctx_a.terrain.iter().rev().map(|(k, v)| (*k, *v)).collect();
        ctx_b.supply = ctx_a.supply.iter().rev().map(|(k, v)| (*k, *v)).collect();
        ctx_b.combat_width_capacity =
            ctx_a.combat_width_capacity.iter().rev().map(|(k, v)| (*k, *v)).collect();

        let first = compute_war_ai_orders_with_context(&snap, &cfg, &ctx_a);
        for _ in 0..8 {
            assert_eq!(compute_war_ai_orders_with_context(&snap, &cfg, &ctx_a), first);
            assert_eq!(compute_war_ai_orders_with_context(&snap, &cfg, &ctx_b), first);
        }
    }

    #[test]
    fn multi_turn_germany_poland_advances_without_deadlock() {
        // 1 Berlin (GER cap) -- 2 Pomerania -- 4 Danzig -- 6 Warsaw (POL cap)
        //                   \-- 3 Silesia  -- 5 Krakow --/
        let mut provinces: HashMap<u32, AiProvinceView> = vec![
            prov(1, "GER", 10, true, &[2, 3]),
            prov(2, "GER", 3, false, &[1, 4]),
            prov(3, "GER", 3, false, &[1, 5]),
            prov(4, "POL", 5, false, &[2, 5, 6]),
            prov(5, "POL", 5, false, &[3, 4, 6]),
            prov(6, "POL", 20, true, &[4, 5]),
        ]
        .into_iter()
        .map(|p| (p.id, p))
        .collect();

        let mut divisions = vec![
            div(1, "GER", 1, 0.95, 60.0),
            div(2, "GER", 1, 0.95, 60.0),
            div(3, "GER", 1, 0.95, 60.0),
            div(4, "GER", 2, 0.95, 60.0),
            div(5, "GER", 2, 0.95, 60.0),
            div(6, "GER", 3, 0.95, 60.0),
            div(7, "GER", 3, 0.95, 60.0),
            div(101, "POL", 4, 0.9, 30.0),
            div(102, "POL", 5, 0.9, 30.0),
            div(103, "POL", 6, 0.9, 40.0),
        ];

        let cfg = WarAiConfig::default();
        let mut stagnant_turns = 0;
        let mut captured = false;

        for _turn in 0..40 {
            if provinces[&6].controller == "GER" {
                captured = true;
                break;
            }
            let snap = AiTheaterSnapshot {
                tag: "GER".to_string(),
                enemies: HashSet::from(["POL".to_string()]),
                allies: HashSet::new(),
                divisions: divisions.clone(),
                provinces: provinces.clone(),
            };
            let orders = compute_war_ai_orders(&snap, &cfg);
            let mut action = false;
            let mut attacks: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

            for order in &orders {
                match *order {
                    WarAiOrder::MoveUnit { div_id, target_province } => {
                        action = true;
                        let cur = divisions.iter().find(|d| d.id == div_id).unwrap().province;
                        if provinces[&target_province].controller == "GER" {
                            if let Some(path) = shortest_friendly_path(&snap, cur, target_province) {
                                if let Some(&hop) = path.first() {
                                    divisions.iter_mut().find(|d| d.id == div_id).unwrap().province = hop;
                                }
                            }
                        } else {
                            attacks.entry(target_province).or_default().push(div_id);
                        }
                    }
                    WarAiOrder::RetreatUnit { div_id, safe_province } => {
                        action = true;
                        divisions.iter_mut().find(|d| d.id == div_id).unwrap().province = safe_province;
                    }
                    WarAiOrder::PrioritizeEquipment { .. } => {}
                }
            }

            for (target, atk_ids) in attacks {
                let atk: f32 = atk_ids.iter().filter_map(|id| divisions.iter().find(|d| d.id == *id)).map(|d| d.effective_power()).sum();
                let def: f32 = divisions.iter().filter(|d| d.owner == "POL" && d.province == target).map(|d| d.effective_power()).sum();
                if def == 0.0 || atk >= def * cfg.attack_strength_ratio {
                    for d in divisions.iter_mut().filter(|d| d.owner == "POL" && d.province == target) {
                        d.org_ratio = (d.org_ratio - 0.4).max(0.0);
                    }
                    let broken = divisions.iter().filter(|d| d.owner == "POL" && d.province == target).all(|d| d.org_ratio < cfg.low_org_retreat);
                    if broken {
                        let retreat = provinces[&target].neighbors.iter().copied().find(|n| provinces[n].controller == "POL");
                        for d in divisions.iter_mut().filter(|d| d.owner == "POL" && d.province == target) {
                            if let Some(rt) = retreat { d.province = rt; } else { d.strength_ratio = 0.0; d.retreating = true; }
                        }
                        provinces.get_mut(&target).unwrap().controller = "GER".to_string();
                        for id in atk_ids {
                            divisions.iter_mut().find(|d| d.id == id).unwrap().province = target;
                        }
                    }
                }
            }

            for d in &mut divisions {
                if !d.retreating {
                    d.org_ratio = (d.org_ratio + 0.1).min(1.0);
                }
            }

            if action { stagnant_turns = 0; } else { stagnant_turns += 1; }
            assert!(stagnant_turns < 3, "War AI deadlocked: no orders for 3 turns");
        }

        assert!(captured, "Germany should capture Warsaw within 40 turns");
    }
}
