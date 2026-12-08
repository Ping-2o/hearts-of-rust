//! Strategic resources and international trade (HOI4 Clausewitz model).
//!
//! Engine constants grounded in shipped `common/resources/00_resources.txt`,
//! `common/defines/00_defines.lua`, and `common/ideas/_economic.txt`:
//! * `RESOURCES_PER_CIV_FACTORY = 8` (`00_resources.txt`: `cic = 0.125`, i.e. 1/0.125 = 8 units per CIV)
//! * `CONVOY_COST_PER_RESOURCE = 0.1` (`00_resources.txt`: `convoys = 0.1`, i.e. 1 convoy per 10 units)
//! * `BASE_TRADE_FACTOR = 150.0` (`00_defines.lua:2199` `NTrade.BASE_TRADE_FACTOR`)
//! * `MAX_CIV_FACTORIES_PER_TRADE = 15` (`00_defines.lua:685` `MAX_CIV_FACTORIES_PER_CONTRACT`)
//! * `PRODUCTION_RESOURCE_LACK_PENALTY = -0.05` (`00_defines.lua:654` `NProduction.PRODUCTION_RESOURCE_LACK_PENALTY`)
//! * Export law ratios (`common/ideas/_economic.txt`): `free_trade` = 0.80,
//!   `export_focus` = 0.50 (default), `limited_exports` = 0.25, `closed_economy` = 0.00.

use crate::{par_map_indexed, sorted_txt, text_doc, World};
use std::collections::HashMap;
use std::path::Path;

/// Number of resource units purchased per 1 civilian factory (`cic = 0.125`).
pub const RESOURCES_PER_CIV_FACTORY: u32 = 8;

/// Convoys required per resource unit for overseas trade (`convoys = 0.1`).
pub const CONVOY_COST_PER_RESOURCE: f32 = 0.1;

/// Base trade influence factor (`NTrade.BASE_TRADE_FACTOR`, `00_defines.lua:2199`).
pub const BASE_TRADE_FACTOR: f32 = 150.0;

/// Maximum civilian factories assignable to a single trade deal.
pub const MAX_CIV_FACTORIES_PER_TRADE: u32 = 15;

/// Production output penalty per missing unit of a required resource (`-5%`).
pub const PRODUCTION_RESOURCE_LACK_PENALTY: f32 = -0.05;

/// Per-infrastructure-level resource extraction bonus
/// (`NCountry.INFRASTRUCTURE_RESOURCE_BONUS`, `00_defines.lua:761`).
pub const INFRASTRUCTURE_RESOURCE_BONUS: f32 = 0.15;

/// Maximum aggregate resource-shortage production penalty (`-95%`).
pub const MAX_RESOURCE_DEFICIT_PENALTY: f32 = -0.95;

/// The six strategic resources traded on the world market.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ResourceKind {
    Oil = 0,
    Aluminium = 1,
    Rubber = 2,
    Tungsten = 3,
    Steel = 4,
    Chromium = 5,
}

impl ResourceKind {
    /// All six strategic resources in canonical HOI4 `GFX_resources_strip` order.
    pub const ALL: [ResourceKind; 6] = [
        ResourceKind::Oil,
        ResourceKind::Aluminium,
        ResourceKind::Rubber,
        ResourceKind::Tungsten,
        ResourceKind::Steel,
        ResourceKind::Chromium,
    ];

    /// Array index `0..6`.
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 0-based sprite frame in `GFX_resources_strip` (`icon_frame - 1` from `00_resources.txt`).
    #[inline]
    pub const fn icon_frame(self) -> u32 {
        self as u32
    }

    /// Script key used in `history/states/*.txt` and `common/resources/00_resources.txt`.
    #[inline]
    pub const fn key(self) -> &'static str {
        match self {
            ResourceKind::Oil => "oil",
            ResourceKind::Aluminium => "aluminium",
            ResourceKind::Rubber => "rubber",
            ResourceKind::Tungsten => "tungsten",
            ResourceKind::Steel => "steel",
            ResourceKind::Chromium => "chromium",
        }
    }

    /// Human-readable display label.
    #[inline]
    pub const fn display_name(self) -> &'static str {
        match self {
            ResourceKind::Oil => "Oil",
            ResourceKind::Aluminium => "Aluminium",
            ResourceKind::Rubber => "Rubber",
            ResourceKind::Tungsten => "Tungsten",
            ResourceKind::Steel => "Steel",
            ResourceKind::Chromium => "Chromium",
        }
    }

    /// Parse a resource script key (case-insensitive).
    pub fn from_key(key: &str) -> Option<Self> {
        if key.eq_ignore_ascii_case("oil") {
            Some(ResourceKind::Oil)
        } else if key.eq_ignore_ascii_case("aluminium") || key.eq_ignore_ascii_case("aluminum") {
            Some(ResourceKind::Aluminium)
        } else if key.eq_ignore_ascii_case("rubber") {
            Some(ResourceKind::Rubber)
        } else if key.eq_ignore_ascii_case("tungsten") {
            Some(ResourceKind::Tungsten)
        } else if key.eq_ignore_ascii_case("steel") {
            Some(ResourceKind::Steel)
        } else if key.eq_ignore_ascii_case("chromium") {
            Some(ResourceKind::Chromium)
        } else {
            None
        }
    }
}

/// Natural resource deposits inside a single map state (`history/states/*.txt`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StateResources {
    /// Amounts indexed by [`ResourceKind::index`].
    pub amounts: [f32; 6],
}

impl StateResources {
    #[inline]
    pub fn get(&self, kind: ResourceKind) -> f32 {
        self.amounts[kind.index()]
    }

    #[inline]
    pub fn set(&mut self, kind: ResourceKind, value: f32) {
        self.amounts[kind.index()] = value.max(0.0);
    }

    #[inline]
    pub fn add(&mut self, kind: ResourceKind, delta: f32) {
        self.amounts[kind.index()] = (self.amounts[kind.index()] + delta).max(0.0);
    }

    #[inline]
    pub fn total(&self) -> f32 {
        self.amounts.iter().sum()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.amounts.iter().all(|&v| v <= 0.0)
    }
}

/// Parse `resources = { steel=12 oil=4 ... }` across all `history/states/*.txt`
/// files in parallel using `std::thread::scope` (via [`par_map_indexed`]).
pub fn load_state_resources(game_dir: &Path) -> Result<HashMap<u32, StateResources>, String> {
    let states_dir = game_dir.join("history/states");
    if !states_dir.is_dir() {
        return Err(format!(
            "history/states directory not found: {}",
            states_dir.display()
        ));
    }
    let files = sorted_txt(&states_dir);
    let parsed = par_map_indexed(&files, |_i, file| -> Result<Option<(u32, StateResources)>, String> {
        let doc = text_doc(file).map_err(|e| e.0)?;
        let Some(root) = doc.members_ro(0).find(|m| m.key.is_some()) else {
            return Ok(None);
        };
        if !doc.is_container(root.idx) {
            return Ok(None);
        }
        let mut state_id: Option<u32> = None;
        let mut res = StateResources::default();
        for m in doc.members_ro(root.idx) {
            match m.key {
                Some("id") => {
                    if let Some(id) = doc.val_int(m.idx) {
                        if id > 0 {
                            state_id = Some(id as u32);
                        }
                    }
                }
                Some("resources") if doc.is_container(m.idx) => {
                    for rm in doc.members_ro(m.idx) {
                        let Some(k) = rm.key else { continue };
                        let Some(kind) = ResourceKind::from_key(k) else {
                            continue;
                        };
                        if let Some(val) = doc.val_num(rm.idx) {
                            if val > 0.0 {
                                res.add(kind, val as f32);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        match state_id {
            Some(sid) if !res.is_empty() => Ok(Some((sid, res))),
            _ => Ok(None),
        }
    })?;

    let mut out = HashMap::with_capacity(parsed.len());
    for entry in parsed.into_iter().flatten() {
        out.insert(entry.0, entry.1);
    }
    Ok(out)
}

/// An active bilateral resource trade deal (`8` resource units per `1` civilian factory).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TradeDeal {
    pub importer: String,
    pub exporter: String,
    pub resource: ResourceKind,
    pub units: u32,
    pub civ_cost: u32,
    pub convoy_cost: u32,
}

/// Complete resource accounting snapshot for one country.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CountryResourceBalance {
    /// Domestic extraction from controlled states.
    pub produced: [f32; 6],
    /// Portion reserved for export by trade law (`produced * export_law_ratio`).
    pub exported: [f32; 6],
    /// Resource units purchased from foreign trade deals.
    pub imported: [f32; 6],
    /// Resource demand from active military/naval production lines.
    pub consumed: [f32; 6],
    /// Net balance (`produced - exported + imported - consumed`). Negative values are deficits.
    pub net: [f32; 6],
    /// Civilian factories paid out for imports.
    pub civ_paid: u32,
    /// Civilian factories received from foreign buyers.
    pub civ_received: u32,
    /// Production output penalty from resource shortages (`-5%` per missing unit, capped at `-95%`).
    /// Value is in `-0.95..=0.0` (`0.0` = no deficit).
    pub deficit_penalty: f32,
}

impl CountryResourceBalance {
    #[inline]
    pub fn net_of(&self, kind: ResourceKind) -> f32 {
        self.net[kind.index()]
    }

    #[inline]
    pub fn deficit_of(&self, kind: ResourceKind) -> f32 {
        (-self.net[kind.index()]).max(0.0)
    }

    #[inline]
    pub fn total_deficit(&self) -> f32 {
        self.net.iter().map(|&v| (-v).max(0.0)).sum()
    }

    /// Production multiplier after applying `deficit_penalty` (`0.05..=1.0`).
    #[inline]
    pub fn output_multiplier(&self) -> f32 {
        (1.0 + self.deficit_penalty).clamp(0.05, 1.0)
    }
}

/// World-level resource map and active international trade deals.
#[derive(Clone, Debug, Default)]
pub struct TradeState {
    pub state_resources: HashMap<u32, StateResources>,
    pub deals: Vec<TradeDeal>,
}

impl TradeState {
    /// Construct from preloaded state resources.
    pub fn new(state_resources: HashMap<u32, StateResources>) -> Self {
        Self {
            state_resources,
            deals: Vec::new(),
        }
    }

    /// Load all state resources from `game_dir/history/states/*.txt`.
    pub fn load(game_dir: &Path) -> Result<Self, String> {
        Ok(Self::new(load_state_resources(game_dir)?))
    }

    /// Active export law ratio for `tag` (`common/ideas/_economic.txt`,
    /// `modifier = { min_export = ... }` of the trade-law ideas):
    /// * `free_trade` = `0.80` (line 1233)
    /// * `export_focus` = `0.50` (HOI4 default, line 1348)
    /// * `limited_exports` = `0.25` (line 1479)
    /// * `uncontrolled_exports` = `0.25` (line 1150)
    /// * `autarkic_economy` / `autarkic_economy_improved` = `0.15` (lines 1598, 1641)
    /// * `closed_economy` = `0.00` (line 1745)
    /// * `special_economic_zones` = `0.90` (line 1833)
    pub fn export_law_ratio(world: &World, tag: &str) -> f32 {
        let Some(cs) = world.countries.get(tag).and_then(|c| c.state.as_ref()) else {
            return 0.50;
        };
        // Last trade law added wins (mirrors `economy.rs` `LAW_SLOTS` resolution).
        for idea in cs.ideas.iter().rev() {
            if let Some(ratio) = trade_law_ratio_for_idea(idea) {
                return ratio;
            }
        }
        0.50
    }

    /// Create, update, or remove (when `factories == 0`) a trade deal.
    ///
    /// Applies HOI4 rules: `8` resource units per `1` civilian factory, capped at
    /// [`MAX_CIV_FACTORIES_PER_TRADE`], and `0.1` convoys per resource unit (rounded up).
    pub fn set_trade_deal(
        &mut self,
        importer: &str,
        exporter: &str,
        resource: ResourceKind,
        factories: u32,
    ) {
        if importer.eq_ignore_ascii_case(exporter) || factories == 0 {
            self.deals.retain(|d| {
                !(d.importer.eq_ignore_ascii_case(importer)
                    && d.exporter.eq_ignore_ascii_case(exporter)
                    && d.resource == resource)
            });
            return;
        }
        let civ_cost = factories.min(MAX_CIV_FACTORIES_PER_TRADE);
        let units = civ_cost * RESOURCES_PER_CIV_FACTORY;
        let convoy_cost = ((units as f32) * CONVOY_COST_PER_RESOURCE).ceil() as u32;

        if let Some(existing) = self.deals.iter_mut().find(|d| {
            d.importer.eq_ignore_ascii_case(importer)
                && d.exporter.eq_ignore_ascii_case(exporter)
                && d.resource == resource
        }) {
            existing.units = units;
            existing.civ_cost = civ_cost;
            existing.convoy_cost = convoy_cost;
        } else {
            self.deals.push(TradeDeal {
                importer: importer.to_string(),
                exporter: exporter.to_string(),
                resource,
                units,
                civ_cost,
                convoy_cost,
            });
        }
    }

    /// Adjust an existing trade deal by `delta_factories` (`+1` / `-1`). Returns new `civ_cost`.
    pub fn adjust_trade_deal(
        &mut self,
        importer: &str,
        exporter: &str,
        resource: ResourceKind,
        delta_factories: i32,
    ) -> u32 {
        let cur = self
            .deals
            .iter()
            .find(|d| {
                d.importer.eq_ignore_ascii_case(importer)
                    && d.exporter.eq_ignore_ascii_case(exporter)
                    && d.resource == resource
            })
            .map(|d| d.civ_cost as i32)
            .unwrap_or(0);
        let next = (cur + delta_factories).clamp(0, MAX_CIV_FACTORIES_PER_TRADE as i32) as u32;
        self.set_trade_deal(importer, exporter, resource, next);
        next
    }

    /// Cancel all import deals of `resource` by `importer`.
    pub fn cancel_imports(&mut self, importer: &str, resource: ResourceKind) {
        self.deals.retain(|d| {
            !(d.importer.eq_ignore_ascii_case(importer) && d.resource == resource)
        });
    }

    /// Cancel every deal where `is_hostile(importer, exporter)` returns `true`.
    /// Returns the number of cancelled deals.
    pub fn cancel_hostile_deals<F>(&mut self, mut is_hostile: F) -> usize
    where
        F: FnMut(&str, &str) -> bool,
    {
        let before = self.deals.len();
        self.deals
            .retain(|d| !is_hostile(&d.importer, &d.exporter));
        before - self.deals.len()
    }

    /// Whether `importer` may trade with `exporter` at all: a country
    /// cannot trade with itself or with a country it is at war with
    /// (`has_war_with`, mirrored across both sides).
    pub fn can_trade_with(world: &World, importer: &str, exporter: &str) -> bool {
        if importer.eq_ignore_ascii_case(exporter) {
            return false;
        }
        let at_war = |a: &str, b: &str| -> bool {
            world
                .countries
                .get(&a.to_ascii_uppercase())
                .and_then(|c| c.state.as_ref())
                .map_or(false, |s| s.wars_with.contains(&b.to_ascii_uppercase()))
        };
        !(at_war(importer, exporter) || at_war(exporter, importer))
    }

    /// Maximum civilian factories `exporter` can serve for `resource`:
    /// remaining exportable units / [`RESOURCES_PER_CIV_FACTORY`],
    /// capped at [`MAX_CIV_FACTORIES_PER_TRADE`].
    pub fn max_import_factories(
        &self,
        world: &World,
        exporter: &str,
        resource: ResourceKind,
        state_controllers: &HashMap<u32, String>,
    ) -> u32 {
        let avail = self.available_for_export(world, exporter, state_controllers)[resource.index()]
            .max(0.0);
        ((avail / RESOURCES_PER_CIV_FACTORY as f32).floor() as u32)
            .min(MAX_CIV_FACTORIES_PER_TRADE)
    }

    /// Create/update a deal while enforcing the exporter's remaining
    /// supply and the war/self eligibility rule. Returns the number of
    /// factories actually contracted (`0` = deal removed / not allowed).
    pub fn set_trade_deal_capped(
        &mut self,
        world: &World,
        importer: &str,
        exporter: &str,
        resource: ResourceKind,
        factories: u32,
        state_controllers: &HashMap<u32, String>,
    ) -> u32 {
        if !Self::can_trade_with(world, importer, exporter) || factories == 0 {
            self.set_trade_deal(importer, exporter, resource, 0);
            return 0;
        }
        // updating an existing deal releases its current units first
        let existing = self
            .deals
            .iter()
            .find(|d| {
                d.importer == importer && d.exporter == exporter && d.resource == resource
            })
            .map(|d| d.units)
            .unwrap_or(0);
        let avail = self.available_for_export(world, exporter, state_controllers)[resource.index()]
            + existing as f32;
        let by_supply = (avail.max(0.0) / RESOURCES_PER_CIV_FACTORY as f32).floor() as u32;
        let civ = factories.min(MAX_CIV_FACTORIES_PER_TRADE).min(by_supply);
        self.set_trade_deal(importer, exporter, resource, civ);
        civ
    }

    /// Total resources extracted across all states currently controlled by `tag`.
    pub fn country_produced(
        &self,
        world: &World,
        tag: &str,
        state_controllers: &HashMap<u32, String>,
    ) -> [f32; 6] {
        let mut produced = [0.0f32; 6];
        for (&sid, sr) in &self.state_resources {
            let controller = state_controllers
                .get(&sid)
                .map(String::as_str)
                .or_else(|| {
                    world
                        .states
                        .get(&(sid as i64))
                        .and_then(|s| s.owner.as_deref())
                });
            if controller == Some(tag) {
                // infrastructure multiplies extraction
                // (`NCountry.INFRASTRUCTURE_RESOURCE_BONUS`, 0.15/level).
                let infra = world
                    .states
                    .get(&(sid as i64))
                    .and_then(|s| s.buildings.get("infrastructure").copied())
                    .unwrap_or(0)
                    .max(0) as f32;
                let mult = 1.0 + INFRASTRUCTURE_RESOURCE_BONUS * infra;
                for r in ResourceKind::ALL {
                    produced[r.index()] += sr.amounts[r.index()] * mult;
                }
            }
        }
        produced
    }

    /// Remaining exportable market supply of each resource for `exporter`
    /// (`produced * export_law_ratio - already_sold`).
    pub fn available_for_export(
        &self,
        world: &World,
        exporter: &str,
        state_controllers: &HashMap<u32, String>,
    ) -> [f32; 6] {
        let produced = self.country_produced(world, exporter, state_controllers);
        let ratio = Self::export_law_ratio(world, exporter);
        let mut avail = [0.0f32; 6];
        for r in ResourceKind::ALL {
            avail[r.index()] = produced[r.index()] * ratio;
        }
        for d in &self.deals {
            if d.exporter == exporter {
                let idx = d.resource.index();
                avail[idx] = (avail[idx] - d.units as f32).max(0.0);
            }
        }
        avail
    }

    /// Can `importer` open an import deal for `resource` with `exporter`?
    ///
    /// HOI4 eligibility rules modelled here:
    /// * a country cannot trade with itself;
    /// * the exporter must have exportable market supply left
    ///   (`produced * export law ratio - already sold`);
    /// * countries at war cannot trade (the deal is cancelled on war
    ///   declaration by `cancel_hostile_deals`).
    pub fn can_trade(
        &self,
        world: &World,
        importer: &str,
        exporter: &str,
        resource: ResourceKind,
        state_controllers: &HashMap<u32, String>,
    ) -> bool {
        if importer.eq_ignore_ascii_case(exporter) {
            return false;
        }
        let at_war = world
            .countries
            .get(importer)
            .and_then(|c| c.state.as_ref())
            .map(|s| {
                s.wars_with
                    .iter()
                    .chain(s.defensive_wars.iter())
                    .any(|t| t.eq_ignore_ascii_case(exporter))
            })
            .unwrap_or(false);
        if at_war {
            return false;
        }
        let avail = self.available_for_export(world, exporter, state_controllers);
        avail[resource.index()] > 0.0
    }

    /// Compute full resource balance and exact shortage penalty (`-5%` per missing unit,
    /// capped at `-95%`) for `tag`.
    ///
    /// Imported resources are capped by each exporter's market supply
    /// (`produced * export law ratio`, in deal order) exactly like the
    /// engine's trade-route delivery: a deal can never deliver more of a
    /// resource than the exporter has available to sell.
    pub fn compute_balance(
        &self,
        world: &World,
        tag: &str,
        state_controllers: &HashMap<u32, String>,
        production_demand: [f32; 6],
    ) -> CountryResourceBalance {
        let produced = self.country_produced(world, tag, state_controllers);
        let export_ratio = Self::export_law_ratio(world, tag);
        let mut exported = [0.0f32; 6];
        for r in ResourceKind::ALL {
            exported[r.index()] = produced[r.index()] * export_ratio;
        }

        let mut imported = [0.0f32; 6];
        let mut civ_paid: u32 = 0;
        let mut civ_received: u32 = 0;
        // Exporter market supply, consumed in deal order (delivery cap).
        let mut exporter_avail: HashMap<String, [f32; 6]> = HashMap::new();
        for deal in &self.deals {
            let avail = exporter_avail
                .entry(deal.exporter.clone())
                .or_insert_with(|| {
                    let produced =
                        self.country_produced(world, &deal.exporter, state_controllers);
                    let ratio = Self::export_law_ratio(world, &deal.exporter);
                    let mut a = [0.0f32; 6];
                    for r in ResourceKind::ALL {
                        a[r.index()] = produced[r.index()] * ratio;
                    }
                    a
                });
            let idx = deal.resource.index();
            let delivered = (deal.units as f32).min(avail[idx]).max(0.0);
            avail[idx] = (avail[idx] - delivered).max(0.0);
            if deal.importer == tag {
                imported[idx] += delivered;
                civ_paid = civ_paid.saturating_add(deal.civ_cost);
            }
            if deal.exporter == tag {
                civ_received = civ_received.saturating_add(deal.civ_cost);
            }
        }

        let mut net = [0.0f32; 6];
        let mut total_missing = 0.0f32;
        for r in ResourceKind::ALL {
            let i = r.index();
            let balance = produced[i] - exported[i] + imported[i] - production_demand[i];
            net[i] = balance;
            if balance < 0.0 {
                total_missing += -balance;
            }
        }

        let deficit_penalty = if total_missing > 0.0 {
            (PRODUCTION_RESOURCE_LACK_PENALTY * total_missing)
                .clamp(MAX_RESOURCE_DEFICIT_PENALTY, 0.0)
        } else {
            0.0
        };

        CountryResourceBalance {
            produced,
            exported,
            imported,
            consumed: production_demand,
            net,
            civ_paid,
            civ_received,
            deficit_penalty,
        }
    }
}

fn trade_law_ratio_for_idea(idea: &str) -> Option<f32> {
    // Values are the `min_export` member of each trade law's `modifier`
    // block in common/ideas/_economic.txt (line numbers in the doc above).
    if idea.eq_ignore_ascii_case("free_trade") {
        Some(0.80)
    } else if idea.eq_ignore_ascii_case("export_focus") {
        Some(0.50)
    } else if idea.eq_ignore_ascii_case("limited_exports") {
        Some(0.25)
    } else if idea.eq_ignore_ascii_case("closed_economy") {
        Some(0.0)
    } else if idea.eq_ignore_ascii_case("uncontrolled_exports") {
        Some(0.25)
    } else if idea.eq_ignore_ascii_case("special_economic_zones") {
        Some(0.90)
    } else if idea.eq_ignore_ascii_case("autarkic_economy")
        || idea.eq_ignore_ascii_case("autarkic_economy_improved")
    {
        Some(0.15)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, State};
    use std::path::PathBuf;

    fn sample_world() -> (World, TradeState) {
        let mut world = World::default();
        let mut ger = Country {
            tag: "GER".into(),
            name: "Germany".into(),
            ..Default::default()
        };
        ger.state = Some(CountryState {
            ideas: vec!["limited_exports".into()],
            ..Default::default()
        });
        world.countries.insert("GER".into(), ger);

        let mut swe = Country {
            tag: "SWE".into(),
            name: "Sweden".into(),
            ..Default::default()
        };
        swe.state = Some(CountryState {
            ideas: vec!["free_trade".into()],
            ..Default::default()
        });
        world.countries.insert("SWE".into(), swe);

        let mut sov = Country {
            tag: "SOV".into(),
            name: "Soviet Union".into(),
            ..Default::default()
        };
        sov.state = Some(CountryState {
            ideas: vec!["closed_economy".into()],
            ..Default::default()
        });
        world.countries.insert("SOV".into(), sov);

        world.states.insert(
            51,
            State {
                id: 51,
                owner: Some("GER".into()),
                cores: vec!["GER".into()],
                ..Default::default()
            },
        );
        world.states.insert(
            666,
            State {
                id: 666,
                owner: Some("SWE".into()),
                cores: vec!["SWE".into()],
                ..Default::default()
            },
        );

        let mut sr = HashMap::new();
        let mut s51 = StateResources::default();
        s51.set(ResourceKind::Steel, 40.0);
        sr.insert(51, s51);
        let mut s666 = StateResources::default();
        s666.set(ResourceKind::Steel, 80.0);
        s666.set(ResourceKind::Tungsten, 20.0);
        sr.insert(666, s666);

        (world, TradeState::new(sr))
    }

    #[test]
    fn export_law_ratios_and_last_idea_wins() {
        let (mut world, _) = sample_world();
        assert!((TradeState::export_law_ratio(&world, "GER") - 0.25).abs() < 1e-6);
        assert!((TradeState::export_law_ratio(&world, "SWE") - 0.80).abs() < 1e-6);
        assert!((TradeState::export_law_ratio(&world, "SOV") - 0.0).abs() < 1e-6);
        // Unknown tag defaults to export_focus (0.50).
        assert!((TradeState::export_law_ratio(&world, "ENG") - 0.50).abs() < 1e-6);

        // Full trade-law table as shipped in common/ideas/_economic.txt.
        assert_eq!(trade_law_ratio_for_idea("free_trade"), Some(0.80));
        assert_eq!(trade_law_ratio_for_idea("export_focus"), Some(0.50));
        assert_eq!(trade_law_ratio_for_idea("limited_exports"), Some(0.25));
        assert_eq!(trade_law_ratio_for_idea("uncontrolled_exports"), Some(0.25));
        assert_eq!(trade_law_ratio_for_idea("autarkic_economy"), Some(0.15));
        assert_eq!(trade_law_ratio_for_idea("autarkic_economy_improved"), Some(0.15));
        assert_eq!(trade_law_ratio_for_idea("closed_economy"), Some(0.0));
        assert_eq!(trade_law_ratio_for_idea("special_economic_zones"), Some(0.90));
        assert_eq!(trade_law_ratio_for_idea("partial_economic_mobilisation"), None);

        // Switching law appends a newer idea; latest wins.
        world
            .countries
            .get_mut("GER")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .ideas
            .push("export_focus".into());
        assert!((TradeState::export_law_ratio(&world, "GER") - 0.50).abs() < 1e-6);
    }

    #[test]
    fn trade_eligibility_and_delivery_cap() {
        let (mut world, mut trade) = sample_world();
        let controllers = HashMap::new();
        // SWE has 80 steel * 0.80 = 64 exportable; GER cannot trade with itself.
        assert!(trade.can_trade(&world, "GER", "SWE", ResourceKind::Steel, &controllers));
        assert!(!trade.can_trade(&world, "GER", "GER", ResourceKind::Steel, &controllers));
        // SWE has no tungsten beyond 20 * 0.8 = 16.
        assert!(trade.can_trade(&world, "GER", "SWE", ResourceKind::Tungsten, &controllers));
        // SOV is closed economy -> nothing available.
        assert!(!trade.can_trade(&world, "GER", "SOV", ResourceKind::Steel, &controllers));

        // At war -> no trade.
        world
            .countries
            .get_mut("GER")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .wars_with
            .insert("SWE".into());
        assert!(!trade.can_trade(&world, "GER", "SWE", ResourceKind::Steel, &controllers));
        world
            .countries
            .get_mut("GER")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .wars_with
            .clear();

        // Two importers each ask for 15 factories (120 units) of SWE tungsten,
        // but SWE can only deliver 16 units total: the second deal gets 0.
        trade.set_trade_deal("GER", "SWE", ResourceKind::Tungsten, 15);
        trade.set_trade_deal("ITA", "SWE", ResourceKind::Tungsten, 15);
        let ger = trade.compute_balance(&world, "GER", &controllers, [0.0; 6]);
        assert!((ger.imported[ResourceKind::Tungsten.index()] - 16.0).abs() < 1e-4);
        let ita = trade.compute_balance(&world, "ITA", &controllers, [0.0; 6]);
        assert!((ita.imported[ResourceKind::Tungsten.index()] - 0.0).abs() < 1e-4);
    }

    #[test]
    fn trade_deals_deficit_penalty_and_hostile_cancellation() {
        let (world, mut trade) = sample_world();
        let controllers = HashMap::new();

        // GER produces 40 steel, limited_exports = 25% -> 10 exported -> 30 domestic.
        // Demand 36 steel => -6 steel deficit => -30% penalty (-0.30).
        let mut demand = [0.0f32; 6];
        demand[ResourceKind::Steel.index()] = 36.0;
        let bal = trade.compute_balance(&world, "GER", &controllers, demand);
        assert!((bal.produced[ResourceKind::Steel.index()] - 40.0).abs() < 1e-5);
        assert!((bal.exported[ResourceKind::Steel.index()] - 10.0).abs() < 1e-5);
        assert!((bal.net_of(ResourceKind::Steel) - (-6.0)).abs() < 1e-5);
        assert!((bal.deficit_penalty - (-0.30)).abs() < 1e-5);
        assert!((bal.output_multiplier() - 0.70).abs() < 1e-5);

        // Import 1 CIV factory (8 steel) from SWE -> surplus +2, zero penalty.
        trade.set_trade_deal("GER", "SWE", ResourceKind::Steel, 1);
        assert_eq!(trade.deals.len(), 1);
        assert_eq!(trade.deals[0].units, 8);
        assert_eq!(trade.deals[0].civ_cost, 1);
        assert_eq!(trade.deals[0].convoy_cost, 1);

        let bal2 = trade.compute_balance(&world, "GER", &controllers, demand);
        assert!((bal2.net_of(ResourceKind::Steel) - 2.0).abs() < 1e-5);
        assert_eq!(bal2.civ_paid, 1);
        assert_eq!(bal2.deficit_penalty, 0.0);

        let swe_bal = trade.compute_balance(&world, "SWE", &controllers, [0.0; 6]);
        assert_eq!(swe_bal.civ_received, 1);

        // Huge deficit caps penalty at -95%.
        demand[ResourceKind::Steel.index()] = 200.0;
        let bal_cap = trade.compute_balance(&world, "GER", &controllers, demand);
        assert!((bal_cap.deficit_penalty - (-0.95)).abs() < 1e-5);

        // Factory cap at MAX_CIV_FACTORIES_PER_TRADE.
        trade.set_trade_deal("GER", "SWE", ResourceKind::Tungsten, 99);
        assert_eq!(trade.deals[1].civ_cost, MAX_CIV_FACTORIES_PER_TRADE);
        assert_eq!(
            trade.deals[1].units,
            MAX_CIV_FACTORIES_PER_TRADE * RESOURCES_PER_CIV_FACTORY
        );

        // Cancel hostile deals removes GER <-> SWE when hostile.
        let cancelled = trade.cancel_hostile_deals(|a, b| {
            (a == "GER" && b == "SWE") || (a == "SWE" && b == "GER")
        });
        assert_eq!(cancelled, 2);
        assert!(trade.deals.is_empty());
    }

    #[test]
    fn infrastructure_bonus_export_cap_and_war_eligibility() {
        let (mut world, mut trade) = sample_world();
        let controllers = HashMap::new();

        // SWE extracts 80 steel + 20 tungsten from state 666.
        // INFRASTRUCTURE_RESOURCE_BONUS = 0.15/level: 2 levels → ×1.30.
        world
            .states
            .get_mut(&666)
            .unwrap()
            .buildings
            .insert("infrastructure".into(), 2);
        let swe = trade.country_produced(&world, "SWE", &controllers);
        assert!((swe[ResourceKind::Steel.index()] - 104.0).abs() < 1e-4, "80 × 1.30");

        // free_trade exports 80% → 83.2 steel available → 10 civ factories.
        assert_eq!(
            trade.max_import_factories(&world, "SWE", ResourceKind::Steel, &controllers),
            10
        );
        assert_eq!(
            trade.set_trade_deal_capped(
                &world,
                "GER",
                "SWE",
                ResourceKind::Steel,
                99,
                &controllers
            ),
            10
        );
        assert_eq!(trade.deals[0].units, 80);

        // War makes the partners ineligible; the deal is removed.
        world
            .countries
            .get_mut("SWE")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .wars_with
            .insert("GER".into());
        assert!(!TradeState::can_trade_with(&world, "GER", "SWE"));
        assert_eq!(
            trade.set_trade_deal_capped(
                &world,
                "GER",
                "SWE",
                ResourceKind::Steel,
                2,
                &controllers
            ),
            0
        );
        assert!(trade.deals.is_empty());
    }

    #[test]
    fn real_hoi4_1936_state_resources_load_parallel() {
        let Some(game_dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from) else {
            return;
        };
        if !game_dir.is_dir() {
            return;
        }
        let world = World::load_for_gui(&game_dir).expect("World::load_for_gui failed");
        let trade = TradeState::load(&game_dir).expect("TradeState::load failed");
        assert!(
            trade.state_resources.len() > 250,
            "expected >250 resource-bearing states, got {}",
            trade.state_resources.len()
        );

        let controllers = HashMap::new();
        let ger = trade.country_produced(&world, "GER", &controllers);
        let fra = trade.country_produced(&world, "FRA", &controllers);
        let mal = trade.country_produced(&world, "MAL", &controllers);
        let sov = trade.country_produced(&world, "SOV", &controllers);

        // Verify real 1936 resource distributions:
        // GER: heavy steel & aluminium (also state 51 Moselland parses cleanly with coal present).
        assert!(ger[ResourceKind::Steel.index()] >= 100.0, "GER steel={:?}", ger);
        assert!(ger[ResourceKind::Aluminium.index()] >= 50.0, "GER al={:?}", ger);
        assert!(trade.state_resources.get(&51).unwrap().get(ResourceKind::Steel) > 0.0);
        // FRA: major steel & aluminium producer.
        assert!(fra[ResourceKind::Steel.index()] >= 200.0, "FRA steel={:?}", fra);
        assert!(fra[ResourceKind::Aluminium.index()] >= 150.0, "FRA al={:?}", fra);
        // MAL (British Malaya): dominant rubber producer.
        assert!(mal[ResourceKind::Rubber.index()] >= 300.0, "MAL rubber={:?}", mal);
        // SOV: major oil & steel producer.
        assert!(sov[ResourceKind::Oil.index()] >= 100.0, "SOV oil={:?}", sov);
        assert!(sov[ResourceKind::Steel.index()] >= 250.0, "SOV steel={:?}", sov);
    }

    #[test]
    fn real_hoi4_resource_definitions_match_constants() {
        let Some(game_dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from) else {
            return;
        };
        if !game_dir.is_dir() {
            return;
        }
        let path = game_dir.join("common/resources/00_resources.txt");
        let Ok(doc) = crate::text_doc(&path) else {
            return;
        };
        let mut cic = None;
        let mut convoys = None;
        for m in doc.members_ro(0) {
            if m.key != Some("resources") || !doc.is_container(m.idx) {
                continue;
            }
            for rm in doc.members_ro(m.idx) {
                if rm.key != Some("steel") || !doc.is_container(rm.idx) {
                    continue;
                }
                for f in doc.members_ro(rm.idx) {
                    match f.key {
                        Some("cic") => cic = doc.val_num(f.idx),
                        Some("convoys") => convoys = doc.val_num(f.idx),
                        _ => {}
                    }
                }
            }
        }
        let cic = cic.expect("steel cic") as f32;
        let convoys = convoys.expect("steel convoys") as f32;
        // 00_resources.txt: cic = 0.125 -> 8 resource units per civilian factory.
        assert_eq!((1.0 / cic).round() as u32, RESOURCES_PER_CIV_FACTORY);
        assert!((convoys - CONVOY_COST_PER_RESOURCE).abs() < 1e-6);
    }
}
